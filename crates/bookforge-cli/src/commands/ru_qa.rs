use anyhow::{Context, Result};
use bookforge_core::ReasoningMode;
use bookforge_core::config::{JsonMode, RetryAfterPolicy};
use bookforge_core::glossary::{GlossaryCategory, GlossaryScopeKind, GlossaryStatus, GlossaryTerm};
use bookforge_core::ir::Block;
use bookforge_core::providers::provider_defaults;
use bookforge_epub::read_epub;
use bookforge_llm::{
    CompletionRequest, DEFAULT_DECISION_MODEL, GeminiDecisionClient, KeyPoolConfig, LlmProvider,
    MultiKeyProvider, OpenAiCompatibleConfig, OpenAiCompatibleProvider, RequestMetadata,
    ResponseFormat, SemanticVerdict, apply_verified_patches, build_judge_patch_prompt,
    build_propose_patches_prompt, discover_gemini_keys_from_env, judge_pair_semantic,
    parse_judge_verdict, parse_patches, resolve_gemini_proxy,
};
use bookforge_ru_qa::{
    LegacyBible, MasterGlossary, MorphEngine, RuSyntaxChecker, Severity, audit_pair,
    build_passport, check_adjacent_gender_slips, index_en_candidates, select_best_term_strict,
    verify_bible_genders_en,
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
        #[arg(long, default_value_t = 0.65)]
        min_confidence: f64,
    },
    /// Inspect discovered free-tier Gemini keys and Token Harbor env status (never prints secrets).
    KeysStatus,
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
    let book = read_epub(source).with_context(|| format!("reading {}", source.display()))?;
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
    let mg = if let Some(csv_path) = csv {
        let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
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
        let book = read_epub(src).with_context(|| format!("reading {}", src.display()))?;
        Some(
            book.blocks
                .iter()
                .map(block_text)
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase(),
        )
    } else {
        None
    };

    let mut ranked: Vec<_> = mg
        .iter()
        .filter(|e| {
            if let Some(ref text) = book_text_lower {
                let needle = e.en_term.to_lowercase();
                needle.len() >= 4 && text.contains(&needle)
            } else {
                true
            }
        })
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
                source_text: e.en_term.clone(),
                target_text: ru,
                category: GlossaryCategory::Phrase,
                notes: Some(format!(
                    "ULTIMATE_GLOSSARY::{tag} strict={strict_domain} score={:.3}",
                    e.score
                )),
                case_sensitive: false,
                always_active: false,
                status: GlossaryStatus::Accepted,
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

