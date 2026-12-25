//! Deterministic EN glossary candidate indexer (`Biga73/translator` `memory/index.py`)
//! and preflight Bible character-gender verifier (`NW15D/sunny-narrator` `dict_review.py`,
//! optionally enhanced with `SergeyShk/enSyntax` dependency parsing).

use crate::gender::honorific_gender;
use crate::morph_qa::MorphEngine;
use crate::prompts_ru::normalize_gender;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

static ALPHA_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z’']+").expect("valid regex"));
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryCandidateItem {
    pub text: String,
    pub count: usize,
    pub kind: String, // "multiword" | "acronym" | "word" | "lowercase_term"
    pub sample_context: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GenderVerification {
    pub name_en: String,
    pub current_gender: Option<String>,
    pub inferred_gender: Option<String>,
    pub source: String, // "honorific" | "pronouns" | "ensyntax" | "ambiguous" | "none"
    pub he_votes: usize,
    pub she_votes: usize,
    #[serde(default)]
    pub they_votes: usize,
    pub contradiction: bool,
}

/// Deterministic EN candidate indexer (shared implementation lives in
/// `bookforge_core::glossary::index_en_text_candidates`, `F11`).
pub fn index_en_candidates(
    text: &str,
    _morph: &MorphEngine,
    min_count: usize,
    lowercase_min_count: usize,
    max_items: usize,
) -> Vec<GlossaryCandidateItem> {
    bookforge_core::glossary::index_en_text_candidates(
        text,
        min_count,
        lowercase_min_count,
        max_items,
    )
    .into_iter()
    .map(|c| GlossaryCandidateItem {
        text: c.text,
        count: c.count,
        kind: c.kind,
        sample_context: c.sample_context,
    })
    .collect()
}

/// Verifies character genders against the English source text using:
/// 1) Honorific titles (`Miss Raby` → `she`, `Mr. Smith` → `he`)
/// 2) 3rd-person singular pronouns in sentences mentioning ONLY that character
///    (`he/him/his` vs `she/her/hers`)
/// 3) Optional `ensyntax` dependency verification when `en_syntax_model` is provided.
pub fn verify_bible_genders_en(
    text: &str,
    characters: &[(String, Option<String>)],
    morph: &MorphEngine,
    #[cfg(feature = "syntax")] en_syntax: Option<&ensyntax::Parser>,
) -> Vec<GenderVerification> {
    const HONORIFICS: &[&str] = &[
        "mr",
        "mrs",
        "ms",
        "miss",
        "dr",
        "sir",
        "madam",
        "lord",
        "lady",
        "prof",
        "господин",
        "госпожа",
        "мистер",
        "миссис",
        "мисс",
        "доктор",
        "сэр",
        "лорд",
        "леди",
        "мадам",
    ];
    let char_heads: Vec<(String, Vec<String>, Option<String>)> = characters
        .iter()
        .filter_map(|(name, cur)| {
            let heads: Vec<String> = name
                .split_whitespace()
                .filter_map(|tok| {
                    let head = tok
                        .trim_matches(|c: char| !c.is_alphanumeric())
                        .to_lowercase();
                    if head.len() < 2 || HONORIFICS.contains(&head.as_str()) {
                        None
                    } else {
                        Some(head)
                    }
                })
                .collect();
            if heads.is_empty() {
                return None;
            }
            let norm_cur = cur
                .as_deref()
                .and_then(normalize_gender)
                .map(str::to_string);
            Some((name.clone(), heads, norm_cur))
        })
        .collect();

    let mut votes: HashMap<usize, (usize, usize, usize, bool)> = HashMap::new();

    // Paragraph boundaries reset pronoun resolution (`LIT-14`).
    for paragraph in text.split("\n\n") {
        let mut prev_single_char: Option<usize> = None;
        for sent in morph.split_sentences_en(paragraph) {
            let trimmed = sent.trim_start();
            let starts_dialogue = trimmed.starts_with('"')
                || trimmed.starts_with('“')
                || trimmed.starts_with('«')
                || trimmed.starts_with('—')
                || trimmed.starts_with('-');
            if starts_dialogue {
                prev_single_char = None;
            }
            let toks: Vec<String> = ALPHA_TOKEN_RE
                .find_iter(&sent)
                .map(|m| m.as_str().to_string())
                .collect();
            if toks.is_empty() {
                continue;
            }
            let lower_set: HashSet<String> = toks.iter().map(|t| t.to_lowercase()).collect();

            let mut present_chars: Vec<usize> = char_heads
                .iter()
                .enumerate()
                .filter(|(_, (_, heads, _))| heads.iter().any(|h| lower_set.contains(h)))
                .map(|(idx, _)| idx)
                .collect();
            present_chars.sort_unstable();
            present_chars.dedup();
            let first_lower = toks[0].to_lowercase();
            let starts_with_pronoun = matches!(
                first_lower.as_str(),
                "he" | "she" | "they" | "his" | "her" | "their" | "him" | "them"
            );
            let target_idx = match present_chars.as_slice() {
                [only] => {
                    prev_single_char = Some(*only);
                    *only
                }
                [] => {
                    // Carry the previous character only when the sentence is a
                    // pronoun-led continuation, never across a new subject.
                    match prev_single_char {
                        Some(prev) if starts_with_pronoun => prev,
                        _ => {
                            prev_single_char = None;
                            continue;
                        }
                    }
                }
                _ => {
                    prev_single_char = None;
                    continue;
                }
            };

            let mut he = 0usize;
            let mut she = 0usize;
            let mut they = 0usize;
            for (i, t) in toks.iter().enumerate() {
                let low = t.to_lowercase();
                let prev_low = i
                    .checked_sub(1)
                    .and_then(|p| toks.get(p))
                    .map(|p| p.to_lowercase());
                let is_object_pronoun = matches!(low.as_str(), "him" | "her" | "them")
                    && prev_low.as_deref().is_some_and(|p| {
                        matches!(
                            p,
                            "at" | "to"
                                | "for"
                                | "with"
                                | "on"
                                | "in"
                                | "of"
                                | "from"
                                | "about"
                                | "by"
                                | "near"
                                | "behind"
                                | "before"
                                | "after"
                                | "toward"
                                | "towards"
                        )
                    });
                if is_object_pronoun {
                    continue;
                }
                match low.as_str() {
                    "he" | "him" | "his" | "himself" => he += 1,
                    "she" | "her" | "hers" | "herself" => she += 1,
                    "they" | "them" | "their" | "theirs" | "themselves" => they += 1,
                    _ => {}
                }
            }
            if he == 0 && she == 0 && they == 0 {
                continue;
            }

            #[cfg(feature = "syntax")]
            let mut used_syntax = false;
            #[cfg(not(feature = "syntax"))]
            let used_syntax = false;
            #[cfg(feature = "syntax")]
            if let Some(parser) = en_syntax {
                let analyzed: Vec<(String, String, String)> = toks
                    .iter()
                    .map(|f| {
                        let top = morph.en_dict().analyze(f).into_iter().next();
                        match top.and_then(|a| {
                            let tag = morph.en_dict().ud_tag(a.ud)?;
                            Some((a.lemma, tag.pos().to_string(), tag.feats_string()))
                        }) {
                            Some(t) => t,
                            None => (f.to_lowercase(), "X".to_string(), String::new()),
                        }
                    })
                    .collect();
                let words: Vec<ensyntax::Word<'_>> = toks
                    .iter()
                    .zip(analyzed.iter())
                    .map(|(f, (lemma, upos, feats))| {
                        ensyntax::Word::new(f.as_str(), upos.as_str(), feats.as_str())
                            .with_lemma(lemma.as_str())
                    })
                    .collect();
                let rels = parser.parse(&words);
                if rels
                    .iter()
                    .any(|r| matches!(r.deprel, "nsubj" | "nmod:poss"))
                {
                    used_syntax = true;
                }
            }

            let entry = votes.entry(target_idx).or_insert((0, 0, 0, false));
            entry.0 += he;
            entry.1 += she;
            entry.2 += they;
            if used_syntax {
                entry.3 = true;
            }
        }
    }

    char_heads
        .into_iter()
        .enumerate()
        .map(|(idx, (name_en, _, current_gender))| {
            if let Some(hg) = honorific_gender(&name_en) {
                let contradiction = current_gender
                    .as_deref()
                    .is_some_and(|c| matches!(c, "he" | "she") && c != hg);
                return GenderVerification {
                    name_en,
                    current_gender,
                    inferred_gender: Some(hg.to_string()),
                    source: "honorific".into(),
                    he_votes: 0,
                    she_votes: 0,
                    they_votes: 0,
                    contradiction,
                };
            }
            let (he_votes, she_votes, they_votes, used_syntax) =
                votes.get(&idx).copied().unwrap_or((0, 0, 0, false));
            let total = he_votes + she_votes + they_votes;
            let ratio = |n: usize| n as f64 / total as f64;
            let (inferred, source) = if total >= 3 && ratio(he_votes) >= 0.75 {
                (
                    Some("he".into()),
                    if used_syntax { "ensyntax" } else { "pronouns" },
                )
            } else if total >= 3 && ratio(she_votes) >= 0.75 {
                (
                    Some("she".into()),
                    if used_syntax { "ensyntax" } else { "pronouns" },
                )
            } else if total >= 3 && ratio(they_votes) >= 0.75 {
                (
                    Some("they".into()),
                    if used_syntax { "ensyntax" } else { "pronouns" },
                )
            } else if total > 0 {
                (None, "ambiguous")
            } else {
                (None, "none")
            };
            let contradiction = current_gender
                .as_deref()
                .zip(inferred.as_deref())
                .is_some_and(|(c, inf)| matches!(c, "he" | "she" | "they") && c != inf);
            GenderVerification {
                name_en,
                current_gender,
                inferred_gender: inferred,
                source: source.into(),
                he_votes,
                she_votes,
                they_votes,
                contradiction,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_names_and_lowercase_terms() {
        let morph = MorphEngine::bundled().expect("bundled NLP");
        let text = "If I’d known. If I’m late. So As it happened, Dr. Arton stepped onto the alien clay. Arton knew the alien clay was alive. The alien clay shifted beneath Arton's boots. The Directorate watched.";
        let cands = index_en_candidates(text, &morph, 2, 2, 20);
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"Arton"), "got {texts:?}");
        assert!(texts.contains(&"alien clay"), "got {texts:?}");
        for noise in ["I’d", "I’m", "If", "So", "As"] {
            assert!(
                !texts.contains(&noise),
                "noise `{noise}` leaked into {texts:?}"
            );
        }
    }

    #[test]
    fn verifies_gender_via_honorific_and_pronouns() {
        let morph = MorphEngine::bundled().expect("bundled NLP");
        let text = "Juna sighed. She checked her suit. She knew her air was low. Juna waited. Miss Raby smiled.";
        let chars = vec![
            ("Juna".to_string(), Some("male".to_string())),
            ("Miss Raby".to_string(), None),
        ];
        #[cfg(feature = "syntax")]
        let res = {
            let model_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("models")
                .join("en-syntax.bin");
            let parser = if model_path.exists() {
                ensyntax::Parser::from_path(&model_path).ok()
            } else {
                None
            };
            verify_bible_genders_en(text, &chars, &morph, parser.as_ref())
        };
        #[cfg(not(feature = "syntax"))]
        let res = verify_bible_genders_en(text, &chars, &morph);

        let juna = res.iter().find(|v| v.name_en == "Juna").unwrap();
        assert_eq!(juna.inferred_gender.as_deref(), Some("she"));
        assert!(juna.contradiction);
        let raby = res.iter().find(|v| v.name_en == "Miss Raby").unwrap();
        assert_eq!(raby.inferred_gender.as_deref(), Some("she"));
        assert_eq!(raby.source, "honorific");
    }
}

#[cfg(test)]
mod wave4_tests {
    use super::*;

    #[test]
    fn f46_he_is_not_attributed_to_previous_character() {
        let morph = MorphEngine::bundled().expect("bundled NLP");
        let chars = vec![("Juna".to_string(), Some("female".to_string()))];
        let text = "Juna entered. The man smiled at her. He waved.";
        #[cfg(feature = "syntax")]
        let res = {
            let model_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("models")
                .join("en-syntax.bin");
            let parser = if model_path.exists() {
                ensyntax::Parser::from_path(&model_path).ok()
            } else {
                None
            };
            verify_bible_genders_en(text, &chars, &morph, parser.as_ref())
        };
        #[cfg(not(feature = "syntax"))]
        let res = verify_bible_genders_en(text, &chars, &morph);
        let juna = res.iter().find(|v| v.name_en == "Juna").unwrap();
        assert_ne!(juna.inferred_gender.as_deref(), Some("he"));
        assert!(!juna.contradiction);
        assert_eq!(
            juna.he_votes, 0,
            "he must not be attributed to Juna: {juna:?}"
        );
    }

    #[test]
    fn lit14_full_name_index_and_they_votes() {
        let morph = MorphEngine::bundled().expect("bundled NLP");
        let text = "Maria Ivanova entered. Maria smiled. She waved. She nodded. She left.";
        let chars = vec![("Maria Ivanova".to_string(), Some("female".to_string()))];
        #[cfg(feature = "syntax")]
        let res = verify_bible_genders_en(text, &chars, &morph, None);
        #[cfg(not(feature = "syntax"))]
        let res = verify_bible_genders_en(text, &chars, &morph);
        assert_eq!(res[0].inferred_gender.as_deref(), Some("she"));
        assert_eq!(res[0].she_votes, 3);

        let text = "Alex entered. They smiled. They nodded. They waved.";
        let chars = vec![("Alex".to_string(), Some("they".to_string()))];
        #[cfg(feature = "syntax")]
        let res = verify_bible_genders_en(text, &chars, &morph, None);
        #[cfg(not(feature = "syntax"))]
        let res = verify_bible_genders_en(text, &chars, &morph);
        assert_eq!(res[0].they_votes, 3);
        assert_eq!(res[0].inferred_gender.as_deref(), Some("they"));
    }
}

#[cfg(test)]
mod f11_tests {
    use super::*;

    #[test]
    fn f11_shared_en_candidate_indexer_matches_core() {
        let morph = MorphEngine::bundled().expect("bundled NLP");
        let text = "Dr. Arton stepped onto the alien clay. Arton knew the alien clay was alive. The alien clay shifted beneath Arton's boots. The Directorate watched.";
        let from_ru_qa = index_en_candidates(text, &morph, 2, 2, 20);
        let from_core = bookforge_core::glossary::index_en_text_candidates(text, 2, 2, 20);
        let ru_qa_texts: Vec<String> = from_ru_qa.iter().map(|c| c.text.clone()).collect();
        let core_texts: Vec<String> = from_core.iter().map(|c| c.text.clone()).collect();
        assert_eq!(ru_qa_texts, core_texts);
    }
}
