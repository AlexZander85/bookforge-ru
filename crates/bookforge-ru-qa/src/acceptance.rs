//! SHA-256 bound acceptance passport (`AC-01…AC-09`) adapted from
//! `Crabbb/book-translate` (`references/fiction-epub-acceptance.md`).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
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
    pub total_segments: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub criteria: Vec<CriterionStatus>,
}

pub fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let bytes = fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn build_passport(
    source_path: &Path,
    artifact_path: &Path,
    total_segments: usize,
    error_count: usize,
    warning_count: usize,
    glossary_expected: usize,
    glossary_matched: usize,
) -> Result<AcceptancePassport, std::io::Error> {
    let source_sha256 = sha256_file(source_path)?;
    let artifact_sha256 = sha256_file(artifact_path)?;
    let auto_ok = if error_count == 0 { "pass" } else { "fail" };
    let warn_state = if warning_count == 0 {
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
            evidence: format!("{total_segments} segments audited, errors={error_count}"),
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
            status: warn_state.into(),
            evidence: format!("warnings={warning_count} (style/drift/rhythm)"),
        },
        CriterionStatus {
            id: "AC-05".into(),
            name: "Книжный русский".into(),
            status: warn_state.into(),
            evidence: "Checked via rumorph spelling, typography, style_drift".into(),
        },
        CriterionStatus {
            id: "AC-06".into(),
            name: "Согласованность всей книги".into(),
            status: if glossary_matched == glossary_expected {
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
        total_segments,
        error_count,
        warning_count,
        criteria,
    })
}
