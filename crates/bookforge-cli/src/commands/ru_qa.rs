use anyhow::{Context, Result};
use bookforge_core::ReasoningMode;
use bookforge_core::config::{JsonMode, RetryAfterPolicy};
use bookforge_core::glossary::{GlossaryCategory, GlossaryScopeKind, GlossaryStatus, GlossaryTerm};
use bookforge_core::ir::Block;
use bookforge_core::providers::provider_defaults;
#[cfg(test)]
use bookforge_epub::read_epub;
use bookforge_llm::{
    CompletionRequest, DEFAULT_DECISION_MODEL, GeminiDecisionClient, KeyManagerV106, LlmProvider,
    MockMode, MockProvider, MultiKeyProvider, OpenAiCompatibleConfig, OpenAiCompatibleProvider,
    RequestMetadata, ResponseFormat, SemanticVerdict, apply_verified_patches_with_verdicts,
    decision_contract_fallback_reason, discover_gemini_keys_from_env, gemini_free_tier_pool_config,
    is_russian_target, judge_pair_semantic, resolve_gemini_proxy,
};
use bookforge_ru_qa::{
    LegacyBible, MasterGlossary, MorphEngine, PassportEvidence, RuFeatureOptions, RuSyntaxChecker,
    Severity, audit_pair, audit_pair_with_syntax, build_passport_with_evidence,
    check_adjacent_gender_slips_with_morph, check_first_person_gender_slips_with_morph,
    index_en_candidates, select_best_term_strict, verify_bible_genders_en,
};
use bookforge_store::{EditorialQaFindingInput, JobStore};
use clap::{Args, Subcommand};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Args)]
pub struct RuQaArgs {
    #[command(subcommand)]
    pub action: RuQaAction,
}

#[derive(Debug, Subcommand)]
pub enum RuQaAction {
    /// Audit an English source EPUB against its Russian translation using pure-Rust NLP + rusyntax.
    Audit {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        target: PathBuf,
        #[arg(long)]
        bible: Option<PathBuf>,
        #[arg(long)]
        ru_syntax_model: Option<PathBuf>,
        #[arg(long)]
        json: Option<PathBuf>,
        #[arg(long, default_value_t = 30)]
        max_samples: usize,
    },
    /// Deterministic EN term candidate indexer + preflight Bible gender verifier (`ensyntax`).
    IndexBible {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        bible: Option<PathBuf>,
        #[arg(long)]
        en_syntax_model: Option<PathBuf>,
        #[arg(long, default_value_t = 3)]
        min_count: usize,
        #[arg(long, default_value_t = 6)]
        lowercase_min: usize,
        #[arg(long, default_value_t = 120)]
        max_items: usize,
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// Profile and validate a master EN->RU glossary CSV with `rumorph`.
    GlossaryAudit {
        #[arg(long)]
        csv: PathBuf,
        #[arg(long, default_value = "lit")]
        tag: String,
        #[arg(long, default_value_t = 0.70)]
        min_score: f64,
    },
    /// Import rumorph-validated terms from ULTIMATE_GLOSSARY.csv (or embedded master_glossary.tsv.gz) into BookForge SQLite glossary.
    ImportMasterGlossary {
        #[arg(long)]
        csv: Option<PathBuf>,
        #[arg(long)]
        book_id: String,
        #[arg(long)]
        source: Option<PathBuf>,
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long, default_value = "lit")]
        tag: String,
        #[arg(long, default_value_t = 0.85)]
        min_score: f64,
        #[arg(long, default_value_t = 500)]
        limit: usize,
        /// Strict domain matching: import ONLY terms explicitly tagged with `--tag`
        /// (prevents `::biz`/`::sci`/`::gen` terms leaking into `::lit`).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        strict_domain: bool,
    },
    /// Run pure-Rust RU QA (plus optional semantic-judge / patch-judge) on a BookForge job and save findings to Review Studio v2.
    ReviewJob {
        job_id: String,
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long)]
        bible: Option<PathBuf>,
        #[arg(long)]
        ru_syntax_model: Option<PathBuf>,
        #[arg(long, default_value_t = false)]
        semantic_judge: bool,
        #[arg(long, default_value_t = false)]
        patch_judge: bool,
        #[arg(long, default_value_t = false)]
        decision_judge: bool,
        #[arg(long)]
        gemini_proxy: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value_t = false)]
        gemini_key_pool: bool,
        #[arg(long, default_value_t = 0.65, value_parser = parse_unit_interval, allow_hyphen_values = true)]
        min_confidence: f64,
        /// Risk-axis threshold for the calibrated `has_issue` aggregate (0.0..=1.0).
        #[arg(long, default_value_t = 0.55, value_parser = parse_unit_interval, allow_hyphen_values = true)]
        min_risk: f64,
        /// Style-axis threshold on the 0..3 quality score.
        #[arg(long, default_value_t = 2.2, value_parser = parse_style_threshold, allow_hyphen_values = true)]
        min_style: f64,
    },
    /// Inspect discovered free-tier Gemini keys and Token Harbor env status (never prints secrets).
    KeysStatus,
}

fn parse_unit_interval(raw: &str) -> std::result::Result<f64, String> {
    let value: f64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("expected a number in [0.0, 1.0], got '{raw}'"))?;
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(format!("expected a number in [0.0, 1.0], got '{raw}'"));
    }
    Ok(value)
}

fn parse_style_threshold(raw: &str) -> std::result::Result<f64, String> {
    let value: f64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("expected a number in [0.0, 3.0], got '{raw}'"))?;
    if !value.is_finite() || !(0.0..=3.0).contains(&value) {
        return Err(format!("expected a number in [0.0, 3.0], got '{raw}'"));
    }
    Ok(value)
}

fn block_text(block: &Block) -> String {
    block
        .text_runs
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("")
}

fn resolve_model_path(explicit: Option<&Path>, default_filename: &str) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return p.exists().then(|| p.to_path_buf());
    }
    let cwd_candidate = Path::new("models").join(default_filename);
    if cwd_candidate.exists() {
        return Some(cwd_candidate);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for anc in parent.ancestors().take(4) {
            let c = anc.join("models").join(default_filename);
            if c.exists() {
                return Some(c);
            }
        }
    }
    None
}

#[cfg(feature = "embed-models")]
const EMBEDDED_RU_SYNTAX: &[u8] = include_bytes!("../../../../models/ru-syntax.bin");
#[cfg(feature = "embed-models")]
const EMBEDDED_EN_SYNTAX: &[u8] = include_bytes!("../../../../models/en-syntax.bin");

fn load_ru_syntax(explicit: Option<&Path>) -> Option<RuSyntaxChecker> {
    if let Some(p) = resolve_model_path(explicit, "ru-syntax.bin") {
        return RuSyntaxChecker::from_model_path(p).ok();
    }
    #[cfg(feature = "embed-models")]
    {
        RuSyntaxChecker::from_model_bytes(EMBEDDED_RU_SYNTAX).ok()
    }
    #[cfg(not(feature = "embed-models"))]
    None
}

fn load_en_syntax(explicit: Option<&Path>) -> Option<bookforge_ru_qa::ensyntax::Parser> {
    if let Some(p) = resolve_model_path(explicit, "en-syntax.bin") {
        return bookforge_ru_qa::ensyntax::Parser::from_path(p).ok();
    }
    #[cfg(feature = "embed-models")]
    {
        bookforge_ru_qa::ensyntax::Parser::from_bytes(EMBEDDED_EN_SYNTAX).ok()
    }
    #[cfg(not(feature = "embed-models"))]
    None
}

fn open_store(db: Option<&Path>) -> Result<JobStore> {
    match db {
        Some(p) => Ok(JobStore::open(p)?),
        None => Ok(JobStore::open_default()?),
    }
}

pub async fn run(args: RuQaArgs) -> Result<()> {
    match args.action {
        RuQaAction::KeysStatus => run_keys_status(),
        RuQaAction::GlossaryAudit {
            csv,
            tag,
            min_score,
        } => run_glossary_audit(&csv, &tag, min_score),
        RuQaAction::IndexBible {
            source,
            bible,
            en_syntax_model,
            min_count,
            lowercase_min,
            max_items,
            json,
        } => run_index_bible(
            &source,
            bible.as_deref(),
            en_syntax_model.as_deref(),
            min_count,
            lowercase_min,
            max_items,
            json.as_deref(),
        ),
        RuQaAction::ImportMasterGlossary {
            csv,
            book_id,
            source,
            db,
            tag,
            min_score,
            limit,
            strict_domain,
        } => run_import_master_glossary(
            csv.as_deref(),
            &book_id,
            source.as_deref(),
            db.as_deref(),
            &tag,
            min_score,
            limit,
            strict_domain,
        ),
        RuQaAction::ReviewJob {
            job_id,
            db,
            bible,
            ru_syntax_model,
            semantic_judge,
            patch_judge,
            decision_judge,
            gemini_proxy,
            provider,
            model,
            gemini_key_pool,
            min_confidence,
            min_risk,
            min_style,
        } => {
            run_review_job(
                &job_id,
                db.as_deref(),
                bible.as_deref(),
                ru_syntax_model.as_deref(),
                semantic_judge,
                patch_judge,
                decision_judge,
                gemini_proxy.as_deref(),
                provider.as_deref(),
                model.as_deref(),
                gemini_key_pool,
                min_confidence,
                min_risk,
                min_style,
            )
            .await
        }
        RuQaAction::Audit {
            source,
            target,
            bible,
            ru_syntax_model,
            json,
            max_samples,
        } => run_epub_audit(
            &source,
            &target,
            bible.as_deref(),
            ru_syntax_model.as_deref(),
            json.as_deref(),
            max_samples,
        ),
    }
}

fn run_keys_status() -> Result<()> {
    let gemini = discover_gemini_keys_from_env();
    println!(
        "Gemini free-tier key pool: {} key(s) discovered",
        gemini.len()
    );
    for k in &gemini {
        println!(
            "  [{}] env={} len={} (secret redacted)",
            k.meta.index, k.meta.source_env, k.meta.length
        );
    }
    match std::env::var("TOKENHARBOR_API_KEY") {
        Ok(v) if !v.trim().is_empty() => {
            println!(
                "Token Harbor: SET (len={}, secret redacted)",
                v.trim().len()
            );
        }
        _ => {
            println!(
                "Token Harbor: NOT SET (set TOKENHARBOR_API_KEY for deepseek-v4.1-flash-1214)"
            );
        }
    }
    let ru_m = resolve_model_path(None, "ru-syntax.bin");
    let en_m = resolve_model_path(None, "en-syntax.bin");
    let ru_label = ru_m
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| {
            if cfg!(feature = "embed-models") {
                "<embedded>".into()
            } else {
                "MISSING".into()
            }
        });
    let en_label = en_m
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| {
            if cfg!(feature = "embed-models") {
                "<embedded>".into()
            } else {
                "MISSING".into()
            }
        });
    println!("Syntax models: ru-syntax.bin={ru_label} | en-syntax.bin={en_label}");
    #[cfg(feature = "pdf-hayro")]
    println!(
        "PDF backend: hayro (pure Rust, no external Poppler required; --pdf-backend poppler available)"
    );
    #[cfg(not(feature = "pdf-hayro"))]
    println!("PDF backend: poppler (external tools required)");
    #[cfg(feature = "ocr-rten")]
    {
        match bookforge_pdf::discover_rten_ocr_models() {
            Some((det, rec)) => println!(
                "OCR models (ocrs): det={} | rec={}",
                det.display(),
                rec.display()
            ),
            None if bookforge_pdf::has_embedded_ocr_models() => {
                println!(
                    "OCR models (ocrs): <embedded:text-detection.onnx> | <embedded:text-recognition.onnx>"
                )
            }
            None => println!(
                "OCR models (ocrs): MISSING (place text-detection.onnx + text-recognition.onnx in models/)"
            ),
        }
    }
    if bookforge_ru_qa::has_embedded_glossary() {
        println!(
            "Master glossary: <embedded: master_glossary.tsv.gz ({:.2} MB)>",
            bookforge_ru_qa::embedded_glossary_byte_len() as f64 / (1024.0 * 1024.0)
        );
    } else if let Some(p) = resolve_model_path(None, "master_glossary.tsv.gz") {
        println!("Master glossary: {}", p.display());
    } else {
        println!("Master glossary: external (--csv required)");
    }
    let proxy = resolve_gemini_proxy(None).or_else(|| {
        std::env::var("HTTPS_PROXY")
            .ok()
            .filter(|s| !s.trim().is_empty())
    });
    println!(
        "Gemini proxy: {}",
        proxy.unwrap_or_else(|| "DIRECT (none)".into())
    );
    Ok(())
}

fn run_glossary_audit(csv: &Path, tag: &str, min_score: f64) -> Result<()> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let mg = MasterGlossary::load_csv(csv, min_score, tag, Some(&morph))
        .with_context(|| format!("loading glossary CSV {}", csv.display()))?;
    println!("Master glossary: {}", csv.display());
    println!(
        "  total={} kept={} dropped_cyr_en={} dropped_date={} dropped_bad_agreement={}",
        mg.stats.total_rows,
        mg.stats.kept_rows,
        mg.stats.dropped_cyr_en,
        mg.stats.dropped_date_noise,
        mg.stats.dropped_bad_agreement
    );
    Ok(())
}

