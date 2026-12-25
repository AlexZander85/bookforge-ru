//! Character gender agreement checking & preflight Bible verification,
//! adapted from `NW15D/sunny-narrator` (`gender_check.py` + `dict_review.py`):
//! - Slavic past-tense/short-adj ending cross-check (`сказал` vs `сказала`,
//!   handling reflexive `-ся`/`-сь` and ignoring neuter impersonal forms)
//! - Quote/colon clause barriers (prevents attribution across dialogue quotes)
//! - Honorific preflight (`Mr./Sir/Lord/Мистер` → `he`, `Mrs./Miss/Ms./Леди` → `she`)
//! - Optional `rusyntax` (`ru-syntax.bin`) / `ensyntax` (`en-syntax.bin`)
//!   dependency-parser hooks (enabled with `--features syntax`).

use crate::prompts_ru::normalize_gender;
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

const SLAVIC_CONSONANTS: &[char] = &[
    'б', 'в', 'г', 'д', 'ж', 'з', 'й', 'к', 'л', 'м', 'н', 'п', 'р', 'с', 'т', 'ф', 'х', 'ц', 'ч',
    'ш', 'щ',
];
const BARRIER_CHARS: &[char] = &['"', '«', '»', '„', '“', '”', ':', ';'];
const HONORIFIC_HE: &[&str] = &[
    "mr",
    "sir",
    "lord",
    "master",
    "mister",
    "signor",
    "monsieur",
    "herr",
    "don",
    "господин",
    "мистер",
    "сэр",
    "лорд",
];
const HONORIFIC_SHE: &[&str] = &[
    "mrs",
    "miss",
    "ms",
    "lady",
    "madam",
    "madame",
    "mademoiselle",
    "frau",
    "signora",
    "госпожа",
    "миссис",
    "мисс",
    "леди",
    "мадам",
];

static WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[А-Яа-яЁё]+").expect("valid regex"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenderIssue {
    pub character_ru: String,
    pub expected_gender: String,
    pub verb: String,
    pub found_gender: String,
}

/// Infers `"Masc"` or `"Fem"` from a Russian past-tense verb or short adjective
/// ending (after stripping reflexive `-ся`/`-сь`).
pub fn slavic_form_gender(word: &str) -> Option<&'static str> {
    let mut w = word.trim().to_lowercase();
    if w.chars().count() < 3 {
        return None;
    }
    if (w.ends_with("ся") || w.ends_with("сь")) && w.chars().count() > 3 {
        let new_len = w.len() - "ся".len();
        w.truncate(new_len);
    }
    if w.ends_with('а') {
        return Some("Fem");
    }
    let last = w.chars().next_back()?;
    if SLAVIC_CONSONANTS.contains(&last) {
        return Some("Masc");
    }
    None
}

/// Reliable gender cue from an honorific title at the start of a name (`Miss Raby` → `"she"`).
pub fn honorific_gender(name: &str) -> Option<&'static str> {
    let mut parts = name.split_whitespace();
    let first = parts.next()?.trim_matches('.').to_lowercase();
    let _second = parts.next()?; // Must be at least two tokens (`Miss Raby`, not standalone `Miss`).
    if HONORIFIC_HE.contains(&first.as_str()) {
        Some("he")
    } else if HONORIFIC_SHE.contains(&first.as_str()) {
        Some("she")
    } else {
        None
    }
}

/// Fast heuristic check for `<Subject> ... <past-tense verb>` slips
/// respecting quote/colon barriers (`«Привет», — спросил он` won't attribute
/// across quotes). Uses `rumorph` UPOS (`VERB`/`AUX`/`ADJ`) so nouns ending
/// in `-л` (`Вашти стол.`) are never mistaken for verbs (`F42`).
pub fn check_adjacent_gender_slips(
    text: &str,
    characters: &[(String, String)],
) -> Vec<GenderIssue> {
    match crate::morph_qa::MorphEngine::bundled() {
        Ok(morph) => check_adjacent_gender_slips_with_morph(text, characters, &morph),
        Err(_) => Vec::new(),
    }
}

