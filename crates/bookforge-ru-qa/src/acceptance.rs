//! SHA-256 bound acceptance passport (`AC-01…AC-09`) adapted from
//! `Crabbb/book-translate` (`references/fiction-epub-acceptance.md`).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CriterionStatus {
    pub id: String,
    pub name: String,
    pub status: String, // "pass" | "warning" | "pending" | "fail"
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptancePassport {
    pub source_path: String,
    pub source_sha256: String,
    pub artifact_path: String,
    pub artifact_sha256: String,
    #[serde(rename = "blocks")]
    pub total_blocks: usize,
    #[serde(default)]
    pub src_blocks: usize,
    #[serde(default)]
    pub tgt_blocks: usize,
    #[serde(default)]
    pub compared: usize,
    #[serde(default)]
    pub coverage_ratio: f64,
    pub error_count: usize,
    pub warning_count: usize,
    pub criteria: Vec<CriterionStatus>,
}

/// Evidence required before `AC-04`/`AC-05` may claim `pass` (`LIT-23`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PassportEvidence {
    pub decision_active: bool,
    pub rusyntax_active: bool,
    pub bible_active: bool,
}

/// Verified block-layout evidence for `AC-01` (completeness) and `AC-08`
/// (order). Counts stay separate so a short target can never look "aligned".
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PassportCoverage {
    pub src_blocks: usize,
    pub tgt_blocks: usize,
    pub compared: usize,
    /// True only when a 1→2 block split was proven block-by-block.
    pub split_proven: bool,
    /// `Some(true)` verified order, `Some(false)` proven reorder, `None` unverified.
    pub order_preserved: Option<bool>,
}

impl PassportCoverage {
    pub fn aligned(src_blocks: usize, tgt_blocks: usize) -> Self {
        let compared = src_blocks.min(tgt_blocks);
        Self {
            src_blocks,
            tgt_blocks,
            compared,
            split_proven: false,
            order_preserved: None,
        }
    }

    pub fn coverage_ratio(&self) -> f64 {
        if self.src_blocks == 0 {
            0.0
        } else {
            self.compared as f64 / self.src_blocks as f64
        }
    }
}

pub fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