fn run_index_bible(
    source: &Path,
    bible_path: Option<&Path>,
    en_syntax_model: Option<&Path>,
    min_count: usize,
    lowercase_min: usize,
    max_items: usize,
    json_out: Option<&Path>,
) -> Result<()> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let book = bookforge_epub::read_book(source)
        .with_context(|| format!("reading {}", source.display()))?;
    let full_text = book
        .blocks
        .iter()
        .map(block_text)
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    let candidates = index_en_candidates(&full_text, &morph, min_count, lowercase_min, max_items);
    let en_parser = load_en_syntax(en_syntax_model);

    let verifications = if let Some(bp) = bible_path {
        let b = LegacyBible::load_json(bp).map_err(|e| anyhow::anyhow!(e))?;
        let chars: Vec<(String, Option<String>)> = b
            .characters
            .iter()
            .filter(|c| !c.name_en.trim().is_empty())
            .map(|c| (c.name_en.clone(), c.gender.clone()))
            .collect();
        verify_bible_genders_en(&full_text, &chars, &morph, en_parser.as_ref())
    } else {
        Vec::new()
    };

    println!(
        "IndexBible: {} ({} chars, en-syntax={})",
        source.display(),
        full_text.len(),
        if en_parser.is_some() { "ON" } else { "OFF" }
    );
    println!("  candidates: {}", candidates.len());
    for c in candidates.iter().take(20) {
        println!("    [{}] {} (x{})", c.kind, c.text, c.count);
    }
    if !verifications.is_empty() {
        let contradictions = verifications.iter().filter(|v| v.contradiction).count();
        println!(
            "  Bible gender verification: {} chars, contradictions={contradictions}",
            verifications.len()
        );
        for v in &verifications {
            let flag = if v.contradiction {
                "CONTRADICTION!"
            } else {
                "ok"
            };
            println!(
                "    {} | cur={:?} inferred={:?} via={} (he={} she={}) [{}]",
                v.name_en,
                v.current_gender,
                v.inferred_gender,
                v.source,
                v.he_votes,
                v.she_votes,
                flag
            );
        }
    }

    if let Some(out) = json_out {
        let payload = serde_json::json!({
            "source": source.display().to_string(),
            "en_syntax_active": en_parser.is_some(),
            "candidates": candidates,
            "gender_verifications": verifications,
        });
        fs::write(out, serde_json::to_string_pretty(&payload)?)?;
        println!("  saved to {}", out.display());
    }
    Ok(())
}

const AMBIGUOUS_SOFT_HINT_WORDS: &[&str] = &[
    "bond", "order", "light", "case", "land", "point", "line", "run", "set", "state", "right",
    "left", "head", "hand", "back", "side", "way", "time", "work", "life", "world", "house",
    "room", "door", "water", "fire", "earth", "air", "sound", "voice", "face", "eye", "name",
    "word", "book", "story", "part", "place", "kind", "form", "type", "level", "power", "force",
    "change", "move", "turn", "start", "end", "open", "close", "hold", "keep", "give", "take",
    "make", "go", "come", "see", "look", "feel", "find", "tell", "ask", "call", "try", "need",
    "want", "like", "love", "hate", "know", "think", "mean", "show", "lead", "follow", "bring",
    "carry", "break", "build", "grow", "live", "die", "play", "read", "write", "speak", "hear",
    "watch", "wait", "help", "use",
];

fn is_ambiguous_soft_hint(en_term: &str) -> bool {
    let trimmed = en_term.trim();
    if trimmed.contains(char::is_whitespace) {
        return false;
    }
    AMBIGUOUS_SOFT_HINT_WORDS.contains(&trimmed.to_lowercase().as_str())
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal CLI subcommand forwarding flat clap flags directly"
)]
fn run_import_master_glossary(
    csv: Option<&Path>,
    book_id: &str,
    source_epub: Option<&Path>,
    db: Option<&Path>,
    tag: &str,
    min_score: f64,
    limit: usize,
    strict_domain: bool,
) -> Result<()> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let mg = if let Some(csv_path) = csv {
        MasterGlossary::load_csv(csv_path, min_score, tag, Some(&morph))
            .with_context(|| format!("loading glossary CSV {}", csv_path.display()))?
    } else if let Some(gz_path) = resolve_model_path(None, "master_glossary.tsv.gz") {
        let bytes = fs::read(&gz_path)
            .with_context(|| format!("reading glossary archive {}", gz_path.display()))?;
        MasterGlossary::load_tsv_gz_bytes(&bytes, min_score, tag, None)
            .with_context(|| format!("decoding glossary archive {}", gz_path.display()))?
    } else {
        #[cfg(feature = "embed-glossary")]
        {
            MasterGlossary::load_embedded(min_score, tag)
                .context("decoding embedded master_glossary.tsv.gz")?
        }
        #[cfg(not(feature = "embed-glossary"))]
        {
            anyhow::bail!(
                "no glossary provided: pass --csv <ULTIMATE_GLOSSARY.csv>, place master_glossary.tsv.gz in models/, or rebuild with --features embed-glossary"
            );
        }
    };

    let book_text_lower = if let Some(src) = source_epub {
        let book =
            bookforge_epub::read_book(src).with_context(|| format!("reading {}", src.display()))?;
        Some(
            book.blocks
                .iter()
                .map(block_text)
                .collect::<Vec<_>>()
                .join(" "),
        )
    } else {
        None
    };

    // N8-06: F65 Aho-Corasick word-boundary pass plus `enmorph` lemma matching
    // so `alien ships` finds the master term `alien ship`, while `land` never
    // matches inside `island`.
    let matched_terms: Option<HashSet<String>> = book_text_lower.as_deref().map(|text| {
        let mut matched = mg.matched_terms_in_text(text);
        let lemmas = morph.en_lemmas(text);
        for entry in mg.iter() {
            let key = entry.en_term.to_lowercase();
            if !matched.contains(&key) && morph.en_term_present_in_lemmas(&lemmas, &entry.en_term) {
                matched.insert(key);
            }
        }
        matched
    });

    let mut ranked: Vec<_> = mg
        .iter()
        .filter(|e| {
            if let Some(ref matched) = matched_terms {
                matched.contains(&e.en_term.to_lowercase())
            } else {
                true
            }
        })
        // F12: strict-domain filter BEFORE sort/truncate.
        .filter(|e| {
            if strict_domain {
                !select_best_term_strict(&e.ru_options, tag, true).is_empty()
            } else {
                true
            }
        })
        // LIT-13: skip ambiguous base single-word vocabulary from soft hints.
        .filter(|e| !is_ambiguous_soft_hint(&e.en_term))
        .collect();
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    ranked.truncate(limit);

    let terms: Vec<GlossaryTerm> = ranked
        .into_iter()
        .filter_map(|e| {
            let ru = select_best_term_strict(&e.ru_options, tag, strict_domain);
            if ru.is_empty() {
                return None;
            }
            Some(GlossaryTerm {
                id: None,
                scope_kind: GlossaryScopeKind::Book,
                scope_id: Some(book_id.to_string()),
                source_text: e.en_term.to_string(),
                target_text: ru,
                category: GlossaryCategory::Phrase,
                notes: Some(format!(
                    "ULTIMATE_GLOSSARY soft hint::{tag} strict={strict_domain} score={:.3}",
                    e.score
                )),
                case_sensitive: false,
                always_active: false,
                // LIT-13: master glossary is a soft hint, never a hard Accepted rule.
                status: GlossaryStatus::AutoCandidate,
                source_language: "en".to_string(),
                target_language: "ru".to_string(),
                source_count: 1,
            })
        })
        .collect();

    let store = open_store(db)?;
    let imported = store.upsert_glossary_terms(&terms)?;
    println!(
        "Imported {imported} clean rumorph-validated terms into book_id={book_id} (csv kept={}, dropped_bad_agreement={})",
        mg.stats.kept_rows, mg.stats.dropped_bad_agreement
    );
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ReviewJobReport {
    pub blocks_audited: usize,
    pub findings_saved: usize,
    pub patches_applied: usize,
    pub decision_status: String,
    pub semantic_status: String,
    pub patch_status: String,
    pub rusyntax_on: bool,
}