pub fn check_adjacent_gender_slips_with_morph(
    text: &str,
    characters: &[(String, String)],
    morph: &crate::morph_qa::MorphEngine,
) -> Vec<GenderIssue> {
    let char_map = build_character_map(characters);
    if char_map.is_empty() {
        return Vec::new();
    }

    let mut issues = Vec::new();
    for clause in text
        .split(|c: char| BARRIER_CHARS.contains(&c) || matches!(c, '.' | '!' | '?' | '…' | '\n'))
    {
        let tokens: Vec<&str> = WORD_RE.find_iter(clause).map(|m| m.as_str()).collect();
        for (i, subj) in tokens.iter().enumerate() {
            // Only treat capitalized subjects as proper names.
            if !subj.chars().next().is_some_and(char::is_uppercase) {
                continue;
            }
            let Some(&expected) = char_map.get(&subj.to_lowercase()) else {
                continue;
            };
            for verb in tokens.iter().skip(i + 1).take(4) {
                let v_low = verb.to_lowercase();
                if !is_ru_verb_or_adj(&v_low, morph) {
                    continue;
                }
                let Some(found) = slavic_form_gender(&v_low) else {
                    continue;
                };
                let wrong = match expected {
                    "she" => found == "Masc",
                    "he" => found == "Fem",
                    "they" => true,
                    _ => false,
                };
                if wrong {
                    issues.push(GenderIssue {
                        character_ru: subj.to_string(),
                        expected_gender: expected.to_string(),
                        verb: verb.to_string(),
                        found_gender: found.to_string(),
                    });
                }
                break;
            }
        }
    }
    issues
}

/// `LIT-14`: first-person past-tense agreement (`я подошёл` vs narrator `f`).
pub fn check_first_person_gender_slips(text: &str, narrator_gender: &str) -> Vec<GenderIssue> {
    match crate::morph_qa::MorphEngine::bundled() {
        Ok(morph) => check_first_person_gender_slips_with_morph(text, narrator_gender, &morph),
        Err(_) => Vec::new(),
    }
}

pub fn check_first_person_gender_slips_with_morph(
    text: &str,
    narrator_gender: &str,
    morph: &crate::morph_qa::MorphEngine,
) -> Vec<GenderIssue> {
    let Some(expected) = normalize_gender(narrator_gender) else {
        return Vec::new();
    };
    if !matches!(expected, "he" | "she" | "they") {
        return Vec::new();
    }
    // Strip direct speech so another character's quoted replica (`«Я сказал»`)
    // never triggers a false slip under a female first-person narrator.
    let narrative = crate::ru_features_qa::strip_direct_speech(text);
    let mut issues = Vec::new();
    for clause in narrative
        .split(|c: char| BARRIER_CHARS.contains(&c) || matches!(c, '.' | '!' | '?' | '…' | '\n'))
    {
        let tokens: Vec<&str> = WORD_RE.find_iter(clause).map(|m| m.as_str()).collect();
        for (i, token) in tokens.iter().enumerate() {
            if token.to_lowercase() != "я" {
                continue;
            }
            let mut matched = false;
            // Forward scan (`я проснулся`, plus coordinated `я ... и видел`).
            for verb in tokens.iter().skip(i + 1).take(5) {
                let v_low = verb.to_lowercase();
                if matches!(
                    v_low.as_str(),
                    "он" | "она" | "оно" | "мы" | "вы" | "ты" | "они"
                ) {
                    break;
                }
                if !is_ru_past_verb_or_short_adj(&v_low, morph) {
                    continue;
                }
                let Some(found) = slavic_form_gender(&v_low) else {
                    continue;
                };
                let wrong = match expected {
                    "she" => found == "Masc",
                    "he" => found == "Fem",
                    "they" => true,
                    _ => false,
                };
                if wrong {
                    issues.push(GenderIssue {
                        character_ru: "я".to_string(),
                        expected_gender: expected.to_string(),
                        verb: verb.to_string(),
                        found_gender: found.to_string(),
                    });
                }
                matched = true;
                break;
            }
            if matched {
                continue;
            }
            // Backward scan for inverted attribution (`сказал я`, `решил я`, `проговорил я`).
            for verb in tokens.iter().take(i).rev().take(3) {
                let v_low = verb.to_lowercase();
                if matches!(
                    v_low.as_str(),
                    "и" | "а"
                        | "но"
                        | "что"
                        | "чтобы"
                        | "когда"
                        | "если"
                        | "хотя"
                        | "он"
                        | "она"
                        | "оно"
                        | "мы"
                        | "вы"
                        | "ты"
                        | "они"
                ) {
                    break;
                }
                if !is_ru_past_verb_or_short_adj(&v_low, morph) {
                    continue;
                }
                let Some(found) = slavic_form_gender(&v_low) else {
                    continue;
                };
                let wrong = match expected {
                    "she" => found == "Masc",
                    "he" => found == "Fem",
                    "they" => true,
                    _ => false,
                };
                if wrong {
                    issues.push(GenderIssue {
                        character_ru: "я".to_string(),
                        expected_gender: expected.to_string(),
                        verb: verb.to_string(),
                        found_gender: found.to_string(),
                    });
                }
                break;
            }
        }
    }
    issues
}