fn build_openai_config(
    provider_name: &str,
    model_override: Option<&str>,
) -> Result<OpenAiCompatibleConfig> {
    let defaults = provider_defaults(provider_name)
        .with_context(|| format!("unknown provider '{provider_name}'"))?;
    let base_url = defaults
        .base_url
        .with_context(|| format!("provider '{provider_name}' requires explicit base_url"))?
        .to_string();
    let model = model_override
        .or(defaults.default_model)
        .with_context(|| format!("provider '{provider_name}' requires --model"))?
        .to_string();
    Ok(OpenAiCompatibleConfig {
        base_url,
        api_key_env: defaults.api_key_env.to_string(),
        model,
        timeout_seconds: 120,
        provider_max_attempts: 3,
        reasoning_mode: ReasoningMode::Off,
        retry_after_policy: RetryAfterPolicy::RespectHeader,
        max_backoff_seconds: 30,
        max_idle_per_host: 4,
        json_mode: JsonMode::Auto,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal orchestration function forwarding QA layer dependencies"
)]
async fn run_review_job_with_llm<P: LlmProvider>(
    provider: &P,
    reviewer_label: &str,
    morph: &MorphEngine,
    ru_syntax: Option<&RuSyntaxChecker>,
    decision_client: Option<&GeminiDecisionClient>,
    glossary: &[(String, String)],
    characters: &[(String, String)],
    protected_latin: &HashSet<String>,
    segments: &[(String, String, String)], // (segment_id, src_text, tgt_text)
    do_semantic: bool,
    do_patch: bool,
    min_confidence: f64,
) -> Vec<(
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
)> {
    // Returns (segment_id, kind, severity, message, snippet, suggested_translation, reviewer_model)
    let mut out = Vec::new();
    let glossary_block = glossary
        .iter()
        .map(|(en, ru)| format!("{en} → {ru}"))
        .collect::<Vec<_>>()
        .join("\n");

    for (seg_id, src, tgt) in segments {
        let rep = audit_pair(src, tgt, glossary, protected_latin, morph);
        let mut issues_summary = Vec::new();
        for f in rep.findings {
            if f.severity == Severity::Hint {
                continue;
            }
            let sev = match f.severity {
                Severity::Error => "high",
                Severity::Warning => "medium",
                Severity::Hint => "low",
            };
            issues_summary.push(format!("[{}] {}: {}", f.code, f.message, f.snippet));
            out.push((
                seg_id.clone(),
                f.code,
                sev.to_string(),
                f.message,
                f.snippet,
                None,
                "bookforge-ru-qa".to_string(),
            ));
        }

        if !characters.is_empty() {
            let slips = if let Some(checker) = ru_syntax {
                checker.check_text(tgt, characters, morph)
            } else {
                check_adjacent_gender_slips(tgt, characters)
            };
            for s in slips {
                let msg = format!(
                    "Gender mismatch for {} (expected {}, verb '{}')",
                    s.character_ru, s.expected_gender, s.verb
                );
                issues_summary.push(msg.clone());
                out.push((
                    seg_id.clone(),
                    "gender_slip".to_string(),
                    "high".to_string(),
                    msg,
                    s.verb,
                    None,
                    if ru_syntax.is_some() {
                        "bookforge-ru-qa/rusyntax".to_string()
                    } else {
                        "bookforge-ru-qa".to_string()
                    },
                ));
            }
        }

        if do_semantic
            && !src.trim().is_empty()
            && !tgt.trim().is_empty()
            && let Ok(SemanticVerdict::No) = judge_pair_semantic(provider, morph, src, tgt).await
        {
            issues_summary.push("semantic-judge: RU may omit or distort EN meaning".into());
            out.push((
                seg_id.clone(),
                "semantic_mismatch".to_string(),
                "high".to_string(),
                "Count-guided semantic judge answered 'no'".to_string(),
                String::new(),
                None,
                reviewer_label.to_string(),
            ));
        }

        if let Some(dc) = decision_client
            && !src.trim().is_empty()
            && !tgt.trim().is_empty()
            && let Ok(drep) = dc
                .evaluate_translation_pair(src, tgt, &glossary_block)
                .await
            && drep.has_issue(0.55, 2.2)
        {
            let summary = drep.summary();
            issues_summary.push(format!("gemini-decision-2: {summary}"));
            let sev =
                if drep.style_score < 1.5 || drep.has_omission >= 0.75 || drep.gender_error >= 0.75
                {
                    "high"
                } else {
                    "medium"
                };
            out.push((
                seg_id.clone(),
                "decision_review".to_string(),
                sev.to_string(),
                format!("gemini-decision-2 calibrated flag: {summary}"),
                String::new(),
                None,
                DEFAULT_DECISION_MODEL.to_string(),
            ));
        }

        if do_patch
            && !issues_summary.is_empty()
            && !src.trim().is_empty()
            && !tgt.trim().is_empty()
        {
            let prompt = build_propose_patches_prompt(
                src,
                tgt,
                &issues_summary.join("\n"),
                &glossary_block,
                6,
            );
            let req = CompletionRequest {
                system: "Return strict JSON patches only.".to_string(),
                user: prompt,
                response_format: ResponseFormat::Json,
                temperature: 0.1,
                max_output_tokens: Some(1024),
                metadata: RequestMetadata::default(),
            };
            if let Ok(resp) = provider.complete(req).await {
                let patches = parse_patches(&resp.content, 6);
                if !patches.is_empty() {
                    let mut approved_patches = Vec::new();
                    for p in patches {
                        let verdict = if let Some(dc) = decision_client {
                            match dc
                                .judge_patch_calibrated(src, &p.bad_ru, &p.fixed_ru, &p.reason)
                                .await
                            {
                                Ok((approved, prob)) => bookforge_llm::JudgeVerdict {
                                    approved,
                                    reason: format!("gemini-decision-2 calibrated p={prob:.3}"),
                                    confidence: prob,
                                },
                                Err(_) => continue,
                            }
                        } else {
                            let jp = build_judge_patch_prompt(src, &p, &glossary_block);
                            let jreq = CompletionRequest {
                                system: "Return strict JSON verdict only.".to_string(),
                                user: jp,
                                response_format: ResponseFormat::Json,
                                temperature: 0.0,
                                max_output_tokens: Some(256),
                                metadata: RequestMetadata::default(),
                            };
                            match provider.complete(jreq).await {
                                Ok(jr) => parse_judge_verdict(&jr.content),
                                Err(_) => continue,
                            }
                        };
                        if verdict.approved && verdict.confidence >= min_confidence {
                            approved_patches.push((p, verdict));
                        }
                    }
                    if !approved_patches.is_empty() {
                        let only_patches: Vec<_> =
                            approved_patches.iter().map(|(p, _)| p.clone()).collect();
                        let mut idx = 0usize;
                        let applied = apply_verified_patches(
                            tgt,
                            only_patches,
                            |_| {
                                let v = approved_patches[idx].1.clone();
                                idx += 1;
                                v
                            },
                            min_confidence,
                        );
                        if applied.applied > 0 {
                            out.push((
                                seg_id.clone(),
                                "patch_suggestion".to_string(),
                                "medium".to_string(),
                                format!(
                                    "Patch-judge applied {} verified surgical fix(es)",
                                    applied.applied
                                ),
                                String::new(),
                                Some(applied.text),
                                reviewer_label.to_string(),
                            ));
                        }
                    }
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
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
) -> Result<()> {
    let store = open_store(db)?;
    let job = store
        .get_job(job_id)?
        .with_context(|| format!("job '{job_id}' not found"))?;
    let term_rows = store.load_terminal_segment_translations(job_id)?;
    let block_rows = store.load_block_translations(job_id)?;
    let src_book = read_epub(&job.input_path)
        .with_context(|| format!("reading job input {}", job.input_path.display()))?;
    let src_by_block: HashMap<String, String> = src_book
        .blocks
        .iter()
        .map(|b| (b.id.0.clone(), block_text(b)))
        .collect();

    let mut seg_src: HashMap<String, String> = HashMap::new();
    for br in &block_rows {
        if let Some(s) = src_by_block.get(&br.block_id) {
            let entry = seg_src.entry(br.segment_id.clone()).or_default();
            if !entry.is_empty() {
                entry.push('\n');
            }
            entry.push_str(s);
        }
    }
    let segments: Vec<(String, String, String)> = term_rows
        .into_iter()
        .map(|r| {
            let src = seg_src.remove(&r.segment_id).unwrap_or_default();
            (r.segment_id, src, r.translated_text)
        })
        .collect();

    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
    let ru_syntax = load_ru_syntax(ru_syntax_model);

    let (glossary, characters) = if let Some(bp) = bible_path {
        let b = LegacyBible::load_json(bp).map_err(|e| anyhow::anyhow!(e))?;
        let chars: Vec<(String, String)> = b
            .characters
            .iter()
            .filter_map(|c| Some((c.name_ru.clone(), c.gender.clone()?)))
            .collect();
        (b.glossary_pairs(), chars)
    } else {
        (Vec::new(), Vec::new())
    };
    let protected_latin = HashSet::new();

    let decision_client = if do_decision {
        let keys = discover_gemini_keys_from_env();
        if keys.is_empty() {
            anyhow::bail!("--decision-judge set but no GEMINI_API_KEY* env vars found");
        }
        Some(GeminiDecisionClient::new(
            keys,
            DEFAULT_DECISION_MODEL,
            gemini_proxy,
        )?)
    } else {
        None
    };

    let raw_findings = if do_semantic || do_patch {
        let prov_name = provider_override.unwrap_or(&job.provider);
        let cfg = build_openai_config(prov_name, model_override.or(Some(&job.model)))?;
        let label = format!("{prov_name}/{}", cfg.model);
        if gemini_key_pool && prov_name == "gemini" {
            let keys = discover_gemini_keys_from_env();
            if keys.is_empty() {
                anyhow::bail!("--gemini-key-pool set but no GEMINI_API_KEY* env vars found");
            }
            let mut ps = Vec::with_capacity(keys.len());
            for k in &keys {
                ps.push(
                    OpenAiCompatibleProvider::new(cfg.clone())?
                        .with_bearer_credential(Some(k.expose().to_string())),
                );
            }
            let pool = MultiKeyProvider::new(cfg.model.clone(), ps, KeyPoolConfig::default());
            run_review_job_with_llm(
                &pool,
                &label,
                &morph,
                ru_syntax.as_ref(),
                decision_client.as_ref(),
                &glossary,
                &characters,
                &protected_latin,
                &segments,
                do_semantic,
                do_patch,
                min_confidence,
            )
            .await
        } else {
            let prov = OpenAiCompatibleProvider::new(cfg)?;
            run_review_job_with_llm(
                &prov,
                &label,
                &morph,
                ru_syntax.as_ref(),
                decision_client.as_ref(),
                &glossary,
                &characters,
                &protected_latin,
                &segments,
                do_semantic,
                do_patch,
                min_confidence,
            )
            .await
        }
    } else {
        // Offline pure-Rust (+ optional free-tier gemini-decision-2) review.
        let dummy = bookforge_llm::MockProvider::new(bookforge_llm::MockMode::Identity, "Russian");
        run_review_job_with_llm(
            &dummy,
            "bookforge-ru-qa",
            &morph,
            ru_syntax.as_ref(),
            decision_client.as_ref(),
            &glossary,
            &characters,
            &protected_latin,
            &segments,
            false,
            false,
            min_confidence,
        )
        .await
    };

    let inputs: Vec<EditorialQaFindingInput<'_>> = raw_findings
        .iter()
        .map(
            |(seg_id, kind, sev, msg, snip, sug, model)| EditorialQaFindingInput {
                segment_id: seg_id,
                block_id: None,
                kind,
                severity: sev,
                message: msg,
                source_excerpt: None,
                translation_excerpt: if snip.is_empty() {
                    None
                } else {
                    Some(snip.as_str())
                },
                suggested_translation: sug.as_deref(),
                reviewer_model: Some(model.as_str()),
            },
        )
        .collect();
    let saved = store.replace_editorial_findings(job_id, &inputs)?;
    println!(
        "ReviewJob {job_id}: audited {} segments (rusyntax={}, semantic_judge={do_semantic}, patch_judge={do_patch}) -> saved {saved} findings into Review Studio v2",
        segments.len(),
        if ru_syntax.is_some() { "ON" } else { "OFF" }
    );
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
    let src_book = read_epub(source).with_context(|| format!("reading {}", source.display()))?;
    let tgt_book = read_epub(target).with_context(|| format!("reading {}", target.display()))?;

    let (glossary, characters) = if let Some(bp) = bible_path {
        let b = LegacyBible::load_json(bp).map_err(|e| anyhow::anyhow!(e))?;
        let chars: Vec<(String, String)> = b
            .characters
            .iter()
            .filter_map(|c| Some((c.name_ru.clone(), c.gender.clone()?)))
            .collect();
        (b.glossary_pairs(), chars)
    } else {
        (Vec::new(), Vec::new())
    };

    let mut protected_latin = HashSet::new();
    for (en, ru) in &glossary {
        for w in en.split_whitespace() {
            if ru.to_lowercase().contains(&w.to_lowercase()) {
                protected_latin.insert(w.to_lowercase());
            }
        }
    }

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
        let rep = audit_pair(&src, &tgt, gl_slice, &protected_latin, &morph);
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
                check_adjacent_gender_slips(&tgt, &characters)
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
    }

    if !aligned {
        println!(
            "  NOTE: block counts differ (src={} vs tgt={}); paired EN<->RU checks skipped (monolingual RU QA ran on all {} target blocks).",
            src_book.blocks.len(),
            tgt_book.blocks.len(),
            tgt_book.blocks.len()
        );
    }

    let passport = build_passport(
        source,
        target,
        pairs,
        errors,
        warnings,
        glossary_expected,
        glossary_matched,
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