pub fn build_passport(
    source_path: &Path,
    artifact_path: &Path,
    total_blocks: usize,
    error_count: usize,
    warning_count: usize,
    glossary_expected: usize,
    glossary_matched: usize,
) -> Result<AcceptancePassport, std::io::Error> {
    build_passport_with_evidence(
        source_path,
        artifact_path,
        total_blocks,
        error_count,
        warning_count,
        glossary_expected,
        glossary_matched,
        PassportEvidence::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_passport_with_evidence(
    source_path: &Path,
    artifact_path: &Path,
    total_blocks: usize,
    error_count: usize,
    warning_count: usize,
    glossary_expected: usize,
    glossary_matched: usize,
    evidence: PassportEvidence,
) -> Result<AcceptancePassport, std::io::Error> {
    let coverage = PassportCoverage::aligned(total_blocks, total_blocks);
    build_passport_with_coverage(
        source_path,
        artifact_path,
        total_blocks,
        error_count,
        warning_count,
        glossary_expected,
        glossary_matched,
        evidence,
        coverage,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_passport_with_coverage(
    source_path: &Path,
    artifact_path: &Path,
    total_blocks: usize,
    error_count: usize,
    warning_count: usize,
    glossary_expected: usize,
    glossary_matched: usize,
    evidence: PassportEvidence,
    coverage: PassportCoverage,
) -> Result<AcceptancePassport, std::io::Error> {
    let source_sha256 = sha256_file(source_path)?;
    let artifact_sha256 = sha256_file(artifact_path)?;
    let coverage_ratio = coverage.coverage_ratio();
    let aligned = coverage.src_blocks == coverage.tgt_blocks;
    let complete_proven = coverage.src_blocks > 0
        && coverage.compared >= coverage.src_blocks
        && (aligned || coverage.split_proven);
    let loss_proven = coverage.src_blocks > 0 && coverage.tgt_blocks < coverage.src_blocks;
    let ac01_status = if complete_proven {
        if error_count == 0 { "pass" } else { "fail" }
    } else if loss_proven {
        "fail"
    } else {
        "pending"
    };
    let ac01_evidence = format!(
        "src_blocks={} tgt_blocks={} compared={} coverage_ratio={coverage_ratio:.3}; blocks={total_blocks} errors={error_count}",
        coverage.src_blocks, coverage.tgt_blocks, coverage.compared
    );
    let ac08_status = match coverage.order_preserved {
        Some(false) => "fail",
        Some(true) if complete_proven => "pass",
        _ => "pending",
    };
    let order_evidence = match coverage.order_preserved {
        Some(true) => "order verified separately from SHA-256",
        Some(false) => "block order reordered vs source",
        None => "order unverified (not implied by SHA-256)",
    };
    let style_evidence_ok =
        evidence.decision_active && evidence.rusyntax_active && evidence.bible_active;
    let style_status = if !style_evidence_ok {
        "pending"
    } else if warning_count == 0 {
        "pass"
    } else {
        "warning"
    };
    let gl_evidence = if glossary_expected == 0 {
        "no glossary rules matched".into()
    } else {
        format!("{glossary_matched}/{glossary_expected} matched")
    };

    let criteria = vec![
        CriterionStatus {
            id: "AC-01".into(),
            name: "Полнота книги".into(),
            status: ac01_status.into(),
            evidence: ac01_evidence,
        },
        CriterionStatus {
            id: "AC-02".into(),
            name: "Точность в контексте".into(),
            status: "pending".into(),
            evidence: "Requires semantic judge / bilingual human spot-check".into(),
        },
        CriterionStatus {
            id: "AC-03".into(),
            name: "Обоснованные решения в трудных местах".into(),
            status: "pending".into(),
            evidence: "Track in editorial decisions log".into(),
        },
        CriterionStatus {
            id: "AC-04".into(),
            name: "Голос и художественные приёмы".into(),
            status: style_status.into(),
            evidence: format!(
                "warnings={warning_count}; decision-2={}, rusyntax={}, bible={}",
                evidence.decision_active, evidence.rusyntax_active, evidence.bible_active
            ),
        },
        CriterionStatus {
            id: "AC-05".into(),
            name: "Книжный русский".into(),
            status: style_status.into(),
            evidence: format!(
                "decision-2={}, rusyntax={}, bible={} (required for pass)",
                evidence.decision_active, evidence.rusyntax_active, evidence.bible_active
            ),
        },
        CriterionStatus {
            id: "AC-06".into(),
            name: "Согласованность всей книги".into(),
            status: if glossary_expected == 0 {
                "pending"
            } else if glossary_matched == glossary_expected {
                "pass"
            } else {
                "warning"
            }
            .into(),
            evidence: gl_evidence,
        },
        CriterionStatus {
            id: "AC-07".into(),
            name: "Рабочий EPUB".into(),
            status: "pending".into(),
            evidence: "Verify with `bookforge validate` / EPUBCheck".into(),
        },
        CriterionStatus {
            id: "AC-08".into(),
            name: "Порядок и возобновление".into(),
            status: ac08_status.into(),
            evidence: format!("{order_evidence}; source/artifact SHA-256 bound"),
        },
        CriterionStatus {
            id: "AC-09".into(),
            name: "Финальный вердикт и комплект".into(),
            status: if error_count == 0 { "pending" } else { "fail" }.into(),
            evidence: format!("errors={error_count}, warnings={warning_count}"),
        },
    ];

    Ok(AcceptancePassport {
        source_path: source_path.display().to_string(),
        source_sha256,
        artifact_path: artifact_path.display().to_string(),
        artifact_sha256,
        total_blocks,
        src_blocks: coverage.src_blocks,
        tgt_blocks: coverage.tgt_blocks,
        compared: coverage.compared,
        coverage_ratio,
        error_count,
        warning_count,
        criteria,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit23_f66_empty_run_is_pending_and_blocks_field() {
        let dir = std::env::temp_dir().join("bookforge_acceptance_wave4");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.txt");
        let art = dir.join("art.txt");
        std::fs::write(&src, b"source").unwrap();
        std::fs::write(&art, b"artifact").unwrap();
        let passport = build_passport(&src, &art, 0, 0, 0, 0, 0).expect("passport");
        let ac04 = passport.criteria.iter().find(|c| c.id == "AC-04").unwrap();
        let ac05 = passport.criteria.iter().find(|c| c.id == "AC-05").unwrap();
        let ac06 = passport.criteria.iter().find(|c| c.id == "AC-06").unwrap();
        assert_eq!(ac04.status, "pending");
        assert_eq!(ac05.status, "pending");
        assert_eq!(ac06.status, "pending");
        let json = serde_json::to_value(&passport).unwrap();
        assert!(json.get("blocks").is_some());
        assert!(json.get("total_segments").is_none());

        let with_evidence = build_passport_with_evidence(
            &src,
            &art,
            3,
            0,
            0,
            0,
            0,
            PassportEvidence {
                decision_active: true,
                rusyntax_active: true,
                bible_active: true,
            },
        )
        .unwrap();
        assert_eq!(
            with_evidence
                .criteria
                .iter()
                .find(|c| c.id == "AC-04")
                .unwrap()
                .status,
            "pass"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn t_b01_missing_swap_and_proven_split_keep_honest_passport_statuses() {
        let dir = std::env::temp_dir().join("bookforge_acceptance_bf02");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.txt");
        let art = dir.join("art.txt");
        std::fs::write(&src, b"source").unwrap();
        std::fs::write(&art, b"artifact").unwrap();
        let evidence = PassportEvidence::default();

        // Sentence loss: 5 of 6 blocks -> AC-01 fail, AC-08 pending.
        let loss = build_passport_with_coverage(
            &src,
            &art,
            5,
            0,
            0,
            0,
            0,
            evidence,
            PassportCoverage {
                src_blocks: 6,
                tgt_blocks: 5,
                compared: 0,
                split_proven: false,
                order_preserved: None,
            },
        )
        .unwrap();
        let status = |passport: &AcceptancePassport, id: &str| {
            passport
                .criteria
                .iter()
                .find(|c| c.id == id)
                .unwrap()
                .status
                .clone()
        };
        assert_eq!(status(&loss, "AC-01"), "fail");
        assert_eq!(status(&loss, "AC-08"), "pending");

        // Two paragraphs swapped: AC-08 fail is separate from SHA-256.
        let swap = build_passport_with_coverage(
            &src,
            &art,
            2,
            0,
            0,
            0,
            0,
            evidence,
            PassportCoverage {
                src_blocks: 2,
                tgt_blocks: 2,
                compared: 2,
                split_proven: false,
                order_preserved: Some(false),
            },
        )
        .unwrap();
        assert_eq!(status(&swap, "AC-01"), "pass");
        assert_eq!(status(&swap, "AC-08"), "fail");

        // Proven 1→2 split: AC-01 and AC-08 pass.
        let split = build_passport_with_coverage(
            &src,
            &art,
            6,
            0,
            0,
            0,
            0,
            evidence,
            PassportCoverage {
                src_blocks: 5,
                tgt_blocks: 6,
                compared: 5,
                split_proven: true,
                order_preserved: Some(true),
            },
        )
        .unwrap();
        assert_eq!(status(&split, "AC-01"), "pass");
        assert_eq!(status(&split, "AC-08"), "pass");
        assert_eq!(split.src_blocks, 5);
        assert_eq!(split.tgt_blocks, 6);
        assert_eq!(split.compared, 5);
        assert!((split.coverage_ratio - 1.0).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f66_streaming_sha256_matches_reference() {
        let dir = std::env::temp_dir().join("bookforge_sha_stream");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("big.bin");
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let mut hasher = Sha256::new();
        hasher.update(&data);
        let expected: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(sha256_file(&path).unwrap(), expected);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
