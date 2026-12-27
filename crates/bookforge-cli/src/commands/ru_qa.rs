mod literary;

use anyhow::{Context, Result};
use bookforge_core::ReasoningMode;
use bookforge_core::config::{JsonMode, RetryAfterPolicy};
use bookforge_core::glossary::{GlossaryCategory, GlossaryScopeKind, GlossaryStatus, GlossaryTerm};
use bookforge_core::ir::Block;
use bookforge_core::providers::provider_defaults;
#[cfg(test)]
use bookforge_epub::read_epub;
use bookforge_epub::reader::{SectionRole, classify_section_role};
use bookforge_llm::{
    CompletionRequest, DEFAULT_DECISION_MODEL, GeminiDecisionClient, KeyManagerV106, LlmProvider,
    MockMode, MockProvider, MultiKeyProvider, OpenAiCompatibleConfig, OpenAiCompatibleProvider,
    RequestMetadata, ResponseFormat, SemanticVerdict, apply_verified_patches_with_verdicts,
    decision_contract_fallback_reason, discover_gemini_keys_from_env, gemini_free_tier_pool_config,
    is_russian_target, judge_pair_semantic, resolve_gemini_proxy,
};
use bookforge_ru_qa::{
    LegacyBible, MasterGlossary, MorphEngine, MqmDimension, PassportEvidence, RuFeatureOptions,
    RuQaFinding, RuSyntaxChecker, Severity, audit_pair, audit_pair_with_syntax,
    check_adjacent_gender_slips_with_morph, check_book_term_drift,
    check_first_person_gender_slips_with_morph, check_forbidden_variants,
    check_indeclinable_female_surnames, check_latin_name_leaks, check_nonbinary_first_person_slips,
    check_pair_and_addressee_gender_slips_with_morph, check_register_colloquial,
    check_tu_vy_matrix_drift, fix_latin_name_leaks, index_en_candidates, select_best_term_strict,
    verify_bible_genders_en,
};
use bookforge_ru_qa::acceptance::{PassportCoverage, build_passport_with_coverage};
use bookforge_store::{EditorialQaFindingInput, JobStore};
use clap::{Args, Subcommand};
use std::collections::{BTreeSet, HashMap, HashSet};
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
        #[arg(long, default_value_t = false)]
        nonfiction: bool,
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
        /// Optional critic/style provider for high-severity Helium patches (e.g. `gemini`).
        #[arg(long)]
        critic_provider: Option<String>,
        /// Optional critic/style model for high-severity Helium patches (e.g. `gemini-4-helium`).
        #[arg(long)]
        critic_model: Option<String>,
        /// `targeted` (default, ~250-400 risky blocks) or `full` (every block).
        #[arg(long, value_enum, default_value_t = DecisionScope::Targeted)]
        decision_scope: DecisionScope,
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

