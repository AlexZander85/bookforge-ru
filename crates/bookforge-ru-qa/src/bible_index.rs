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

static PHRASE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Z][A-Za-z’'\-]*(?:[ \t]+(?:of|the|de|da|di|du|van|von|la|le)[ \t]+[A-Z][A-Za-z’'\-]*|[ \t]+[A-Z][A-Za-z’'\-]*)+")
        .expect("valid regex")
});
static CAP_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z][A-Za-z’'\-]*").expect("valid regex"));
static LOWER_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[a-z][a-z’'\-]{2,}\b").expect("valid regex"));
static ALPHA_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z’']+").expect("valid regex"));

const STOPWORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "and",
    "or",
    "but",
    "in",
    "on",
    "at",
    "by",
    "for",
    "from",
    "with",
    "of",
    "to",
    "into",
    "over",
    "under",
    "about",
    "against",
    "between",
    "through",
    "during",
    "above",
    "below",
    "up",
    "down",
    "out",
    "off",
    "than",
    "what",
    "why",
    "how",
    "who",
    "whom",
    "whose",
    "which",
    "where",
    "when",
    "while",
    "after",
    "before",
    "then",
    "now",
    "here",
    "there",
    "yes",
    "no",
    "oh",
    "ah",
    "well",
    "just",
    "only",
    "even",
    "also",
    "not",
    "never",
    "always",
    "often",
    "if",
    "so",
    "as",
    "yet",
    "still",
    "perhaps",
    "maybe",
    "however",
    "although",
    "though",
    "because",
    "until",
    "unless",
    "since",
    "once",
    "almost",
    "sometimes",
    "instead",
    "meanwhile",
    "suddenly",
    "finally",
    "actually",
    "really",
    "very",
    "too",
    "quite",
    "rather",
    "either",
    "neither",
    "both",
    "all",
    "any",
    "some",
    "many",
    "most",
    "more",
    "less",
    "few",
    "several",
    "each",
    "every",
    "such",
    "another",
    "other",
    "same",
    "own",
    "much",
    "enough",
    "again",
    "something",
    "someone",
    "somebody",
    "nothing",
    "nobody",
    "everyone",
    "everybody",
    "everything",
    "anything",
    "anyone",
    "anybody",
    "somewhere",
    "nowhere",
    "everywhere",
    "anywhere",
    "he",
    "she",
    "it",
    "they",
    "we",
    "you",
    "i",
    "his",
    "her",
    "their",
    "my",
    "your",
    "our",
    "its",
    "him",
    "them",
    "us",
    "me",
    "this",
    "that",
    "these",
    "those",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "being",
    "have",
    "has",
    "had",
    "do",
    "does",
    "did",
    "can",
    "could",
    "will",
    "would",
    "shall",
    "should",
    "may",
    "might",
    "must",
    "one",
    "two",
    "three",
    "said",
    "say",
    "says",
    "knew",
    "know",
    "think",
    "thought",
    "made",
    "make",
    "came",
    "come",
    "went",
    "going",
    "got",
    "get",
    "looked",
    "look",
    "saw",
    "see",
    "told",
    "tell",
    "asked",
    "ask",
    "let",
    "like",
    "take",
    "give",
    "go",
    "back",
    "okay",
    "ok",
    "right",
    "please",
    "thank",
    "thanks",
    "good",
    "great",
    "true",
    "false",
    "wait",
    "stop",
    "hold",
    "mr",
    "mrs",
    "ms",
    "dr",
    "prof",
    "sir",
    "madam",
    "miss",
    "lord",
    "lady",
    "chapter",
    "part",
    "book",
    // Contractions
    "i'd",
    "i'm",
    "i'll",
    "i've",
    "it's",
    "it'd",
    "it'll",
    "he's",
    "he'd",
    "he'll",
    "she's",
    "she'd",
    "she'll",
    "we're",
    "we'd",
    "we'll",
    "we've",
    "they're",
    "they'd",
    "they'll",
    "they've",
    "you're",
    "you'd",
    "you'll",
    "you've",
    "that's",
    "there's",
    "here's",
    "what's",
    "who's",
    "let's",
    "don't",
    "doesn't",
    "didn't",
    "can't",
    "couldn't",
    "won't",
    "wouldn't",
    "shouldn't",
    "isn't",
    "aren't",
    "wasn't",
    "weren't",
    "haven't",
    "hasn't",
    "hadn't",
    "ain't",
];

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
    pub contradiction: bool,
}

fn is_stopword(s: &str) -> bool {
    let low = s.to_lowercase().replace('’', "'");
    if STOPWORDS.contains(&low.as_str()) {
        return true;
    }
    low.split_whitespace().all(|w| STOPWORDS.contains(&w))
}

fn strip_possessive(raw: &str) -> &str {
    raw.trim_end_matches("’s")
        .trim_end_matches("'s")
        .trim_end_matches(['’', '\'', '-', '.'])
}