impl ReviewJobReport {
    pub(crate) fn summary_line(&self, job_id: &str, rusyntax_on: bool) -> String {
        format!(
            "ReviewJob {job_id}: audited {} blocks (rusyntax={}, decision={}, semantic={}, patch={}) -> saved {} findings ({} patches applied) into Review Studio v2",
            self.blocks_audited,
            if rusyntax_on { "ON" } else { "OFF" },
            self.decision_status,
            self.semantic_status,
            self.patch_status,
            self.findings_saved,
            self.patches_applied
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AppliedBlockPatch {
    pub segment_id: String,
    pub block_id: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ReviewJobOutcome {
    pub report: ReviewJobReport,
    pub applied_patches: Vec<AppliedBlockPatch>,
}

#[derive(Debug, Clone)]
pub(crate) struct ReviewJobOptions<'a> {
    pub bible_path: Option<&'a Path>,
    pub ru_syntax_model: Option<&'a Path>,
    pub do_semantic: bool,
    pub do_patch: bool,
    pub do_decision: bool,
    pub gemini_proxy: Option<&'a str>,
    pub min_confidence: f64,
    pub min_risk: f64,
    pub min_style: f64,
    pub cancel_token: Option<tokio_util::sync::CancellationToken>,
    pub human_stdout: bool,
    /// Test seam: bypass real env key discovery without mutating process env.
    pub gemini_keys_override: Option<Vec<bookforge_llm::KeySecret>>,
    /// Shared 50K TPM key manager (`F27`) when the caller already runs a pool.
    pub key_manager: Option<KeyManagerV106>,
    /// Test seam for the `gemini-decision-2` endpoint.
    pub decision_endpoint_override: Option<&'a str>,
    /// Optional override for the batched patch_judge token budget (~40-60K by
    /// default; test seam).
    pub patch_batch_token_target: Option<usize>,
}

struct ReviewBlock {
    segment_id: String,
    block_id: String,
    source: String,
    target: String,
}

struct ReviewFinding {
    segment_id: String,
    block_id: String,
    kind: String,
    severity: String,
    message: String,
    snippet: String,
    suggested_translation: Option<String>,
    reviewer_model: String,
}

/// Owned snapshot of a finding so the final SQLite write can move it into
/// `spawn_blocking` (`F61`) without borrowing the async stack frame.
struct OwnedEditorialFinding {
    segment_id: String,
    block_id: String,
    kind: String,
    severity: String,
    message: String,
    translation_excerpt: Option<String>,
    suggested_translation: Option<String>,
    reviewer_model: String,
}

#[cfg(test)]
static F61_BLOCKING_TASKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// F61: run synchronous SQLite/FS/EPUB work on Tokio's blocking pool.
async fn run_blocking_review_io<T, F>(label: &'static str, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    #[cfg(test)]
    F61_BLOCKING_TASKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    tokio::task::spawn_blocking(f)
        .await
        .with_context(|| format!("blocking {label} task failed"))?
}

#[derive(Default)]
struct BibleContext {
    glossary: Vec<(String, String)>,
    characters: Vec<(String, String)>,
    characters_block: String,
    speech: Vec<(String, String, String)>,
    narrative_voice: String,
    style_note: String,
    narrator_gender: Option<String>,
    raw_rules: Vec<String>,
    style_sheet_block: String,
    entity_notes: Vec<String>,
    tu_vy_pairs: Vec<String>,
    do_not_translate: Vec<String>,
}

pub(crate) fn build_protected_latin(glossary: &[(String, String)]) -> HashSet<String> {
    let mut protected_latin = HashSet::new();
    for (en, _ru) in glossary {
        for word in en.split_whitespace() {
            let normalized = word
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if !normalized.is_empty() {
                protected_latin.insert(normalized);
            }
        }
    }
    protected_latin
}

fn build_openai_config(
    provider_name: &str,
    model_override: Option<&str>,
    base_url_override: Option<&str>,
    api_key_env_override: Option<&str>,
    reasoning_mode: ReasoningMode,
) -> Result<OpenAiCompatibleConfig> {
    let defaults = provider_defaults(provider_name)
        .with_context(|| format!("unknown provider '{provider_name}'"))?;
    let base_url = base_url_override
        .map(str::to_string)
        .or_else(|| defaults.base_url.map(str::to_string))
        .with_context(|| format!("provider '{provider_name}' requires explicit base_url"))?;
    let model = model_override
        .or(defaults.default_model)
        .with_context(|| format!("provider '{provider_name}' requires --model"))?
        .to_string();
    let api_key_env = api_key_env_override
        .unwrap_or(defaults.api_key_env)
        .to_string();
    Ok(OpenAiCompatibleConfig {
        base_url,
        api_key_env,
        model,
        timeout_seconds: 120,
        provider_max_attempts: 3,
        reasoning_mode,
        retry_after_policy: RetryAfterPolicy::RespectHeader,
        max_backoff_seconds: 30,
        max_idle_per_host: 4,
        json_mode: JsonMode::Auto,
    })
}

fn push_unique_pair(
    out: &mut Vec<(String, String)>,
    seen: &mut HashSet<String>,
    source: String,
    target: String,
) {
    let key = source.trim().to_lowercase();
    if key.is_empty() || target.trim().is_empty() || !seen.insert(key) {
        return;
    }
    out.push((source, target));
}

fn load_bible_context(
    store: &JobStore,
    job: &bookforge_store::JobRecord,
    bible_path: Option<&Path>,
) -> Result<BibleContext> {
    let mut ctx = BibleContext::default();
    let mut seen_glossary = HashSet::new();

    if let Some(bp) = bible_path {
        let bible = LegacyBible::load_json(bp).map_err(|e| anyhow::anyhow!(e))?;
        ctx.narrative_voice = bible.narrative_voice.clone();
        ctx.style_note = bible.style_note.clone();
        ctx.narrator_gender = bible.narrator_gender.clone();
        ctx.characters_block = bible.characters_prompt_block();
        ctx.raw_rules.extend(bible.raw_name_rules.iter().cloned());
        ctx.raw_rules.extend(bible.raw_term_rules.iter().cloned());
        for (en, ru) in bible.glossary_pairs() {
            push_unique_pair(&mut ctx.glossary, &mut seen_glossary, en, ru);
        }
        for c in &bible.characters {
            if let Some(gender) = c.gender.as_deref()
                && !c.name_ru.trim().is_empty()
            {
                ctx.characters.push((c.name_ru.clone(), gender.to_string()));
            }
            if !c.speech.trim().is_empty() {
                ctx.speech
                    .push((c.name_en.clone(), c.name_ru.clone(), c.speech.clone()));
            }
        }
    }

    let Some(book_id) = job.book_id.as_deref() else {
        return Ok(ctx);
    };
    let effective_source = job
        .source_lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto");

    let mut terms = store.load_active_glossary_terms(
        effective_source,
        &job.target_lang,
        Some(book_id),
        job.series_id.as_deref(),
    )?;
    if effective_source != "auto" {
        let auto_book: Vec<_> = store
            .load_active_glossary_terms("auto", &job.target_lang, Some(book_id), None)?
            .into_iter()
            .filter(|term| term.scope_kind == GlossaryScopeKind::Book)
            .collect();
        terms.extend(auto_book);
    }
    for term in terms {
        push_unique_pair(
            &mut ctx.glossary,
            &mut seen_glossary,
            term.source_text,
            term.target_text,
        );
    }

    let mut stored_entities = store.load_active_entities(
        effective_source,
        &job.target_lang,
        Some(book_id),
        job.series_id.as_deref(),
    )?;
    if effective_source != "auto" {
        let auto_book: Vec<_> = store
            .load_active_entities("auto", &job.target_lang, Some(book_id), None)?
            .into_iter()
            .filter(|entity| entity.scope_kind == GlossaryScopeKind::Book)
            .collect();
        stored_entities.extend(auto_book);
    }
    let active: Vec<bookforge_core::entity::Entity> = stored_entities
        .into_iter()
        .map(|r| bookforge_core::entity::Entity {
            id: Some(r.id),
            scope_kind: r.scope_kind,
            scope_id: r.scope_id,
            source_name: r.source_name,
            target_name: r.target_name,
            gender_target: r.gender_target,
            role: r.role,
            notes: r.notes,
            source_language: r.source_language,
            target_language: r.target_language,
        })
        .collect();
    for entity in bookforge_core::entity::merge_scope_entities(&active) {
        if let Some(gender) = entity.gender_target {
            ctx.characters
                .push((entity.target_name.clone(), gender.as_short().to_string()));
        }
        if let Some(notes) = entity
            .notes
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            ctx.entity_notes
                .push(format!("{} — {notes}", entity.target_name));
        }
    }

    let sheets = store.load_active_style_sheets(
        &job.target_lang,
        Some(book_id),
        job.series_id.as_deref(),
    )?;
    let mut parsed = Vec::new();
    for record in sheets {
        match crate::commands::style::parse_style_toml(&record.content_toml) {
            Ok(sheet) => parsed.push(sheet),
            Err(err) => tracing::warn!(
                style_id = record.id,
                "skipping stored style sheet that failed to parse: {err}"
            ),
        }
    }
    if let Some(merged) = bookforge_core::style::merge_style_sheets(&parsed) {
        if let Some(gender) = merged.narrator_gender.as_deref()
            && ctx.narrator_gender.is_none()
        {
            ctx.narrator_gender = Some(gender.to_string());
        }
        ctx.tu_vy_pairs = merged.tu_vy_pairs.clone();
        ctx.do_not_translate = merged.do_not.translate_terms.clone();
        ctx.style_sheet_block = bookforge_core::style::render_style_block(Some(&merged));
    }
    Ok(ctx)
}

fn render_glossary_block(glossary: &[(String, String)]) -> String {
    glossary
        .iter()
        .map(|(en, ru)| format!("{en} → {ru}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn build_style_card(ctx: &BibleContext, source: &str, target: &str) -> String {
    let mut lines = Vec::new();
    if !ctx.narrative_voice.trim().is_empty() {
        lines.push(format!("Narrative voice: {}", ctx.narrative_voice.trim()));
    }
    if !ctx.style_note.trim().is_empty() {
        lines.push(format!("Style note: {}", ctx.style_note.trim()));
    }
    if !ctx.characters_block.trim().is_empty() {
        lines.push(format!("Characters:\n{}", ctx.characters_block.trim()));
    }
    if !ctx.raw_rules.is_empty() {
        lines.push(format!("Bible rules:\n{}", ctx.raw_rules.join("\n")));
    }
    if !ctx.style_sheet_block.trim().is_empty() {
        lines.push(format!("Style sheet:\n{}", ctx.style_sheet_block.trim()));
    }
    if !ctx.entity_notes.is_empty() {
        lines.push(format!("Character notes:\n{}", ctx.entity_notes.join("\n")));
    }
    let haystack = format!("{}\n{}", source.to_lowercase(), target.to_lowercase());
    let mut active: Vec<&(String, String, String)> = ctx
        .speech
        .iter()
        .filter(|(en, ru, speech)| {
            !speech.trim().is_empty()
                && [en.as_str(), ru.as_str()]
                    .iter()
                    .any(|name| !name.trim().is_empty() && haystack.contains(&name.to_lowercase()))
        })
        .collect();
    if active.is_empty() {
        active = ctx
            .speech
            .iter()
            .filter(|(_, _, speech)| !speech.trim().is_empty())
            .collect();
    }
    for (en, ru, speech) in active {
        let name = if ru.trim().is_empty() { en } else { ru };
        lines.push(format!(
            "Character speech — {}: {}",
            name.trim(),
            speech.trim()
        ));
    }
    lines.join("\n")
}

fn build_judge_context(glossary_block: &str, style_card: &str) -> String {
    let mut parts = Vec::new();
    if !glossary_block.trim().is_empty() {
        parts.push(format!("GLOSSARY:\n{}", glossary_block.trim()));
    }
    if !style_card.trim().is_empty() {
        parts.push(format!("STYLE CARD:\n{}", style_card.trim()));
    }
    parts.join("\n\n")
}

fn is_fatal_review_error(err: &bookforge_llm::LlmError) -> bool {
    matches!(err, bookforge_llm::LlmError::BudgetExceeded(_))
        || err
            .to_string()
            .to_lowercase()
            .contains("interrupted by user")
}

/// H7-02: ~40-60K token batches of flagged blocks for the patch critic.
const DEFAULT_PATCH_BATCH_TARGET_TOKENS: usize = 48_000;

const DEFAULT_DECISION_CONCURRENCY: usize = 4;
const MAX_DECISION_CONCURRENCY: usize = 16;

fn parse_decision_concurrency(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, MAX_DECISION_CONCURRENCY))
        .unwrap_or(DEFAULT_DECISION_CONCURRENCY)
}

fn resolve_decision_concurrency() -> usize {
    parse_decision_concurrency(
        std::env::var("BOOKFORGE_DECISION_CONCURRENCY")
            .ok()
            .as_deref(),
    )
}

struct FlaggedBlock {
    block_index: usize,
    issues_summary: Vec<String>,
    style_card: String,
}

struct PatchJudgeWork {
    flagged_index: usize,
    block_index: usize,
    block_id: String,
    patch: bookforge_llm::EditorialPatch,
}

fn flagged_block_priority(flagged: &FlaggedBlock) -> u8 {
    const HIGH_PRIORITY: &[&str] = &["SYN-CLAUSE-GAP", "SYN-HEAVY-TREE", "RU-TUVY-DRIFT"];
    if flagged
        .issues_summary
        .iter()
        .any(|issue| HIGH_PRIORITY.iter().any(|code| issue.contains(code)))
    {
        2
    } else {
        0
    }
}

fn pack_indices_by_tokens(
    len: usize,
    target_tokens: usize,
    mut estimate: impl FnMut(usize) -> u64,
) -> Vec<Vec<usize>> {
    let target = target_tokens.max(1) as u64;
    let mut batches = Vec::new();
    let mut current = Vec::new();
    let mut used = 256u64;
    for index in 0..len {
        let est = estimate(index).max(64);
        if !current.is_empty() && used.saturating_add(est) > target {
            batches.push(std::mem::take(&mut current));
            used = 256;
        }
        current.push(index);
        used = used.saturating_add(est);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

fn estimate_flagged_block_tokens(blocks: &[ReviewBlock], flagged: &FlaggedBlock) -> u64 {
    let block = &blocks[flagged.block_index];
    bookforge_llm::estimate_request_tokens_pessimistic(&block.source)
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &block.target,
        ))
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &flagged.issues_summary.join("\n"),
        ))
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &flagged.style_card,
        ))
        .saturating_add(256)
}

fn estimate_patch_judge_tokens(work: &PatchJudgeWork, blocks: &[ReviewBlock]) -> u64 {
    let block = &blocks[work.block_index];
    bookforge_llm::estimate_request_tokens_pessimistic(&block.source)
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &block.target,
        ))
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &work.patch.bad_ru,
        ))
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &work.patch.fixed_ru,
        ))
        .saturating_add(bookforge_llm::estimate_request_tokens_pessimistic(
            &work.patch.reason,
        ))
        .saturating_add(256)
}