pub(super) fn block_text(block: &Block) -> String {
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

pub(super) fn load_en_syntax(explicit: Option<&Path>) -> Option<bookforge_ru_qa::ensyntax::Parser> {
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
            critic_provider,
            critic_model,
            decision_scope,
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
                critic_provider.as_deref(),
                critic_model.as_deref(),
                decision_scope,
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
            nonfiction,
        } => run_epub_audit(
            &source,
            &target,
            bible.as_deref(),
            ru_syntax_model.as_deref(),
            json.as_deref(),
            max_samples,
            nonfiction,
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
    let plan = super::author_style::plan(&book, &morph, en_parser.as_ref(), min_count, max_items);
    println!(
        "Semantic plan: {} words, {} passages, {} voices, {} candidates",
        plan.words,
        plan.scenes.len(),
        plan.voices.len(),
        plan.candidates.len()
    );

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
        let mut senses = Vec::new();
        let mut readings = Vec::new();
        for (index, block) in book.blocks.iter().enumerate() {
            let clean = bookforge_core::marker::strip_marker_tokens(&block_text(block));
            for reading in bookforge_ru_qa::idiom_sense::spectrum::scan(
                &clean,
                bookforge_ru_qa::idiom_sense::EMBEDDED,
            ) {
                readings.push(serde_json::json!({"block":index,"decision":reading}));
            }
            for decision in bookforge_ru_qa::idiom_sense::scan(&clean) {
                senses.push(serde_json::json!({"block":index,"decision":decision}));
            }
        }
        let payload = serde_json::json!({
            "source": source.display().to_string(),
            "en_syntax_active": en_parser.is_some(),
            "idiom_syntax_embedded": bookforge_ru_qa::idiom_sense::EMBEDDED,
            "idiom_senses": senses,
            "idiom_readings": readings,
            "candidates": candidates,
            "semantic_plan": plan,
            "draft_cues": plan.guidance(),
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ReviewStageCounters {
    pub planned: usize,
    pub executed: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl ReviewStageCounters {
    fn line(&self) -> String {
        format!(
            "planned={} executed={} failed={} skipped={}",
            self.planned, self.executed, self.failed, self.skipped
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ReviewStageCounts {
    pub decision: ReviewStageCounters,
    pub semantic_fallback: ReviewStageCounters,
    pub patch_judge: ReviewStageCounters,
    pub spell_batch: ReviewStageCounters,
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
    pub stages: ReviewStageCounts,
}

impl ReviewJobReport {
    pub(crate) fn summary_line(&self, job_id: &str, rusyntax_on: bool) -> String {
        format!(
            "ReviewJob {job_id}: audited {} blocks (rusyntax={}, decision={}, semantic={}, patch={}) -> saved {} findings ({} patches applied) into Review Studio v2 [decision {}, semantic {}, patch {}, spell {}]",
            self.blocks_audited,
            if rusyntax_on { "ON" } else { "OFF" },
            self.decision_status,
            self.semantic_status,
            self.patch_status,
            self.findings_saved,
            self.patches_applied,
            self.stages.decision.line(),
            self.stages.semantic_fallback.line(),
            self.stages.patch_judge.line(),
            self.stages.spell_batch.line()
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DecisionScope {
    #[default]
    Targeted,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatchRoute {
    Ignore,
    DeepSeek,
    Helium,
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
    /// Optional override for the batched patch_judge token budget (~16K by
    /// default; test seam).
    pub patch_batch_token_target: Option<usize>,
    /// `Targeted` audits flagged/risky blocks + 5% control sample; `Full` audits all blocks.
    pub decision_scope: DecisionScope,
    /// Automatic review keeps the same sample on fallback. Explicit review-job remains exhaustive.
    pub automatic_review: bool,
    /// Run a single-request dictionary spellcheck on unique `SPELL-UNKNOWN` words via fast provider.
    pub enable_spell_batch: bool,
    /// Suppress literary `KANC`/`GOV`/`STAMP` escalations to Helium on nonfiction books.
    pub is_nonfiction: bool,
}

struct ReviewBlock {
    segment_id: String,
    block_id: String,
    section_label: String,
    section_role: SectionRole,
    kind: String,
    source: String,
    target: String,
}

fn review_edit_coverage(blocks: &[ReviewBlock], patches: &[AppliedBlockPatch]) -> String {
    let changed: HashSet<_> = patches
        .iter()
        .map(|p| (&p.segment_id, &p.block_id))
        .collect();
    let paragraphs: HashSet<_> = blocks
        .iter()
        .filter(|b| {
            b.section_role == SectionRole::Body
                && b.kind == "paragraph"
                && !b.source.trim().is_empty()
                && !b.target.trim().is_empty()
        })
        .map(|b| (&b.segment_id, &b.block_id))
        .collect();
    let total = paragraphs.len();
    if total == 0 {
        return "review edits: no paired body paragraphs".into();
    }
    let count = paragraphs.intersection(&changed).count();
    let pct = 100.0 * count as f64 / total as f64;
    let excess = if count > total / 10 {
        " (above 10% target)"
    } else {
        ""
    };
    format!("review edits: {count}/{total} body paragraphs ({pct:.1}%){excess}")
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
    forbidden_variants: Vec<bookforge_core::style::ForbiddenVariant>,
    indeclinable_female_names: Vec<String>,
    name_pairs: Vec<(String, String)>,
    style_sheet: Option<bookforge_core::style::StyleSheet>,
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
            if !c.name_en.trim().is_empty() && !c.name_ru.trim().is_empty() {
                ctx.name_pairs
                    .push((c.name_en.trim().to_string(), c.name_ru.trim().to_string()));
            }
        }
    }

    for (en, ru) in &ctx.glossary {
        if has_cyrillic(ru) {
            ctx.name_pairs.push((en.clone(), ru.clone()));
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
            // W2-06: auto-populate indeclinable female surnames from Bible
            // entities (feminine name ending in a consonant, not -ова/-ева/
            // -ина/-ая).
            if gender == bookforge_core::entity::EntityGender::Feminine
                && is_indeclinable_female_name(&entity.target_name)
                && !ctx
                    .indeclinable_female_names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&entity.target_name))
            {
                ctx.indeclinable_female_names
                    .push(entity.target_name.clone());
            }
        }
        if !entity.source_name.trim().is_empty()
            && !entity.target_name.trim().is_empty()
            && has_cyrillic(&entity.target_name)
        {
            ctx.name_pairs.push((
                entity.source_name.trim().to_string(),
                entity.target_name.trim().to_string(),
            ));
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
        ctx.forbidden_variants = merged.forbidden_variants.clone();
        for name in &merged.indeclinable_female_names {
            if !name.trim().is_empty()
                && !ctx
                    .indeclinable_female_names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(name))
            {
                ctx.indeclinable_female_names.push(name.clone());
            }
        }
        ctx.style_sheet_block = bookforge_core::style::render_style_block(Some(&merged));
        ctx.style_sheet = Some(merged);
    }
    Ok(ctx)
}

fn has_cyrillic(value: &str) -> bool {
    value
        .chars()
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

fn is_indeclinable_female_name(name: &str) -> bool {
    let last_word = name.split_whitespace().last().unwrap_or(name).trim();
    let segment = last_word
        .rsplit('-')
        .find(|part| !part.is_empty())
        .unwrap_or(last_word);
    if segment.chars().count() < 4 {
        return false;
    }
    let Some(last) = segment
        .chars()
        .last()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
    else {
        return false;
    };
    const CONSONANTS: &str = "бвгджзйклмнпрстфхцчшщ";
    if !CONSONANTS.contains(last) {
        return false;
    }
    let lower = segment.to_lowercase();
    !(lower.ends_with("ова")
        || lower.ends_with("ева")
        || lower.ends_with("ёва")
        || lower.ends_with("ина")
        || lower.ends_with("ая")
        || lower.ends_with("яя"))
}

fn render_glossary_block(glossary: &[(String, String)]) -> String {
    glossary
        .iter()
        .map(|(en, ru)| format!("{en} → {ru}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
fn build_style_card(ctx: &BibleContext, source: &str, target: &str) -> String {
    build_style_card_for_section(ctx, source, target, "")
}

fn build_style_card_for_section(
    ctx: &BibleContext,
    source: &str,
    target: &str,
    section_label: &str,
) -> String {
    let mut lines = Vec::new();
    if let Some(sheet) = ctx.style_sheet.as_ref()
        && !section_label.trim().is_empty()
    {
        for card in bookforge_llm::style_card::chapter_style_cards(sheet, section_label) {
            lines.push(card);
        }
    }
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

/// Keep patch batches compact (~16K tokens) so Helium doesn't hang on 150 KB
/// payloads, and cap total batches per job so a 20 RPD free-tier quota is spent
/// only on high-severity literary defects rather than hundreds of warnings.
const DEFAULT_PATCH_BATCH_TARGET_TOKENS: usize = 16_000;
const DEFAULT_MAX_PATCH_BATCHES: usize = 3;
const MAX_PATCH_BATCHES_CAP: usize = 50;
const DEFAULT_MAX_DECISION_BLOCKS: usize = 400;
const MAX_DECISION_BLOCKS_CAP: usize = 20_000;
const DEFAULT_MAX_DEEPSEEK_BATCHES: usize = 12;
const MAX_SPELL_BATCH_WORDS: usize = 400;

fn parse_decision_block_cap(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, MAX_DECISION_BLOCKS_CAP))
        .unwrap_or(DEFAULT_MAX_DECISION_BLOCKS)
}

fn resolve_decision_block_cap() -> usize {
    parse_decision_block_cap(
        std::env::var("BOOKFORGE_MAX_DECISION_BLOCKS")
            .ok()
            .as_deref(),
    )
}

fn is_style_drift_code(code: &str) -> bool {
    code == "GOV-01" || code.starts_with("KANC-") || code.starts_with("STAMP-")
}

fn is_copyright_role(role: SectionRole) -> bool {
    matches!(role, SectionRole::Copyright)
}

#[allow(dead_code)]
fn is_style_debt_hint_code(code: &str) -> bool {
    matches!(
        code,
        "CALQUE-RELATIVE-WAS"
            | "CALQUE-PASSIVE-PARTICIPLE"
            | "CALQUE-PASSIVE-REFL"
            | "CALQUE-LONG-NOUN-CHAIN"
            | "CALQUE-ABSTRACT"
            | "CALQ-16"
            | "PLEO-01"
            | "COGNATE-REPEAT"
            | "POSSESSIVE-BLOAT"
    ) || code.starts_with("KANC-")
}

fn is_austere_chapter(
    section_label: &str,
    style_sheet: Option<&bookforge_core::style::StyleSheet>,
) -> bool {
    let Some(sheet) = style_sheet else {
        return false;
    };
    if let Some(tone) = bookforge_core::style::effective_allowed_register_tone(sheet, section_label)
    {
        let low = tone.to_ascii_lowercase();
        if low.contains("austere_alien") || low.contains("high_literary") || low.contains("formal")
        {
            return true;
        }
    }
    let Some(pov) = bookforge_core::style::active_pov_for_chapter(sheet, section_label) else {
        return false;
    };
    let meta = format!(
        "{} {} {}",
        pov.narrator.as_deref().unwrap_or(""),
        pov.notes.as_deref().unwrap_or(""),
        sheet.voice.narrator_register.as_deref().unwrap_or("")
    )
    .to_lowercase();
    const AUSTERE_MARKERS: &[&str] = &[
        "austere",
        "alien",
        "formal",
        "high_literary",
        "чужд",
        "отстран",
        "торжеств",
        "возвышен",
    ];
    AUSTERE_MARKERS.iter().any(|marker| meta.contains(marker))
}

fn syntax_hint_route(code: &str, severity: Severity, automatic: bool) -> Option<PatchRoute> {
    if severity != Severity::Hint {
        return None;
    }
    match (code, automatic) {
        ("SYN-CLAUSE-GAP", true) | ("OMIT-SIZE-OUTLIER", _) => Some(PatchRoute::DeepSeek),
        ("SYN-HEAVY-TREE", true) => Some(PatchRoute::Ignore),
        ("SYN-CLAUSE-GAP" | "SYN-HEAVY-TREE", false) => Some(PatchRoute::Helium),
        _ => None,
    }
}

fn route_finding_code(code: &str, severity: Severity, is_nonfiction: bool) -> PatchRoute {
    match code {
        "RHYTHM-MONOTONOUS" | "SPELL-UNKNOWN" | "RU-ASPECT-HINT" | "TERM-CASE-DRIFT" => {
            PatchRoute::Ignore
        }
        "SYN-CLAUSE-GAP" | "SYN-HEAVY-TREE" | "STYLE-DEBT" => PatchRoute::Helium,
        c if is_style_drift_code(c) => {
            if !is_nonfiction
                && (severity == Severity::Error
                    || (severity == Severity::Warning && c.starts_with("STAMP-")))
            {
                PatchRoute::Helium
            } else {
                PatchRoute::Ignore
            }
        }
        "PROMPT-LEAK"
        | "CHAT-ARTIFACT"
        | "SCRIPT-MIXED"
        | "SCRIPT-LATIN"
        | "NUMBER-MISSING"
        | "GLOSSARY-MISSING"
        | "GLOSSARY-FORBIDDEN"
        | "REGISTER-CLASH"
        | "REGISTER-COLLOQUIAL"
        | "REGISTER-FORBIDDEN"
        | "CALQUE-ABSTRACT"
        | "PAIR-GENDER-SLIP"
        | "ADDRESSEE-GENDER-SLIP"
        | "RU-PREP-CASE"
        | "SYN-CASE-GOV"
        | "RU-ANIMACY"
        | "gender_slip"
        | "NAME-BAD-DECLENSION"
        | "NONBINARY-1P-PL"
        | "TERM-NAME-DRIFT"
        | "TERM-ID-FORMAT"
        | "RU-TENSE-DRIFT"
        | "RU-TUVY-DRIFT"
        | "SYN-BROKEN-ROOT"
        | "DRIFT-NEG-DROP"
        | "DRIFT-NEG-ADD"
        | "DRIFT-MODAL-OBLIG"
        | "DRIFT-MODAL-RECOM"
        | "OMIT-SIZE-OUTLIER"
        | "semantic_mismatch" => PatchRoute::DeepSeek,
        _ if severity == Severity::Error => PatchRoute::DeepSeek,
        _ => PatchRoute::Ignore,
    }
}

fn is_extreme_length_ratio(source: &str, target: &str) -> bool {
    let src_len = source.chars().count();
    let tgt_len = target.chars().count();
    if src_len < 40 || tgt_len == 0 {
        return false;
    }
    let ratio = tgt_len as f64 / src_len as f64;
    !(0.80..=1.35).contains(&ratio)
}

fn is_risky_prose_for_decision(source: &str, target: &str) -> bool {
    if target.chars().count() >= 450 || source.chars().count() >= 450 {
        return true;
    }
    if target.contains('—') || target.contains('«') || target.contains('"') {
        return true;
    }
    let low = target.to_lowercase();
    low.contains(" я ") || low.starts_with("я ") || low.contains(" мне ") || low.contains(" меня ")
}

/// Short ironic replies are excluded from the long-paragraph dry-voice gate
/// but must still reach editorial review on their own signal.
fn is_short_ironic_reply(text: &str) -> bool {
    let trimmed = text.trim();
    if !(trimmed.starts_with('—')
        || trimmed.starts_with('«')
        || trimmed.starts_with('"')
        || trimmed.starts_with('-'))
    {
        return false;
    }
    let low = trimmed.to_lowercase();
    low.contains('!')
        || low.contains('?')
        || low.contains('…')
        || [
            "блестящ",
            "конечно",
            "как же",
            "ну да",
            "прекрасн",
            "замечательн",
            "спасибо",
            "ирон",
            "насмеш",
        ]
        .iter()
        .any(|marker| low.contains(marker))
}

/// Unified STYLE-06 predicate (`BF-17`/`L11`): the decision report owns the
/// thresholds (`idiom >= 0.70`, `voice < 1.8`, `words >= 50`); short ironic
/// replies get their own advisory route.
fn wants_style06_for_block(
    block: &ReviewBlock,
    report: &bookforge_llm::TranslationDecisionReport,
) -> bool {
    let word_count = block.target.split_whitespace().count();
    let is_heading = matches!(
        block.kind.as_str(),
        "heading" | "title" | "subtitle" | "page_furniture"
    );
    let trimmed = block.target.trim_start();
    let is_short_reply =
        word_count < 12 && (trimmed.starts_with('—') || trimmed.starts_with('«'));
    let short_ironic = is_short_reply && is_short_ironic_reply(&block.target);
    report.wants_helium_idiom_review(
        word_count,
        is_heading || (is_short_reply && !short_ironic),
    ) || (short_ironic
        && (report.voice_score.is_some_and(|voice| voice < 1.8)
            || report
                .literal_idiom_or_missed_allusion
                .is_some_and(|literal| literal >= 0.70)))
}

fn contains_word_case_insensitive(text: &str, word: &str) -> bool {
    let needle = word.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '\'' | '’')))
        .any(|token| token.to_lowercase() == needle)
}

fn round_robin_by_section(blocks: &[ReviewBlock], candidates: Vec<usize>) -> Vec<usize> {    let mut by_section: std::collections::BTreeMap<&str, Vec<usize>> =
        std::collections::BTreeMap::new();
    for idx in candidates {
        by_section
            .entry(blocks[idx].section_label.as_str())
            .or_default()
            .push(idx);
    }
    let mut queues: Vec<std::collections::VecDeque<usize>> = by_section
        .into_values()
        .map(std::collections::VecDeque::from)
        .collect();
    let mut ordered = Vec::new();
    loop {
        let mut progressed = false;
        for q in &mut queues {
            if let Some(idx) = q.pop_front() {
                ordered.push(idx);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    ordered
}

#[cfg(test)]
fn select_decision_indices(
    blocks: &[ReviewBlock],
    substantive_flagged: &[bool],
    scope: DecisionScope,
    cap: usize,
) -> Vec<usize> {
    select_decision_indices_with_context(blocks, substantive_flagged, scope, cap, &[], None)
}

fn select_decision_indices_with_context(
    blocks: &[ReviewBlock],
    substantive_flagged: &[bool],
    scope: DecisionScope,
    cap: usize,
    entity_names: &[String],
    style_sheet: Option<&bookforge_core::style::StyleSheet>,
) -> Vec<usize> {
    let nonempty: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| !b.source.trim().is_empty() && !b.target.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    if scope == DecisionScope::Full {
        return nonempty;
    }
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    let flagged: Vec<usize> = nonempty
        .iter()
        .copied()
        .filter(|&idx| substantive_flagged.get(idx).copied().unwrap_or(false))
        .collect();
    // L08: when flags would consume the whole `cap`, reserve ~10% of the
    // budget for a random stratified control sample of clean (unflagged)
    // blocks from every chapter/POV. Inclusion probability stays
    // `reserved / clean_pool` (proportional stratified sampling).
    let flagged_count = flagged.len();
    let clean_pool = nonempty.len().saturating_sub(flagged_count);
    let reserve = if flagged_count >= cap && clean_pool > 0 && cap >= 10 {
        (cap / 10).max(1).min(clean_pool)
    } else {
        0
    };
    let priority_cap = cap.saturating_sub(reserve);
    for idx in round_robin_by_section(blocks, flagged)
        .into_iter()
        .take(priority_cap)
    {
        seen.insert(idx);
        selected.push(idx);
    }
    // Добор D: dialogue blocks that mention Bible entity names + the first two
    // blocks after each POV switch (`pov_map` boundaries).
    let entity_tokens: Vec<String> = entity_names
        .iter()
        .flat_map(|name| name.split(|c: char| !c.is_alphanumeric()))
        .map(|tok| tok.to_lowercase())
        .filter(|tok| tok.chars().count() >= 3)
        .collect();
    let mut boosted = Vec::new();
    for &idx in &nonempty {
        let block = &blocks[idx];
        let target = &block.target;
        let is_dialogue = target.contains('—') || target.contains('«') || target.contains('"');
        let mentions_entity = !entity_tokens.is_empty()
            && entity_tokens.iter().any(|token| {
                target.to_lowercase().contains(token.as_str())
                    || block.source.to_lowercase().contains(token.as_str())
            });
        if is_dialogue && mentions_entity {
            boosted.push(idx);
        }
    }
    if let Some(sheet) = style_sheet
        && !sheet.pov_map.is_empty()
    {
        let mut previous_pattern: Option<String> = None;
        let mut blocks_since_switch = 0usize;
        for &idx in &nonempty {
            let rule =
                bookforge_core::style::active_pov_for_chapter(sheet, &blocks[idx].section_label);
            let pattern = rule.map(|r| r.chapter_pattern.clone());
            if pattern.is_some() && pattern != previous_pattern {
                blocks_since_switch = 0;
            }
            if pattern.is_some() && blocks_since_switch < 2 {
                boosted.push(idx);
                blocks_since_switch += 1;
            }
            previous_pattern = pattern;
        }
    }
    for idx in round_robin_by_section(blocks, boosted) {
        if selected.len() >= priority_cap {
            break;
        }
        if seen.insert(idx) {
            selected.push(idx);
        }
    }
    // Chunk boundaries (first/last 2 blocks per segment) + extreme length ratios,
    // stratified evenly across sections so early chapters never starve late chapters.
    let mut seg_positions: HashMap<&str, Vec<usize>> = HashMap::new();
    for &idx in &nonempty {
        seg_positions
            .entry(blocks[idx].segment_id.as_str())
            .or_default()
            .push(idx);
    }
    let mut boundary_or_ratio = Vec::new();
    for &idx in &nonempty {
        let is_boundary = seg_positions
            .get(blocks[idx].segment_id.as_str())
            .is_some_and(|list| {
                list.len() >= 4
                    && (list[..2].contains(&idx) || list[list.len() - 2..].contains(&idx))
            });
        if is_boundary || is_extreme_length_ratio(&blocks[idx].source, &blocks[idx].target) {
            boundary_or_ratio.push(idx);
        }
    }
    for idx in round_robin_by_section(blocks, boundary_or_ratio) {
        if selected.len() >= priority_cap {
            break;
        }
        if seen.insert(idx) {
            selected.push(idx);
        }
    }
    let risky: Vec<usize> = nonempty
        .iter()
        .copied()
        .filter(|&idx| is_risky_prose_for_decision(&blocks[idx].source, &blocks[idx].target))
        .collect();
    for idx in round_robin_by_section(blocks, risky) {
        if selected.len() >= priority_cap {
            break;
        }
        if seen.insert(idx) {
            selected.push(idx);
        }
    }
    let clean: Vec<_> = nonempty
        .iter()
        .copied()
        .filter(|idx| !seen.contains(idx) && !substantive_flagged.get(*idx).copied().unwrap_or(false))
        .collect();
    let remaining_slots = cap.saturating_sub(selected.len());
    let slots = if reserve > 0 {
        reserve.min(remaining_slots).min(clean.len())
    } else {
        clean.len().div_ceil(20).min(remaining_slots)
    };
    if slots > 0 {
        let covered_labels: HashSet<&str> = selected
            .iter()
            .map(|&idx| blocks[idx].section_label.as_str())
            .collect();
        let sampled = stratified_clean_sample(
            blocks,
            &clean,
            slots,
            style_sheet,
            &covered_labels,
        );
        for idx in sampled {
            if seen.insert(idx) {
                selected.push(idx);
            }
        }
    }
    if reserve > 0 && selected.len() < cap {
        for idx in round_robin_by_section(
            blocks,
            nonempty
                .iter()
                .copied()
                .filter(|idx| !seen.contains(idx))
                .collect(),
        ) {
            if selected.len() >= cap {
                break;
            }
            if seen.insert(idx) {
                selected.push(idx);
            }
        }
    }
    selected.sort_unstable();
    selected
}

fn stable_hash_u64(value: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn stratified_clean_sample(
    blocks: &[ReviewBlock],
    clean: &[usize],
    slots: usize,
    style_sheet: Option<&bookforge_core::style::StyleSheet>,
    covered_labels: &HashSet<&str>,
) -> Vec<usize> {
    if clean.is_empty() || slots == 0 {
        return Vec::new();
    }
    let mut by_stratum: std::collections::BTreeMap<(String, String), Vec<usize>> =
        std::collections::BTreeMap::new();
    for &idx in clean {
        let block = &blocks[idx];
        let pov = style_sheet
            .and_then(|sheet| {
                bookforge_core::style::active_pov_for_chapter(sheet, &block.section_label)
            })
            .map(|rule| rule.chapter_pattern.clone())
            .unwrap_or_default();
        by_stratum
            .entry((block.section_label.clone(), pov))
            .or_default()
            .push(idx);
    }
    let mut strata: Vec<((String, String), Vec<usize>)> = by_stratum.into_iter().collect();
    for (_, stratum) in &mut strata {
        stratum.sort_by_key(|idx| {
            stable_hash_u64(&format!(
                "{}:{}",
                blocks[*idx].segment_id, blocks[*idx].block_id
            ))
        });
    }
    strata.sort_by(|left, right| {
        let left_covered = covered_labels.contains(left.0 .0.as_str());
        let right_covered = covered_labels.contains(right.0 .0.as_str());
        left_covered
            .cmp(&right_covered)
            .then_with(|| stable_hash_u64(&left.0 .0).cmp(&stable_hash_u64(&right.0 .0)))
            .then_with(|| left.0 .1.cmp(&right.0 .1))
    });
    if slots < strata.len() {
        return strata
            .iter()
            .take(slots)
            .filter_map(|(_, stratum)| stratum.first().copied())
            .collect();
    }
    let total = clean.len() as f64;
    let quota = slots as f64;
    let mut assignment: Vec<usize> = vec![0; strata.len()];
    let mut assigned = 0usize;
    // First give every POV/chapter stratum one slot when the budget allows.
    for (i, (_, stratum)) in strata.iter().enumerate() {
        if assigned >= slots {
            break;
        }
        if !stratum.is_empty() && slots >= strata.len() {
            assignment[i] = 1;
            assigned += 1;
        }
    }
    // Distribute the rest proportionally (π = slots / pool), largest remainder.
    let mut remainders: Vec<(f64, usize)> = Vec::new();
    while assigned < slots {
        let mut progressed = false;
        for (i, (_, stratum)) in strata.iter().enumerate() {
            let ideal = quota * stratum.len() as f64 / total;
            let target = ideal.floor() as usize;
            if assignment[i] < stratum.len() && assignment[i] < target {
                assignment[i] += 1;
                assigned += 1;
                progressed = true;
                if assigned >= slots {
                    break;
                }
            }
        }
        if progressed {
            continue;
        }
        for (i, (_, stratum)) in strata.iter().enumerate() {
            let ideal = quota * stratum.len() as f64 / total;
            remainders.push((ideal - assignment[i] as f64, i));
            if stratum.is_empty() {
                remainders.pop();
            }
        }
        remainders.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.1.cmp(&right.1))
        });
        let mut added = false;
        for (_, i) in remainders.drain(..) {
            if assigned >= slots {
                break;
            }
            if assignment[i] < strata[i].1.len() {
                assignment[i] += 1;
                assigned += 1;
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut out = Vec::with_capacity(slots);
    for ((_, stratum), count) in strata.iter().zip(assignment) {
        out.extend(stratum.iter().copied().take(count));
    }
    out
}

fn parse_rhythm_score_from_snippet(snippet: &str) -> Option<f64> {
    let rest = snippet.split("score=Some(").nth(1)?;
    rest.split(')').next()?.trim().parse::<f64>().ok()
}

fn parse_spell_batch_corrections(raw: &str, allowed: &HashSet<String>) -> Vec<(String, String)> {
    let trimmed = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) else {
        return Vec::new();
    };
    if start >= end {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&trimmed[start..=end]) else {
        return Vec::new();
    };
    let Some(arr) = val.get("typos").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in arr {
        let Some(bad) = item.get("bad").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        let Some(fixed) = item.get("fixed").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        let bad_low = bad.to_lowercase();
        let fix_low = fixed.to_lowercase();
        if bad_low.is_empty()
            || fix_low.is_empty()
            || bad_low == fix_low
            || !allowed.contains(&bad_low)
            || !seen.insert(bad_low.clone())
        {
            continue;
        }
        if fixed.contains(char::is_whitespace)
            || !fixed
                .chars()
                .all(|c| ('\u{0400}'..='\u{052F}').contains(&c) || matches!(c, '-' | '‐' | '‑'))
        {
            continue;
        }
        let len_diff = bad_low.chars().count().abs_diff(fix_low.chars().count());
        if len_diff > 3 {
            continue;
        }
        out.push((bad_low, fixed.to_string()));
    }
    out
}

#[cfg(test)]
fn replace_whole_word_case_preserving(
    text: &str,
    target_lower: &str,
    replacement: &str,
) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut hits = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap();
        if ch.is_alphabetic() {
            let start = i;
            i += ch.len_utf8();
            while i < text.len() {
                let nc = text[i..].chars().next().unwrap();
                if nc.is_alphabetic() {
                    i += nc.len_utf8();
                } else {
                    break;
                }
            }
            let word = &text[start..i];
            if word.to_lowercase() == target_lower {
                hits += 1;
                if word.chars().next().is_some_and(char::is_uppercase) {
                    let mut chars = replacement.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                } else {
                    out.push_str(&replacement.to_lowercase());
                }
            } else {
                out.push_str(word);
            }
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, hits)
}

/// Guarded global spell-batch replacement: never touches capitalized tokens
/// (proper names/homonyms), protected Bible terms, or words that occur
/// capitalized elsewhere in the book (ambiguous case split).
fn replace_spell_word_guarded(
    text: &str,
    target_lower: &str,
    replacement: &str,
    protected: &HashSet<String>,
) -> (String, usize) {
    if target_lower.is_empty() || protected.contains(target_lower) {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut hits = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap();
        if ch.is_alphabetic() {
            let start = i;
            i += ch.len_utf8();
            while i < text.len() {
                let nc = text[i..].chars().next().unwrap();
                if nc.is_alphabetic() {
                    i += nc.len_utf8();
                } else {
                    break;
                }
            }
            let word = &text[start..i];
            if word.chars().next().is_some_and(char::is_uppercase) {
                out.push_str(word);
            } else if word.to_lowercase() == target_lower {
                hits += 1;
                out.push_str(&replacement.to_lowercase());
            } else {
                out.push_str(word);
            }
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, hits)
}

/// Lowercase tokens that appear capitalized (mid-word uppercase initial) in
/// any chapter: names or ambiguous homonyms that a global spell batch must not
/// rewrite without contextual confirmation.
fn capitalized_book_tokens(blocks: &[ReviewBlock]) -> HashSet<String> {
    let mut out = HashSet::new();
    for block in blocks {
        let text = &block.target;
        let mut chars = text.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            if !ch.is_alphabetic() {
                continue;
            }
            let start = idx;
            let mut end = idx + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = chars.peek() {
                if next_ch.is_alphabetic() {
                    end = next_idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            if ch.is_uppercase() {
                let word = text[start..end].to_lowercase();
                if !word.is_empty() {
                    out.insert(word);
                }
            }
        }
    }
    out
}

fn parse_max_patch_batches(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, MAX_PATCH_BATCHES_CAP))
        .unwrap_or(DEFAULT_MAX_PATCH_BATCHES)
}

fn resolve_max_patch_batches() -> usize {
    parse_max_patch_batches(std::env::var("BOOKFORGE_MAX_PATCH_BATCHES").ok().as_deref())
}

async fn save_editorial_findings_snapshot(
    store_path: &Path,
    job_id: &str,
    findings: &[ReviewFinding],
) -> Result<usize> {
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
    let save_store_path = store_path.to_path_buf();
    let save_job_id = job_id.to_string();
    run_blocking_review_io("findings save", move || -> Result<usize> {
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
    .await
}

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
    let mut priority = 0u8;
    for issue in &flagged.issues_summary {
        if HIGH_PRIORITY.iter().any(|code| issue.contains(code)) {
            priority = priority.max(2);
        }
        if issue.contains("STYLE-DEBT") || issue.contains("STYLE-06") {
            priority = priority.max(3);
        }
        // Добор D: long Latin leaks (`len >= 6`) get elevated DeepSeek priority.
        if issue.contains("SCRIPT-LATIN")
            && let Some((_, snippet)) = issue.rsplit_once(": ")
            && snippet
                .split(|c: char| !c.is_alphabetic())
                .any(|word| word.chars().count() >= 6 && word.is_ascii())
        {
            priority = priority.max(2);
        }
    }
    priority
}

fn should_rewrite_whole_block(total_sentences: usize, flagged_sentences: usize) -> bool {
    (total_sentences == 2 && flagged_sentences >= 2)
        || (total_sentences >= 3 && flagged_sentences * 2 >= total_sentences)
}

const SUBSTANTIVE_PREFIXES: &[&str] = &["EVENT-", "DRIFT-", "CALQUE-", "SYN-", "GLOSSARY-"];
const SUBSTANTIVE_CODES: &[&str] = &[
    "OMIT-SIZE-OUTLIER",
    "NUMBER-MISSING",
    "SCRIPT-MIXED",
    "SCRIPT-LATIN",
    "PROMPT-LEAK",
    "CHAT-ARTIFACT",
    "PAIR-GENDER-SLIP",
    "ADDRESSEE-GENDER-SLIP",
    "gender_slip",
    "semantic_mismatch",
];
const NOISE_STYLE_PREFIXES: &[&str] = &["TYPO-"];
const NOISE_STYLE_CODES: &[&str] = &[
    "SPELL-UNKNOWN",
    "RHYTHM-MONOTONOUS",
    "RU-ASPECT-HINT",
    "COGNATE-REPEAT",
    "TERM-CASE-DRIFT",
    "RU-COLLOCATION",
    "TRANSLATIONESE-RISK",
];

fn is_substantive_escalation_code(code: &str) -> bool {
    if NOISE_STYLE_PREFIXES.iter().any(|p| code.starts_with(p))
        || NOISE_STYLE_CODES.contains(&code)
    {
        return false;
    }
    SUBSTANTIVE_PREFIXES.iter().any(|p| code.starts_with(p))
        || SUBSTANTIVE_CODES.contains(&code)
}

fn issue_code(issue: &str) -> Option<&str> {
    let trimmed = issue.trim_start();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        return Some(&rest[..end]);
    }
    if trimmed.starts_with("Gender mismatch")
        || trimmed.starts_with("First-person gender mismatch")
    {
        return Some("gender_slip");
    }
    if trimmed.starts_with("semantic-judge:") {
        return Some("semantic_mismatch");
    }
    None
}

fn issue_snippet(issue: &str) -> &str {
    issue
        .rsplit_once(": ")
        .map(|(_, snippet)| snippet.trim())
        .unwrap_or("")
}

fn flagged_sentence_count(issues: &[String], target: &str, morph: &MorphEngine) -> usize {
    let sentences = morph.split_sentences_ru(target);
    if sentences.is_empty() {
        return 0;
    }
    let mut flagged: HashSet<usize> = HashSet::new();
    for issue in issues {
        let Some(code) = issue_code(issue) else {
            continue;
        };
        if !is_substantive_escalation_code(code) {
            continue;
        }
        let snippet = issue_snippet(issue);
        let matched = if snippet.is_empty() {
            None
        } else {
            let needle: String = snippet.chars().take(24).collect();
            sentences
                .iter()
                .position(|sentence| sentence.contains(&needle) || sentence.contains(snippet))
                .or_else(|| {
                    let word = snippet
                        .split_whitespace()
                        .find(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 4)?;
                    sentences.iter().position(|sentence| sentence.contains(word))
                })
        };
        let index = matched.unwrap_or_else(|| {
            (0..sentences.len())
                .find(|index| !flagged.contains(index))
                .unwrap_or(0)
        });
        flagged.insert(index);
    }
    flagged.len().min(sentences.len())
}

fn has_structural_escalation_code(issues: &[String]) -> bool {
    issues.iter().any(|issue| {
        issue_code(issue).is_some_and(|code| {
            matches!(code.split('-').next(), Some("SYN" | "EVENT" | "CALQUE"))
        })
    })
}

fn should_promote_escalated_to_helium(
    helium_len: usize,
    max_helium_batches: usize,
    already_helium: bool,
    has_structural_code: bool,
) -> bool {
    !already_helium && has_structural_code && helium_len < max_helium_batches
}

fn flagged_block_style_debt(flagged: &FlaggedBlock) -> usize {
    flagged
        .issues_summary
        .iter()
        .filter_map(|issue| {
            let rest = issue.split("debt=").nth(1)?;
            rest.split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse::<usize>()
                .ok()
        })
        .max()
        .unwrap_or(0)
}

/// Only escalate rejected fast-provider patches to Helium for severe/literary defects;
/// never burn scarce 20 RPD quota on routine `GLOSSARY-MISSING` or `SYN-CASE-GOV` warnings.
fn should_escalate_to_helium(flagged: &FlaggedBlock) -> bool {
    const ESCALATE_CODES: &[&str] = &[
        "SYN-CLAUSE-GAP",
        "SYN-HEAVY-TREE",
        "RU-TUVY-DRIFT",
        "semantic_mismatch",
        "SCRIPT-MIXED",
        "GLOSSARY-FORBIDDEN",
        "PROMPT-LEAK",
        "CHAT-ARTIFACT",
        "gender_slip",
        "NAME-BAD-DECLENSION",
        "DRIFT-NEG-DROP",
        "STAMP-",
        "GOV-01",
        "KANC-",
    ];
    flagged
        .issues_summary
        .iter()
        .any(|issue| ESCALATE_CODES.iter().any(|code| issue.contains(code)))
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
    let section_by_block: HashMap<String, (String, SectionRole)> = src_book
        .sections
        .iter()
        .flat_map(|s| {
            // T-A06: identical label to translation (`SegmentMetadata::section_label`).
            let label = bookforge_core::segment::SegmentMetadata {
                section_title: s.title.clone(),
                section_href: Some(s.href.clone()),
                ..Default::default()
            }
            .section_label();
            let role = classify_section_role(&s.href, None, s.title.as_deref());
            s.block_ids
                .iter()
                .map(move |bid| (bid.0.clone(), (label.clone(), role)))
        })
        .collect();
    let src_by_block: HashMap<String, String> = src_book
        .blocks
        .iter()
        .map(|b| (b.id.0.clone(), block_text(b)))
        .collect();
    let kind_by_block: HashMap<String, String> = src_book
        .blocks
        .iter()
        .map(|b| {
            (
                b.id.0.clone(),
                bookforge_core::segment::block_kind_label(b.kind).to_string(),
            )
        })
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
            let (section_label, section_role) = section_by_block
                .get(&block.block_id.0)
                .cloned()
                .unwrap_or_else(|| (String::new(), SectionRole::Body));
            let kind = kind_by_block
                .get(&block.block_id.0)
                .cloned()
                .unwrap_or_else(|| "paragraph".to_string());
            blocks.push(ReviewBlock {
                segment_id: segment.segment_id.clone(),
                block_id: block.block_id.0,
                section_label,
                section_role,
                kind,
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
    let mut semantic_attempts = 0usize;
    let mut semantic_inconclusive = 0usize;
    let mut stages = ReviewStageCounts::default();
    let mut patch_status: String;

    // Pass 1: Pure-Rust offline QA first (~20s, 0 API) so targeted `decision-2`
    // and the smart `PatchRoute` queues know every block's real signals upfront.
    let mut findings: Vec<ReviewFinding> = Vec::new();
    let mut applied_patches: Vec<AppliedBlockPatch> = Vec::new();
    let mut deepseek_queue: Vec<FlaggedBlock> = Vec::new();
    let mut helium_queue: Vec<FlaggedBlock> = Vec::new();
    let mut block_style_cards: Vec<String> = Vec::with_capacity(blocks.len());
    let mut block_issues: Vec<Vec<String>> = vec![Vec::new(); blocks.len()];
    let mut block_ds_flag: Vec<bool> = vec![false; blocks.len()];
    let mut block_he_flag: Vec<bool> = vec![false; blocks.len()];
    let mut block_low_rhythm: Vec<bool> = vec![false; blocks.len()];
    let mut substantive_flagged: Vec<bool> = vec![false; blocks.len()];
    let bible_char_tokens: HashSet<String> = bible
        .characters
        .iter()
        .flat_map(|(name, _)| name.split(|c: char| !c.is_alphanumeric()))
        .map(|tok| tok.to_lowercase())
        .filter(|tok| !tok.is_empty())
        .collect();
    let mut prep_dnt: Vec<String> = bible.do_not_translate.clone();
    prep_dnt.extend(bible.characters.iter().map(|(name, _)| name.clone()));
    let base_feature_options = RuFeatureOptions {
        tu_vy_pairs: &bible.tu_vy_pairs,
        do_not_translate: &prep_dnt,
        austere_register: false,
        allowed_register_tone: None,
        narrator_register: None,
        strict_echo_guard: false,
        allowed_refrains: &[],
        is_nonfiction: options.is_nonfiction,
    };
    let mut unknown_spell_words: Vec<String> = Vec::new();
    let mut unknown_spell_seen: HashSet<String> = HashSet::new();

    // W2-07: safe exact-nominative Latin name fixes before QA (oblique
    // forms like `Garveneerа` are left for `GLOSSARY-FORBIDDEN` below).
    if !bible.name_pairs.is_empty() {
        for (block_index, block) in blocks.iter_mut().enumerate() {
            let fixed = fix_latin_name_leaks(&block.target, &bible.name_pairs);
            if fixed == block.target {
                continue;
            }
            let segment_id = block.segment_id.clone();
            let block_id = block.block_id.clone();
            block.target = fixed.clone();
            block_issues[block_index]
                .push("[latin_name_fix] Latin name leak normalized to Cyrillic canon".to_string());
            findings.push(ReviewFinding {
                segment_id,
                block_id,
                kind: "latin_name_fix".to_string(),
                severity: "medium".to_string(),
                message: "Latin name leak normalized to Cyrillic canonical form".to_string(),
                snippet: fixed.chars().take(120).collect(),
                suggested_translation: Some(fixed.clone()),
                reviewer_model: "bookforge-ru-qa".to_string(),
            });
            applied_patches.push(AppliedBlockPatch {
                segment_id: block.segment_id.clone(),
                block_id: block.block_id.clone(),
                text: fixed,
            });
        }
    }

    let style_hints = !options.is_nonfiction
        && !bible
            .style_sheet
            .as_ref()
            .and_then(|s| s.genre)
            .is_some_and(|g| g.is_nonfiction());
    let (mut literary_notes, style_windows) =
        literary::analyze(&blocks, &bible, &morph, !style_hints);
    // Keep distributional signals outside all provider queues.
    findings.extend(literary::local_findings(&blocks, &style_windows));
    let edit_guard = bookforge_ru_qa::literary::guard::Guard {
        morph: &morph,
        terms: &bible.glossary,
        names: &bible.name_pairs,
    };
    let radar_hints: Vec<(String, String)> =
        bookforge_llm::idiom_radar::scan_radar_from_blocks(&src_book.blocks)
            .map(|report| {
                report
                    .hits
                    .into_iter()
                    .map(|hit| {
                        let hint = hit
                            .hint_ru
                            .unwrap_or_else(|| format!("natural Russian adaptation for '{}'", hit.term));
                        (hit.term.trim().to_lowercase(), hint)
                    })
                    .filter(|(term, _)| !term.is_empty())
                    .collect()
            })
            .unwrap_or_default();
    for (block_index, block) in blocks.iter().enumerate() {
        check_review_cancel(&options)?;
        let mut style_card = build_style_card_for_section(
            &bible,
            &block.source,
            &block.target,
            &block.section_label,
        );
        let note = &mut literary_notes[block_index];
        if let Some(speaker) = &note.speaker {
            let source = if note.inferred {
                "tentative, verify"
            } else {
                "attribution"
            };
            style_card.push_str(&format!("\nSpeaker ({source}): {speaker}"));
        }
        let clean = bookforge_core::marker::strip_marker_tokens(&block.source);
        let source_lower = clean.to_lowercase();
        let local = bookforge_ru_qa::idiom_sense::spectrum::best(
            &clean,
            bookforge_ru_qa::idiom_sense::EMBEDDED,
        );
        let matched = local
            .as_ref()
            .map(|d| (d.label, d.hint.as_str()))
            .or_else(|| {
                radar_hints.iter().find_map(|(term, hint)| {
                    (!term.is_empty()
                        && source_lower.contains(term.as_str())
                        && bookforge_ru_qa::idiom_sense::spectrum::policy(term).is_none())
                    .then_some((term.as_str(), hint.as_str()))
                })
            });
        if let Some((term, hint)) = matched
            && !bible.style_sheet.as_ref().is_some_and(|sheet| {
                bookforge_core::style::effective_wordplay_and_allusions(sheet, &block.section_label)
                    .iter()
                    .any(|card| card.source.eq_ignore_ascii_case(term))
            })
        {
            style_card.push_str(&format!("\nIdiom/allusion radar: [{term}] → {hint}"));
            findings.push(ReviewFinding {
                segment_id: block.segment_id.clone(),
                block_id: block.block_id.clone(),
                kind: "IDIOM-RADAR".to_string(),
                severity: "low".to_string(),
                message: format!("Idiom/allusion radar candidate [{term}] → {hint}"),
                snippet: term.to_owned(),
                suggested_translation: None,
                reviewer_model: "bookforge-ru-qa/idiom-radar".to_string(),
            });
        }
        block_style_cards.push(style_card);
        let style_sheet = bible.style_sheet.as_ref();
        let allowed_register_tone = style_sheet.and_then(|s| {
            bookforge_core::style::effective_allowed_register_tone(s, &block.section_label)
        });
        let narrator_register = style_sheet.and_then(|s| s.voice.narrator_register.as_deref());
        let strict_echo_guard = style_sheet.is_some_and(|s| {
            bookforge_core::style::effective_strict_echo_guard(s, &block.section_label)
        });
        let allowed_refrains: &[String] = style_sheet
            .map(|s| bookforge_core::style::effective_echo_exceptions(s, &block.section_label))
            .unwrap_or(&[]);
        let feature_options = RuFeatureOptions {
            austere_register: is_austere_chapter(&block.section_label, style_sheet),
            allowed_register_tone,
            narrator_register,
            strict_echo_guard,
            allowed_refrains,
            ..base_feature_options
        };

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
        let mut finding_codes: HashSet<String> = HashSet::new();
        for f in rep.findings {
            if f.code == bookforge_ru_qa::literary::naturalness::CODE {
                if block.section_role == SectionRole::Body && block.kind == "paragraph" {
                    findings.push(ReviewFinding {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        kind: f.code,
                        severity: "low".into(),
                        message: f.message,
                        snippet: f.snippet,
                        suggested_translation: None,
                        reviewer_model: "bookforge-ru-qa/naturalness-v2".into(),
                    });
                }
                continue;
            }
            finding_codes.insert(f.code.clone());
            if f.code.starts_with("EVENT-") || f.code == "MOTIF-REFRAIN" {
                substantive_flagged[block_index] = true;
            }
            let syntax_route = syntax_hint_route(&f.code, f.severity, options.automatic_review);
            if f.severity == Severity::Hint && syntax_route.is_none() {
                if f.code == bookforge_ru_qa::literary::translationese::CODE {
                    if style_hints
                        && block.section_role == SectionRole::Body
                        && block.kind == "paragraph"
                    {
                        findings.push(ReviewFinding {
                            segment_id: block.segment_id.clone(),
                            block_id: block.block_id.clone(),
                            kind: f.code,
                            severity: "low".into(),
                            message: f.message,
                            snippet: f.snippet,
                            suggested_translation: None,
                            reviewer_model: "bookforge-ru-qa/translationese-v1".into(),
                        });
                    }
                    continue;
                }
                continue;
            }
            if f.code == "SCRIPT-LATIN" && is_copyright_role(block.section_role) {
                continue;
            }
            if f.code == "SPELL-UNKNOWN" {
                if morph.matches_allowed_ru_word(&f.snippet, &bible_char_tokens) {
                    continue;
                }
                let word = f.snippet.trim().to_lowercase();
                if unknown_spell_words.len() < MAX_SPELL_BATCH_WORDS
                    && !word.is_empty()
                    && unknown_spell_seen.insert(word.clone())
                {
                    unknown_spell_words.push(word);
                }
            }
            if f.code == "RHYTHM-MONOTONOUS"
                && parse_rhythm_score_from_snippet(&f.snippet).is_some_and(|s| s < 0.40)
            {
                block_low_rhythm[block_index] = true;
            }
            let sev = match f.severity {
                Severity::Error => "high",
                Severity::Warning => "medium",
                Severity::Hint => "low",
            };
            match syntax_route
                .unwrap_or_else(|| route_finding_code(&f.code, f.severity, options.is_nonfiction))
            {
                PatchRoute::Helium => {
                    block_he_flag[block_index] = true;
                    substantive_flagged[block_index] = true;
                }
                PatchRoute::DeepSeek => {
                    block_ds_flag[block_index] = true;
                    substantive_flagged[block_index] = true;
                }
                PatchRoute::Ignore => {}
            }
            let suppress_block_issue =
                f.code == "OMIT-SIZE-OUTLIER" && finding_codes.contains("SYN-CLAUSE-GAP");
            if !matches!(syntax_route, Some(PatchRoute::Ignore)) && !suppress_block_issue {
                block_issues[block_index]
                    .push(format!("[{}] {}: {}", f.code, f.message, f.snippet));
            }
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
        // W2-05 / STYLE-04: structured tu/vy matrix drift + detached-register
        // colloquial guard. `STYLE-DEBT` arrives once from the library check
        // above (single source of truth, `BF-16`).
        let narrator_gender_value = style_sheet
            .and_then(|s| bookforge_core::style::effective_narrator_gender(s, &block.section_label))
            .or(bible.narrator_gender.as_deref());
        let pair_gender = style_sheet
            .and_then(|s| bookforge_core::style::effective_pair_gender(s, &block.section_label));
        let mut extra_findings = std::mem::take(&mut note.findings);
        if !extra_findings.is_empty() {
            substantive_flagged[block_index] = true;
        }
        if let Some(ng) = narrator_gender_value.or(pair_gender.map(|_| "f")) {
            extra_findings.extend(check_pair_and_addressee_gender_slips_with_morph(
                &block.target,
                ng,
                pair_gender,
                &morph,
            ));
        }
        if let Some(sheet) = style_sheet
            && !sheet.tu_vy_matrix.is_empty()
        {
            extra_findings.extend(check_tu_vy_matrix_drift(
                &block.target,
                &morph,
                &sheet.tu_vy_matrix,
            ));
        }
        if let Some(register) = narrator_register
            && is_austere_chapter(&block.section_label, style_sheet)
        {
            extra_findings.extend(check_register_colloquial(&block.target, Some(register)));
        }
        extra_findings.extend(check_latin_name_leaks(&block.target, &bible.name_pairs));
        let forbidden_words = style_sheet
            .map(|s| {
                bookforge_core::style::effective_forbidden_register_words(s, &block.section_label)
            })
            .unwrap_or(&[]);
        for word in forbidden_words {
            let trimmed = word.trim();
            if !trimmed.is_empty() && contains_word_case_insensitive(&block.target, trimmed) {
                extra_findings.push(RuQaFinding {
                    code: "REGISTER-FORBIDDEN".into(),
                    dimension: MqmDimension::Terminology,
                    severity: Severity::Warning,
                    message: format!(
                        "Forbidden register word '{trimmed}' for this POV/chapter (Book Bible/style sheet)"
                    ),
                    snippet: trimmed.to_string(),
                });
            }
        }
        extra_findings.retain(|f| finding_codes.insert(f.code.clone()));
        for f in extra_findings {
            let sev = match f.severity {
                Severity::Error => "high",
                Severity::Warning => "medium",
                Severity::Hint => "low",
            };
            match route_finding_code(&f.code, f.severity, options.is_nonfiction) {
                PatchRoute::Helium => {
                    block_he_flag[block_index] = true;
                    substantive_flagged[block_index] = true;
                }
                PatchRoute::DeepSeek => {
                    block_ds_flag[block_index] = true;
                    substantive_flagged[block_index] = true;
                }
                PatchRoute::Ignore => {}
            }
            block_issues[block_index].push(format!("[{}] {}: {}", f.code, f.message, f.snippet));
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
                block_ds_flag[block_index] = true;
                substantive_flagged[block_index] = true;
                block_issues[block_index].push(msg.clone());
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
        let mut block_gender_slips = 0usize;
        if let Some(narrator_gender) = bible
            .style_sheet
            .as_ref()
            .and_then(|s| bookforge_core::style::effective_narrator_gender(s, &block.section_label))
            .or(bible.narrator_gender.as_deref())
        {
            for s in
                check_first_person_gender_slips_with_morph(&block.target, narrator_gender, &morph)
            {
                let msg = format!(
                    "First-person gender mismatch (expected {}, verb '{}')",
                    s.expected_gender, s.verb
                );
                block_gender_slips += 1;
                block_ds_flag[block_index] = true;
                substantive_flagged[block_index] = true;
                block_issues[block_index].push(msg.clone());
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
        if block_gender_slips >= 3 {
            block_he_flag[block_index] = true;
        }
        for f in check_forbidden_variants(&block.target, &bible.forbidden_variants)
            .into_iter()
            .chain(check_indeclinable_female_surnames(
                &block.target,
                &bible.indeclinable_female_names,
            ))
            .chain(check_nonbinary_first_person_slips(&block.target, &morph))
        {
            let sev = match f.severity {
                Severity::Error => "high",
                Severity::Warning => "medium",
                Severity::Hint => "low",
            };
            block_ds_flag[block_index] = true;
            substantive_flagged[block_index] = true;
            block_issues[block_index].push(format!("[{}] {}: {}", f.code, f.message, f.snippet));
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
    }

    // BF-16: cross-block STYLE-ECHO window (three adjacent body blocks). The
    // library check handles paragraphs inside one block; this covers three
    // separate <p> blocks and honors Book Bible `echo_exceptions` refrains.
    let echo_candidates: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.section_role == SectionRole::Body && !b.target.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    let mut reported_echo: HashSet<(String, String)> = HashSet::new();
    for window in echo_candidates.windows(3) {
        let (a, b, c) = (window[0], window[1], window[2]);
        let style_sheet = bible.style_sheet.as_ref();
        let label = &blocks[c].section_label;
        let strict = style_sheet.is_some_and(|s| {
            bookforge_core::style::effective_strict_echo_guard(s, label)
        });
        let allowed = style_sheet
            .map(|s| bookforge_core::style::effective_echo_exceptions(s, label))
            .unwrap_or(&[]);
        let texts = [
            blocks[a].target.as_str(),
            blocks[b].target.as_str(),
            blocks[c].target.as_str(),
        ];
        for echo in bookforge_ru_qa::check_style_echo(&texts, Some(&morph), strict, allowed) {
            let word = echo
                .snippet
                .split('\'')
                .nth(1)
                .unwrap_or(echo.snippet.as_str())
                .to_lowercase();
            let normalized_word = word.replace('ё', "е");
            if blocks[a].section_label == *label
                && blocks[b].section_label == *label
                && bookforge_ru_qa::literary::motifs::mirrored_block_echo(
                    [
                        blocks[a].source.as_str(),
                        blocks[b].source.as_str(),
                        blocks[c].source.as_str(),
                    ],
                    texts,
                    allowed,
                    &normalized_word,
                    &morph,
                )
            {
                continue;
            }
            let exempt = allowed.iter().any(|allowed_word| {
                allowed_word.trim().to_lowercase().replace('ё', "е") == normalized_word
            }) || normalized_word.is_empty();
            if exempt || !reported_echo.insert((blocks[c].block_id.clone(), normalized_word)) {
                continue;
            }
            let message = format!("Echo across three neighboring blocks: {}", echo.snippet);
            block_issues[c].push(format!("[STYLE-ECHO] {message}"));
            findings.push(ReviewFinding {
                segment_id: blocks[c].segment_id.clone(),
                block_id: blocks[c].block_id.clone(),
                kind: "STYLE-ECHO".to_string(),
                severity: "low".to_string(),
                message,
                snippet: echo.snippet,
                suggested_translation: None,
                reviewer_model: "bookforge-ru-qa".to_string(),
            });
        }
    }

    // Book-level transliteration, numeric-ID format, and casing drift audit.
    let all_targets: Vec<&str> = blocks.iter().map(|b| b.target.as_str()).collect();
    for drift in check_book_term_drift(&all_targets, &bible.glossary) {
        let block = &blocks[drift.block_index];
        if route_finding_code(
            &drift.finding.code,
            drift.finding.severity,
            options.is_nonfiction,
        ) == PatchRoute::DeepSeek
        {
            block_ds_flag[drift.block_index] = true;
            substantive_flagged[drift.block_index] = true;
            block_issues[drift.block_index].push(format!(
                "[{}] {}: {}",
                drift.finding.code, drift.finding.message, drift.finding.snippet
            ));
        }
        findings.push(ReviewFinding {
            segment_id: block.segment_id.clone(),
            block_id: block.block_id.clone(),
            kind: drift.finding.code,
            severity: if drift.finding.severity == Severity::Error {
                "high"
            } else {
                "medium"
            }
            .to_string(),
            message: drift.finding.message,
            snippet: drift.finding.snippet,
            suggested_translation: None,
            reviewer_model: "bookforge-ru-qa/term-drift".to_string(),
        });
    }

    // Pass 2: Targeted (default) or full `gemini-decision-2` prefetch.
    let decision_concurrency = resolve_decision_concurrency();
    let decision_cap = resolve_decision_block_cap();
    let mut entity_names: Vec<String> = bible
        .characters
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    entity_names.extend(bible.name_pairs.iter().map(|(_, ru)| ru.clone()));
    let decision_indices = select_decision_indices_with_context(
        &blocks,
        &substantive_flagged,
        options.decision_scope,
        decision_cap,
        &entity_names,
        bible.style_sheet.as_ref(),
    );
    let mut decision_results: Vec<
        Option<
            std::result::Result<bookforge_llm::TranslationDecisionReport, bookforge_llm::LlmError>,
        >,
    > = (0..blocks.len()).map(|_| None).collect();
    if let Some(dc) = decision_client.as_ref() {
        let total = decision_indices.len();
        stages.decision.planned = total;
        let est_mins = (total as f64 / 83.0).ceil() as usize;
        if total > 0 {
            let scope_label = match options.decision_scope {
                DecisionScope::Targeted => "targeted",
                DecisionScope::Full => "full",
            };
            tracing::info!(
                target: "bookforge::ru_qa",
                job_id = %job_id,
                total,
                all_blocks = blocks.len(),
                scope = scope_label,
                concurrency = decision_concurrency,
                "gemini-decision-2 plan: {total}/{} blocks (scope={scope_label}, concurrency={decision_concurrency}, ETA ~{est_mins}m)",
                blocks.len()
            );
            if options.human_stdout {
                eprintln!(
                    "gemini-decision-2 plan: {total}/{} blocks (scope={scope_label}, concurrency={decision_concurrency}, ETA ~{est_mins}m)",
                    blocks.len()
                );
            }
        }
        let mut next = 0usize;
        let mut completed = 0usize;
        let mut set = tokio::task::JoinSet::new();
        let mut aborted_by_contract = false;
        while next < total || !set.is_empty() {
            check_review_cancel(&options)?;
            // Probe with 1 request before fanning out so HTTP 404 or schema
            // drift fails fast without wasting concurrent calls (and keeps F35
            // deterministic).
            let allowed_in_flight = if completed == 0 {
                1
            } else {
                decision_concurrency
            };
            while !aborted_by_contract && next < total && set.len() < allowed_in_flight {
                let block_index = decision_indices[next];
                next += 1;
                let judge_context =
                    build_judge_context(&glossary_block, &block_style_cards[block_index]);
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
            if completed.is_multiple_of(100) || completed == total {
                tracing::info!(
                    target: "bookforge::ru_qa",
                    job_id = %job_id,
                    done = completed,
                    total,
                    "gemini-decision-2 progress: {completed}/{total}"
                );
                if options.human_stdout && total >= 50 {
                    eprintln!("gemini-decision-2 progress: {completed}/{total}");
                }
            }
            if aborted_by_contract {
                break;
            }
        }
    }

    // Count decision outcomes before pass 3 consumes `decision_results`.
    {
        let mut executed = 0usize;
        let mut failed = 0usize;
        for res in &decision_results {
            match res {
                Some(Ok(_)) => executed += 1,
                Some(Err(_)) => failed += 1,
                None => {}
            }
        }
        stages.decision.executed = executed;
        stages.decision.failed = failed;
        stages.decision.skipped = stages
            .decision
            .planned
            .saturating_sub(executed + failed);
        if options.do_decision && decision_client.is_some() && stages.decision.planned == 0 {
            decision_status = "skipped (0 candidates)".to_string();
        } else if stages.decision.failed > 0 && stages.decision.executed == 0 {
            decision_status = format!("failed ({} decision calls failed)", stages.decision.failed);
        } else if stages.decision.failed > 0 {
            decision_status.push_str(&format!(" ({} failed)", stages.decision.failed));
        }
    }

    // Pass 3: Merge `decision-2` / fallback `semantic_judge` and route into queues.
    if decision_fallback.is_none() {
        decision_fallback = decision_results.iter().flatten().find_map(|result| {
            result
                .as_ref()
                .err()
                .and_then(decision_contract_fallback_reason)
        });
    }
    let targeted = options.automatic_review && options.decision_scope == DecisionScope::Targeted;
    let aborted = targeted
        && decision_results.iter().flatten().any(|result| {
            result
                .as_ref()
                .err()
                .and_then(decision_contract_fallback_reason)
                .is_some()
        });
    // STYLE-06: unified `wants_helium_idiom_review` predicate from
    // `gemini_decisions` (idiom >= 0.70, dry voice < 1.8 on >= 50 words),
    // plus standalone short ironic replies.
    let mut style06_candidates: Vec<(usize, Option<f64>, Option<f64>, usize)> = Vec::new();
    for (block_index, block) in blocks.iter().enumerate() {
        check_review_cancel(&options)?;
        let has_src_tgt = !block.source.trim().is_empty() && !block.target.trim().is_empty();
        let already_screened = matches!(decision_results[block_index], Some(Ok(_)));
        if let Some(res) = decision_results[block_index].take()
            && (decision_fallback.is_none() || targeted)
            && has_src_tgt
        {
            match res {
                Ok(drep) => {
                    let word_count = block.target.split_whitespace().count();
                    let literal = drep.literal_idiom_or_missed_allusion;
                    let voice = drep.voice_score;
                    if wants_style06_for_block(block, &drep) {
                        style06_candidates.push((block_index, literal, voice, word_count));
                    }
                    if drep.has_issue(options.min_risk, options.min_style) {
                        let summary = drep.summary();
                        block_issues[block_index].push(format!("gemini-decision-2: {summary}"));
                        let style_collapse = drep.style_score < 1.5
                            || voice.is_some_and(|value| value < 1.2)
                            || (block_low_rhythm[block_index] && drep.style_score < 1.8)
                            || ((drep.has_omission >= 0.70 || drep.has_hallucination >= 0.70)
                                && voice.is_some_and(|value| value < 2.0));
                        let risk_high = drep.has_omission >= 0.75
                            || drep.has_hallucination >= 0.75
                            || drep.gender_error >= 0.75
                            || drep.glossary_violation >= 0.75;
                        let sev = if style_collapse || risk_high {
                            if style_collapse {
                                block_he_flag[block_index] = true;
                            } else {
                                block_ds_flag[block_index] = true;
                            }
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
                }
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
            && (decision_client.is_none() || decision_fallback.is_some() || aborted)
            && (!targeted
                || (!already_screened && decision_indices.binary_search(&block_index).is_ok()));
        if run_semantic {
            check_review_cancel(&options)?;
            semantic_attempts += 1;
            stages.semantic_fallback.planned += 1;
            match judge_pair_semantic(semantic_provider, &morph, &block.source, &block.target).await
            {
                Ok(SemanticVerdict::No) => {
                    stages.semantic_fallback.executed += 1;
                    let message = "Count-guided semantic judge answered 'no'".to_string();
                    block_ds_flag[block_index] = true;
                    block_issues[block_index]
                        .push("semantic-judge: RU may omit or distort EN meaning".into());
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
                Ok(SemanticVerdict::Yes) => {
                    stages.semantic_fallback.executed += 1;
                }
                Ok(SemanticVerdict::Unknown) => {
                    stages.semantic_fallback.executed += 1;
                    semantic_inconclusive += 1;
                }
                Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                Err(err) => {
                    stages.semantic_fallback.failed += 1;
                    semantic_inconclusive += 1;
                    tracing::warn!(
                        job_id = %job_id,
                        error = %err,
                        "semantic_judge call failed"
                    );
                }
            }
        }
    }
    stages.semantic_fallback.skipped = stages
        .semantic_fallback
        .planned
        .saturating_sub(stages.semantic_fallback.executed + stages.semantic_fallback.failed);

    // STYLE-06 cap: only the top 15-20 driest/most literal blocks go to Helium
    // (still inside `max_helium_batches = 3`).
    style06_candidates.sort_by(|left, right| {
        right
            .1
            .unwrap_or(f64::NEG_INFINITY)
            .partial_cmp(&left.1.unwrap_or(f64::NEG_INFINITY))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                left.2
                    .unwrap_or(f64::INFINITY)
                    .partial_cmp(&right.2.unwrap_or(f64::INFINITY))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| right.3.cmp(&left.3))
    });
    let fmt_opt = |value: Option<f64>| {
        value
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "n/a".to_string())
    };
    for (block_index, literal, voice, word_count) in style06_candidates.into_iter().take(20) {
        block_he_flag[block_index] = true;
        substantive_flagged[block_index] = true;
        let literal_text = fmt_opt(literal);
        let voice_text = fmt_opt(voice);
        block_issues[block_index].push(format!(
            "[STYLE-06] literal_idiom={literal_text}, voice={voice_text}, words={word_count}"
        ));
        let block = &blocks[block_index];
        findings.push(ReviewFinding {
            segment_id: block.segment_id.clone(),
            block_id: block.block_id.clone(),
            kind: "STYLE-06".to_string(),
            severity: "high".to_string(),
            message: format!(
                "Literal idiom / dry literary voice candidate (idiom={literal_text}, voice={voice_text})"
            ),
            snippet: block.target.chars().take(120).collect(),
            suggested_translation: None,
            reviewer_model: DEFAULT_DECISION_MODEL.to_string(),
        });
    }

    let target_tokens = options
        .patch_batch_token_target
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_PATCH_BATCH_TARGET_TOKENS);
    let max_helium_batches = resolve_max_patch_batches();

    for (block_index, block) in blocks.iter().enumerate() {
        let has_src_tgt = !block.source.trim().is_empty() && !block.target.trim().is_empty();
        if options.do_patch && has_src_tgt {
            let total_sentences = morph.split_sentences_ru(&block.target).len();
            let flagged_sentences =
                flagged_sentence_count(&block_issues[block_index], &block.target, &morph);
            if should_rewrite_whole_block(total_sentences, flagged_sentences) {
                block_issues[block_index].insert(
                    0,
                    format!(
                        "[REWRITE-WHOLE-BLOCK] {flagged_sentences}/{total_sentences} предложений с содержательными дефектами — перепиши абзац целиком, устранив все пункты ниже и сохранив смысл, маркеры и стиль."
                    ),
                );
                let structural = has_structural_escalation_code(&block_issues[block_index]);
                if should_promote_escalated_to_helium(
                    helium_queue.len(),
                    max_helium_batches,
                    block_he_flag[block_index],
                    structural,
                ) {
                    block_he_flag[block_index] = true;
                } else if !block_he_flag[block_index] && !block_ds_flag[block_index] {
                    block_ds_flag[block_index] = true;
                }
            }
            if block_he_flag[block_index] {
                helium_queue.push(FlaggedBlock {
                    block_index,
                    issues_summary: std::mem::take(&mut block_issues[block_index]),
                    style_card: std::mem::take(&mut block_style_cards[block_index]),
                });
            } else if block_ds_flag[block_index] {
                deepseek_queue.push(FlaggedBlock {
                    block_index,
                    issues_summary: std::mem::take(&mut block_issues[block_index]),
                    style_card: std::mem::take(&mut block_style_cards[block_index]),
                });
            }
        }
    }

    // Checkpoint audit + decision-2 findings into SQLite BEFORE any LLM patching.
    let mut saved = save_editorial_findings_snapshot(&store_path, &job_id_owned, &findings).await?;

    if options.do_patch {
        let spell_count = if options.enable_spell_batch {
            unknown_spell_words.len()
        } else {
            0
        };
        tracing::info!(
            target: "bookforge::ru_qa",
            job_id = %job_id,
            spell_words = spell_count,
            deepseek_blocks = deepseek_queue.len(),
            helium_blocks = helium_queue.len(),
            helium_cap_batches = max_helium_batches,
            "patch router plan: spell_words={spell_count} | deepseek={} | helium={} (cap={max_helium_batches} batches)",
            deepseek_queue.len(),
            helium_queue.len()
        );
        if options.human_stdout {
            eprintln!(
                "patch router plan: spell_words={spell_count} | deepseek={} | helium={} (cap={max_helium_batches} batches)",
                deepseek_queue.len(),
                helium_queue.len()
            );
        }
    }

    // Pass 4A: 1-request dictionary spellcheck on unique `SPELL-UNKNOWN` words (fast provider).
    if options.do_patch && options.enable_spell_batch && !unknown_spell_words.is_empty() {
        stages.spell_batch.planned = 1;
        let word_list = unknown_spell_words.join(", ");
        let req = CompletionRequest {
            system: "Return strict JSON typo corrections only.".to_string(),
            user: format!(
                "Below are unique lowercase Russian words absent from OpenCorpora. \
                 Return ONLY genuine Russian spelling typos (like безсветной -> бессветной). \
                 Do NOT alter sci-fi neologisms, compound terms, slang, or proper names. \
                 Format: {{\"typos\":[{{\"bad\":\"...\",\"fixed\":\"...\"}}]}}. If none, return {{\"typos\":[]}}.\n\nWords: {word_list}"
            ),
            response_format: ResponseFormat::Json,
            temperature: 0.0,
            max_output_tokens: Some(2048),
            metadata: RequestMetadata {
                prompt_template: Some("spell_batch".to_string()),
                phase: Some(bookforge_llm::AttemptPhase::Qa),
                ..RequestMetadata::default()
            },
        };
        match semantic_provider.complete(req).await {
            Ok(resp) => {
                stages.spell_batch.executed = 1;
                let parsed = parse_spell_batch_corrections(&resp.content, &unknown_spell_seen);
                let mut protected: HashSet<String> = prep_dnt
                    .iter()
                    .map(|word| word.trim().to_lowercase())
                    .filter(|word| !word.is_empty())
                    .collect();
                for (source, target) in &bible.glossary {
                    protected.insert(source.trim().to_lowercase());
                    protected.insert(target.trim().to_lowercase());
                }
                for (source, target) in &bible.name_pairs {
                    protected.insert(source.trim().to_lowercase());
                    protected.insert(target.trim().to_lowercase());
                }
                let capitalized = capitalized_book_tokens(&blocks);
                let fixes: Vec<(String, String)> = parsed
                    .into_iter()
                    .filter(|(bad, _)| {
                        !protected.contains(bad) && !capitalized.contains(bad)
                    })
                    .collect();
                if !fixes.is_empty() {
                    let mut fixed_blocks = 0usize;
                    for block in &mut blocks {
                        let mut updated = block.target.clone();
                        let mut changed_notes = Vec::new();
                        for (bad, good) in &fixes {
                            let (next, hits) =
                                replace_spell_word_guarded(&updated, bad, good, &protected);
                            if hits > 0 {
                                updated = next;
                                changed_notes.push(format!("{bad}→{good}"));
                            }
                        }
                        if !changed_notes.is_empty() {
                            fixed_blocks += 1;
                            block.target = updated.clone();
                            findings.push(ReviewFinding {
                                segment_id: block.segment_id.clone(),
                                block_id: block.block_id.clone(),
                                kind: "spell_fix".to_string(),
                                severity: "medium".to_string(),
                                message: format!("Spell-batch fix: {}", changed_notes.join(", ")),
                                snippet: changed_notes.join(", "),
                                suggested_translation: Some(updated.clone()),
                                reviewer_model: "fast-spell-batch".to_string(),
                            });
                            applied_patches.push(AppliedBlockPatch {
                                segment_id: block.segment_id.clone(),
                                block_id: block.block_id.clone(),
                                text: updated,
                            });
                        }
                    }
                    tracing::info!(
                        target: "bookforge::ru_qa",
                        job_id = %job_id,
                        typos = fixes.len(),
                        fixed_blocks,
                        "spell_batch fixed {} typo(s) across {fixed_blocks} block(s)",
                        fixes.len()
                    );
                }
            }
            Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
            Err(err) => {
                stages.spell_batch.failed = 1;
                tracing::warn!(
                    job_id = %job_id,
                    error = %err,
                    "spell_batch skipped due to provider error"
                );
            }
        }
    } else if options.do_patch && options.enable_spell_batch {
        stages.spell_batch.skipped = 1;
    }

    let mut escalated_to_helium: Vec<FlaggedBlock> = Vec::new();
    let mut patch_queues: Vec<(&str, Vec<FlaggedBlock>, usize, bool)> = Vec::new();
    if options.do_patch && !deepseek_queue.is_empty() {
        patch_queues.push((
            "deepseek",
            deepseek_queue,
            DEFAULT_MAX_DEEPSEEK_BATCHES,
            true,
        ));
    }
    if options.do_patch {
        patch_queues.push(("helium", helium_queue, max_helium_batches, false));
    }

    for (queue_name, mut flagged, max_batches, is_fast_queue) in patch_queues {
        if !is_fast_queue && !escalated_to_helium.is_empty() {
            flagged.append(&mut escalated_to_helium);
        }
        if flagged.is_empty() {
            continue;
        }
        flagged.sort_by(|left, right| {
            flagged_block_priority(right)
                .cmp(&flagged_block_priority(left))
                .then_with(|| flagged_block_style_debt(right).cmp(&flagged_block_style_debt(left)))
        });
        let mut block_batches = pack_indices_by_tokens(flagged.len(), target_tokens, |index| {
            estimate_flagged_block_tokens(&blocks, &flagged[index])
        });
        let total_untrimmed = block_batches.len();
        if block_batches.len() > max_batches {
            tracing::info!(
                target: "bookforge::ru_qa",
                job_id = %job_id,
                queue = queue_name,
                flagged_blocks = flagged.len(),
                total_batches = total_untrimmed,
                capped_batches = max_batches,
                "patch_judge[{queue_name}] capping batches to respect budget"
            );
            block_batches.truncate(max_batches);
        }
        stages.patch_judge.skipped += total_untrimmed.saturating_sub(block_batches.len());
        let total_batches = block_batches.len();
        tracing::info!(
            target: "bookforge::ru_qa",
            job_id = %job_id,
            queue = queue_name,
            flagged_blocks = flagged.len(),
            total_batches,
            target_tokens,
            "patch_judge[{queue_name}] started: {total_batches} batch(es) from {} block(s)",
            flagged.len()
        );
        if options.human_stdout {
            eprintln!(
                "patch_judge[{queue_name}] started: {total_batches} batch(es) from {} block(s)",
                flagged.len()
            );
        }
        for (batch_idx, batch) in block_batches.into_iter().enumerate() {
            let batch_started = std::time::Instant::now();
            tracing::info!(
                target: "bookforge::ru_qa",
                job_id = %job_id,
                queue = queue_name,
                batch = batch_idx + 1,
                total_batches,
                blocks = batch.len(),
                "patch_judge[{queue_name}] batch {}/{total_batches} ({} blocks) started",
                batch_idx + 1,
                batch.len()
            );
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
                max_output_tokens: Some(if is_fast_queue {
                    (1024usize * batch.len()).clamp(1024, 8192) as u32
                } else {
                    // Leave room for Gemini Helium thinking tokens alongside JSON patches.
                    (1024usize * batch.len()).clamp(4096, 16384) as u32
                }),
                metadata: RequestMetadata {
                    prompt_template: Some("patch_propose".to_string()),
                    segment_id: segment_ids.first().cloned(),
                    segment_ids,
                    block_ids,
                    phase: Some(bookforge_llm::AttemptPhase::Qa),
                    ..RequestMetadata::default()
                },
            };
            let propose_res = if is_fast_queue {
                semantic_provider.complete(req).await
            } else {
                patch_provider.complete(req).await
            };
            stages.patch_judge.planned += 1;
            let response = match propose_res {
                Ok(response) => {
                    stages.patch_judge.executed += 1;
                    tracing::info!(
                        target: "bookforge::ru_qa",
                        job_id = %job_id,
                        queue = queue_name,
                        batch = batch_idx + 1,
                        total_batches,
                        elapsed_s = batch_started.elapsed().as_secs(),
                        "patch_judge[{queue_name}] batch {}/{total_batches} proposed in {}s",
                        batch_idx + 1,
                        batch_started.elapsed().as_secs()
                    );
                    response
                }
                Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                Err(err) => {
                    stages.patch_judge.failed += 1;
                    tracing::warn!(
                        job_id = %job_id,
                        queue = queue_name,
                        batch = batch_idx + 1,
                        total_batches,
                        elapsed_s = batch_started.elapsed().as_secs(),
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
                        stages.patch_judge.planned += 1;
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
                                stages.patch_judge.executed += 1;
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
                                stages.patch_judge.failed += 1;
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
                    let judge_res = if is_fast_queue {
                        semantic_provider.complete(req).await
                    } else {
                        patch_provider.complete(req).await
                    };
                    stages.patch_judge.planned += 1;
                    match judge_res {
                        Ok(response) => {
                            stages.patch_judge.executed += 1;
                            let parsed = bookforge_llm::parse_batched_judge_verdicts(
                                &response.content,
                                &judge_items,
                            );
                            verdicts.extend(parsed);
                        }
                        Err(err) if is_fatal_review_error(&err) => return Err(err.into()),
                        Err(err) => {
                            stages.patch_judge.failed += 1;
                            tracing::warn!(
                                job_id = %job_id,
                                queue = queue_name,
                                error = %err,
                                "batched patch judge failed"
                            );
                        }
                    }
                }
            }
            for (flagged_index, patches) in block_patches {
                let flagged_block = &flagged[flagged_index];
                let block = &blocks[flagged_block.block_index];
                let mut block_verdicts: HashMap<(String, String), bookforge_llm::JudgeVerdict> =
                    HashMap::new();
                let mut locally_held = false;
                for patch in &patches {
                    if let Some(verdict) = verdicts.get(&(
                        block.block_id.clone(),
                        patch.bad_ru.clone(),
                        patch.fixed_ru.clone(),
                    )) {
                        if let Some(reason) = literary::review_reason(
                            block,
                            &edit_guard,
                            patch,
                            verdict,
                            options.min_confidence,
                        ) {
                            locally_held = true;
                            findings.push(literary::held(block, reason));
                            continue;
                        }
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
                for outcome in applied.outcomes.iter().filter(|outcome| {
                    outcome.status == bookforge_llm::PatchStatus::Rejected
                }) {
                    let reason = outcome
                        .verdict
                        .as_ref()
                        .map(|verdict| verdict.reason.clone())
                        .unwrap_or_else(|| "rejected".to_string());
                    let message = format!("Patch rejected by structural validation: {reason}");
                    block_issues[flagged_block.block_index]
                        .push(format!("[PATCH-REJECTED] {message}"));
                    findings.push(ReviewFinding {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        kind: "patch_rejected".to_string(),
                        severity: "low".to_string(),
                        message,
                        snippet: outcome.patch.bad_ru.chars().take(80).collect(),
                        suggested_translation: None,
                        reviewer_model: reviewer_label.to_string(),
                    });
                }
                if applied.applied > 0
                    && let Some(reason) = bookforge_ru_qa::literary::utility::edit_violation(
                        &block.target,
                        &applied.text,
                    )
                    .or_else(|| edit_guard.regression(&block.source, &block.target, &applied.text))
                {
                    findings.push(literary::held(block, reason));
                    continue;
                }
                if applied.applied > 0 {
                    findings.push(ReviewFinding {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        kind: "patch_suggestion".to_string(),
                        severity: "medium".to_string(),
                        message: format!(
                            "Patch-judge[{queue_name}] applied {} verified surgical fix(es)",
                            applied.applied
                        ),
                        snippet: String::new(),
                        suggested_translation: Some(applied.text.clone()),
                        reviewer_model: if is_fast_queue {
                            "fast-deepseek-patch".to_string()
                        } else {
                            reviewer_label.to_string()
                        },
                    });
                    applied_patches.push(AppliedBlockPatch {
                        segment_id: block.segment_id.clone(),
                        block_id: block.block_id.clone(),
                        text: applied.text,
                    });
                } else if is_fast_queue
                    && !locally_held
                    && escalated_to_helium.len() < 12
                    && should_escalate_to_helium(flagged_block)
                {
                    escalated_to_helium.push(FlaggedBlock {
                        block_index: flagged_block.block_index,
                        issues_summary: flagged_block.issues_summary.clone(),
                        style_card: flagged_block.style_card.clone(),
                    });
                }
            }
        }
        if is_fast_queue && !escalated_to_helium.is_empty() {
            // Note: patch_queues is iterated sequentially; any rejected fast patch
            // is logged so operators can inspect escalation count.
            tracing::info!(
                target: "bookforge::ru_qa",
                job_id = %job_id,
                escalated = escalated_to_helium.len(),
                "deepseek queue finished with {} patch(es) rejected",
                escalated_to_helium.len()
            );
        }
        if !is_fast_queue && patch_provider.quota_fallback_used() {
            tracing::warn!(
                job_id = %job_id,
                "patch_judge provider quota exhausted; remaining batches used the draft provider"
            );
        }
    }
    let quota_fallback = options.do_patch && patch_provider.quota_fallback_used();
    patch_status = if !options.do_patch {
        "disabled".to_string()
    } else if stages.patch_judge.planned == 0 {
        "skipped (no patch candidates)".to_string()
    } else if stages.patch_judge.executed == 0 {
        format!(
            "failed ({} planned, {} failed)",
            stages.patch_judge.planned, stages.patch_judge.failed
        )
    } else {
        let mut status = if stages.patch_judge.failed > 0 {
            format!(
                "partial ({} of {} calls answered, {} failed)",
                stages.patch_judge.executed, stages.patch_judge.planned, stages.patch_judge.failed
            )
        } else {
            "ran".to_string()
        };
        if quota_fallback {
            status.push_str(" (fallback to draft provider after quota exhaustion)");
        }
        status
    };

    if !applied_patches.is_empty() || findings.iter().any(|f| f.kind == "patch_held") {
        saved = save_editorial_findings_snapshot(&store_path, &job_id_owned, &findings).await?;
    }
    if let Some(reason) = decision_fallback {
        decision_status = format!("fallback to semantic_judge ({reason})");
    }
    let semantic_status = if !options.do_semantic {
        "disabled".to_string()
    } else if targeted {
        format!(
            "targeted: {semantic_attempts} semantic calls, {semantic_inconclusive} inconclusive, {} failed, {} blocks selected",
            stages.semantic_fallback.failed,
            decision_indices.len()
        )
    } else if semantic_attempts > 0 || decision_client.is_none() {
        if stages.semantic_fallback.failed > 0 {
            format!(
                "ran ({} of {} semantic calls failed)",
                stages.semantic_fallback.failed, stages.semantic_fallback.planned
            )
        } else {
            "ran".to_string()
        }
    } else {
        "skipped (decision active)".to_string()
    };
    if options.automatic_review {
        let coverage = review_edit_coverage(&blocks, &applied_patches);
        patch_status.push_str(&format!("; {coverage}"));
    }
    let report = ReviewJobReport {
        blocks_audited: blocks.len(),
        findings_saved: saved,
        patches_applied: applied_patches.len(),
        decision_status,
        semantic_status,
        patch_status,
        rusyntax_on: ru_syntax.is_some(),
        stages,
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
    critic_provider_override: Option<&str>,
    critic_model_override: Option<&str>,
    decision_scope: DecisionScope,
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
        decision_scope,
        automatic_review: false,
        enable_spell_batch: true,
        is_nonfiction: false,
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
    let mut cfg = build_openai_config(
        prov_name,
        model_override.or(Some(&job.model)),
        same_provider.then_some(job.base_url.as_deref()).flatten(),
        same_provider
            .then_some(job.api_key_env.as_deref())
            .flatten(),
        ReasoningMode::Off,
    )?;
    cfg.timeout_seconds = cfg.timeout_seconds.min(90);
    let label = format!("{prov_name}/{}", cfg.model);
    let critic_requested = critic_provider_override.is_some() || critic_model_override.is_some();
    if critic_requested {
        let fast = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
            cfg,
            tokio_util::sync::CancellationToken::new(),
            gemini_proxy,
        )?;
        let critic_name = critic_provider_override.unwrap_or("gemini");
        let critic_same = critic_name == job.provider;
        let mut critic_cfg = build_openai_config(
            critic_name,
            critic_model_override,
            critic_same.then_some(job.base_url.as_deref()).flatten(),
            critic_same.then_some(job.api_key_env.as_deref()).flatten(),
            ReasoningMode::Off,
        )?;
        critic_cfg.timeout_seconds = critic_cfg.timeout_seconds.min(120);
        let critic_label = format!("{critic_name}/{}", critic_cfg.model);
        if gemini_key_pool && critic_name == "gemini" {
            let keys = discover_gemini_keys_from_env();
            if keys.is_empty() {
                anyhow::bail!("--gemini-key-pool set but no GEMINI_API_KEY* env vars found");
            }
            let manager = KeyManagerV106::new(keys.len(), gemini_free_tier_pool_config(keys.len()));
            let mut ps = Vec::with_capacity(keys.len());
            for k in &keys {
                ps.push(
                    OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                        critic_cfg.clone(),
                        tokio_util::sync::CancellationToken::new(),
                        gemini_proxy,
                    )?
                    .with_bearer_credential(Some(k.expose().to_string())),
                );
            }
            let pool = MultiKeyProvider::new_shared(critic_cfg.model.clone(), ps, manager.clone());
            let patch_chain = bookforge_llm::QuotaFallbackProvider::new(pool, fast.clone());
            let mut options = options;
            options.key_manager = Some(manager);
            run_review_job_with_providers(
                &store,
                job_id,
                &fast,
                &patch_chain,
                &critic_label,
                options,
            )
            .await?;
        } else {
            let critic = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
                critic_cfg,
                tokio_util::sync::CancellationToken::new(),
                gemini_proxy,
            )?;
            let patch_chain = bookforge_llm::QuotaFallbackProvider::new(critic, fast.clone());
            run_review_job_with_providers(
                &store,
                job_id,
                &fast,
                &patch_chain,
                &critic_label,
                options,
            )
            .await?;
        }
    } else if gemini_key_pool && prov_name == "gemini" {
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
fn anchor_tokens(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = BTreeSet::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i - start >= 1 {
                out.insert(chars[start..i].iter().collect::<String>());
            }
        } else if chars[i].is_ascii_alphabetic() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphabetic()
                    || (matches!(chars[i], '\'' | '’')
                        && i + 1 < chars.len()
                        && chars[i + 1].is_ascii_alphabetic()))
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_lowercase();
            if word.chars().count() >= 4 {
                out.insert(word);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn filtered_anchors_pair(
    src_texts: &[String],
    tgt_texts: &[String],
) -> (Vec<BTreeSet<String>>, Vec<BTreeSet<String>>) {
    let src_raw: Vec<BTreeSet<String>> = src_texts.iter().map(|text| anchor_tokens(text)).collect();
    let tgt_raw: Vec<BTreeSet<String>> = tgt_texts.iter().map(|text| anchor_tokens(text)).collect();
    let src_vocab: HashSet<&String> = src_raw.iter().flatten().collect();
    let tgt_vocab: HashSet<&String> = tgt_raw.iter().flatten().collect();
    let shared: HashSet<String> = src_vocab
        .intersection(&tgt_vocab)
        .map(|anchor| (*anchor).clone())
        .collect();
    let filter = |raw: Vec<BTreeSet<String>>| -> Vec<BTreeSet<String>> {
        raw.into_iter()
            .map(|set| {
                set.into_iter()
                    .filter(|anchor| shared.contains(anchor))
                    .collect()
            })
            .collect()
    };
    (filter(src_raw), filter(tgt_raw))
}

fn unique_anchor_index(anchors: &[BTreeSet<String>]) -> HashMap<String, usize> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for set in anchors {
        for anchor in set {
            *counts.entry(anchor.as_str()).or_default() += 1;
        }
    }
    let mut index = HashMap::new();
    for (block_idx, set) in anchors.iter().enumerate() {
        for anchor in set {
            if counts.get(anchor.as_str()) == Some(&1) {
                index.insert(anchor.clone(), block_idx);
            }
        }
    }
    index
}

/// Verify RG-01 layout honesty: derive `src_blocks`, `tgt_blocks`, `compared`,
/// `split_proven` (only when a full 1→2 DP alignment is proven via shared
/// numeric/name anchors) and `order_preserved` (only via anchor mapping).
fn analyze_text_coverage(src_texts: &[String], tgt_texts: &[String]) -> PassportCoverage {
    let mut coverage = PassportCoverage {
        src_blocks: src_texts.len(),
        tgt_blocks: tgt_texts.len(),
        compared: 0,
        split_proven: false,
        order_preserved: None,
    };
    if src_texts.is_empty() && tgt_texts.is_empty() {
        return coverage;
    }
    let (src_anchors, tgt_anchors) = filtered_anchors_pair(src_texts, tgt_texts);
    if src_texts.len() == tgt_texts.len() {
        coverage.compared = src_texts.len();
        let src_unique = unique_anchor_index(&src_anchors);
        let tgt_unique = unique_anchor_index(&tgt_anchors);
        let mut mapped: std::collections::BTreeMap<usize, usize> =
            std::collections::BTreeMap::new();
        let mut conflicts = false;
        for (anchor, &src_idx) in &src_unique {
            let Some(&tgt_idx) = tgt_unique.get(anchor) else {
                continue;
            };
            if let Some(existing) = mapped.insert(src_idx, tgt_idx)
                && existing != tgt_idx
            {
                conflicts = true;
            }
        }
        let pairs: Vec<(usize, usize)> = mapped.into_iter().collect();
        if pairs.len() >= 2 {
            let values: Vec<usize> = pairs.iter().map(|(_, target_idx)| *target_idx).collect();
            let inverted = values.windows(2).any(|pair| pair[0] > pair[1]);
            if inverted {
                coverage.order_preserved = Some(false);
            } else if !conflicts
                && pairs.len() == src_texts.len()
                && pairs
                    .iter()
                    .enumerate()
                    .all(|(expected, &(_, target_idx))| target_idx == expected)
            {
                coverage.order_preserved = Some(true);
            }
        }
        return coverage;
    }
    if tgt_texts.len() > src_texts.len() {
        let extra = tgt_texts.len() - src_texts.len();
        if extra <= 256 && !src_texts.is_empty() {
            let mut reachable = vec![vec![false; extra + 1]; src_texts.len() + 1];
            reachable[0][0] = true;
            for src_idx in 0..src_texts.len() {
                for d in 0..=extra {
                    if !reachable[src_idx][d] {
                        continue;
                    }
                    let tgt_idx = src_idx + d;
                    if tgt_idx >= tgt_texts.len() {
                        continue;
                    }
                    let src_set = &src_anchors[src_idx];
                    let tgt_set = &tgt_anchors[tgt_idx];
                    if !src_set.is_empty() && src_set == tgt_set {
                        reachable[src_idx + 1][d] = true;
                    }
                    if tgt_idx + 1 < tgt_texts.len() && d < extra {
                        let first = &tgt_anchors[tgt_idx];
                        let second = &tgt_anchors[tgt_idx + 1];
                        let union: BTreeSet<String> =
                            first.union(second).cloned().collect();
                        if !src_set.is_empty() && union == *src_set {
                            reachable[src_idx + 1][d + 1] = true;
                        }
                    }
                }
            }
            if reachable[src_texts.len()][extra] {
                coverage.split_proven = true;
                coverage.compared = src_texts.len();
                coverage.order_preserved = Some(true);
            }
        }
    }
    coverage
}

fn run_epub_audit(
    source: &Path,
    target: &Path,
    bible_path: Option<&Path>,
    ru_syntax_model: Option<&Path>,
    json_out: Option<&Path>,
    max_samples: usize,
    is_nonfiction: bool,
) -> Result<()> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let ru_syntax = load_ru_syntax(ru_syntax_model);
    let en_syntax = load_en_syntax(None);
    let src_book = bookforge_epub::read_book(source)
        .with_context(|| format!("reading {}", source.display()))?;
    let tgt_book = bookforge_epub::read_book(target)
        .with_context(|| format!("reading {}", target.display()))?;

    let mut literary_names = Vec::new();
    let (glossary, characters, narrator_gender) = if let Some(bp) = bible_path {
        let b = LegacyBible::load_json(bp).map_err(|e| anyhow::anyhow!(e))?;
        literary_names.extend(
            b.characters
                .iter()
                .filter(|c| !c.name_en.trim().is_empty() && !c.name_ru.trim().is_empty())
                .map(|c| (c.name_en.clone(), c.name_ru.clone())),
        );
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
    let src_texts: Vec<String> = src_book.blocks.iter().map(block_text).collect();
    let tgt_texts: Vec<String> = tgt_book.blocks.iter().map(block_text).collect();
    let coverage = analyze_text_coverage(&src_texts, &tgt_texts);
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
        let audit_feature_options = RuFeatureOptions {
            is_nonfiction,
            ..RuFeatureOptions::default()
        };
        let rep = audit_pair_with_syntax(
            &src,
            &tgt,
            gl_slice,
            &protected_latin,
            &morph,
            &audit_feature_options,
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

    let passport = build_passport_with_coverage(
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
        coverage,
    )?;

    println!(
        "RU QA Audit: {} -> {} (rusyntax={})",
        source.display(),
        target.display(),
        if ru_syntax.is_some() { "ON" } else { "OFF" }
    );
    println!(
        "  blocks: src={} tgt={} compared={} coverage={:.3} split_proven={} order={}",
        coverage.src_blocks,
        coverage.tgt_blocks,
        coverage.compared,
        coverage.coverage_ratio(),
        coverage.split_proven,
        match coverage.order_preserved {
            Some(true) => "preserved",
            Some(false) => "reordered",
            None => "unverified",
        }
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
        let mut report = serde_json::to_value(&passport)?;
        if aligned && coverage.order_preserved != Some(false) {
            let windows = literary::epub_windows(
                &src_book,
                &src_texts,
                &tgt_texts,
                &literary_names,
                is_nonfiction,
                &morph,
            );
            report["literary_windows"] = serde_json::to_value(windows)?;
        }
        let payload = serde_json::to_string_pretty(&report)?;
        fs::write(out_path, payload)?;
        println!("  passport saved to {}", out_path.display());
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct PassportReviewContext<'a> {
    pub report: Option<&'a ReviewJobReport>,
    pub review_failed: bool,
    pub ru_syntax_model: Option<&'a Path>,
}

/// D1 final pipeline step: write the AC-01..AC-09 acceptance passport bound to
/// the published EPUB without printing anything to stdout.
pub(crate) fn write_epub_passport(
    source: &Path,
    artifact: &Path,
    out_path: &Path,
    store: &JobStore,
    job: &bookforge_store::JobRecord,
    review: &PassportReviewContext<'_>,
) -> Result<bookforge_ru_qa::AcceptancePassport> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let src_book = bookforge_epub::read_book(source)
        .with_context(|| format!("reading {}", source.display()))?;
    let tgt_book = bookforge_epub::read_book(artifact)
        .with_context(|| format!("reading {}", artifact.display()))?;
    let bible = load_bible_context(store, job, None)?;
    let glossary = bible.glossary.clone();
    let protected_latin = build_protected_latin(&glossary);
    let src_texts: Vec<String> = src_book.blocks.iter().map(block_text).collect();
    let tgt_texts: Vec<String> = tgt_book.blocks.iter().map(block_text).collect();
    let coverage = analyze_text_coverage(&src_texts, &tgt_texts);
    let aligned = coverage.src_blocks == coverage.tgt_blocks;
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
        let rep = audit_pair(&src, &tgt, &glossary, &protected_latin, &morph);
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
    let ru_syntax_active = load_ru_syntax(review.ru_syntax_model).is_some();
    let decision_active = !review.review_failed
        && review
            .report
            .is_some_and(|report| report.stages.decision.executed > 0);
    let bible_active =
        !glossary.is_empty() || !bible.characters.is_empty() || bible.style_sheet.is_some();
    let passport = build_passport_with_coverage(
        source,
        artifact,
        tgt_book.blocks.len(),
        errors,
        warnings,
        glossary_expected,
        glossary_matched,
        PassportEvidence {
            decision_active,
            rusyntax_active: ru_syntax_active,
            bible_active,
        },
        coverage,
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
    use bookforge_store::{CreateJob, NewEntity, NewStyleSheet, SaveTranslation};
    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct ScriptedReviewProvider {
        requests: Arc<Mutex<Vec<CompletionRequest>>>,
        semantic: String,
        proposal: Option<String>,
        verdict: Option<String>,
        spell: Option<String>,
        fail_semantic: bool,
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
                spell: None,
                fail_semantic: false,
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

        fn with_spell(mut self, spell: &str) -> Self {
            self.spell = Some(spell.to_string());
            self
        }

        fn with_failing_semantic(mut self) -> Self {
            self.fail_semantic = true;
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
            if self.fail_semantic && system.contains("compare an English passage") {
                return Err(bookforge_llm::LlmError::Provider(
                    "semantic service down".to_string(),
                ));
            }
            let content = if system.contains("Return strict JSON typo corrections only") {
                self.spell.clone().unwrap_or_else(|| r#"{"typos":[]}"#.to_string())
            } else if system.contains("compare an English passage") {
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
            decision_scope: DecisionScope::Targeted,
            automatic_review: false,
            enable_spell_batch: true,
            is_nonfiction: false,
        }
    }

    fn findings(store: &JobStore, job_id: &str) -> Vec<bookforge_store::StoredQaFinding> {
        store
            .segment_qa_findings(job_id)
            .expect("findings readable")
    }

    #[tokio::test]
    async fn naturalness_saves_only_a_local_note_even_when_patching_is_enabled() {
        if load_ru_syntax(None).is_none() || load_en_syntax(None).is_none() {
            return;
        }
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["He made a decision."],
            &["Он взял решение."],
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.enable_spell_batch = false;
        let report =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        let saved = findings(&store, &fixture.job_id);
        let note = saved
            .iter()
            .find(|f| f.reviewer_model.as_deref() == Some("bookforge-ru-qa/naturalness-v2"))
            .expect("collocation hint");
        assert!(note.message.contains("принять решение"));
        assert!(note.suggested_translation.is_none());
        assert!(report.applied_patches.is_empty());
        assert!(provider.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn literary_window_saves_a_local_hint_without_proposals() {
        let en = "Wait now. Every morning the captain checked each door and carefully wrote down everything that had happened during his watch. ".repeat(6);
        let ru = "Постой же. Каждое утро капитан проверял все двери и старательно записывал всё, что происходило за время его ночного дежурства. ".repeat(6);
        let flat = "Каждое утро капитан внимательно проверял двери перед началом очередной вахты. Потом он подробно описывал в журнале события минувшей ночной смены. ".repeat(6);
        let mut translations = [ru.as_str(); 6];
        translations[5] = &flat;
        let (fixture, store) = setup_job("Russian", None, &[en.as_str(); 6], &translations);
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_patch = false;
        opts.do_semantic = false;
        opts.enable_spell_batch = false;
        let report =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        let saved = findings(&store, &fixture.job_id);
        let warning = saved
            .iter()
            .find(|f| f.kind == "editorial_ruqa_rhythm_flat")
            .expect("window-level rhythm finding");
        assert_eq!(warning.block_id.as_ref(), fixture.block_ids.last());
        assert!(warning.suggested_translation.is_none());
        assert!(report.applied_patches.is_empty());
        assert!(provider.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn literary_classifier_only_saves_advice() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["The inspectors found omissions in the records."],
            &[
                "В результате проведения проверки сотрудниками было осуществлено выявление нарушений порядка предоставления сведений о состоянии здания.",
            ],
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = false;
        let report =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        let saved = findings(&store, &fixture.job_id);
        let f = saved
            .iter()
            .find(|f| f.kind == "editorial_ruqa_translationese_risk")
            .unwrap();
        assert_eq!(f.severity, "warning");
        assert_eq!(
            f.reviewer_model.as_deref(),
            Some("bookforge-ru-qa/translationese-v1")
        );
        assert!(f.message.contains("Индекс"));
        assert_eq!(f.block_id.as_ref(), fixture.block_ids.first());
        assert!(f.suggested_translation.is_none());
        assert!(report.applied_patches.is_empty());
        assert!(provider.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn literary_review_persists_risks_without_rewriting() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("lit"),
            &[
                "Mark rescued Anna.",
                "He did not sign.",
                "He waited. He waited. He waited.",
                "‘I was ready,’ my brother said.",
            ],
            &[
                "Анна спасла Марка.",
                "Он подписал.",
                "Он ждал.",
                "— Я была готова, — сказал брат.",
            ],
        );
        add_book_entity(&store, "lit", "Mark", "Марк", EntityGender::Masculine);
        add_book_entity(&store, "lit", "Anna", "Анна", EntityGender::Feminine);
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = false;
        let result =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        assert!(result.applied_patches.is_empty());
        let saved = findings(&store, &fixture.job_id);
        for expected in [
            "event_roles",
            "event_polarity",
            "motif_refrain",
            "speaker_gender",
        ] {
            assert!(
                saved
                    .iter()
                    .any(|f| f.kind == format!("editorial_ruqa_{expected}")),
                "{expected}: {saved:?}"
            );
        }
    }

    #[test]
    fn literary_sampling_spreads_flagged_blocks_across_sections() {
        let blocks: Vec<_> = (0..5)
            .map(|i| ReviewBlock {
                segment_id: i.to_string(),
                block_id: i.to_string(),
                section_label: if i < 4 { "a".into() } else { "b".into() },
                section_role: SectionRole::Body,
                kind: "paragraph".into(),
                source: "Go.".into(),
                target: "Иди.".into(),
            })
            .collect();
        let selected = select_decision_indices(&blocks, &[true; 5], DecisionScope::Targeted, 2);
        assert_eq!(selected, [0, 4]);
        let selected = select_decision_indices(
            &blocks,
            &[true, false, false, false, false],
            DecisionScope::Targeted,
            2,
        );
        assert_eq!(selected, [0, 4]);
        assert!(
            select_decision_indices(&blocks, &[false; 5], DecisionScope::Targeted, 0).is_empty()
        );
    }

    #[tokio::test]
    async fn literary_guard_holds_modal_loss_after_positive_vote() {
        let (fixture, store) =
            setup_job("Russian", None, &["He must leave."], &["Он должен уйти."]);
        let provider = ScriptedReviewProvider::new("no")
            .with_proposal(r#"{"patches":[{"bad_ru":"должен","fixed_ru":"может","reason":"style","category":"style"}]}"#)
            .with_verdict(r#"{"approved":true,"confidence":0.99,"reason":"ok"}"#);
        let result =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", options())
                .await
                .unwrap();
        assert!(result.applied_patches.is_empty());
        assert!(findings(&store, &fixture.job_id)
            .iter().any(|f| f.kind=="editorial_ruqa_patch_held" && f.message.contains("модальности")));
    }

    #[tokio::test]
    async fn literary_guard_holds_loss_of_negation_even_with_approval() {
        let (fixture, store) =
            setup_job("Russian", None, &["He did not come."], &["Он не пришёл."]);
        let provider=ScriptedReviewProvider::new("no")
            .with_proposal(r#"{"patches":[{"bad_ru":"не пришёл","fixed_ru":"пришёл","reason":"style","category":"grammar"}]}"#)
            .with_verdict(r#"{"approved":true,"confidence":0.99,"reason":"ok"}"#);
        let result =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", options())
                .await
                .unwrap();
        assert!(result.applied_patches.is_empty());
        assert!(
            findings(&store, &fixture.job_id)
                .iter()
                .any(|f| f.kind == "editorial_ruqa_patch_held")
        );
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
    async fn draft_automatic_semantic_fallback_keeps_the_targeted_sample() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["It was winter."; 40],
            &["Стояла зима."; 40],
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.automatic_review = true;
        opts.do_decision = true;
        opts.do_patch = false;
        let result =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        assert_eq!(result.report.blocks_audited, 40);
        assert_eq!(provider.requests.lock().unwrap().len(), 2);
        assert!(result.report.semantic_status.contains("2 semantic calls"));
        assert!(result.report.patch_status.contains("0/40"));
    }

    #[test]
    fn draft_edit_rate_counts_each_paragraph_once() {
        let mut blocks: Vec<_> = (0..11)
            .map(|i| ReviewBlock {
                segment_id: "s".into(),
                block_id: i.to_string(),
                section_label: "scene".into(),
                section_role: SectionRole::Body,
                kind: "paragraph".into(),
                source: "He ran.".into(),
                target: "Он бежал.".into(),
            })
            .collect();
        blocks[10].kind = "heading".into();
        let patch = |id: &str| AppliedBlockPatch {
            segment_id: "s".into(),
            block_id: id.into(),
            text: "Он побежал.".into(),
        };
        assert_eq!(
            review_edit_coverage(&blocks, &[patch("0"), patch("0"), patch("10")]),
            "review edits: 1/10 body paragraphs (10.0%)"
        );
        assert!(review_edit_coverage(&blocks, &[patch("0"), patch("1")]).contains("above 10%"));
        assert!(review_edit_coverage(&[], &[]).contains("no paired"));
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
                None,
                None,
                DecisionScope::Targeted,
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
            use std::io::{BufRead, BufReader, Read, Write};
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
                            // Windows may propagate nonblocking mode from the polling listener.
                            stream.set_nonblocking(false).expect("blocking request");
                            stream
                                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                                .expect("request timeout");
                            // Closing a socket with unread POST data can cause a reset and retry.
                            let mut reader = BufReader::new(&stream);
                            let mut length = 0;
                            for header in reader.by_ref().lines() {
                                let header = header.expect("request header");
                                if header.is_empty() {
                                    break;
                                }
                                if let Some((key, value)) = header.split_once(':')
                                    && key.eq_ignore_ascii_case("content-length")
                                {
                                    length = value.trim().parse::<u64>().expect("request length");
                                }
                            }
                            let received =
                                std::io::copy(&mut reader.take(length), &mut std::io::sink())
                                    .expect("drain request");
                            assert_eq!(received, length);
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

    #[test]
    fn f35_decision_stub_waits_for_split_request() {
        use std::io::{Read, Write};
        use std::time::Duration;
        let stub = DecisionStub::start("200 OK", "{}");
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", stub.port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket.write_all(b"POST / HTTP/1.1\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        socket.write_all(b"Content-Length: 2\r\n\r\n{").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(stub.hits(), 0);
        socket.write_all(b"}").unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(stub.hits(), 1);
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
    async fn n8_06_clause_gap_block_routes_to_helium_and_gender_slip_to_deepseek() {
        if load_ru_syntax(None).is_none() || load_en_syntax(None).is_none() {
            return;
        }
        let paragraphs = [
            "Vashti met the alien.",
            "The man who came here told us that the ship had arrived, and then he left.",
        ];
        let translations = ["Вашти сказал да.", "Мужчина сказал о корабле."];
        let (fixture, store) = setup_job("Russian", Some("book-n8-06"), &paragraphs, &translations);
        add_book_entity(
            &store,
            "book-n8-06",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        add_book_glossary(&store, "book-n8-06", "alien", "чужой");
        let fast = BatchedPatchProvider::new(fixture.block_ids.clone());
        let critic = BatchedPatchProvider::new(fixture.block_ids.clone());
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        opts.enable_spell_batch = false;
        opts.patch_batch_token_target = Some(1);
        run_review_job_with_providers(&store, &fixture.job_id, &fast, &critic, "helium/test", opts)
            .await
            .expect("review stage succeeds");

        let fast_propose: Vec<_> = fast
            .requests
            .lock()
            .expect("fast requests")
            .iter()
            .filter(|r| r.system.contains("Return strict JSON patches only"))
            .cloned()
            .collect();
        let critic_propose: Vec<_> = critic
            .requests
            .lock()
            .expect("critic requests")
            .iter()
            .filter(|r| r.system.contains("Return strict JSON patches only"))
            .cloned()
            .collect();
        assert_eq!(
            fast_propose.len(),
            1,
            "gender_slip must go to fast/DeepSeek"
        );
        assert!(fast_propose[0].user.contains("Вашти сказал да."));
        assert_eq!(
            critic_propose.len(),
            1,
            "SYN-CLAUSE-GAP must go to critic/Helium"
        );
        assert!(critic_propose[0].user.contains("Мужчина сказал о корабле."));
        assert!(critic_propose[0].user.contains("SYN-CLAUSE-GAP"));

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

    #[test]
    fn max_patch_batches_env_defaults_and_clamps() {
        assert_eq!(parse_max_patch_batches(None), 3);
        assert_eq!(parse_max_patch_batches(Some("")), 3);
        assert_eq!(parse_max_patch_batches(Some("bad")), 3);
        assert_eq!(parse_max_patch_batches(Some("0")), 1);
        assert_eq!(parse_max_patch_batches(Some("5")), 5);
        assert_eq!(parse_max_patch_batches(Some("999")), 50);
    }

    #[tokio::test]
    async fn warning_only_glossary_finding_does_not_spend_helium_patch_call() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-warn-only"),
            &["Vashti met the alien."],
            &["Вашти встретила его."],
        );
        add_book_glossary(&store, "book-warn-only", "alien", "чужой");
        let fast = BatchedPatchProvider::new(fixture.block_ids.clone());
        let critic = BatchedPatchProvider::new(fixture.block_ids.clone());
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        opts.enable_spell_batch = false;
        run_review_job_with_providers(&store, &fixture.job_id, &fast, &critic, "helium/test", opts)
            .await
            .expect("review stage succeeds");

        let critic_requests = critic.requests.lock().expect("critic mutex").clone();
        assert!(
            critic_requests.is_empty(),
            "GLOSSARY-MISSING must never invoke critic/Helium: {critic_requests:?}"
        );
        let fast_requests = fast.requests.lock().expect("fast mutex").clone();
        assert!(
            fast_requests
                .iter()
                .any(|r| r.system.contains("Return strict JSON patches only")),
            "GLOSSARY-MISSING must route to fast/DeepSeek"
        );
        let saved = findings(&store, &fixture.job_id);
        assert!(
            saved.iter().any(|f| f.kind.contains("glossary")),
            "warning finding must still be persisted in SQLite"
        );
    }

    #[test]
    fn calibrated_syntax_routing_preserves_manual_review_and_strong_signals() {
        for code in ["SYN-CLAUSE-GAP", "SYN-HEAVY-TREE"] {
            assert_eq!(syntax_hint_route(code, Severity::Warning, true), None);
            assert_eq!(
                syntax_hint_route(code, Severity::Hint, false),
                Some(PatchRoute::Helium)
            );
        }
        assert_eq!(
            syntax_hint_route("SYN-CLAUSE-GAP", Severity::Hint, true),
            Some(PatchRoute::DeepSeek)
        );
        assert_eq!(
            syntax_hint_route("SYN-HEAVY-TREE", Severity::Hint, true),
            Some(PatchRoute::Ignore)
        );
        assert_eq!(
            syntax_hint_route("STYLE-CRUTCH", Severity::Hint, true),
            None
        );
    }

    #[test]
    fn cal05_omit_size_outlier_hint_routes_to_deepseek() {
        for automatic in [true, false] {
            assert_eq!(
                syntax_hint_route("OMIT-SIZE-OUTLIER", Severity::Hint, automatic),
                Some(PatchRoute::DeepSeek),
                "automatic={automatic}"
            );
        }
        assert_eq!(
            syntax_hint_route("OMIT-SIZE-OUTLIER", Severity::Warning, true),
            None
        );
        assert_eq!(
            route_finding_code("OMIT-SIZE-OUTLIER", Severity::Hint, false),
            PatchRoute::DeepSeek
        );
        assert!(bookforge_ru_qa::syntax_parity::omit_size_outlier(
            "He walked into the room. He sat down by the window.",
            "Он вошёл."
        ));
        assert!(!bookforge_ru_qa::syntax_parity::omit_size_outlier(
            "He walked into the room.",
            "Он вошёл в комнату."
        ));
        assert!(!bookforge_ru_qa::syntax_parity::omit_size_outlier(
            "He walked into the room and sat down by the window. She watched him silently from the doorway.",
            "Он вошёл в комнату и сел у окна. Она молча наблюдала за ним от двери."
        ));
    }

    #[test]
    fn esc01_paragraph_escalation_matrix_and_cap_guard() {
        for (total, flagged, expected) in [
            (0, 0, false),
            (1, 1, false),
            (2, 1, false),
            (2, 2, true),
            (3, 1, false),
            (3, 2, true),
            (4, 1, false),
            (4, 2, true),
            (5, 2, false),
            (5, 3, true),
        ] {
            assert_eq!(
                should_rewrite_whole_block(total, flagged),
                expected,
                "total={total} flagged={flagged}"
            );
        }
        for code in [
            "EVENT-POLARITY",
            "DRIFT-NEG-DROP",
            "CALQUE-ABSTRACT",
            "SYN-CASE-GOV",
            "GLOSSARY-MISSING",
            "OMIT-SIZE-OUTLIER",
            "NUMBER-MISSING",
            "SCRIPT-MIXED",
            "SCRIPT-LATIN",
            "PROMPT-LEAK",
            "CHAT-ARTIFACT",
            "PAIR-GENDER-SLIP",
            "ADDRESSEE-GENDER-SLIP",
            "gender_slip",
            "semantic_mismatch",
        ] {
            assert!(is_substantive_escalation_code(code), "{code}");
        }
        for code in [
            "SPELL-UNKNOWN",
            "RHYTHM-MONOTONOUS",
            "RU-ASPECT-HINT",
            "COGNATE-REPEAT",
            "TERM-CASE-DRIFT",
            "RU-COLLOCATION",
            "TRANSLATIONESE-RISK",
            "TYPO-01",
            "TYPO-02",
        ] {
            assert!(!is_substantive_escalation_code(code), "{code}");
        }
        let morph = MorphEngine::bundled().expect("morph");
        let target = "Он пришёл домой. Он ушёл в сад. Он остался там.";
        let issues = vec![
            "[SYN-CASE-GOV] Agreement mismatch: Он пришёл домой.".to_string(),
            "[SPELL-UNKNOWN] Lowercase word: ушёл".to_string(),
            "[RHYTHM-MONOTONOUS] Monotonous rhythm: x".to_string(),
            "[EVENT-POLARITY] Check negation: Он ушёл в сад.".to_string(),
            "Gender mismatch for Вашти (expected female, verb 'сказал')".to_string(),
        ];
        let flagged = flagged_sentence_count(&issues, target, &morph);
        assert_eq!(flagged, 3, "only substantive issues map to sentences");
        assert!(should_rewrite_whole_block(3, flagged));
        let noise_only = vec![
            "[SPELL-UNKNOWN] Lowercase word: ушёл".to_string(),
            "[RHYTHM-MONOTONOUS] Monotonous rhythm: x".to_string(),
            "[TYPO-01] typography".to_string(),
            "[RU-ASPECT-HINT] aspect".to_string(),
            "[COGNATE-REPEAT] repeat".to_string(),
        ];
        assert_eq!(flagged_sentence_count(&noise_only, target, &morph), 0);
        assert!(has_structural_escalation_code(&issues));
        let non_structural = vec!["[DRIFT-NEG-DROP] EN sentence 1".to_string()];
        assert!(!has_structural_escalation_code(&non_structural));
        // Cap guard: promotions never push helium_queue past max_helium_batches.
        let max_helium_batches = 3;
        let mut helium_queue_len = 0usize;
        for _ in 0..10 {
            if should_promote_escalated_to_helium(
                helium_queue_len,
                max_helium_batches,
                false,
                true,
            ) {
                helium_queue_len += 1;
            }
        }
        assert_eq!(helium_queue_len, max_helium_batches);
        assert!(!should_promote_escalated_to_helium(0, 3, true, true));
        assert!(!should_promote_escalated_to_helium(0, 3, false, false));
    }

    #[test]
    fn patch_route_separates_deepseek_helium_and_ignore() {
        assert_eq!(
            route_finding_code("RHYTHM-MONOTONOUS", Severity::Warning, false),
            PatchRoute::Ignore
        );
        assert_eq!(
            route_finding_code("SPELL-UNKNOWN", Severity::Warning, false),
            PatchRoute::Ignore
        );
        assert_eq!(
            route_finding_code("RU-ASPECT-HINT", Severity::Hint, false),
            PatchRoute::Ignore
        );
        assert_eq!(
            route_finding_code("SYN-CASE-GOV", Severity::Warning, false),
            PatchRoute::DeepSeek
        );
        assert_eq!(
            route_finding_code("gender_slip", Severity::Error, false),
            PatchRoute::DeepSeek
        );
        assert_eq!(
            route_finding_code("GLOSSARY-MISSING", Severity::Warning, false),
            PatchRoute::DeepSeek
        );
        assert_eq!(
            route_finding_code("SYN-CLAUSE-GAP", Severity::Warning, false),
            PatchRoute::Helium
        );
        assert_eq!(
            route_finding_code("SYN-HEAVY-TREE", Severity::Warning, false),
            PatchRoute::Helium
        );
        assert_eq!(
            route_finding_code("KANC-01", Severity::Error, false),
            PatchRoute::Helium
        );
        assert_eq!(
            route_finding_code("KANC-01", Severity::Error, true),
            PatchRoute::Ignore
        );
        assert_eq!(
            route_finding_code("STYLE-DEBT", Severity::Warning, false),
            PatchRoute::Helium
        );
        assert_eq!(
            route_finding_code("REGISTER-CLASH", Severity::Warning, false),
            PatchRoute::DeepSeek
        );
        assert!(is_style_debt_hint_code("COGNATE-REPEAT"));
        assert!(is_style_debt_hint_code("POSSESSIVE-BLOAT"));
        assert!(is_style_debt_hint_code("KANC-03"));
        assert!(!is_austere_chapter("Chapter 2", None));
        let mut pov_sheet = bookforge_core::style::built_in_style_for_target("Russian")
            .expect("built-in RU style sheet");
        pov_sheet.pov_map = vec![
            bookforge_core::style::PovRule {
                chapter_pattern: "Chronicle|Interlude".into(),
                narrator: Some("Collective mind".into()),
                notes: Some("allowed_register_tone=austere_alien; отстранённый голос".into()),
                ..Default::default()
            },
            bookforge_core::style::PovRule {
                chapter_pattern: "Diary".into(),
                narrator: Some("First-person lead".into()),
                notes: Some("allowed_register_tone=colloquial_ironic".into()),
                ..Default::default()
            },
        ];
        assert!(is_austere_chapter("2.4 Chronicle", Some(&pov_sheet)));
        assert!(is_austere_chapter("1.6 Interlude", Some(&pov_sheet)));
        assert!(!is_austere_chapter("1.2 Diary", Some(&pov_sheet)));
        assert!(!is_austere_chapter("3.1 Epilogue", Some(&pov_sheet)));
    }

    #[test]
    fn spell_batch_parser_and_case_preserving_replace() {
        let mut allowed = HashSet::new();
        allowed.insert("безсветной".to_string());
        allowed.insert("экзогеолог".to_string());
        let raw = r#"{"typos":[{"bad":"безсветной","fixed":"бессветной"},{"bad":"чужоеслово","fixed":"другоеслово"},{"bad":"экзогеолог","fixed":"экзогеолог"}]}"#;
        let fixes = parse_spell_batch_corrections(raw, &allowed);
        assert_eq!(
            fixes,
            vec![("безсветной".to_string(), "бессветной".to_string())]
        );
        let (out, hits) = replace_whole_word_case_preserving(
            "Безсветной была та безсветной бездна.",
            "безсветной",
            "бессветной",
        );
        assert_eq!(hits, 2);
        assert_eq!(out, "Бессветной была та бессветной бездна.");
    }

    #[test]
    fn targeted_decision_indices_prioritize_risky_and_sample_clean() {
        let blocks: Vec<ReviewBlock> = (0..60)
            .map(|i| ReviewBlock {
                segment_id: format!("s{i}"),
                block_id: format!("b{i}"),
                section_label: "1.1 LIGHT".into(),
                section_role: SectionRole::Body,
                kind: "paragraph".into(),
                source: "Plain sentence.".into(),
                target: if i == 5 {
                    "— Привет! — сказала она.".into()
                } else {
                    "Обычное предложение.".into()
                },
            })
            .collect();
        let mut flagged = vec![false; 60];
        flagged[17] = true;
        let targeted = select_decision_indices(&blocks, &flagged, DecisionScope::Targeted, 400);
        assert!(targeted.contains(&17), "flagged block must be included");
        assert!(targeted.contains(&5), "dialogue block must be included");
        assert!(
            targeted.len() < 15,
            "targeted scope must skip most clean blocks: {}",
            targeted.len()
        );
        let full = select_decision_indices(&blocks, &flagged, DecisionScope::Full, 400);
        assert_eq!(full.len(), 60);
    }

    #[test]
    fn w2_style_card_injects_active_pov_voice_and_anti_repeat() {
        let mut sheet = bookforge_core::style::built_in_style_for_target("Russian")
            .expect("built-in RU style sheet");
        sheet.pov_map = vec![bookforge_core::style::PovRule {
            chapter_pattern: "LIGHT".into(),
            narrator: Some("Джуна".into()),
            narrator_gender: Some("f".into()),
            address_to_reader: Some("ты".into()),
            allowed_register_tone: Some("austere_alien".into()),
            rhythm_target: Some("короткие рубленые фразы".into()),
            forbidden_register_words: vec!["короче".into(), "вообще-то".into()],
            strict_echo_guard: Some(true),
            echo_exceptions: vec!["Пелена".into()],
            wordplay_and_allusions: vec![bookforge_core::style::WordplayAllusion {
                source: "cut corners".into(),
                kind: Some("idiom".into()),
                ru_guidance: Some("срезать углы".into()),
            }],
            ..Default::default()
        }];
        let ctx = BibleContext {
            style_sheet: Some(sheet),
            ..Default::default()
        };
        let card = build_style_card_for_section(&ctx, "src", "tgt", "1.2 LIGHT");
        assert!(card.contains("[ACTIVE POV: chapter=\"1.2 LIGHT\""));
        assert!(card.contains("gender=\"f\""));
        assert!(card.contains("— Готова."));
        assert!(card.contains("[VOICE:"));
        assert!(card.contains("ТОН=austere_alien"));
        assert!(card.contains("РИТМ=короткие рубленые фразы"));
        assert!(card.contains("ЗАПРЕЩЕНО=короче, вообще-то"));
        assert!(card.contains("рефрены сохраняй: Пелена"));
        assert!(card.contains("[cut corners (idiom)] → срезать углы"));
        assert!(card.contains("АНТИ-ПОВТОР"));
    }

    #[test]
    fn w2_dobor_d_boosts_entity_dialogue_and_pov_boundaries() {
        let mut sheet = bookforge_core::style::built_in_style_for_target("Russian")
            .expect("built-in RU style sheet");
        sheet.pov_map = vec![
            bookforge_core::style::PovRule {
                chapter_pattern: "LIGHT".into(),
                narrator: Some("N".into()),
                ..Default::default()
            },
            bookforge_core::style::PovRule {
                chapter_pattern: "DARKNESS".into(),
                narrator: Some("D".into()),
                ..Default::default()
            },
        ];
        let blocks: Vec<ReviewBlock> = (0..12)
            .map(|i| ReviewBlock {
                segment_id: format!("s{i}"),
                block_id: format!("b{i}"),
                section_label: if i < 7 {
                    "1.1 LIGHT".into()
                } else {
                    "2.1 DARKNESS".into()
                },
                section_role: SectionRole::Body,
                kind: "paragraph".into(),
                source: "Plain sentence.".into(),
                target: if i == 4 {
                    "— Арвен, иди сюда.".into()
                } else {
                    "Обычное предложение.".into()
                },
            })
            .collect();
        let flagged = vec![false; 12];
        let selected = select_decision_indices_with_context(
            &blocks,
            &flagged,
            DecisionScope::Targeted,
            12,
            &["Арвен".to_string()],
            Some(&sheet),
        );
        assert!(selected.contains(&4), "entity dialogue must be boosted");
        assert!(
            selected.contains(&7) && selected.contains(&8),
            "first two blocks after POV switch must be boosted: {selected:?}"
        );
    }

    #[test]
    fn w2_06_auto_indeclinable_female_names_and_route_codes() {
        assert!(is_indeclinable_female_name("Умбар"));
        assert!(is_indeclinable_female_name("Сте-Этьен"));
        assert!(is_indeclinable_female_name("Фенцзюан"));
        assert!(!is_indeclinable_female_name("Иванова"));
        assert!(!is_indeclinable_female_name("Мария"));
        for code in [
            "PAIR-GENDER-SLIP",
            "ADDRESSEE-GENDER-SLIP",
            "REGISTER-COLLOQUIAL",
            "CALQUE-ABSTRACT",
        ] {
            assert_eq!(
                route_finding_code(code, Severity::Warning, false),
                PatchRoute::DeepSeek,
                "{code}"
            );
        }
    }

    fn add_book_style(store: &JobStore, book_id: &str, toml: &str) {
        store
            .upsert_style_sheet(&NewStyleSheet {
                scope_kind: GlossaryScopeKind::Book,
                scope_id: Some(book_id),
                target_language: "Russian",
                content_toml: toml,
                fingerprint: "test-style-fp",
            })
            .expect("style inserted");
    }

    #[derive(Clone)]
    struct PartialPatchProvider {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        block_ids: Vec<String>,
        fail_from: usize,
    }

    impl PartialPatchProvider {
        fn new(block_ids: Vec<String>, fail_from: usize) -> Self {
            Self {
                calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                block_ids,
                fail_from,
            }
        }
    }

    impl LlmProvider for PartialPatchProvider {
        async fn complete(
            &self,
            request: CompletionRequest,
        ) -> std::result::Result<CompletionResponse, bookforge_llm::LlmError> {
            let is_patch = request.system.contains("Return strict JSON patches only");
            let is_judge = request.system.contains("Return strict JSON verdict only");
            if is_patch || is_judge {
                let call = self
                    .calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                if call >= self.fail_from {
                    return Err(bookforge_llm::LlmError::Provider(
                        "second patch batch down".to_string(),
                    ));
                }
            }
            let content = if is_patch {
                let patches: Vec<serde_json::Value> = self
                    .block_ids
                    .iter()
                    .map(|block_id| {
                        serde_json::json!({
                            "block_id": block_id,
                            "bad_ru": "сказал",
                            "fixed_ru": "сказала",
                            "reason": "female agreement"
                        })
                    })
                    .collect();
                serde_json::json!({"patches": patches}).to_string()
            } else if is_judge {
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
                            "reason": "ok"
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

    fn decision_report_with(
        voice: Option<f64>,
        idiom: Option<f64>,
    ) -> bookforge_llm::TranslationDecisionReport {
        bookforge_llm::TranslationDecisionReport {
            has_omission: 0.0,
            has_hallucination: 0.0,
            gender_error: 0.0,
            glossary_violation: 0.0,
            style_score: 3.0,
            voice_score: voice,
            literal_idiom_or_missed_allusion: idiom,
            needs_patch: 0.0,
            input_tokens: 0,
        }
    }

    #[tokio::test]
    async fn t_a04_zero_candidates_reports_skipped_stages() {
        let (fixture, store) = setup_job("Russian", None, &["He was home."], &["Он был дома."]);
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        assert_eq!(outcome.report.stages.patch_judge.planned, 0);
        assert_eq!(outcome.report.stages.patch_judge.executed, 0);
        assert_eq!(
            outcome.report.patch_status,
            "skipped (no patch candidates)"
        );
        assert_eq!(outcome.report.stages.spell_batch.planned, 0);
        assert_eq!(outcome.report.stages.spell_batch.executed, 0);
    }

    #[tokio::test]
    async fn t_a04_service_failure_is_not_reported_as_ran() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-a04-fail"),
            &["Vashti said yes.", "Vashti said no."],
            &["Вашти сказал да.", "Вашти сказал нет."],
        );
        add_book_entity(
            &store,
            "book-a04-fail",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        let provider = BatchedPatchProvider::failing(fixture.block_ids.clone(), "patch down");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        assert!(outcome.report.stages.patch_judge.planned >= 1);
        assert_eq!(outcome.report.stages.patch_judge.executed, 0);
        assert!(outcome.report.stages.patch_judge.failed >= 1);
        assert!(
            outcome.report.patch_status.starts_with("failed"),
            "{}",
            outcome.report.patch_status
        );
        assert!(!outcome.report.patch_status.contains("ran"));
    }

    #[tokio::test]
    async fn t_a04_partial_execution_reports_partial_and_semantic_failure_surfaces() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-a04-partial"),
            &["Vashti said yes.", "Vashti said no."],
            &["Вашти сказал да.", "Вашти сказал нет."],
        );
        add_book_entity(
            &store,
            "book-a04-partial",
            "Vashti",
            "Вашти",
            EntityGender::Feminine,
        );
        // `options()` has no Gemini keys, so semantic_judge runs here.
        let provider = PartialPatchProvider::new(fixture.block_ids.clone(), 2);
        let mut opts = options();
        opts.do_semantic = true;
        opts.do_patch = true;
        opts.do_decision = false;
        opts.patch_batch_token_target = Some(1);
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        assert!(outcome.report.stages.patch_judge.planned >= 2);
        assert!(outcome.report.stages.patch_judge.executed >= 1);
        assert!(outcome.report.stages.patch_judge.failed >= 1);
        assert!(
            outcome.report.patch_status.starts_with("partial"),
            "{}",
            outcome.report.patch_status
        );

        let (fixture2, store2) =
            setup_job("Russian", None, &["He came home."], &["Он пришёл домой."]);
        let failing_semantic = ScriptedReviewProvider::new("yes").with_failing_semantic();
        let mut opts2 = options();
        opts2.do_semantic = true;
        opts2.do_patch = false;
        opts2.do_decision = false;
        let outcome2 = run_review_job_with_provider(
            &store2,
            &fixture2.job_id,
            &failing_semantic,
            "local",
            opts2,
        )
        .await
        .unwrap();
        assert!(outcome2.report.stages.semantic_fallback.planned >= 1);
        assert_eq!(outcome2.report.stages.semantic_fallback.executed, 0);
        assert!(outcome2.report.stages.semantic_fallback.failed >= 1);
        assert!(
            outcome2.report.semantic_status.contains("failed"),
            "{}",
            outcome2.report.semantic_status
        );
    }

    #[test]
    fn t_a04_write_epub_passport_passes_real_glossary_and_evidence() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-passport"),
            &["Vashti met the alien."],
            &["Вашти встретила чужого."],
        );
        add_book_glossary(&store, "book-passport", "alien", "чужой");
        let artifact = fixture._dir.path().join("artifact.epub");
        build_epub(&artifact, "ru", &["Вашти встретила чужого."]);
        let passport_path = fixture._dir.path().join("passport.json");
        let job = store
            .get_job(&fixture.job_id)
            .expect("job lookup")
            .expect("job exists");
        let report = ReviewJobReport {
            stages: ReviewStageCounts {
                decision: ReviewStageCounters {
                    planned: 1,
                    executed: 1,
                    failed: 0,
                    skipped: 0,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let context = PassportReviewContext {
            report: Some(&report),
            review_failed: false,
            ru_syntax_model: None,
        };
        let passport = write_epub_passport(
            &fixture.input_path,
            &artifact,
            &passport_path,
            &store,
            &job,
            &context,
        )
        .expect("passport written");
        assert_eq!(passport.src_blocks, 1);
        assert_eq!(passport.tgt_blocks, 1);
        assert_eq!(passport.compared, 1);
        let ac04 = passport
            .criteria
            .iter()
            .find(|c| c.id == "AC-04")
            .unwrap();
        assert!(ac04.evidence.contains("decision-2=true"), "{}", ac04.evidence);
        let ac06 = passport
            .criteria
            .iter()
            .find(|c| c.id == "AC-06")
            .unwrap();
        assert!(
            ac06.evidence.contains("1/1 matched"),
            "loaded glossary must reach the passport: {}",
            ac06.evidence
        );
        let failed_context = PassportReviewContext {
            report: Some(&report),
            review_failed: true,
            ru_syntax_model: None,
        };
        let failed_passport = write_epub_passport(
            &fixture.input_path,
            &artifact,
            &passport_path,
            &store,
            &job,
            &failed_context,
        )
        .expect("failed passport written");
        let ac04_failed = failed_passport
            .criteria
            .iter()
            .find(|c| c.id == "AC-04")
            .unwrap();
        assert_eq!(ac04_failed.status, "pending");
        assert!(ac04_failed.evidence.contains("decision-2=false"));
    }

    #[test]
    fn t_a05_spell_parser_rejects_malformed_json_without_panic() {
        let allowed: HashSet<String> = ["безсветной".to_string()].into_iter().collect();
        assert!(parse_spell_batch_corrections("} x {", &allowed).is_empty());
        assert!(parse_spell_batch_corrections("{\"typos\":[", &allowed).is_empty());
        assert!(parse_spell_batch_corrections("", &allowed).is_empty());
    }

    #[tokio::test]
    async fn t_a05_spell_batch_skips_proper_names_and_homonyms() {
        let (fixture, store) = setup_job(
            "Russian",
            None,
            &["Kyvotyr came.", "It is kyvotyr."],
            &["Кывотыр пришёл.", "Это кывотыр тут."],
        );
        let provider = ScriptedReviewProvider::new("yes")
            .with_spell(r#"{"typos":[{"bad":"кывотыр","fixed":"кывотырь"}]}"#);
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = true;
        opts.do_decision = false;
        let outcome =
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
        assert_eq!(outcome.report.stages.spell_batch.executed, 1);
        assert!(outcome.applied_patches.is_empty());
        let saved = findings(&store, &fixture.job_id);
        assert!(!saved.iter().any(|f| f.kind.contains("spell_fix")));

        // A lowercase-only typo still applies (no uppercase proper-name clash).
        let (fixture2, store2) = setup_job(
            "Russian",
            None,
            &["It is kyvotyr."],
            &["Это кывотыр тут."],
        );
        let provider2 = ScriptedReviewProvider::new("yes")
            .with_spell(r#"{"typos":[{"bad":"кывотыр","fixed":"кывотырь"}]}"#);
        let mut opts2 = options();
        opts2.do_semantic = false;
        opts2.do_patch = true;
        opts2.do_decision = false;
        let outcome2 =
            run_review_job_with_provider(&store2, &fixture2.job_id, &provider2, "local", opts2)
                .await
                .unwrap();
        assert!(outcome2.applied_patches.iter().any(|p| p.text.contains("кывотырь")));
    }

    #[test]
    fn t_b01_coverage_distinguishes_loss_swap_and_proofed_split() {
        let src_dir = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("src.epub");
        let art = src_dir.path().join("art.epub");
        std::fs::write(&src, b"source").unwrap();
        std::fs::write(&art, b"artifact").unwrap();
        let evidence = PassportEvidence::default();

        let loss_src: Vec<String> = ["1", "2", "3", "4", "5", "The last 42 passengers died."]
            .into_iter()
            .map(str::to_string)
            .collect();
        let loss_tgt: Vec<String> = ["1", "2", "3", "4", "5"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let loss_coverage = analyze_text_coverage(&loss_src, &loss_tgt);
        assert_eq!(loss_coverage.src_blocks, 6);
        assert_eq!(loss_coverage.tgt_blocks, 5);
        assert_eq!(loss_coverage.compared, 0);
        let loss_passport = build_passport_with_coverage(
            &src,
            &art,
            5,
            0,
            0,
            0,
            0,
            evidence,
            loss_coverage,
        )
        .unwrap();
        assert_eq!(
            loss_passport
                .criteria
                .iter()
                .find(|c| c.id == "AC-01")
                .unwrap()
                .status,
            "fail"
        );
        assert_eq!(
            loss_passport
                .criteria
                .iter()
                .find(|c| c.id == "AC-08")
                .unwrap()
                .status,
            "pending"
        );

        let swap_src: Vec<String> = ["The ship 42 sank.", "The bell 73 rang."]
            .into_iter()
            .map(str::to_string)
            .collect();
        let swap_tgt: Vec<String> = ["Колокол 73 звонил.", "Корабль 42 затонул."]
            .into_iter()
            .map(str::to_string)
            .collect();
        let swap_coverage = analyze_text_coverage(&swap_src, &swap_tgt);
        assert_eq!(swap_coverage.order_preserved, Some(false));
        let swap_passport = build_passport_with_coverage(
            &src,
            &art,
            2,
            0,
            0,
            0,
            0,
            evidence,
            swap_coverage,
        )
        .unwrap();
        assert_eq!(
            swap_passport
                .criteria
                .iter()
                .find(|c| c.id == "AC-01")
                .unwrap()
                .status,
            "pass"
        );
        assert_eq!(
            swap_passport
                .criteria
                .iter()
                .find(|c| c.id == "AC-08")
                .unwrap()
                .status,
            "fail"
        );

        let split_src: Vec<String> = ["The ship carried 42 souls.", "At 7:15 the bell rang."]
            .into_iter()
            .map(str::to_string)
            .collect();
        let split_tgt: Vec<String> =
            ["Корабль вёз 42 души.", "В 7:15 прозвонил колокол.", "Все вышли на берег."]
                .into_iter()
                .map(str::to_string)
                .collect();
        let split_coverage = analyze_text_coverage(&split_src, &split_tgt);
        assert!(split_coverage.split_proven, "{split_coverage:?}");
        assert_eq!(split_coverage.compared, 2);
        assert_eq!(split_coverage.order_preserved, Some(true));
        let split_passport = build_passport_with_coverage(
            &src,
            &art,
            3,
            0,
            0,
            0,
            0,
            evidence,
            split_coverage,
        )
        .unwrap();
        assert_eq!(
            split_passport
                .criteria
                .iter()
                .find(|c| c.id == "AC-01")
                .unwrap()
                .status,
            "pass"
        );
        assert_eq!(
            split_passport
                .criteria
                .iter()
                .find(|c| c.id == "AC-08")
                .unwrap()
                .status,
            "pass"
        );
    }

    #[tokio::test]
    async fn t_b08_review_job_flags_pair_gender_latin_name_and_idiom_radar() {
        let (fixture, store) = setup_job(
            "Russian",
            Some("book-bf15"),
            &[
                "We both knew the truth.",
                "Garveneer’a led the way.",
                "They cut corners to finish.",
            ],
            &[
                "Мы оба знали правду.",
                "Garveneer’а повёл отряд.",
                "Они срезали углы, чтобы закончить.",
            ],
        );
        add_book_entity(
            &store,
            "book-bf15",
            "Garveneer",
            "Гарвенер",
            EntityGender::Masculine,
        );
        add_book_style(
            &store,
            "book-bf15",
            r#"
[meta]
schema_version = 1
target_language = "Russian"

[meta.scope]
kind = "book"
id = "book-bf15"

[[pov_map]]
chapter_pattern = "chapter"
narrator_gender = "f"
pair_gender = "f+f"
"#,
        );
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = false;
        opts.do_decision = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
            .await
            .unwrap();
        let saved = findings(&store, &fixture.job_id);
        let kinds: Vec<String> = saved.iter().map(|f| f.kind.to_lowercase()).collect();
        assert!(
            kinds.iter().any(|k| k.contains("pair_gender_slip")),
            "f+f + 'мы оба' must flag PAIR-GENDER-SLIP: {saved:?}"
        );
        assert!(
            kinds.iter().any(|k| k.contains("glossary_forbidden")),
            "Garveneer’а must stay flagged for GLOSSARY-FORBIDDEN: {saved:?}"
        );
        assert!(
            saved.iter().any(|f| {
                f.kind.to_lowercase().contains("idiom_radar")
                    && f.message.contains("cut corners")
            }),
            "idiom radar hint must reach the review job: {saved:?}"
        );
    }

    #[tokio::test]
    async fn t_b09_nonfiction_style_hints_and_cross_block_echo() {
        let source = ["The inspectors found omissions in the records."];
        let target =
            ["В результате проведения проверки сотрудниками было осуществлено выявление нарушений порядка предоставления сведений о состоянии здания."];
        for is_nonfiction in [false, true] {
            let (fixture, store) =
                setup_job("Russian", None, &source, &target);
            let provider = ScriptedReviewProvider::new("yes");
            let mut opts = options();
            opts.do_semantic = false;
            opts.do_patch = false;
            opts.is_nonfiction = is_nonfiction;
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
            let has_hint = findings(&store, &fixture.job_id)
                .iter()
                .any(|f| f.kind.contains("translationese_risk"));
            assert_eq!(
                has_hint, !is_nonfiction,
                "is_nonfiction={is_nonfiction} controls style hints"
            );
        }

        let paragraphs = ["The beacon burned.", "The beacon burned.", "The beacon burned."];
        let translations = ["Маяк сиял ярко.", "Маяк сиял ярко.", "Маяк сиял ярко."];
        let (fixture, store) =
            setup_job("Russian", Some("book-echo"), &paragraphs, &translations);
        let provider = ScriptedReviewProvider::new("yes");
        let mut opts = options();
        opts.do_semantic = false;
        opts.do_patch = false;
        run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
            .await
            .unwrap();
        let saved = findings(&store, &fixture.job_id);
        assert!(
            saved
                .iter()
                .any(|f| f.kind.to_lowercase().contains("style_echo")),
            "three adjacent <p> blocks must trigger STYLE-ECHO: {saved:?}"
        );

        let (fixture2, store2) =
            setup_job("Russian", Some("book-echo-refrain"), &paragraphs, &translations);
        add_book_style(
            &store2,
            "book-echo-refrain",
            r#"
strict_echo_guard = true
echo_exceptions = ["Маяк"]

[meta]
schema_version = 1
target_language = "Russian"

[meta.scope]
kind = "book"
id = "book-echo-refrain"
"#,
        );
        let provider2 = ScriptedReviewProvider::new("yes");
        let mut opts2 = options();
        opts2.do_semantic = false;
        opts2.do_patch = false;
        run_review_job_with_provider(&store2, &fixture2.job_id, &provider2, "local", opts2)
            .await
            .unwrap();
        let saved2 = findings(&store2, &fixture2.job_id);
        assert!(
            !saved2.iter().any(|f| {
                f.kind.to_lowercase().contains("style_echo")
                    && f.translation_excerpt
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains("маяк")
            }),
            "allowed refrain must be exempt from STYLE-ECHO: {saved2:?}"
        );
    }

    #[tokio::test]
    async fn t_b09_style_debt_single_source_at_49_50_words_and_2_3_markers() {
        async fn style_debt_count(markers: usize, total_words: usize) -> usize {
            let mut words = vec!["осуществляет".to_string(); markers];
            while words.len() < total_words {
                words.push("слово".to_string());
            }
            let target_text = words.join(" ");
            let (fixture, store) =
                setup_job("Russian", None, &["He acts."], &[target_text.as_str()]);
            let provider = ScriptedReviewProvider::new("yes");
            let mut opts = options();
            opts.do_semantic = false;
            opts.do_patch = false;
            run_review_job_with_provider(&store, &fixture.job_id, &provider, "local", opts)
                .await
                .unwrap();
            findings(&store, &fixture.job_id)
                .iter()
                .filter(|f| f.kind.to_lowercase().contains("style_debt"))
                .count()
        }
        assert_eq!(style_debt_count(3, 50).await, 1);
        assert_eq!(style_debt_count(3, 49).await, 0);
        assert_eq!(style_debt_count(2, 50).await, 0);
    }

    #[test]
    fn t_b10_unified_style06_threshold_table_and_short_irony() {
        fn block(kind: &str, target: &str) -> ReviewBlock {
            ReviewBlock {
                segment_id: "s".into(),
                block_id: "b".into(),
                section_label: "1.1 LIGHT".into(),
                section_role: SectionRole::Body,
                kind: kind.into(),
                source: "src".into(),
                target: target.into(),
            }
        }
        let words = |n: usize| vec!["слово"; n].join(" ");
        let paragraph = |n: usize| block("paragraph", &words(n));
        for voice in [1.49, 1.5, 1.6] {
            assert!(
                wants_style06_for_block(
                    &paragraph(50),
                    &decision_report_with(Some(voice), Some(0.0))
                ),
                "voice {voice} < 1.8 on 50 words"
            );
        }
        assert!(!wants_style06_for_block(
            &paragraph(50),
            &decision_report_with(Some(1.8), Some(0.0))
        ));
        assert!(!wants_style06_for_block(
            &paragraph(49),
            &decision_report_with(Some(1.6), Some(0.0))
        ));
        assert!(!wants_style06_for_block(
            &paragraph(50),
            &decision_report_with(None, Some(0.0))
        ));
        assert!(!wants_style06_for_block(
            &paragraph(50),
            &decision_report_with(Some(3.0), Some(0.69))
        ));
        assert!(wants_style06_for_block(
            &paragraph(50),
            &decision_report_with(Some(3.0), Some(0.70))
        ));
        assert!(!wants_style06_for_block(
            &block("heading", &words(50)),
            &decision_report_with(Some(1.2), Some(0.0))
        ));
        // Short ironic reply is routed on its own signal.
        let ironic = block("paragraph", "— Ну блестяще, — сказала она.");
        assert!(wants_style06_for_block(
            &ironic,
            &decision_report_with(Some(1.6), Some(0.0))
        ));
        // has_issue keeps its calibrated 1.5 floor, while routing uses 1.8.
        let report = decision_report_with(Some(1.6), Some(0.0));
        assert!(!report.has_issue(0.55, 2.2));
        assert!(report.wants_helium_idiom_review(50, false));
    }

    #[test]
    fn t_b19_targeted_reserves_ten_percent_clean_sample_across_povs() {
        let mut sheet = bookforge_core::style::built_in_style_for_target("Russian")
            .expect("built-in RU style sheet");
        sheet.pov_map = vec![
            bookforge_core::style::PovRule {
                chapter_pattern: "LIGHT".into(),
                narrator: Some("L".into()),
                ..Default::default()
            },
            bookforge_core::style::PovRule {
                chapter_pattern: "DARKNESS".into(),
                narrator: Some("D".into()),
                ..Default::default()
            },
        ];
        let mut blocks: Vec<ReviewBlock> = Vec::new();
        for i in 0..450 {
            blocks.push(ReviewBlock {
                segment_id: format!("flagged-{i}"),
                block_id: format!("fb-{i}"),
                section_label: "1.1 LIGHT".into(),
                section_role: SectionRole::Body,
                kind: "paragraph".into(),
                source: "Plain sentence.".into(),
                target: "Обычное предложение.".into(),
            });
        }
        let clean_start = blocks.len();
        for (i, label) in (0..20)
            .map(|i| format!("40.{i} LIGHT"))
            .chain((0..20).map(|i| format!("50.{i} DARKNESS")))
            .enumerate()
        {
            blocks.push(ReviewBlock {
                segment_id: format!("clean-{i}"),
                block_id: format!("cb-{i}"),
                section_label: label,
                section_role: SectionRole::Body,
                kind: "paragraph".into(),
                source: "Plain sentence.".into(),
                target: "Чистое предложение.".into(),
            });
        }
        let mut flagged = vec![false; blocks.len()];
        for flag in flagged.iter_mut().take(clean_start) {
            *flag = true;
        }
        let selected = select_decision_indices_with_context(
            &blocks,
            &flagged,
            DecisionScope::Targeted,
            400,
            &[],
            Some(&sheet),
        );
        assert_eq!(selected.len(), 400);
        let clean_selected: Vec<usize> = selected
            .iter()
            .copied()
            .filter(|&idx| idx >= clean_start)
            .collect();
        assert_eq!(clean_selected.len(), 40, "10% of cap reserved for clean");
        assert!(
            clean_selected.iter().any(|&idx| blocks[idx]
                .section_label
                .contains("LIGHT")),
            "clean sample must cover LIGHT POV from the end"
        );
        assert!(
            clean_selected.iter().any(|&idx| blocks[idx]
                .section_label
                .contains("DARKNESS")),
            "clean sample must cover DARKNESS POV from the end"
        );
    }
}
