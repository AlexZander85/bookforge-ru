use anyhow::{Context, Result};
use bookforge_core::ir::Block;
use bookforge_epub::read_epub;
use bookforge_llm::discover_gemini_keys_from_env;
use bookforge_ru_qa::{
    LegacyBible, MasterGlossary, MorphEngine, Severity, audit_pair, build_passport,
    check_adjacent_gender_slips,
};
use clap::{Args, Subcommand};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub struct RuQaArgs {
    #[command(subcommand)]
    pub action: RuQaAction,
}

#[derive(Debug, Subcommand)]
pub enum RuQaAction {
    /// Audit an English source EPUB against its Russian translation using pure-Rust NLP.
    Audit {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        target: PathBuf,
        #[arg(long)]
        bible: Option<PathBuf>,
        #[arg(long)]
        json: Option<PathBuf>,
        #[arg(long, default_value_t = 30)]
        max_samples: usize,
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

pub async fn run(args: RuQaArgs) -> Result<()> {
    match args.action {
        RuQaAction::KeysStatus => run_keys_status(),
        RuQaAction::GlossaryAudit {
            csv,
            tag,
            min_score,
        } => run_glossary_audit(&csv, &tag, min_score),
        RuQaAction::Audit {
            source,
            target,
            bible,
            json,
            max_samples,
        } => run_epub_audit(&source, &target, bible.as_deref(), json.as_deref(), max_samples),
    }
}

fn run_keys_status() -> Result<()> {
    let gemini = discover_gemini_keys_from_env();
    println!("Gemini free-tier key pool: {} key(s) discovered", gemini.len());
    for k in &gemini {
        println!(
            "  [{}] env={} len={} (secret redacted)",
            k.meta.index, k.meta.source_env, k.meta.length
        );
    }
    match std::env::var("TOKENHARBOR_API_KEY") {
        Ok(v) if !v.trim().is_empty() => {
            println!("Token Harbor: SET (len={}, secret redacted)", v.trim().len());
        }
        _ => {
            println!("Token Harbor: NOT SET (set TOKENHARBOR_API_KEY for deepseek-v4.1-flash-1214)");
        }
    }
    Ok(())
}

fn run_glossary_audit(csv: &PathBuf, tag: &str, min_score: f64) -> Result<()> {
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

fn run_epub_audit(
    source: &PathBuf,
    target: &PathBuf,
    bible_path: Option<&std::path::Path>,
    json_out: Option<&std::path::Path>,
    max_samples: usize,
) -> Result<()> {
    let morph = MorphEngine::bundled().map_err(|e| anyhow::anyhow!(e))?;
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
            if !aligned && matches!(f.code.as_str(), "NUMBER-MISSING" | "GLOSSARY-MISSING" | "DRIFT-NEG-ADD" | "DRIFT-NEG-DROP" | "DRIFT-MODAL-OBLIG" | "DRIFT-MODAL-RECOM") {
                continue;
            }
            match f.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Hint => hints += 1,
            }
            *by_code.entry(f.code.clone()).or_insert(0) += 1;
            if samples.len() < max_samples && f.severity != Severity::Hint {
                samples.push(format!("block#{idx} [{}] {}: {}", f.code, f.message, f.snippet));
            }
        }
        if !characters.is_empty() {
            for slip in check_adjacent_gender_slips(&tgt, &characters) {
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

    println!("RU QA Audit: {} -> {}", source.display(), target.display());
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
    ranked.sort_by(|a, b| b.1.cmp(&a.1));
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