fn check_review_cancel(options: &ReviewJobOptions<'_>) -> Result<()> {
    if options
        .cancel_token
        .as_ref()
        .is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
    {
        anyhow::bail!("ru-qa review-job cancelled");
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal orchestration function forwarding QA layer dependencies"
)]
pub(crate) async fn run_review_job_with_provider<P: LlmProvider>(
    store: &JobStore,
    job_id: &str,
    provider: &P,
    reviewer_label: &str,
    options: ReviewJobOptions<'_>,
) -> Result<ReviewJobOutcome> {
    run_review_job_with_providers(store, job_id, provider, provider, reviewer_label, options).await
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal orchestration function forwarding QA layer dependencies"
)]
pub(crate) async fn run_review_job_with_providers<P: LlmProvider, Q: LlmProvider>(
    store: &JobStore,
    job_id: &str,
    semantic_provider: &P,
    patch_provider: &Q,
    reviewer_label: &str,
    options: ReviewJobOptions<'_>,
) -> Result<ReviewJobOutcome> {
    // F61: every synchronous SQLite / ZIP / EPUB / FS step runs on Tokio's
    // blocking pool. A fresh connection is opened per blocking step from the
    // store path so the closure is `'static` and works on current-thread
    // runtimes too (`spawn_blocking`, never `block_in_place`).
    let store_path = store.path().to_path_buf();
    let job_id_owned = job_id.to_string();
    let job_lookup_path = store_path.clone();
    let job_lookup_id = job_id_owned.clone();
    let job: bookforge_store::JobRecord =
        run_blocking_review_io("job lookup", move || -> Result<_> {
            let store = JobStore::open(&job_lookup_path)?;
            store
                .get_job(&job_lookup_id)?
                .with_context(|| format!("job '{job_lookup_id}' not found"))
        })
        .await?;
    if !is_russian_target(&job.target_lang) {
        anyhow::bail!(
            "ru-qa review-job requires a Russian target job (job '{job_id}' targets '{}'); RU QA checks are Russian-only",
            job.target_lang
        );
    }
    let morph = run_blocking_review_io("morph engine load", || {
        MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))
    })
    .await?;
    let ru_syntax_path = options.ru_syntax_model.map(Path::to_path_buf);
    let (ru_syntax, en_syntax) = run_blocking_review_io("syntax load", move || {
        Ok((
            load_ru_syntax(ru_syntax_path.as_deref()),
            load_en_syntax(None),
        ))
    })
    .await?;
    let bible_path = options.bible_path.map(Path::to_path_buf);
    let bible_job = job.clone();
    let bible_store_path = store_path.clone();
    let bible = run_blocking_review_io("bible context", move || -> Result<BibleContext> {
        let store = JobStore::open(&bible_store_path)?;
        load_bible_context(&store, &bible_job, bible_path.as_deref())
    })
    .await?;
    let protected_latin = build_protected_latin(&bible.glossary);
    let glossary_block = render_glossary_block(&bible.glossary);

    let input_path = job.input_path.clone();
    let src_book = run_blocking_review_io("book input read", move || {
        bookforge_epub::read_book(&input_path)
            .with_context(|| format!("reading job input {}", input_path.display()))
    })
    .await?;
    let src_by_block: HashMap<String, String> = src_book
        .blocks
        .iter()
        .map(|b| (b.id.0.clone(), block_text(b)))
        .collect();
    let segments_store_path = store_path.clone();
    let segments_job_id = job_id_owned.clone();
    let segments = run_blocking_review_io("segment load", move || -> Result<_> {
        let store = JobStore::open(&segments_store_path)?;
        Ok(store.load_terminal_segment_translations(&segments_job_id)?)
    })
    .await?;
    let mut blocks = Vec::new();
    for segment in segments {
        for block in segment.blocks {
            let source = src_by_block
                .get(&block.block_id.0)
                .cloned()
                .unwrap_or_default();
            if source.trim().is_empty() && block.text.trim().is_empty() {
                continue;
            }
            blocks.push(ReviewBlock {
                segment_id: segment.segment_id.clone(),
                block_id: block.block_id.0,
                source,
                target: block.text,
            });
        }
    }

    let keys = options
        .gemini_keys_override
        .clone()
        .unwrap_or_else(discover_gemini_keys_from_env);
    let (decision_client, mut decision_status) = if options.do_decision {
        if keys.is_empty() {
            (None, "skipped (no Gemini key)".to_string())
        } else {
            let client = match options.key_manager.clone() {
                Some(manager) => GeminiDecisionClient::with_manager(
                    keys,
                    DEFAULT_DECISION_MODEL,
                    options.gemini_proxy,
                    manager,
                )?,
                None => {
                    GeminiDecisionClient::new(keys, DEFAULT_DECISION_MODEL, options.gemini_proxy)?
                }
            };
            let client = match options.decision_endpoint_override {
                Some(endpoint) => client.with_endpoint(endpoint),
                None => client,
            };
            (Some(std::sync::Arc::new(client)), "ran".to_string())
        }
    } else {
        (None, "disabled".to_string())
    };
    let mut decision_fallback: Option<&'static str> = None;
    let mut semantic_ran = false;
    let mut patch_status = if options.do_patch {
        "ran".to_string()
    } else {
        "disabled".to_string()
    };

    let mut findings: Vec<ReviewFinding> = Vec::new();
    let mut applied_patches: Vec<AppliedBlockPatch> = Vec::new();
    let mut flagged: Vec<FlaggedBlock> = Vec::new();
    let bible_char_tokens: HashSet<String> = bible
        .characters
        .iter()
        .flat_map(|(name, _)| name.split(|c: char| !c.is_alphanumeric()))
        .map(|tok| tok.to_lowercase())
        .filter(|tok| !tok.is_empty())
        .collect();
    let mut prep_dnt: Vec<String> = bible.do_not_translate.clone();
    prep_dnt.extend(bible.characters.iter().map(|(name, _)| name.clone()));
    let feature_options = RuFeatureOptions {
        tu_vy_pairs: &bible.tu_vy_pairs,
        do_not_translate: &prep_dnt,
    };
    // Run `gemini-decision-2` concurrently (default 4, overridable via
    // `BOOKFORGE_DECISION_CONCURRENCY`, clamped 1..=16) over the shared
    // KeyManagerV106 while keeping results indexed by `block_index` so
    // `findings`/`flagged` ordering matches the sequential pass exactly.
    let decision_concurrency = resolve_decision_concurrency();
    let mut decision_results: Vec<
        Option<
            std::result::Result<bookforge_llm::TranslationDecisionReport, bookforge_llm::LlmError>,
        >,
    > = (0..blocks.len()).map(|_| None).collect();
    if let Some(dc) = decision_client.as_ref() {
        let mut work: Vec<(usize, String)> = Vec::with_capacity(blocks.len());
        for (block_index, block) in blocks.iter().enumerate() {
            if !block.source.trim().is_empty() && !block.target.trim().is_empty() {
                let style_card = build_style_card(&bible, &block.source, &block.target);
                work.push((
                    block_index,
                    build_judge_context(&glossary_block, &style_card),
                ));
            }
        }
        let total = work.len();
        if total > 0 {
            tracing::info!(
                target: "bookforge::ru_qa",
                job_id = %job_id,
                total,
                concurrency = decision_concurrency,
                "gemini-decision-2 started: {total} blocks (concurrency={decision_concurrency})"
            );
            if options.human_stdout && total >= 250 {
                eprintln!(
                    "gemini-decision-2 started: {total} blocks (concurrency={decision_concurrency})"
                );
            }
        }
        let mut next = 0usize;
        let mut completed = 0usize;
        let mut set = tokio::task::JoinSet::new();
        let mut aborted_by_contract = false;
        while next < total || !set.is_empty() {
            check_review_cancel(&options)?;
            while !aborted_by_contract && next < total && set.len() < decision_concurrency {
                let (block_index, judge_context) = work[next].clone();
                next += 1;
                let dc_clone = std::sync::Arc::clone(dc);
                let src = blocks[block_index].source.clone();
                let tgt = blocks[block_index].target.clone();
                set.spawn(async move {
                    let res = dc_clone
                        .evaluate_translation_pair(&src, &tgt, &judge_context)
                        .await;
                    (block_index, res)
                });
            }
            let Some(joined) = set.join_next().await else {
                break;
            };
            let (block_index, res) =
                joined.map_err(|e| anyhow::anyhow!("decision task failed: {e}"))?;
            if let Err(ref err) = res {
                if is_fatal_review_error(err) {
                    set.abort_all();
                    return Err(anyhow::anyhow!("{err}"));
                }
                if decision_contract_fallback_reason(err).is_some() {
                    aborted_by_contract = true;
                    set.abort_all();
                }
            }
            decision_results[block_index] = Some(res);
            completed += 1;
            if completed.is_multiple_of(250) || completed == total {
                tracing::info!(
                    target: "bookforge::ru_qa",
                    job_id = %job_id,
                    done = completed,
                    total,
                    "gemini-decision-2 progress: {completed}/{total}"
                );
                if options.human_stdout && total >= 250 {
                    eprintln!("gemini-decision-2 progress: {completed}/{total}");
                }
            }
            if aborted_by_contract {
                break;
            }
        }
    }
    for (block_index, block) in blocks.iter().enumerate() {
        check_review_cancel(&options)?;
        let mut issues_summary = Vec::new();

        let rep = audit_pair_with_syntax(
            &block.source,
            &block.target,
            &bible.glossary,
            &protected_latin,
            &morph,
            &feature_options,
            ru_syntax.as_ref(),
            en_syntax.as_ref(),
        );
        for f in rep.findings {
            if f.severity == Severity::Hint {
                continue;
            }
            if f.code == "SPELL-UNKNOWN"
                && morph.matches_allowed_ru_word(&f.snippet, &bible_char_tokens)
            {
                continue;
            }
            let sev = match f.severity {
                Severity::Error => "high",
                Severity::Warning => "medium",
                Severity::Hint => "low",
            };
            issues_summary.push(format!("[{}] {}: {}", f.code, f.message, f.snippet));
            findings.push(ReviewFinding {
                segment_id: block.segment_id.clone(),
                block_id: block.block_id.clone(),
                kind: f.code,
                severity: sev.to_string(),
                message: f.message,
                snippet: f.snippet,
                suggested_translation: None,
                reviewer_model: "bookforge-ru-qa".to_string(),
            });
        }

        if !bible.characters.is_empty() {
            let slips = if let Some(checker) = ru_syntax.as_ref() {
                checker.check_text(&block.target, &bible.characters, &morph)
            } else {
                check_adjacent_gender_slips_with_morph(&block.target, &bible.characters, &morph)
            };
            for s in slips {
                let msg = format!(
                    "Gender mismatch for {} (expected {}, verb '{}')",
                    s.character_ru, s.expected_gender, s.verb
                );
                issues_summary.push(msg.clone());
                findings.push(ReviewFinding {
                    segment_id: block.segment_id.clone(),
                    block_id: block.block_id.clone(),
                    kind: "gender_slip".to_string(),
                    severity: "high".to_string(),
                    message: msg,
                    snippet: s.verb,
                    suggested_translation: None,
                    reviewer_model: if ru_syntax.is_some() {
                        "bookforge-ru-qa/rusyntax".to_string()
                    } else {
                        "bookforge-ru-qa".to_string()
                    },
                });
            }
        }
        if let Some(narrator_gender) = bible.narrator_gender.as_deref() {
            for s in
                check_first_person_gender_slips_with_morph(&block.target, narrator_gender, &morph)
            {
                let msg = format!(
                    "First-person gender mismatch (expected {}, verb '{}')",
                    s.expected_gender, s.verb
                );
                issues_summary.push(msg.clone());
                findings.push(ReviewFinding {
                    segment_id: block.segment_id.clone(),
                    block_id: block.block_id.clone(),
                    kind: "gender_slip".to_string(),
                    severity: "high".to_string(),
                    message: msg,
                    snippet: s.verb,
                    suggested_translation: None,
                    reviewer_model: "bookforge-ru-qa".to_string(),
                });
            }
        }

        let style_card = build_style_card(&bible, &block.source, &block.target);
        let has_src_tgt = !block.source.trim().is_empty() && !block.target.trim().is_empty();

        if let Some(res) = decision_results[block_index].take()
            && decision_fallback.is_none()
            && has_src_tgt
        {
            match res {
                Ok(drep) if drep.has_issue(options.min_risk, options.min_style) => {
                    let summary = drep.summary();
                    issues_summary.push(format!("gemini-decision-2: {summary}"));
                    let sev = if drep.style_score < 1.5
                        || drep.has_omission >= 0.75
                        || drep.gender_error >= 0.75
                    {
                        "high"
                    } else {
                        "medium"
                    };
                    findings.push(ReviewFinding {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        kind: "decision_review".to_string(),
                        severity: sev.to_string(),
                        message: format!("gemini-decision-2 calibrated flag: {summary}"),
                        snippet: String::new(),
                        suggested_translation: None,
                        reviewer_model: DEFAULT_DECISION_MODEL.to_string(),
                    });
                }
                Ok(_) => {}
                Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                Err(err) => {
                    if let Some(reason) = decision_contract_fallback_reason(&err) {
                        tracing::warn!(
                            job_id = %job_id,
                            reason,
                            error = %err,
                            "gemini-decision-2 unavailable; falling back to semantic_judge"
                        );
                        decision_fallback = Some(reason);
                    } else {
                        tracing::warn!(
                            job_id = %job_id,
                            error = %err,
                            "gemini-decision-2 call failed"
                        );
                    }
                }
            }
        }
        let run_semantic = options.do_semantic
            && has_src_tgt
            && (decision_client.is_none() || decision_fallback.is_some());
        if run_semantic {
            check_review_cancel(&options)?;
            semantic_ran = true;
            match judge_pair_semantic(semantic_provider, &morph, &block.source, &block.target).await
            {
                Ok(SemanticVerdict::No) => {
                    let message = "Count-guided semantic judge answered 'no'".to_string();
                    issues_summary.push("semantic-judge: RU may omit or distort EN meaning".into());
                    findings.push(ReviewFinding {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        kind: "semantic_mismatch".to_string(),
                        severity: "high".to_string(),
                        message,
                        snippet: String::new(),
                        suggested_translation: None,
                        reviewer_model: reviewer_label.to_string(),
                    });
                }
                Ok(_) => {}
                Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                Err(_) => {}
            }
        }

        if options.do_patch && !issues_summary.is_empty() && has_src_tgt {
            flagged.push(FlaggedBlock {
                block_index,
                issues_summary,
                style_card,
            });
        }
    }

    if options.do_patch && !flagged.is_empty() {
        // N8-06: complex syntax/register findings (`SYN-CLAUSE-GAP`,
        // `SYN-HEAVY-TREE`, `RU-TUVY-DRIFT`) lead the batched Helium queue.
        flagged.sort_by_key(|block| std::cmp::Reverse(flagged_block_priority(block)));
        let target_tokens = options
            .patch_batch_token_target
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_PATCH_BATCH_TARGET_TOKENS);
        let block_batches = pack_indices_by_tokens(flagged.len(), target_tokens, |index| {
            estimate_flagged_block_tokens(&blocks, &flagged[index])
        });
        for batch in block_batches {
            check_review_cancel(&options)?;
            let feedbacks: Vec<String> = batch
                .iter()
                .map(|index| flagged[*index].issues_summary.join("\n"))
                .collect();
            let proposal_blocks: Vec<bookforge_llm::PatchProposalBlock<'_>> = batch
                .iter()
                .enumerate()
                .map(|(position, index)| {
                    let flagged_block = &flagged[*index];
                    let block = &blocks[flagged_block.block_index];
                    bookforge_llm::PatchProposalBlock {
                        block_id: block.block_id.as_str(),
                        source: block.source.as_str(),
                        draft_ru: block.target.as_str(),
                        critic_feedback: feedbacks[position].as_str(),
                        style_card: flagged_block.style_card.as_str(),
                    }
                })
                .collect();
            let prompt = bookforge_llm::build_propose_patches_batch_prompt(
                &proposal_blocks,
                &glossary_block,
                6,
            );
            let segment_ids: Vec<String> = batch
                .iter()
                .map(|index| blocks[flagged[*index].block_index].segment_id.clone())
                .collect();
            let block_ids: Vec<String> = batch
                .iter()
                .map(|index| blocks[flagged[*index].block_index].block_id.clone())
                .collect();
            let req = CompletionRequest {
                system: "Return strict JSON patches only.".to_string(),
                user: prompt,
                response_format: ResponseFormat::Json,
                temperature: 0.1,
                max_output_tokens: Some((1024usize * batch.len()).clamp(1024, 8192) as u32),
                metadata: RequestMetadata {
                    prompt_template: Some("patch_propose".to_string()),
                    segment_id: segment_ids.first().cloned(),
                    segment_ids,
                    block_ids,
                    phase: Some(bookforge_llm::AttemptPhase::Qa),
                    ..RequestMetadata::default()
                },
            };
            let response = match patch_provider.complete(req).await {
                Ok(response) => response,
                Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                Err(err) => {
                    tracing::warn!(
                        job_id = %job_id,
                        error = %err,
                        "batched patch proposal failed"
                    );
                    continue;
                }
            };
            let default_block_id = if batch.len() == 1 {
                Some(blocks[flagged[batch[0]].block_index].block_id.as_str())
            } else {
                None
            };
            let proposals =
                bookforge_llm::parse_batched_patches(&response.content, default_block_id, 6);
            let allowed: HashSet<&str> = batch
                .iter()
                .map(|index| blocks[flagged[*index].block_index].block_id.as_str())
                .collect();
            let mut by_block: HashMap<String, Vec<bookforge_llm::EditorialPatch>> = HashMap::new();
            for proposal in proposals {
                if !allowed.contains(proposal.block_id.as_str()) {
                    tracing::warn!(
                        job_id = %job_id,
                        block_id = %proposal.block_id,
                        "ignoring batch patch for unknown block_id"
                    );
                    continue;
                }
                by_block
                    .entry(proposal.block_id)
                    .or_default()
                    .push(proposal.patch);
            }
            let mut block_patches: Vec<(usize, Vec<bookforge_llm::EditorialPatch>)> = Vec::new();
            for index in &batch {
                let block = &blocks[flagged[*index].block_index];
                if let Some(patches) = by_block.remove(&block.block_id)
                    && !patches.is_empty()
                {
                    block_patches.push((*index, patches));
                }
            }
            if block_patches.is_empty() {
                continue;
            }
            let mut verdicts: HashMap<(String, String, String), bookforge_llm::JudgeVerdict> =
                HashMap::new();
            let mut pending_judge: Vec<PatchJudgeWork> = Vec::new();
            for (flagged_index, patches) in &block_patches {
                let flagged_block = &flagged[*flagged_index];
                let block = &blocks[flagged_block.block_index];
                for patch in patches {
                    check_review_cancel(&options)?;
                    if let Some(dc) = decision_client
                        .as_ref()
                        .filter(|_| decision_fallback.is_none())
                    {
                        let judge_context =
                            build_judge_context(&glossary_block, &flagged_block.style_card);
                        match dc
                            .judge_patch_calibrated_with_context(
                                &block.source,
                                &patch.bad_ru,
                                &patch.fixed_ru,
                                &patch.reason,
                                &judge_context,
                            )
                            .await
                        {
                            Ok((approved, prob)) => {
                                verdicts.insert(
                                    (
                                        block.block_id.clone(),
                                        patch.bad_ru.clone(),
                                        patch.fixed_ru.clone(),
                                    ),
                                    bookforge_llm::JudgeVerdict {
                                        approved,
                                        reason: format!("gemini-decision-2 calibrated p={prob:.3}"),
                                        confidence: prob,
                                    },
                                );
                            }
                            Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                            Err(err) => {
                                if let Some(reason) = decision_contract_fallback_reason(&err) {
                                    tracing::warn!(
                                        job_id = %job_id,
                                        reason,
                                        error = %err,
                                        "gemini-decision-2 patch judge unavailable; falling back to patch_judge"
                                    );
                                    decision_fallback = Some(reason);
                                    pending_judge.push(PatchJudgeWork {
                                        flagged_index: *flagged_index,
                                        block_index: flagged_block.block_index,
                                        block_id: block.block_id.clone(),
                                        patch: patch.clone(),
                                    });
                                } else {
                                    verdicts.insert(
                                        (
                                            block.block_id.clone(),
                                            patch.bad_ru.clone(),
                                            patch.fixed_ru.clone(),
                                        ),
                                        bookforge_llm::JudgeVerdict {
                                            approved: false,
                                            reason: "decision_error".into(),
                                            confidence: 0.0,
                                        },
                                    );
                                }
                            }
                        }
                    } else {
                        pending_judge.push(PatchJudgeWork {
                            flagged_index: *flagged_index,
                            block_index: flagged_block.block_index,
                            block_id: block.block_id.clone(),
                            patch: patch.clone(),
                        });
                    }
                }
            }
            if !pending_judge.is_empty() {
                let judge_batches =
                    pack_indices_by_tokens(pending_judge.len(), target_tokens, |index| {
                        estimate_patch_judge_tokens(&pending_judge[index], &blocks)
                    });
                for judge_batch in judge_batches {
                    check_review_cancel(&options)?;
                    let judge_items: Vec<bookforge_llm::PatchJudgeBlock<'_>> = judge_batch
                        .iter()
                        .map(|index| {
                            let work = &pending_judge[*index];
                            let block = &blocks[work.block_index];
                            bookforge_llm::PatchJudgeBlock {
                                block_id: work.block_id.as_str(),
                                src_text: block.source.as_str(),
                                draft_ru: block.target.as_str(),
                                patch: &work.patch,
                                style_card: flagged[work.flagged_index].style_card.as_str(),
                            }
                        })
                        .collect();
                    let prompt = bookforge_llm::build_judge_patches_batch_prompt(
                        &judge_items,
                        &glossary_block,
                    );
                    let segment_ids: Vec<String> = judge_items
                        .iter()
                        .filter_map(|item| {
                            blocks
                                .iter()
                                .find(|block| block.block_id.as_str() == item.block_id)
                                .map(|block| block.segment_id.clone())
                        })
                        .collect();
                    let block_ids: Vec<String> = judge_items
                        .iter()
                        .map(|item| item.block_id.to_string())
                        .collect();
                    let req = CompletionRequest {
                        system: "Return strict JSON verdict only.".to_string(),
                        user: prompt,
                        response_format: ResponseFormat::Json,
                        temperature: 0.0,
                        max_output_tokens: Some(
                            (512usize * judge_batch.len()).clamp(256, 8192) as u32
                        ),
                        metadata: RequestMetadata {
                            prompt_template: Some("patch_judge".to_string()),
                            segment_id: segment_ids.first().cloned(),
                            segment_ids,
                            block_ids,
                            phase: Some(bookforge_llm::AttemptPhase::Qa),
                            ..RequestMetadata::default()
                        },
                    };
                    match patch_provider.complete(req).await {
                        Ok(response) => {
                            let parsed = bookforge_llm::parse_batched_judge_verdicts(
                                &response.content,
                                &judge_items,
                            );
                            verdicts.extend(parsed);
                        }
                        Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                        Err(err) => {
                            tracing::warn!(
                                job_id = %job_id,
                                error = %err,
                                "batched patch judge failed"
                            );
                        }
                    }
                }
            }
            for (flagged_index, patches) in block_patches {
                let block = &blocks[flagged[flagged_index].block_index];
                let mut block_verdicts: HashMap<(String, String), bookforge_llm::JudgeVerdict> =
                    HashMap::new();
                for patch in &patches {
                    if let Some(verdict) = verdicts.get(&(
                        block.block_id.clone(),
                        patch.bad_ru.clone(),
                        patch.fixed_ru.clone(),
                    )) {
                        block_verdicts.insert(
                            (patch.bad_ru.clone(), patch.fixed_ru.clone()),
                            verdict.clone(),
                        );
                    }
                }
                let applied = apply_verified_patches_with_verdicts(
                    &block.target,
                    patches,
                    &block_verdicts,
                    options.min_confidence,
                );
                if applied.applied > 0 {
                    findings.push(ReviewFinding {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        kind: "patch_suggestion".to_string(),
                        severity: "medium".to_string(),
                        message: format!(
                            "Patch-judge applied {} verified surgical fix(es)",
                            applied.applied
                        ),
                        snippet: String::new(),
                        suggested_translation: Some(applied.text.clone()),
                        reviewer_model: reviewer_label.to_string(),
                    });
                    applied_patches.push(AppliedBlockPatch {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        text: applied.text,
                    });
                }
            }
        }
        if patch_provider.quota_fallback_used() {
            patch_status = "ran (fallback to draft provider after quota exhaustion)".to_string();
            tracing::warn!(
                job_id = %job_id,
                "patch_judge provider quota exhausted; remaining batches used the draft provider"
            );
        }
    }

    let owned_findings: Vec<OwnedEditorialFinding> = findings
        .iter()
        .map(|f| OwnedEditorialFinding {
            segment_id: f.segment_id.clone(),
            block_id: f.block_id.clone(),
            kind: f.kind.clone(),
            severity: f.severity.clone(),
            message: f.message.clone(),
            translation_excerpt: if f.snippet.is_empty() {
                None
            } else {
                Some(f.snippet.clone())
            },
            suggested_translation: f.suggested_translation.clone(),
            reviewer_model: f.reviewer_model.clone(),
        })
        .collect();
    let save_store_path = store_path.clone();
    let save_job_id = job_id_owned.clone();
    let saved = run_blocking_review_io("findings save", move || -> Result<usize> {
        let store = JobStore::open(&save_store_path)?;
        let inputs: Vec<EditorialQaFindingInput<'_>> = owned_findings
            .iter()
            .map(|f| EditorialQaFindingInput {
                segment_id: &f.segment_id,
                block_id: Some(&f.block_id),
                kind: &f.kind,
                severity: &f.severity,
                message: &f.message,
                source_excerpt: None,
                translation_excerpt: f.translation_excerpt.as_deref(),
                suggested_translation: f.suggested_translation.as_deref(),
                reviewer_model: Some(f.reviewer_model.as_str()),
            })
            .collect();
        Ok(store.replace_editorial_findings_in_namespace(
            &save_job_id,
            "editorial_ruqa",
            &inputs,
        )?)
    })
    .await?;
    if let Some(reason) = decision_fallback {
        decision_status = format!("fallback to semantic_judge ({reason})");
    }
    let semantic_status = if !options.do_semantic {
        "disabled".to_string()
    } else if semantic_ran || decision_client.is_none() {
        "ran".to_string()
    } else {
        "skipped (decision active)".to_string()
    };
    let report = ReviewJobReport {
        blocks_audited: blocks.len(),
        findings_saved: saved,
        patches_applied: applied_patches.len(),
        decision_status,
        semantic_status,
        patch_status,
        rusyntax_on: ru_syntax.is_some(),
    };
    if options.human_stdout {
        println!("{}", report.summary_line(job_id, report.rusyntax_on));
    } else {
        tracing::info!(
            target: "bookforge::ru_qa",
            job_id = %job_id,
            blocks = report.blocks_audited,
            findings = report.findings_saved,
            decision = %report.decision_status,
            semantic = %report.semantic_status,
            patch = %report.patch_status,
            "review-job completed"
        );
    }
    Ok(ReviewJobOutcome {
        report,
        applied_patches,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal CLI review-job forwarding flat clap flags directly"
)]
pub(crate) async fn run_review_job(
    job_id: &str,
    db: Option<&Path>,
    bible_path: Option<&Path>,
    ru_syntax_model: Option<&Path>,
    do_semantic: bool,
    do_patch: bool,
    do_decision: bool,
    gemini_proxy: Option<&str>,
    provider_override: Option<&str>,
    model_override: Option<&str>,
    gemini_key_pool: bool,
    min_confidence: f64,
    min_risk: f64,
    min_style: f64,
) -> Result<()> {
    let store = if let Some(path) = db {
        let path = path.to_path_buf();
        run_blocking_review_io("store open", move || -> Result<JobStore> {
            Ok(JobStore::open(path)?)
        })
        .await?
    } else {
        run_blocking_review_io("default store open", || -> Result<JobStore> {
            Ok(JobStore::open_default()?)
        })
        .await?
    };
    let lookup_path = store.path().to_path_buf();
    let lookup_id = job_id.to_string();
    let job: bookforge_store::JobRecord =
        run_blocking_review_io("job lookup", move || -> Result<_> {
            let store = JobStore::open(&lookup_path)?;
            store
                .get_job(&lookup_id)?
                .with_context(|| format!("job '{lookup_id}' not found"))
        })
        .await?;
    if !is_russian_target(&job.target_lang) {
        anyhow::bail!(
            "ru-qa review-job requires a Russian target job (job '{job_id}' targets '{}'); RU QA checks are Russian-only",
            job.target_lang
        );
    }
    let options = ReviewJobOptions {
        bible_path,
        ru_syntax_model,
        do_semantic,
        do_patch,
        do_decision,
        gemini_proxy,
        min_confidence,
        min_risk,
        min_style,
        cancel_token: None,
        human_stdout: true,
        gemini_keys_override: None,
        key_manager: None,
        decision_endpoint_override: None,
        patch_batch_token_target: None,
    };
    if !(do_semantic || do_patch) {
        let dummy = MockProvider::new(MockMode::Identity, "Russian");
        run_review_job_with_provider(&store, job_id, &dummy, "bookforge-ru-qa", options).await?;
        return Ok(());
    }
    let prov_name = provider_override.unwrap_or(&job.provider);
    if prov_name == "mock" {
        let dummy = MockProvider::new(MockMode::PrefixTarget, &job.target_lang);
        run_review_job_with_provider(
            &store,
            job_id,
            &dummy,
            &format!("mock/{}", job.model),
            options,
        )
        .await?;
        return Ok(());
    }
    let same_provider = prov_name == job.provider;
    let cfg = build_openai_config(
        prov_name,
        model_override.or(Some(&job.model)),
        same_provider.then_some(job.base_url.as_deref()).flatten(),
        same_provider
            .then_some(job.api_key_env.as_deref())
            .flatten(),
        ReasoningMode::Off,
    )?;
    let label = format!("{prov_name}/{}", cfg.model);
    if gemini_key_pool && prov_name == "gemini" {
        let keys = discover_gemini_keys_from_env();
        if keys.is_empty() {
            anyhow::bail!("--gemini-key-pool set but no GEMINI_API_KEY* env vars found");
        }
        let manager = KeyManagerV106::new(keys.len(), gemini_free_tier_pool_config(keys.len()));
        let mut ps = Vec::with_capacity(keys.len());
        for k in &keys {
            ps.push(
                OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                    cfg.clone(),
                    tokio_util::sync::CancellationToken::new(),
                    gemini_proxy,
                )?
                .with_bearer_credential(Some(k.expose().to_string())),
            );
        }
        let pool = MultiKeyProvider::new_shared(cfg.model.clone(), ps, manager.clone());
        let mut options = options;
        options.key_manager = Some(manager);
        run_review_job_with_provider(&store, job_id, &pool, &label, options).await?;
    } else {
        let prov = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
            cfg,
            tokio_util::sync::CancellationToken::new(),
            gemini_proxy,
        )?;
        run_review_job_with_provider(&store, job_id, &prov, &label, options).await?;
    }
    Ok(())
}
fn run_epub_audit(
    source: &Path,
    target: &Path,
    bible_path: Option<&Path>,
    ru_syntax_model: Option<&Path>,
    json_out: Option<&Path>,
    max_samples: usize,
) -> Result<()> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let ru_syntax = load_ru_syntax(ru_syntax_model);
    let en_syntax = load_en_syntax(None);
    let src_book = bookforge_epub::read_book(source)
        .with_context(|| format!("reading {}", source.display()))?;
    let tgt_book = bookforge_epub::read_book(target)
        .with_context(|| format!("reading {}", target.display()))?;

    let (glossary, characters, narrator_gender) = if let Some(bp) = bible_path {
        let b = LegacyBible::load_json(bp).map_err(|e| anyhow::anyhow!(e))?;
        let chars: Vec<(String, String)> = b
            .characters
            .iter()
            .filter_map(|c| Some((c.name_ru.clone(), c.gender.clone()?)))
            .collect();
        (b.glossary_pairs(), chars, b.narrator_gender)
    } else {
        (Vec::new(), Vec::new(), None)
    };

    let protected_latin = build_protected_latin(&glossary);

    let aligned = src_book.blocks.len() == tgt_book.blocks.len();
    let pairs = tgt_book.blocks.len();
    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut hints = 0usize;
    let mut gender_slips = 0usize;
    let mut glossary_expected = 0usize;
    let mut glossary_matched = 0usize;
    let mut by_code: HashMap<String, usize> = HashMap::new();
    let mut samples = Vec::new();

    for idx in 0..pairs {
        let src = if aligned {
            block_text(&src_book.blocks[idx])
        } else {
            String::new()
        };
        let tgt = block_text(&tgt_book.blocks[idx]);
        if src.trim().is_empty() && tgt.trim().is_empty() {
            continue;
        }
        let gl_slice: &[(String, String)] = if aligned { &glossary } else { &[] };
        let rep = audit_pair_with_syntax(
            &src,
            &tgt,
            gl_slice,
            &protected_latin,
            &morph,
            &RuFeatureOptions::default(),
            ru_syntax.as_ref(),
            en_syntax.as_ref(),
        );
        glossary_expected += rep.glossary_expected;
        glossary_matched += rep.glossary_matched;
        for f in rep.findings {
            if !aligned
                && matches!(
                    f.code.as_str(),
                    "NUMBER-MISSING"
                        | "GLOSSARY-MISSING"
                        | "DRIFT-NEG-ADD"
                        | "DRIFT-NEG-DROP"
                        | "DRIFT-MODAL-OBLIG"
                        | "DRIFT-MODAL-RECOM"
                )
            {
                continue;
            }
            match f.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Hint => hints += 1,
            }
            *by_code.entry(f.code.clone()).or_insert(0) += 1;
            if samples.len() < max_samples && f.severity != Severity::Hint {
                samples.push(format!(
                    "block#{idx} [{}] {}: {}",
                    f.code, f.message, f.snippet
                ));
            }
        }
        if !characters.is_empty() {
            let slips = if let Some(checker) = ru_syntax.as_ref() {
                checker.check_text(&tgt, &characters, &morph)
            } else {
                check_adjacent_gender_slips_with_morph(&tgt, &characters, &morph)
            };
            for slip in slips {
                gender_slips += 1;
                warnings += 1;
                *by_code.entry("GENDER-SLIP".into()).or_insert(0) += 1;
                if samples.len() < max_samples {
                    samples.push(format!(
                        "block#{idx} [GENDER-SLIP] {} ({}) -> {}",
                        slip.character_ru, slip.expected_gender, slip.verb
                    ));
                }
            }
        }
        if let Some(ng) = narrator_gender.as_deref() {
            for slip in check_first_person_gender_slips_with_morph(&tgt, ng, &morph) {
                gender_slips += 1;
                warnings += 1;
                *by_code.entry("GENDER-SLIP".into()).or_insert(0) += 1;
                if samples.len() < max_samples {
                    samples.push(format!(
                        "block#{idx} [GENDER-SLIP-1P] я ({}) -> {}",
                        slip.expected_gender, slip.verb
                    ));
                }
            }
        }
    }

    if !aligned {
        println!(
            "  NOTE: block counts differ (src={} vs tgt={}); paired EN<->RU checks skipped (monolingual RU QA ran on all {} target blocks).",
            src_book.blocks.len(),
            tgt_book.blocks.len(),
            tgt_book.blocks.len()
        );
    }

    let passport = build_passport_with_evidence(
        source,
        target,
        pairs,
        errors,
        warnings,
        glossary_expected,
        glossary_matched,
        PassportEvidence {
            decision_active: false,
            rusyntax_active: ru_syntax.is_some(),
            bible_active: !characters.is_empty() || !glossary.is_empty(),
        },
    )?;

    println!(
        "RU QA Audit: {} -> {} (rusyntax={})",
        source.display(),
        target.display(),
        if ru_syntax.is_some() { "ON" } else { "OFF" }
    );
    println!(
        "  blocks: src={} tgt={} compared={}",
        src_book.blocks.len(),
        tgt_book.blocks.len(),
        pairs
    );
    println!(
        "  findings: errors={errors} warnings={warnings} hints={hints} gender_slips={gender_slips}"
    );
    println!("  glossary: {glossary_matched}/{glossary_expected}");
    let mut ranked: Vec<_> = by_code.into_iter().collect();
    ranked.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    for (code, cnt) in ranked.iter().take(15) {
        println!("    {code}: {cnt}");
    }
    if !samples.is_empty() {
        println!("  sample findings:");
        for s in &samples {
            println!("    - {s}");
        }
    }
    println!(
        "  SHA-256: src={}.. tgt={}..",
        &passport.source_sha256[..12],
        &passport.artifact_sha256[..12]
    );

    if let Some(out_path) = json_out {
        let payload = serde_json::to_string_pretty(&passport)?;
        fs::write(out_path, payload)?;
        println!("  passport saved to {}", out_path.display());
    }
    Ok(())
}

