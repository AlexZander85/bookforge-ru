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
    let source_sha256 = sha256_file(source_path)?;
    let artifact_sha256 = sha256_file(artifact_path)?;
    let auto_ok = if error_count == 0 { "pass" } else { "fail" };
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
            status: auto_ok.into(),
            evidence: format!("{total_blocks} blocks audited, errors={error_count}"),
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
            status: "pass".into(),
            evidence: "Bound to source/artifact SHA-256".into(),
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