/// Flag masculine case inflections appended to indeclinable female surnames
/// ending in a consonant (e.g. `Умбар` -> `Умбара`/`Умбару`/`Умбаром`).
pub fn check_indeclinable_female_surnames(text: &str, names: &[String]) -> Vec<crate::RuQaFinding> {
    if text.trim().is_empty() || names.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for raw in names {
        let name = raw.trim();
        let last_word = name.split_whitespace().last().unwrap_or(name);
        if last_word.chars().count() < 4 || last_word.contains('-') {
            continue;
        }
        let Some(last_char) = last_word.chars().last().map(|c| c.to_ascii_lowercase()) else {
            continue;
        };
        let last_lower = last_word.to_lowercase();
        if last_lower
            .chars()
            .last()
            .is_none_or(|c| !SLAVIC_CONSONANTS.contains(&c))
        {
            let _ = last_char;
            continue;
        }
        let escaped = regex::escape(&last_lower);
        let Ok(re) = Regex::new(&format!(r"(?iu)\b({escaped}(?:а|у|е|ом|ым|ою))\b"))
        else {
            continue;
        };
        for m in re.find_iter(text) {
            let hit = m.as_str();
            findings.push(crate::RuQaFinding {
                code: "NAME-BAD-DECLENSION".into(),
                dimension: crate::MqmDimension::Fluency,
                severity: crate::Severity::Warning,
                message: format!(
                    "Indeclinable female surname '{last_word}' must not be declined as '{hit}'"
                ),
                snippet: hit.to_string(),
            });
        }
    }
    findings
}

fn is_ru_verb_or_adj(word: &str, morph: &crate::morph_qa::MorphEngine) -> bool {
    morph.ru_dict().analyze(word).iter().any(|p| {
        morph
            .ru_dict()
            .ud_tag(p.ud)
            .is_some_and(|tag| matches!(tag.pos(), "VERB" | "AUX" | "ADJ"))
    })
}

/// First-person gender check (`я ждал` vs `я ждала`) must inspect only
/// singular past-tense verbs or short adjectives — never present/future plurals
/// (`дадут`, `нравятся`) or full adjectives (`ближайший`).
fn is_ru_past_verb_or_short_adj(word: &str, morph: &crate::morph_qa::MorphEngine) -> bool {
    morph.ru_dict().analyze(word).iter().any(|p| {
        let Some(tag) = morph.ru_dict().ud_tag(p.ud) else {
            return false;
        };
        if tag.feat("Number") == Some("Plur") {
            return false;
        }
        match tag.pos() {
            "VERB" | "AUX" => {
                tag.feat("Tense") == Some("Past") && tag.feat("VerbForm") == Some("Fin")
            }
            "ADJ" => tag.feat("Variant") == Some("Short"),
            _ => false,
        }
    })
}

