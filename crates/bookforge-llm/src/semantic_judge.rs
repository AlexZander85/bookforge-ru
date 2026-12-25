//! Count-guided 1-word semantic judge adapted from `Biga73/translator`
//! (`semantic.py`), using accurate `anyseg` EN/RU sentence counts from
//! `bookforge-ru-qa` to cut silent omission misses drastically.

use crate::{CompletionRequest, LlmError, LlmProvider, RequestMetadata, ResponseFormat};
use bookforge_ru_qa::MorphEngine;

pub const SEMANTIC_JUDGE_SYSTEM: &str = "\
You compare an English passage with its Russian translation. \
Answer with exactly one word: yes or no.

Count the sentences in the English and look for each of them in the Russian. \
A sentence or clause of the English that has no counterpart in the Russian makes \
the translation incomplete. Two short English sentences merged into one Russian \
sentence is not a loss: judge the statements, not the numbering.

Answer no when:
- at least one sentence or clause of the English is missing in the Russian;
- the Russian is not a translation: it answers, comments, greets, or explains;
- the Russian is a fragment or stub;
- the Russian is in English or another language.

Answer yes when the Russian carries the meaning of the English, even if it is \
more compact, uses different punctuation, keeps a name/number in English, adds \
a clarifying pronoun or preposition, or merges two English sentences while keeping both statements.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticVerdict {
    Yes,
    No,
    Unknown,
}

pub fn build_semantic_judge_user(src: &str, tgt: &str, morph: &MorphEngine) -> String {
    let en_count = morph.count_sentences_en(src);
    let ru_count = morph.count_sentences_ru(tgt);
    format!(
        "EN ({en_count} sentences): {src}\nRU ({ru_count} sentences): {tgt}\nDoes the RU carry the meaning of the EN?"
    )
}

pub fn parse_semantic_verdict(text: &str) -> SemanticVerdict {
    let low = text.trim().to_ascii_lowercase();
    if low.starts_with('y') {
        SemanticVerdict::Yes
    } else if low.starts_with('n') {
        SemanticVerdict::No
    } else {
        SemanticVerdict::Unknown
    }
}

pub async fn judge_pair_semantic<P: LlmProvider>(
    provider: &P,
    morph: &MorphEngine,
    src: &str,
    tgt: &str,
) -> Result<SemanticVerdict, LlmError> {
    let req = CompletionRequest {
        system: SEMANTIC_JUDGE_SYSTEM.to_string(),
        user: build_semantic_judge_user(src, tgt, morph),
        response_format: ResponseFormat::Text,
        temperature: 0.0,
        max_output_tokens: Some(8),
        metadata: RequestMetadata::default(),
    };
    let resp = provider.complete(req).await?;
    Ok(parse_semantic_verdict(&resp.content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_yes_no_unknown() {
        assert_eq!(parse_semantic_verdict("yes"), SemanticVerdict::Yes);
        assert_eq!(parse_semantic_verdict("No."), SemanticVerdict::No);
        assert_eq!(parse_semantic_verdict("maybe"), SemanticVerdict::Unknown);
    }

    #[test]
    fn prompt_includes_accurate_anyseg_counts() {
        let morph = MorphEngine::bundled().expect("bundled NLP");
        let prompt = build_semantic_judge_user(
            "Dr. Smith arrived at 5 p.m. He sat down.",
            "Доктор Смит приехал в 17:00. Он сел.",
            &morph,
        );
        assert!(prompt.contains("EN (2 sentences):"));
        assert!(prompt.contains("RU (2 sentences):"));
    }
}