/// D1 final pipeline step: write the AC-01..AC-09 acceptance passport bound to
/// the published EPUB without printing anything to stdout.
pub(crate) fn write_epub_passport(
    source: &Path,
    artifact: &Path,
    out_path: &Path,
) -> Result<bookforge_ru_qa::AcceptancePassport> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let src_book = bookforge_epub::read_book(source)
        .with_context(|| format!("reading {}", source.display()))?;
    let tgt_book = bookforge_epub::read_book(artifact)
        .with_context(|| format!("reading {}", artifact.display()))?;
    let aligned = src_book.blocks.len() == tgt_book.blocks.len();
    let protected = HashSet::new();
    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut glossary_expected = 0usize;
    let mut glossary_matched = 0usize;
    for (idx, tgt_block) in tgt_book.blocks.iter().enumerate() {
        let src = if aligned {
            block_text(&src_book.blocks[idx])
        } else {
            String::new()
        };
        let tgt = block_text(tgt_block);
        if src.trim().is_empty() && tgt.trim().is_empty() {
            continue;
        }
        let rep = audit_pair(&src, &tgt, &[], &protected, &morph);
        glossary_expected += rep.glossary_expected;
        glossary_matched += rep.glossary_matched;
        for finding in rep.findings {
            match finding.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Hint => {}
            }
        }
    }
    let passport = build_passport_with_evidence(
        source,
        artifact,
        tgt_book.blocks.len(),
        errors,
        warnings,
        glossary_expected,
        glossary_matched,
        PassportEvidence::default(),
    )?;
    let payload = serde_json::to_string_pretty(&passport)?;
    fs::write(out_path, payload)?;
    Ok(passport)
}