fn build_character_map(characters: &[(String, String)]) -> HashMap<String, &'static str> {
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
    let mut char_map: HashMap<String, &'static str> = HashMap::new();
    for (name, raw_g) in characters {
        let Some(g) = normalize_gender(raw_g) else {
            continue;
        };
        if !matches!(g, "he" | "she" | "they") {
            continue;
        }
        for token in name.split_whitespace() {
            let key = token
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if key.chars().count() < 2 || HONORIFICS.contains(&key.as_str()) {
                continue;
            }
            // Drop ambiguous tokens shared by characters of different genders.
            if char_map.get(&key).is_some_and(|&prev| prev != g) {
                char_map.remove(&key);
            } else {
                char_map.insert(key, g);
            }
        }
    }
    char_map
}

/// Full neural BiLSTM Russian dependency-parsed gender agreement checker
/// (`SergeyShk/ruSyntax` + `rumorph` + `anyseg`, zero Python/spaCy).
/// Catches both direct `nsubj`/`nsubj:pass` predicate mismatches AND
/// coordinated `conj` verb mismatches across long multi-clause sentences.
#[cfg(feature = "syntax")]
pub struct RuSyntaxChecker {
    parser: rusyntax::Parser,
}

#[cfg(feature = "syntax")]
impl RuSyntaxChecker {
    pub fn from_model_path(path: impl AsRef<std::path::Path>) -> Result<Self, String> {
        let parser = rusyntax::Parser::from_path(path)
            .map_err(|e| format!("rusyntax model load failed: {e}"))?;
        Ok(Self { parser })
    }

    pub fn from_model_bytes(data: &[u8]) -> Result<Self, String> {
        let parser = rusyntax::Parser::from_bytes(data)
            .map_err(|e| format!("rusyntax embedded model load failed: {e}"))?;
        Ok(Self { parser })
    }

    pub fn parser(&self) -> &rusyntax::Parser {
        &self.parser
    }