fn snippet(s: &str) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let head: String = chars.by_ref().take(200).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Deterministic EN candidate indexer combining capitalized proper names,
/// multi-word entities, acronyms, and lowercase 2-word domain terms
/// (like `alien clay`, `heavy water`).
pub fn index_en_candidates(
    text: &str,
    morph: &MorphEngine,
    min_count: usize,
    lowercase_min_count: usize,
    max_items: usize,
) -> Vec<GlossaryCandidateItem> {
    let mut lower_counts: HashMap<String, usize> = HashMap::new();
    for m in LOWER_WORD_RE.find_iter(text) {
        *lower_counts.entry(m.as_str().to_string()).or_insert(0) += 1;
    }

    let mut counts: HashMap<String, (String, usize, &'static str, String)> = HashMap::new();
    let mut bigram_counts: HashMap<String, (usize, String)> = HashMap::new();

    for sent in morph.split_sentences_en(text) {
        let mut phrase_spans = Vec::new();
        for m in PHRASE_RE.find_iter(&sent) {
            let cleaned = strip_possessive(m.as_str()).trim();
            if cleaned.split_whitespace().count() < 2 || is_stopword(cleaned) {
                continue;
            }
            let key = cleaned.to_lowercase();
            let entry = counts
                .entry(key)
                .or_insert_with(|| (cleaned.to_string(), 0, "multiword", snippet(&sent)));
            entry.1 += 1;
            phrase_spans.push((m.start(), m.end()));
        }

        for m in CAP_WORD_RE.find_iter(&sent) {
            if phrase_spans
                .iter()
                .any(|(s, e)| m.start() >= *s && m.end() <= *e)
            {
                continue;
            }
            let cleaned = strip_possessive(m.as_str()).trim();
            if cleaned.len() < 2 || is_stopword(cleaned) {
                continue;
            }
            let is_sent_start = !sent[..m.start()].chars().any(|c| c.is_ascii_alphabetic());
            if is_sent_start && lower_counts.contains_key(&cleaned.to_lowercase()) {
                continue;
            }
            let kind = if cleaned.chars().all(|c| c.is_ascii_uppercase()) {
                "acronym"
            } else {
                "word"
            };
            let key = cleaned.to_lowercase();
            let entry = counts
                .entry(key)
                .or_insert_with(|| (cleaned.to_string(), 0, kind, snippet(&sent)));
            entry.1 += 1;
        }

        if lowercase_min_count > 0 {
            let lower_toks: Vec<&str> =
                LOWER_WORD_RE.find_iter(&sent).map(|m| m.as_str()).collect();
            for win in lower_toks.windows(2) {
                if is_stopword(win[0]) || is_stopword(win[1]) {
                    continue;
                }
                let bg = format!("{} {}", win[0], win[1]);
                let entry = bigram_counts
                    .entry(bg)
                    .or_insert_with(|| (0, snippet(&sent)));
                entry.0 += 1;
            }
        }
    }

    let mut out: Vec<GlossaryCandidateItem> = counts
        .into_values()
        .filter(|(_, c, _, _)| *c >= min_count.max(1))
        .map(
            |(text, count, kind, sample_context)| GlossaryCandidateItem {
                text,
                count,
                kind: kind.to_string(),
                sample_context,
            },
        )
        .collect();

    if lowercase_min_count > 0 {
        for (bg, (count, sample_context)) in bigram_counts {
            if count >= lowercase_min_count {
                out.push(GlossaryCandidateItem {
                    text: bg,
                    count,
                    kind: "lowercase_term".to_string(),
                    sample_context,
                });
            }
        }
    }

    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.text.cmp(&b.text)));
    out.truncate(max_items);
    out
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
    let char_heads: Vec<(String, String, Option<String>)> = characters
        .iter()
        .filter_map(|(name, cur)| {
            let head = name
                .split_whitespace()
                .last()?
                .trim_matches('.')
                .to_lowercase();
            if head.len() < 2 {
                return None;
            }
            let norm_cur = cur
                .as_deref()
                .and_then(normalize_gender)
                .map(str::to_string);
            Some((name.clone(), head, norm_cur))
        })
        .collect();

    let mut votes: HashMap<usize, (usize, usize, bool)> = HashMap::new();
    let mut prev_single_char: Option<usize> = None;

    for sent in morph.split_sentences_en(text) {
        let toks: Vec<String> = ALPHA_TOKEN_RE
            .find_iter(&sent)
            .map(|m| m.as_str().to_string())
            .collect();
        let lower_set: HashSet<String> = toks.iter().map(|t| t.to_lowercase()).collect();

        let present_chars: Vec<usize> = char_heads
            .iter()
            .enumerate()
            .filter(|(_, (_, head, _))| lower_set.contains(head))
            .map(|(idx, _)| idx)
            .collect();
        let target_idx = match present_chars.as_slice() {
            [only] => {
                prev_single_char = Some(*only);
                *only
            }
            [] => match prev_single_char {
                Some(prev) => prev,
                None => continue,
            },
            _ => {
                prev_single_char = None;
                continue;
            }
        };

        let mut he = 0usize;
        let mut she = 0usize;
        for t in &toks {
            match t.to_lowercase().as_str() {
                "he" | "him" | "his" | "himself" => he += 1,
                "she" | "her" | "hers" | "herself" => she += 1,
                _ => {}
            }
        }
        if he == 0 && she == 0 {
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
                .any(|r| matches!(r.deprel, "nsubj" | "nmod:poss" | "obj"))
            {
                used_syntax = true;
            }
        }

        let entry = votes.entry(target_idx).or_insert((0, 0, false));
        entry.0 += he;
        entry.1 += she;
        if used_syntax {
            entry.2 = true;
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
                    contradiction,
                };
            }
            let (he_votes, she_votes, used_syntax) =
                votes.get(&idx).copied().unwrap_or((0, 0, false));
            let total = he_votes + she_votes;
            let (inferred, source) = if total >= 3 && (he_votes as f64 / total as f64) >= 0.75 {
                (
                    Some("he".into()),
                    if used_syntax { "ensyntax" } else { "pronouns" },
                )
            } else if total >= 3 && (she_votes as f64 / total as f64) >= 0.75 {
                (
                    Some("she".into()),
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
                .is_some_and(|(c, inf)| matches!(c, "he" | "she") && c != inf);
            GenderVerification {
                name_en,
                current_gender,
                inferred_gender: inferred,
                source: source.into(),
                he_votes,
                she_votes,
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
