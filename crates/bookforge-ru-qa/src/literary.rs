use crate::{MqmDimension, RuQaFinding, Severity};

pub mod adaptive;
pub mod cohesion;
pub mod events;
pub mod guard;
pub mod motifs;
pub mod naturalness;
pub mod parallel;
pub mod rhythm;
#[cfg(feature = "syntax")]
pub mod semantic;
mod speaker_hmm;
pub mod speakers;
pub mod transfer;
pub mod translationese;
pub mod utility;

fn warning(code: &str, message: impl Into<String>, snippet: &str) -> RuQaFinding {
    RuQaFinding {
        code: code.into(),
        dimension: MqmDimension::Accuracy,
        severity: Severity::Warning,
        message: message.into(),
        snippet: snippet.chars().take(120).collect(),
    }
}