    pub fn check_text(
        &self,
        text: &str,
        characters: &[(String, String)],
        morph: &crate::morph_qa::MorphEngine,
    ) -> Vec<GenderIssue> {
        let char_map = build_character_map(characters);
        if char_map.is_empty() {
            return Vec::new();
        }

        let mut issues = Vec::new();
        for sent in morph.split_sentences_ru(text) {
            for clause in sent.split(|c: char| BARRIER_CHARS.contains(&c)) {
                let forms: Vec<String> = WORD_RE
                    .find_iter(clause)
                    .map(|m| m.as_str().to_string())
                    .collect();
                if forms.len() < 2 {
                    continue;
                }
                let analyzed: Vec<(String, String, String)> = forms
                    .iter()
                    .map(|f| {
                        let top = morph.ru_dict().analyze(f).into_iter().next();
                        match top.and_then(|a| {
                            let tag = morph.ru_dict().ud_tag(a.ud)?;
                            Some((a.lemma, tag.pos().to_string(), tag.feats_string()))
                        }) {
                            Some(t) => t,
                            None => (f.to_lowercase(), "X".to_string(), String::new()),
                        }
                    })
                    .collect();

                let words: Vec<rusyntax::Word<'_>> = forms
                    .iter()
                    .zip(analyzed.iter())
                    .map(|(f, (lemma, upos, feats))| {
                        rusyntax::Word::new(f.as_str(), upos.as_str(), feats.as_str())
                            .with_lemma(lemma.as_str())
                    })
                    .collect();
                let rels = self.parser.parse(&words);

                // Dative-experiencer verbs (`нравиться`, `казаться`, `сниться`)
                // frequently take an indeclinable proper name in Dative BEFORE
                // the actual Nominative subject (`Джессин нравился Дафид`).
                const DATIVE_EXPERIENCER_VERBS: &[&str] = &[
                    "нравиться",
                    "понравиться",
                    "казаться",
                    "показаться",
                    "сниться",
                    "присниться",
                    "хотеться",
                    "захотеться",
                    "приходиться",
                    "прийтись",
                    "удаться",
                    "удаваться",
                    "достаться",
                    "доставаться",
                    "надоесть",
                    "надоедать",
                ];
                let mut pred_owners: HashMap<usize, (String, &'static str)> = HashMap::new();
                for (i, rel) in rels.iter().enumerate() {
                    if !matches!(rel.deprel, "nsubj" | "nsubj:pass") || rel.head == 0 {
                        continue;
                    }
                    let subj = &forms[i];
                    if !subj.chars().next().is_some_and(char::is_uppercase) {
                        continue;
                    }
                    let head_idx = rel.head - 1;
                    if head_idx < analyzed.len()
                        && DATIVE_EXPERIENCER_VERBS.contains(&analyzed[head_idx].0.as_str())
                        && let Some(found_gender) =
                            slavic_form_gender(&forms[head_idx].to_lowercase())
                    {
                        let has_matching_other_subject =
                            forms.iter().enumerate().any(|(j, other)| {
                                if j == i || j == head_idx {
                                    return false;
                                }
                                let o_low = other.to_lowercase();
                                if let Some(&other_g) = char_map.get(&o_low) {
                                    return matches!(
                                        (other_g, found_gender),
                                        ("he", "Masc") | ("she", "Fem")
                                    );
                                }
                                analyzed[j].1 == "NOUN"
                                    && analyzed[j].2.contains("Case=Nom")
                                    && analyzed[j].2.contains(&format!("Gender={found_gender}"))
                            });
                        if has_matching_other_subject {
                            continue;
                        }
                    }
                    if let Some(&expected) = char_map.get(&subj.to_lowercase()) {
                        pred_owners.insert(rel.head, (subj.clone(), expected));
                    }
                }
                // Propagate subject ownership across coordinated verbs (`conj`)
                let base_owners: Vec<(usize, (String, &'static str))> =
                    pred_owners.iter().map(|(&k, v)| (k, v.clone())).collect();
                for (head_idx, owner) in base_owners {
                    for (i, rel) in rels.iter().enumerate() {
                        if rel.deprel == "conj" && rel.head == head_idx {
                            pred_owners.entry(i + 1).or_insert_with(|| owner.clone());
                        }
                    }
                }

                for (pred_1based, (subj, expected)) in pred_owners {
                    let i = pred_1based - 1;
                    if i >= forms.len() {
                        continue;
                    }
                    let (_, ref upos, ref feats) = analyzed[i];
                    if !matches!(upos.as_str(), "VERB" | "AUX" | "ADJ") {
                        continue;
                    }
                    if feats.contains("VerbForm=Conv") || feats.contains("VerbForm=Inf") {
                        continue;
                    }
                    let verb = &forms[i];
                    let v_low = verb.to_lowercase();
                    let looks_past_or_short = v_low.ends_with('л')
                        || v_low.ends_with("ла")
                        || v_low.ends_with("лся")
                        || v_low.ends_with("лась")
                        || feats.contains("Variant=Short");
                    if !looks_past_or_short {
                        continue;
                    }
                    let Some(found) = slavic_form_gender(&v_low) else {
                        continue;
                    };
                    let wrong = match expected {
                        "she" => found == "Masc",
                        "he" => found == "Fem",
                        "they" => true,
                        _ => false,
                    };
                    if wrong {
                        issues.push(GenderIssue {
                            character_ru: subj,
                            expected_gender: expected.to_string(),
                            verb: verb.clone(),
                            found_gender: found.to_string(),
                        });
                    }
                }
            }
        }
        issues
    }
}

#[cfg(all(test, feature = "syntax"))]
mod syntax_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn rusyntax_catches_long_clause_coordinated_gender_slip() {
        let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("models")
            .join("ru-syntax.bin");
        if !model_path.exists() {
            return;
        }
        let morph = crate::morph_qa::MorphEngine::bundled().expect("bundled NLP");
        let checker = RuSyntaxChecker::from_model_path(&model_path).expect("load ru-syntax.bin");
        let chars = vec![("Вашти".to_string(), "she".to_string())];
        let text = "Вашти посмотрела на дверь, подумала о плане и сказал тихо.";
        let issues = checker.check_text(text, &chars, &morph);
        assert!(
            issues
                .iter()
                .any(|i| i.verb == "сказал" && i.expected_gender == "she"),
            "expected slip on `сказал`, got {issues:?}"
        );

        // Live pilot regression from The Mercy of Gods (Chapter 2):
        // indeclinable female name in Dative before a masculine subject.
        let pilot_chars = vec![
            ("Джессин".to_string(), "she".to_string()),
            ("Дафид".to_string(), "he".to_string()),
        ];
        let dative =
            "Джессин нравился Дафид — где бы он ни был сегодня вечером — своей тихой полезностью.";
        let dative_issues = checker.check_text(dative, &pilot_chars, &morph);
        assert!(
            dative_issues.is_empty(),
            "false gender slip on dative experiencer: {dative_issues:?}"
        );
    }
}

#[cfg(test)]
mod gender_tests {
    use super::*;

    #[test]
    fn f42_upos_prevents_noun_false_positive_and_catches_verb() {
        let chars = vec![("Вашти".to_string(), "she".to_string())];
        let noun = check_adjacent_gender_slips("Вашти стол.", &chars);
        assert!(noun.is_empty(), "стол is NOUN: {noun:?}");
        let verb = check_adjacent_gender_slips("Вашти тихо сказал.", &chars);
        assert_eq!(verb.len(), 1);
        assert_eq!(verb[0].verb, "сказал");
    }

    #[test]
    fn lit14_first_person_narrator_gender_and_full_name_index() {
        let slip = check_first_person_gender_slips("Я подошёл к двери.", "f");
        assert_eq!(slip.len(), 1);
        assert_eq!(slip[0].verb, "подошёл");
        assert!(check_first_person_gender_slips("Я подошла к двери.", "f").is_empty());
        let chars = vec![("Мария Иванова".to_string(), "she".to_string())];
        let by_first = check_adjacent_gender_slips("Мария сказал тихо.", &chars);
        assert_eq!(by_first.len(), 1);

        // Shroud regression: non-past / full adjectives must not trigger,
        // while genuine masculine past tense for female narrator MUST trigger.
        assert!(
            check_first_person_gender_slips("Они поймут, чего я хочу, и дадут мне шанс.", "f")
                .is_empty()
        );
        assert!(check_first_person_gender_slips("Я нравятся им.", "f").is_empty());
        assert!(check_first_person_gender_slips("Я ближайший помощник.", "f").is_empty());
        assert_eq!(check_first_person_gender_slips("Я ждал.", "f").len(), 1);
        assert_eq!(
            check_first_person_gender_slips("Я вглядывался в темноту.", "f").len(),
            1
        );
        // Audit regressions: inverted `решил я`, stripped quoted male speech, indeclinable `Умбар`.
        assert_eq!(
            check_first_person_gender_slips("Так решил я.", "f").len(),
            1
        );
        assert!(check_first_person_gender_slips("Он ответил: «Я сказал правду».", "f").is_empty());
        let umbar = check_indeclinable_female_surnames(
            "Взгляд Умбара был тяжёлым, и мы спорили с Умбаром.",
            &["Тервин Умбар".to_string()],
        );
        assert_eq!(umbar.len(), 2);
        assert_eq!(umbar[0].code, "NAME-BAD-DECLENSION");
    }
}
