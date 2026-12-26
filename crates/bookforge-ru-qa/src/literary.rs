use crate::{MqmDimension, RuQaFinding, Severity};

pub mod events;
pub mod motifs;
pub mod naturalness;
mod speaker_hmm;
pub mod speakers;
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