#[cfg(test)]
mod review_job_tests {
    use super::*;
    use bookforge_core::entity::EntityGender;
    use bookforge_core::ir::{BlockId, SectionId};
    use bookforge_core::segment::{
        BlockTranslation, Segment, SegmentBlock, SegmentConstraints, SegmentContext, SegmentId,
        SegmentMetadata, SegmentSource, SegmentTextRun,
    };
    use bookforge_llm::{
        CompletionResponse, FinishReason, ProviderCapabilities, WireAttemptFinish,
        WireAttemptObserver, WireAttemptOutcome, WireAttemptStart,
    };
    use bookforge_store::{CreateJob, NewEntity, SaveTranslation};
    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct ScriptedReviewProvider {
        requests: Arc<Mutex<Vec<CompletionRequest>>>,
        semantic: String,
        proposal: Option<String>,
        verdict: Option<String>,
        observer: Option<Arc<dyn WireAttemptObserver>>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    }

    impl ScriptedReviewProvider {
        fn new(semantic: &str) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                semantic: semantic.to_string(),
                proposal: None,
                verdict: None,
                observer: None,
                cancel: None,
            }
        }

        fn with_proposal(mut self, proposal: &str) -> Self {
            self.proposal = Some(proposal.to_string());
            self
        }

        fn with_verdict(mut self, verdict: &str) -> Self {
            self.verdict = Some(verdict.to_string());
            self
        }

        fn with_observer(mut self, observer: Arc<dyn WireAttemptObserver>) -> Self {
            self.observer = Some(observer);
            self
        }

        fn with_cancel(mut self, cancel: tokio_util::sync::CancellationToken) -> Self {
            self.cancel = Some(cancel);
            self
        }
    }

    impl LlmProvider for ScriptedReviewProvider {
        async fn complete(
            &self,
            request: CompletionRequest,
        ) -> std::result::Result<CompletionResponse, bookforge_llm::LlmError> {
            if self
                .cancel
                .as_ref()
                .is_some_and(|token| token.is_cancelled())
            {
                return Err(bookforge_llm::LlmError::Provider(
                    "interrupted by user".to_string(),
                ));
            }
            let attempt_uid = if let Some(observer) = self.observer.as_ref() {
                Some(
                    observer
                        .begin_attempt(WireAttemptStart {
                            provider: "scripted".to_string(),
                            model: "scripted".to_string(),
                            phase: request.metadata.phase,
                            batch_id: request.metadata.batch_id.clone(),
                            segment_ids: request.metadata.segment_ids.clone(),
                            attempt_in_call: 1,
                            retry_reason: None,
                            estimated_input_tokens: 64,
                            max_output_tokens: request.max_output_tokens,
                        })
                        .await?,
                )
            } else {
                None
            };
            self.requests
                .lock()
                .expect("requests mutex")
                .push(request.clone());
            let system = &request.system;
            let content = if system.contains("compare an English passage") {
                self.semantic.clone()
            } else if system.contains("Return strict JSON patches only") {
                self.proposal
                    .clone()
                    .unwrap_or_else(|| r#"{"patches":[]}"#.to_string())
            } else if system.contains("Return strict JSON verdict only") {
                self.verdict.clone().unwrap_or_else(|| {
                    r#"{"approved":true,"confidence":0.95,"reason":"ok"}"#.to_string()
                })
            } else {
                "yes".to_string()
            };
            if let Some(observer) = self.observer.as_ref()
                && let Some(uid) = attempt_uid.as_deref()
            {
                observer.finish_attempt(
                    uid,
                    WireAttemptFinish {
                        outcome: WireAttemptOutcome::Success,
                        http_status: None,
                        finish_reason: Some(FinishReason::Stop),
                        retry_reason: None,
                        latency_ms: 0,
                        error_summary: None,
                        input_tokens: Some(1),
                        input_cached_tokens: Some(0),
                        output_tokens: Some(1),
                    },
                );
            }
            Ok(CompletionResponse {
                content,
                input_tokens: Some(1),
                input_cached_tokens: Some(0),
                output_tokens: Some(1),
                finish_reason: FinishReason::Stop,
                provider_latency_ms: 0,
                raw: serde_json::json!({}),
            })
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                supports_json_response_format: true,
                supports_usage_tokens: true,
            }
        }
    }

    struct ReviewFixture {
        _dir: tempfile::TempDir,
        db_path: PathBuf,
        job_id: String,
        input_path: PathBuf,
        block_ids: Vec<String>,
        segment_ids: Vec<String>,
    }

    fn build_epub(path: &Path, language: &str, paragraphs: &[&str]) {
        let body = paragraphs
            .iter()
            .map(|paragraph| format!("<p>{paragraph}</p>"))
            .collect::<String>();
        let file = fs::File::create(path).expect("fixture EPUB creatable");
        let mut zip = zip::ZipWriter::new(file);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", deflated).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        )
        .unwrap();
        zip.start_file("content.opf", deflated).unwrap();
        zip.write_all(
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">review-fixture</dc:identifier>
    <dc:title></dc:title>
    <dc:language>{language}</dc:language>
  </metadata>
  <manifest>
    <item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="chapter"/></spine>
</package>"#
            )
            .as_bytes(),
        )
        .unwrap();
        zip.start_file("chapter.xhtml", deflated).unwrap();
        zip.write_all(
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head></head>
<body>{body}</body>
</html>"#
            )
            .as_bytes(),
        )
        .unwrap();
        zip.finish().unwrap();
    }

    fn setup_job(
        target: &str,
        book_id: Option<&str>,
        paragraphs: &[&str],
        translations: &[&str],
    ) -> (ReviewFixture, JobStore) {
        let dir = tempfile::tempdir().expect("temp dir");
        let input_path = dir.path().join("input.epub");
        let output_path = dir.path().join("output.epub");
        let db_path = dir.path().join("jobs.sqlite");
        build_epub(&input_path, "en", paragraphs);
        let store = JobStore::open(&db_path).expect("store opens");
        let job = store
            .create_job(CreateJob {
                input: &input_path,
                output: &output_path,
                source_lang: Some("English"),
                target_lang: target,
                provider: "mock",
                model: "mock",
                base_url: None,
                api_key_env: None,
                book_id,
                series_id: None,
            })
            .expect("job created");
        let book = read_epub(&input_path).expect("fixture read");
        assert_eq!(book.blocks.len(), paragraphs.len());
        let mut segments = Vec::new();
        let mut block_ids = Vec::new();
        let mut segment_ids = Vec::new();
        for (ordinal, block) in book.blocks.iter().enumerate() {
            let seg_id = format!("seg_{ordinal:06}");
            let block_id = block.id.0.clone();
            let source_text = block_text(block);
            segments.push(Segment {
                id: SegmentId(seg_id.clone()),
                section_id: SectionId("sec_000000".to_string()),
                ordinal,
                block_ids: vec![BlockId(block_id.clone())],
                source: SegmentSource {
                    text: source_text.clone(),
                    blocks: vec![SegmentBlock {
                        block_id: BlockId(block_id.clone()),
                        kind: "paragraph".to_string(),
                        text: source_text,
                        text_runs: vec![SegmentTextRun {
                            id: format!("run_{ordinal}"),
                            text: String::new(),
                        }],
                        protected_spans: Vec::new(),
                    }],
                    token_estimate: 16,
                },
                context: SegmentContext::default(),
                metadata: SegmentMetadata::default(),
                constraints: SegmentConstraints::default(),
                checksum: format!("checksum_{ordinal}"),
            });
            block_ids.push(block_id);
            segment_ids.push(seg_id);
        }
        store
            .insert_segments(&job.id, &segments, "v3", "mock", "mock", "cache")
            .expect("segments inserted");
        for (idx, (seg_id, block_id)) in segment_ids.iter().zip(block_ids.iter()).enumerate() {
            let text = translations[idx];
            let blocks = [BlockTranslation {
                block_id: BlockId(block_id.clone()),
                text: text.to_string(),
            }];
            store
                .save_translation(SaveTranslation {
                    job_id: &job.id,
                    segment_id: seg_id,
                    translated_text: text,
                    blocks: &blocks,
                    provider: "mock",
                    model: "mock",
                    prompt_version: "v3",
                    input_tokens: Some(1),
                    input_cached_tokens: Some(0),
                    output_tokens: Some(1),
                    tokens_estimated: false,
                })
                .expect("translation saved");
        }
        (
            ReviewFixture {
                _dir: dir,
                db_path,
                job_id: job.id,
                input_path,
                block_ids,
                segment_ids,
            },
            store,
        )
    }

    fn add_book_entity(
        store: &JobStore,
        book_id: &str,
        source: &str,
        target: &str,
        gender: EntityGender,
    ) {
        store
            .upsert_entities(&[NewEntity {
                scope_kind: GlossaryScopeKind::Book,
                scope_id: Some(book_id),
                source_name: source,
                target_name: target,
                gender_target: Some(gender),
                role: None,
                notes: None,
                source_language: "English",
                target_language: "Russian",
            }])
            .expect("entity inserted");
    }

    fn add_book_glossary(store: &JobStore, book_id: &str, source: &str, target: &str) {
        store
            .upsert_glossary_terms(&[GlossaryTerm {
                id: None,
                scope_kind: GlossaryScopeKind::Book,
                scope_id: Some(book_id.to_string()),
                source_text: source.to_string(),
                target_text: target.to_string(),
                category: GlossaryCategory::Phrase,
                notes: None,
                case_sensitive: false,
                always_active: false,
                status: GlossaryStatus::Accepted,
                source_language: "English".to_string(),
                target_language: "Russian".to_string(),
                source_count: 1,
            }])
            .expect("glossary inserted");
    }

    fn options<'a>() -> ReviewJobOptions<'a> {
        ReviewJobOptions {
            bible_path: None,
            ru_syntax_model: None,
            do_semantic: true,
            do_patch: true,
            do_decision: false,
            gemini_proxy: None,
            min_confidence: 0.65,
            min_risk: 0.55,
            min_style: 2.2,
            cancel_token: None,
            human_stdout: false,
            gemini_keys_override: Some(Vec::new()),
            key_manager: None,
            decision_endpoint_override: None,
            patch_batch_token_target: None,
        }
    }

    fn findings(store: &JobStore, job_id: &str) -> Vec<bookforge_store::StoredQaFinding> {
        store
            .segment_qa_findings(job_id)
            .expect("findings readable")
    }

    #[tokio::test]
    async fn f01_review_job_loads_sqlite_bible_and_emits_findings_and_patch() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-f01"),
            &["Vashti met the alien."],
            &["Вашти сказал да."],
        );
        add_book_entity(
            &store,
            "book-f01",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        add_book_glossary(&store, "book-f01", "alien", "чужой");
        let provider = ScriptedReviewProvider::new("yes")
            .with_proposal(
                r#"{"patches":[{"bad_ru":"сказал","fixed_ru":"сказала","reason":"female gender agreement","src_quote":"Vashti said","category":"grammar","severity":"HIGH"}]}"#,
            )
            .with_verdict(r#"{"approved":true,"confidence":0.95,"reason":"fixes gender"}"#);
        let outcome = run_review_job_with_provider(
            &store,
            &fixture.job_id,
            &provider,
            "scripted/test",
            options(),
        )
        .await
        .expect("review stage succeeds");

        assert_eq!(outcome.report.blocks_audited, 1);
        assert_eq!(outcome.report.patches_applied, 1);
        assert_eq!(outcome.applied_patches[0].text, "Вашти сказала да.");

        let saved = findings(&store, &fixture.job_id);
        let kinds: Vec<String> = saved.iter().map(|f| f.kind.clone()).collect();
        assert!(
            kinds.contains(&"editorial_ruqa_gender_slip".to_string()),
            "{kinds:?}"
        );
        assert!(
            kinds.iter().any(|kind| kind.contains("glossary")),
            "expected GLOSSARY-* finding, got {kinds:?}"
        );
        assert!(
            kinds.contains(&"editorial_ruqa_patch_suggestion".to_string()),
            "{kinds:?}"
        );
        // The approved patch text is what the final EPUB rebuild consumes.
        let book = read_epub(&fixture.input_path).expect("fixture read");
        let blocks = [BlockTranslation {
            block_id: BlockId(fixture.block_ids[0].clone()),
            text: outcome.applied_patches[0].text.clone(),
        }];
        let output = fixture._dir.path().join("patched.epub");
        bookforge_epub::rebuild_epub_with_report(
            &book,
            &blocks,
            &output,
            &bookforge_epub::RebuildOptions {
                target_language: Some("Russian".to_string()),
                ..bookforge_epub::RebuildOptions::default()
            },
        )
        .expect("patched EPUB rebuilds");
        let rebuilt = read_epub(&output).expect("patched EPUB read");
        let text = block_text(&rebuilt.blocks[0]);
        assert!(text.contains("Вашти сказала да."), "{text}");
    }

    #[tokio::test]
    async fn f02_decision_skipped_without_gemini_keys_runs_semantic_and_patch() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Vashti said yes."],
            &["Вашти сказала да."],
        );
        let provider = ScriptedReviewProvider::new("no")
            .with_proposal(
                r#"{"patches":[{"bad_ru":"сказала","fixed_ru":"ответила","reason":"style variant","src_quote":"","category":"style","severity":"LOW"}]}"#,
            )
            .with_verdict(r#"{"approved":true,"confidence":0.91,"reason":"natural"}"#);
        let mut opts = options();
        opts.do_decision = true;
        opts.gemini_keys_override = Some(Vec::new());
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
                .await
                .expect("review stage succeeds without Gemini keys");

        assert_eq!(outcome.report.decision_status, "skipped (no Gemini key)");
        assert_eq!(outcome.report.semantic_status, "ran");
        assert_eq!(outcome.report.patch_status, "ran");
        assert_eq!(outcome.report.patches_applied, 1);
        let kinds: Vec<String> = findings(&store, &fixture.job_id)
            .into_iter()
            .map(|f| f.kind)
            .collect();
        assert!(
            kinds.contains(&"editorial_ruqa_semantic_mismatch".to_string()),
            "{kinds:?}"
        );
        assert!(
            kinds.contains(&"editorial_ruqa_patch_suggestion".to_string()),
            "{kinds:?}"
        );
    }

    #[tokio::test]
    async fn f03_review_job_preserves_editorial_dc_findings() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-f03"),
            &["Vashti met the alien."],
            &["Вашти сказал да."],
        );
        add_book_entity(
            &store,
            "book-f03",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        let block_id = fixture.block_ids[0].as_str();
        let seg_id = fixture.segment_ids[0].as_str();
        store
            .replace_editorial_findings_in_namespace(
                &fixture.job_id,
                "editorial_dc",
                &[EditorialQaFindingInput {
                    segment_id: seg_id,
                    block_id: Some(block_id),
                    kind: "mistranslation",
                    severity: "high",
                    message: "double-check finding",
                    source_excerpt: None,
                    translation_excerpt: None,
                    suggested_translation: None,
                    reviewer_model: Some("double-check"),
                }],
            )
            .expect("dc finding inserted");
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        let kinds: Vec<String> = findings(&store, &fixture.job_id)
            .into_iter()
            .map(|f| f.kind)
            .collect();
        assert!(
            kinds.contains(&"editorial_dc_mistranslation".to_string()),
            "double-check finding was wiped: {kinds:?}"
        );
        assert!(
            kinds.contains(&"editorial_ruqa_gender_slip".to_string()),
            "{kinds:?}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn f61_review_job_io_uses_blocking_pool_on_current_thread() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Vashti said hello."],
            &["Вашти сказала привет."],
        );
        let before = F61_BLOCKING_TASKS.load(std::sync::atomic::Ordering::SeqCst);
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        assert!(
            F61_BLOCKING_TASKS.load(std::sync::atomic::Ordering::SeqCst) > before,
            "review-job sync IO must run through spawn_blocking"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn f61_review_job_io_uses_blocking_pool_on_multi_thread() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Vashti said hello."],
            &["Вашти сказала привет."],
        );
        let before = F61_BLOCKING_TASKS.load(std::sync::atomic::Ordering::SeqCst);
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        assert!(
            F61_BLOCKING_TASKS.load(std::sync::atomic::Ordering::SeqCst) > before,
            "review-job sync IO must run through spawn_blocking"
        );
    }

    #[tokio::test]
    async fn f04_semantic_fallback_calls_provider_once_per_block_without_duplicates() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Vashti said hello.", "Vashti said goodbye."],
            &["Вашти сказала привет.", "Вашти сказала пока."],
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        let requests = provider.requests.lock().expect("requests mutex").clone();
        let semantic_calls = requests
            .iter()
            .filter(|request| request.system.contains("compare an English passage"))
            .count();
        assert_eq!(
            semantic_calls, 2,
            "one semantic call per block, no duplicates"
        );
        assert!(
            requests.iter().all(|request| !request
                .system
                .contains("correcting translations that failed audit")),
            "ru-full path must not call blind correct_batch"
        );
        assert!(
            requests.len() <= 2,
            "no extra duplicate QA pass: {}",
            requests.len()
        );
    }

    #[tokio::test]
    async fn f05_review_job_findings_carry_real_block_id() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-f05"),
            &["Vashti met the alien."],
            &["Вашти сказал да."],
        );
        add_book_entity(
            &store,
            "book-f05",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        let saved: Vec<_> = findings(&store, &fixture.job_id)
            .into_iter()
            .filter(|f| f.kind.starts_with("editorial_ruqa_"))
            .collect();
        assert!(!saved.is_empty());
        for finding in saved {
            assert_eq!(
                finding.block_id.as_deref(),
                Some(fixture.block_ids[0].as_str())
            );
        }
    }

    #[tokio::test]
    async fn f06_review_stage_honors_request_budget_and_cancel_token() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Vashti said hello.", "Vashti said goodbye."],
            &["Вашти сказала привет.", "Вашти сказала пока."],
        );
        let prior = store
            .job_attempt_ledger_summary(&fixture.job_id)
            .expect("prior ledger");
        let ledger = crate::accounting::JobLedgerHandle::new_with_budget(
            store.path().to_path_buf(),
            fixture.job_id.clone(),
            bookforge_core::JobBudgetSnapshot {
                max_requests: Some(1),
                max_tokens: None,
                max_cost_micros: None,
            },
            &prior,
            None,
            Arc::new(bookforge_core::NullProgressSink),
        );
        let provider = ScriptedReviewProvider::new("yes")
            .with_observer(ledger.observer(bookforge_llm::AttemptPhase::Qa));
        let mut opts = options();
        opts.do_patch = false;
        let error =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
                .await
                .expect_err("budget should stop the review stage");
        assert!(
            error.to_string().to_lowercase().contains("budget"),
            "{error:#}"
        );
        let calls = provider.requests.lock().expect("requests mutex").len();
        assert!(calls <= 1, "budget allowed more than 1 request: {calls}");

        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        let cancel_provider = ScriptedReviewProvider::new("yes").with_cancel(token.clone());
        let mut cancel_opts = options();
        cancel_opts.do_patch = false;
        cancel_opts.cancel_token = Some(token);
        let cancelled = run_review_job_with_provider(
            &store,
            &fixture.job_id,
            &cancel_provider,
            "scripted/test",
            cancel_opts,
        )
        .await
        .expect_err("cancelled review stage must stop");
        assert!(cancelled.to_string().contains("cancelled"), "{cancelled:#}");
        assert!(
            cancel_provider
                .requests
                .lock()
                .expect("requests mutex")
                .is_empty(),
            "cancel token must prevent provider calls"
        );
    }

    #[tokio::test]
    async fn f16_shared_protected_latin_suppresses_false_latin_findings() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-f16"),
            &["alien clay."],
            &["alien глина."],
        );
        add_book_glossary(&store, "book-f16", "alien", "чужой");
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        let kinds: Vec<String> = findings(&store, &fixture.job_id)
            .into_iter()
            .map(|f| f.kind)
            .collect();
        assert!(
            kinds
                .iter()
                .all(|kind| !kind.to_lowercase().contains("script")),
            "protected_latin term alien must not raise SCRIPT-LATIN: {kinds:?}"
        );
    }

    #[tokio::test]
    async fn lit22_style_card_speech_reaches_patch_judge_prompts() {
        let (fixture, store) = setup_job("Russian", None, &["Mary spoke."], &["Мари сказала да."]);
        let dir = tempfile::tempdir().expect("bible dir");
        let bible_path = dir.path().join("bible.json");
        fs::write(
            &bible_path,
            serde_json::to_string(&serde_json::json!({
                "narrative_voice": "первое лицо, сухой ритм",
                "style_note": "короткие реплики",
                "characters": [{
                    "name_en": "Mary",
                    "name_ru": "Мари",
                    "gender": "f",
                    "speech": "говорит отрывисто, с героем на вы"
                }]
            }))
            .expect("bible json"),
        )
        .expect("bible written");
        let provider = ScriptedReviewProvider::new("no")
            .with_proposal(
                r#"{"patches":[{"bad_ru":"сказала","fixed_ru":"ответила","reason":"voice","src_quote":"","category":"style","severity":"LOW"}]}"#,
            )
            .with_verdict(r#"{"approved":true,"confidence":0.9,"reason":"keeps voice"}"#);
        let mut opts = options();
        opts.bible_path = Some(&bible_path);
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
            .await
            .expect("review stage succeeds");
        let requests = provider.requests.lock().expect("requests mutex").clone();
        let patch_requests: Vec<_> = requests
            .iter()
            .filter(|request| {
                request.system.contains("Return strict JSON patches only")
                    || request.system.contains("Return strict JSON verdict only")
            })
            .collect();
        assert!(
            !patch_requests.is_empty(),
            "expected patch propose + judge calls"
        );
        for request in patch_requests {
            assert!(
                request.user.contains("говорит отрывисто, с героем на вы"),
                "style card speech missing from patch_judge prompt: {}",
                request.user
            );
        }
        // Decision request serialization is covered by build_decision_input test
        // in bookforge-llm; here the same style card flows into both judge paths.
        let style_card = build_style_card(
            &load_bible_context(
                &store,
                &store.get_job(&fixture.job_id).unwrap().unwrap(),
                Some(&bible_path),
            )
            .expect("bible context"),
            "Mary spoke.",
            "Мари сказала да.",
        );
        let decision_input = bookforge_llm::gemini_decisions::build_decision_input(
            "Mary spoke.",
            "Мари сказала да.",
            &style_card,
        );
        assert!(decision_input.contains("говорит отрывисто, с героем на вы"));
    }

    #[test]
    fn f63_review_job_rejects_non_russian_job() {
        let (fixture, store) = setup_job("French", None, &["Bonjour."], &["Bonjour."]);
        drop(store);
        let error = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(run_review_job(
                &fixture.job_id,
                Some(&fixture.db_path),
                None,
                None,
                false,
                false,
                false,
                None,
                None,
                None,
                false,
                0.65,
                0.55,
                2.2,
            ))
            .expect_err("non-Russian job must be rejected");
        let message = error.to_string();
        assert!(
            message.contains("requires a Russian target job"),
            "{message}"
        );
        assert!(message.contains("French"), "{message}");
    }

    #[test]
    fn f32_min_confidence_and_thresholds_reject_invalid_values() {
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(subcommand)]
            action: RuQaAction,
        }

        for bad in ["1.5", "-0.1", "nan", "inf"] {
            let err =
                Wrapper::try_parse_from(["prog", "review-job", "job1", "--min-confidence", bad])
                    .expect_err("must reject invalid --min-confidence");
            assert_ne!(err.exit_code(), 0, "{bad}");
        }
        assert!(
            Wrapper::try_parse_from(["prog", "review-job", "job1", "--min-risk", "1.5"]).is_err()
        );
        assert!(
            Wrapper::try_parse_from(["prog", "review-job", "job1", "--min-style", "3.5"]).is_err()
        );
        let parsed = Wrapper::try_parse_from([
            "prog",
            "review-job",
            "job1",
            "--min-confidence",
            "0.5",
            "--min-risk",
            "0.6",
            "--min-style",
            "2.0",
        ])
        .expect("valid thresholds parse");
        match parsed.action {
            RuQaAction::ReviewJob {
                min_confidence,
                min_risk,
                min_style,
                ..
            } => {
                assert_eq!(min_confidence, 0.5);
                assert_eq!(min_risk, 0.6);
                assert_eq!(min_style, 2.0);
            }
            _ => panic!("expected review-job"),
        }
    }

    struct DecisionStub {
        port: u16,
        hits: Arc<std::sync::atomic::AtomicUsize>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl DecisionStub {
        fn start(status: &'static str, body: &'static str) -> Self {
            use std::io::{Read, Write};
            use std::net::TcpListener;
            use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            listener.set_nonblocking(true).expect("nonblocking");
            let port = listener.local_addr().expect("addr").port();
            let hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let hits_bg = hits.clone();
            let stop_bg = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ =
                                stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                            let mut buf = [0u8; 4096];
                            let _ = stream.read(&mut buf);
                            hits_bg.fetch_add(1, Ordering::SeqCst);
                            let response = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(response.as_bytes());
                            let _ = stream.flush();
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                hits,
                stop,
                handle: Some(handle),
            }
        }

        fn endpoint(&self) -> String {
            format!("http://127.0.0.1:{}/v1beta/decisions", self.port)
        }

        fn hits(&self) -> usize {
            self.hits.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for DecisionStub {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    #[tokio::test]
    async fn f35_decision_404_or_invalid_schema_falls_back_to_semantic_judge() {
        let cases = [
            (
                "404 Not Found",
                r#"{"error":{"code":404,"message":"not found"}}"#,
                "HTTP 404",
            ),
            (
                "200 OK",
                r#"{"answers":{}}"#,
                "invalid decision response schema",
            ),
        ];
        for (status, body, needle) in cases {
            let stub = DecisionStub::start(status, body);
            let endpoint = stub.endpoint();
            let (fixture, store) = setup_job(
                "Russian",
                None,
                &["Vashti said hello.", "Vashti said goodbye."],
                &["Вашти сказала привет.", "Вашти сказала пока."],
            );
            let provider = ScriptedReviewProvider::new("yes");
            let mut opts = options();
            opts.do_patch = false;
            opts.do_semantic = true;
            opts.do_decision = true;
            opts.gemini_keys_override = Some(vec![bookforge_llm::KeySecret::new(
                0,
                "GEMINI_API_KEY_TEST",
                "dummy-key",
            )]);
            opts.decision_endpoint_override = Some(&endpoint);
            let outcome = run_review_job_with_provider(
                &store,
                &fixture.job_id,
                &provider,
                "scripted/test",
                opts,
            )
            .await
            .expect("review-job must survive decision contract failure");
            assert!(
                outcome
                    .report
                    .decision_status
                    .starts_with("fallback to semantic_judge"),
                "{}",
                outcome.report.decision_status
            );
            assert!(
                outcome.report.decision_status.contains(needle),
                "{}",
                outcome.report.decision_status
            );
            assert_eq!(outcome.report.semantic_status, "ran");
            assert_eq!(stub.hits(), 1, "decision API called once before fallback");
            let requests = provider.requests.lock().expect("requests mutex").clone();
            let semantic_calls = requests
                .iter()
                .filter(|request| request.system.contains("compare an English passage"))
                .count();
            assert_eq!(semantic_calls, 2, "semantic judge covers every block");
        }
    }

    #[derive(Clone)]
    struct BatchedPatchProvider {
        requests: Arc<Mutex<Vec<CompletionRequest>>>,
        block_ids: Vec<String>,
        fail_message: Option<String>,
    }

    impl BatchedPatchProvider {
        fn new(block_ids: Vec<String>) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                block_ids,
                fail_message: None,
            }
        }

        fn failing(block_ids: Vec<String>, message: &str) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                block_ids,
                fail_message: Some(message.to_string()),
            }
        }
    }

    impl LlmProvider for BatchedPatchProvider {
        async fn complete(
            &self,
            request: CompletionRequest,
        ) -> std::result::Result<CompletionResponse, bookforge_llm::LlmError> {
            self.requests
                .lock()
                .expect("requests mutex")
                .push(request.clone());
            if let Some(message) = &self.fail_message {
                return Err(bookforge_llm::LlmError::Provider(message.clone()));
            }
            let content = if request.system.contains("Return strict JSON patches only") {
                let patches: Vec<serde_json::Value> = self
                    .block_ids
                    .iter()
                    .map(|block_id| {
                        serde_json::json!({
                            "block_id": block_id,
                            "bad_ru": "сказал",
                            "fixed_ru": "сказала",
                            "reason": "female gender agreement",
                            "src_quote": "Vashti said",
                            "category": "grammar",
                            "severity": "HIGH"
                        })
                    })
                    .collect();
                serde_json::json!({"patches": patches}).to_string()
            } else if request.system.contains("Return strict JSON verdict only") {
                let verdicts: Vec<serde_json::Value> = self
                    .block_ids
                    .iter()
                    .map(|block_id| {
                        serde_json::json!({
                            "block_id": block_id,
                            "bad_ru": "сказал",
                            "fixed_ru": "сказала",
                            "approved": true,
                            "confidence": 0.95,
                            "reason": "fixes gender"
                        })
                    })
                    .collect();
                serde_json::json!({"verdicts": verdicts}).to_string()
            } else {
                "yes".to_string()
            };
            Ok(CompletionResponse {
                content,
                input_tokens: Some(1),
                input_cached_tokens: Some(0),
                output_tokens: Some(1),
                finish_reason: FinishReason::Stop,
                provider_latency_ms: 0,
                raw: serde_json::json!({}),
            })
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                supports_json_response_format: true,
                supports_usage_tokens: true,
            }
        }
    }

    #[tokio::test]
    async fn h7_02_twenty_flagged_blocks_batch_into_one_or_two_requests() {
        let paragraphs: Vec<String> = (0..20)
            .map(|index| format!("Vashti said yes {index}."))
            .collect();
        let translations: Vec<String> = (0..20).map(|_| "Вашти сказал да.".to_string()).collect();
        let paragraph_refs: Vec<&str> = paragraphs.iter().map(String::as_str).collect();
        let translation_refs: Vec<&str> = translations.iter().map(String::as_str).collect();
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-h7-02"),
            &paragraph_refs,
            &translation_refs,
        );
        add_book_entity(
            &store,
            "book-h7-02",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        let provider = BatchedPatchProvider::new(fixture.block_ids.clone());
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "batched/test", opts)
                .await
                .expect("batched review succeeds");

        let requests = provider.requests.lock().expect("requests mutex").clone();
        let propose = requests
            .iter()
            .filter(|request| request.system.contains("Return strict JSON patches only"))
            .count();
        let judge = requests
            .iter()
            .filter(|request| request.system.contains("Return strict JSON verdict only"))
            .count();
        assert_eq!(
            propose, 1,
            "20 flagged blocks must pack into one propose batch"
        );
        assert_eq!(judge, 1, "20 patches must pack into one judge batch");
        assert_eq!(requests.len(), 2, "expected 1 propose + 1 judge request");
        assert_eq!(outcome.report.patches_applied, 20);
        let applied_ids: HashSet<String> = outcome
            .applied_patches
            .iter()
            .map(|patch| patch.block_id.clone())
            .collect();
        let expected_ids: HashSet<String> = fixture.block_ids.iter().cloned().collect();
        assert_eq!(applied_ids, expected_ids);
        assert!(
            outcome
                .applied_patches
                .iter()
                .all(|patch| patch.text == "Вашти сказала да."),
            "{:?}",
            outcome.applied_patches
        );
    }

    #[tokio::test]
    async fn h7_04_daily_quota_on_helium_falls_back_remaining_batches_to_draft() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-h7-04"),
            &["Vashti said yes.", "Vashti said yes again."],
            &["Вашти сказал да.", "Вашти сказал да."],
        );
        add_book_entity(
            &store,
            "book-h7-04",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        let helium = BatchedPatchProvider::failing(
            fixture.block_ids.clone(),
            "HTTP 429: Quota exceeded for quota metric 'requests per day'",
        );
        let deepseek = BatchedPatchProvider::new(fixture.block_ids.clone());
        let patch_chain =
            bookforge_llm::QuotaFallbackProvider::new(helium.clone(), deepseek.clone());
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        opts.patch_batch_token_target = Some(1);
        let outcome = run_review_job_with_provider(
            &store,
            &fixture.job_id,
            &patch_chain,
            "fallback/test",
            opts,
        )
        .await
        .expect("review-job must survive Helium daily quota exhaustion");

        assert_eq!(outcome.report.patches_applied, 2);
        assert!(
            outcome.report.patch_status.contains("fallback"),
            "{}",
            outcome.report.patch_status
        );
        let helium_requests = helium.requests.lock().expect("helium requests").clone();
        let deepseek_requests = deepseek.requests.lock().expect("deepseek requests").clone();
        assert_eq!(
            helium_requests.len(),
            1,
            "only the first batch should hit Helium before latching fallback"
        );
        let deepseek_propose = deepseek_requests
            .iter()
            .filter(|request| request.system.contains("Return strict JSON patches only"))
            .count();
        assert_eq!(
            deepseek_propose, 2,
            "remaining batch proposals must go straight to DeepSeek"
        );
        let applied_ids: HashSet<String> = outcome
            .applied_patches
            .iter()
            .map(|patch| patch.block_id.clone())
            .collect();
        let expected_ids: HashSet<String> = fixture.block_ids.iter().cloned().collect();
        assert_eq!(applied_ids, expected_ids);
    }

    #[tokio::test]
    async fn h7_06_review_report_tracks_real_rusyntax_state() {
        let expected = load_ru_syntax(None).is_some();
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Vashti said hi."],
            &["Вашти сказала привет."],
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        opts.do_semantic = false;
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "scripted/test", opts)
                .await
                .expect("review stage succeeds");
        assert_eq!(outcome.report.rusyntax_on, expected);
        let line = outcome
            .report
            .summary_line(&fixture.job_id, outcome.report.rusyntax_on);
        if expected {
            assert!(line.contains("rusyntax=ON"), "{line}");
        } else {
            assert!(line.contains("rusyntax=OFF"), "{line}");
        }
    }

    #[tokio::test]
    async fn n8_06_clause_gap_block_leads_batched_helium_requests() {
        if load_ru_syntax(None).is_none() || load_en_syntax(None).is_none() {
            return;
        }
        let paragraphs = [
            "Vashti met the alien.",
            "The man who came here told us that the ship had arrived, and then he left.",
        ];
        let translations = ["Вашти встретила его.", "Мужчина сказал о корабле."];
        let (fixture, store) = setup_job("Russian", Some("book-n8-06"), &paragraphs, &translations);
        add_book_glossary(&store, "book-n8-06", "alien", "чужой");
        let provider = BatchedPatchProvider::new(fixture.block_ids.clone());
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        opts.patch_batch_token_target = Some(1);
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "helium/test", opts)
            .await
            .expect("review stage succeeds");

        let requests = provider.requests.lock().expect("requests mutex").clone();
        let propose: Vec<_> = requests
            .iter()
            .filter(|request| request.system.contains("Return strict JSON patches only"))
            .collect();
        assert!(propose.len() >= 2, "tiny batch budget must split blocks");
        let first_prompt = &propose[0].user;
        let preview: String = first_prompt.chars().take(300).collect();
        assert!(
            first_prompt.contains("Мужчина сказал о корабле."),
            "SYN-CLAUSE-GAP block must lead the Helium batch queue: {preview}"
        );
        assert!(
            first_prompt.contains("SYN-CLAUSE-GAP"),
            "complex flag missing from Helium feedback: {preview}"
        );

        let complex = FlaggedBlock {
            block_index: 0,
            issues_summary: vec!["[SYN-CLAUSE-GAP] EN 3 clauses, RU 0".to_string()],
            style_card: String::new(),
        };
        let plain = FlaggedBlock {
            block_index: 1,
            issues_summary: vec!["[GLOSSARY-MISSING] alien → чужой".to_string()],
            style_card: String::new(),
        };
        assert!(flagged_block_priority(&complex) > flagged_block_priority(&plain));
    }

    #[test]
    fn decision_concurrency_env_defaults_and_clamps() {
        assert_eq!(parse_decision_concurrency(None), 4);
        assert_eq!(parse_decision_concurrency(Some("")), 4);
        assert_eq!(parse_decision_concurrency(Some("abc")), 4);
        assert_eq!(parse_decision_concurrency(Some("0")), 1);
        assert_eq!(parse_decision_concurrency(Some("6")), 6);
        assert_eq!(parse_decision_concurrency(Some("99")), 16);
    }
}
