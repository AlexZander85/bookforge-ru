//! Character gender agreement checking & preflight Bible verification,
//! adapted from `NW15D/sunny-narrator` (`gender_check.py` + `dict_review.py`):
//! - Slavic past-tense/short-adj ending cross-check (`сказал` vs `сказала`,
//!   handling reflexive `-ся`/`-сь` and ignoring neuter impersonal forms)
//! - Quote/colon clause barriers (prevents attribution across dialogue quotes)
//! - Honorific preflight (`Mr./Sir/Lord/Мистер` → `he`, `Mrs./Miss/Ms./Леди` → `she`)
//! - Optional `rusyntax` (`ru-syntax.bin`) / `ensyntax` (`en-syntax.bin`)
//!   dependency-parser hooks (enabled with `--features syntax`).

use crate::prompts_ru::normalize_gender;
use crate::{MqmDimension, RuQaFinding, Severity};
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

fn gender_mismatch(expected: &str, found: &str) -> bool {
    match expected {
        "she" => found == "Masc",
        "he" => found == "Fem",
        "they" => true,
        _ => false,
    }
}

fn is_ru_first_person_singular_verb(word: &str, morph: &crate::morph_qa::MorphEngine) -> bool {
    morph.ru_dict().analyze(word).iter().any(|p| {
        morph.ru_dict().ud_tag(p.ud).is_some_and(|tag| {
            matches!(tag.pos(), "VERB" | "AUX")
                && tag.feat("Person") == Some("1")
                && tag.feat("Number") == Some("Sing")
                && matches!(tag.feat("Tense"), Some("Pres") | Some("Fut"))
        })
    })
}

fn is_ru_nominative_noun(word: &str, morph: &crate::morph_qa::MorphEngine) -> bool {
    morph.ru_dict().analyze(word).iter().any(|p| {
        morph.ru_dict().ud_tag(p.ud).is_some_and(|tag| {
            matches!(tag.pos(), "NOUN" | "PROPN") && tag.feat("Case") == Some("Nom")
        })
    })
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
    // Strip spoken replicas but keep author remarks (`— Подожди, — сказал я.`),
    // so another character's `«Я сказал»` never triggers a false slip while the
    // narrator's own remark stays under gender checking.
    let narrative = crate::ru_features_qa::strip_direct_speech(text);
    let mut issues = Vec::new();
    for clause in narrative
        .split(|c: char| BARRIER_CHARS.contains(&c) || matches!(c, '.' | '!' | '?' | '…' | '\n'))
    {
        let tokens: Vec<&str> = WORD_RE.find_iter(clause).map(|m| m.as_str()).collect();
        let has_explicit_ya = tokens.iter().any(|t| t.to_lowercase() == "я");
        for (i, token) in tokens.iter().enumerate() {
            if token.to_lowercase() != "я" {
                continue;
            }
            // Forward scan (`я проснулся`, plus coordinated `я ... и сверился`).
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
                if gender_mismatch(expected, found) {
                    issues.push(GenderIssue {
                        character_ru: "я".to_string(),
                        expected_gender: expected.to_string(),
                        verb: verb.to_string(),
                        found_gender: found.to_string(),
                    });
                }
            }
            // Backward scan for inverted attribution (`сказал я`, `решил я`).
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
                if gender_mismatch(expected, found) {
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
        // Cautious elliptical first person: `Помню, как проснулся` has no
        // explicit `я`, but the 1sg verb fixes the subject. Only inspect the
        // first predicate right after `как`/`что`, and skip when a nominative
        // noun follows (then that noun is the subject: `как проснулся ветер`).
        if !has_explicit_ya {
            for (i, token) in tokens.iter().enumerate() {
                if !is_ru_first_person_singular_verb(&token.to_lowercase(), morph) {
                    continue;
                }
                let Some(rel) = tokens[i + 1..]
                    .iter()
                    .position(|t| matches!(t.to_lowercase().as_str(), "как" | "что"))
                else {
                    continue;
                };
                let verb_idx = i + 1 + rel + 1;
                let Some(verb) = tokens.get(verb_idx) else {
                    continue;
                };
                let v_low = verb.to_lowercase();
                if !is_ru_past_verb_or_short_adj(&v_low, morph) {
                    continue;
                }
                if tokens
                    .get(verb_idx + 1)
                    .is_some_and(|next| is_ru_nominative_noun(&next.to_lowercase(), morph))
                {
                    continue;
                }
                let Some(found) = slavic_form_gender(&v_low) else {
                    continue;
                };
                if gender_mismatch(expected, found) {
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

static MALE_PRONOUN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?iu)\b(?:он|его|ему|нём|нем|ним)\b").expect("valid regex"));
static MALE_ATTRIBUTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?iu)\b(?:сказал|ответил|спросил|крикнул|произнёс|произнес|проговорил|прошептал|бросил|добавил|заметил|продолжил|повторил|усмехнулся|кивнул|вздохнул|шепнул|возразил)\b")
        .expect("valid regex")
});
static FEMALE_ATTRIBUTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?iu)\b(?:сказала|ответила|спросила|крикнула|произнесла|произнесла|проговорила|прошептала|бросила|добавила|заметила|продолжила|повторила|усмехнулась|кивнула|вздохнула|шепнула|возразила)\b")
        .expect("valid regex")
});
static PAIR_MASC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?iu)\b(?:мы\s+оба|оба\s+из\s+нас|ни\s+один\s+из\s+нас|каждый\s+из\s+нас)\b")
        .expect("valid regex")
});

const MASC_SHORT_ADJECTIVES: &[&str] = &[
    "готов",
    "рад",
    "уверен",
    "должен",
    "согласен",
    "виноват",
    "прав",
    "обязан",
    "намерен",
    "вынужден",
    "спокоен",
    "счастлив",
    "точен",
    "свободен",
    "занят",
    "знаком",
];

fn is_female_pair(pair_gender: &str) -> bool {
    let parts: Vec<String> = pair_gender
        .trim()
        .to_ascii_lowercase()
        .split(['+', ',', '/', '&'])
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect();
    parts.len() >= 2
        && parts.iter().all(|part| {
            matches!(
                part.as_str(),
                "f" | "female" | "fem" | "she" | "ж" | "женский" | "женщина"
            )
        })
}

fn clause_around(text: &str, start: usize, end: usize) -> &str {
    let before = &text[..start];
    let clause_start = before
        .rfind(['.', '!', '?', '…', '\n', ';'])
        .map_or(0, |idx| {
            idx + before[idx..].chars().next().map_or(1, char::len_utf8)
        });
    let after = &text[end..];
    let clause_end = after
        .find(['.', '!', '?', '…', '\n', ';'])
        .map_or(text.len(), |idx| end + idx);
    &text[clause_start..clause_end]
}

fn clause_has_male_cue(clause: &str) -> bool {
    MALE_PRONOUN_RE.is_match(clause) || MALE_ATTRIBUTION_RE.is_match(clause)
}

fn finding(code: &str, severity: Severity, message: String, snippet: String) -> RuQaFinding {
    RuQaFinding {
        code: code.to_string(),
        dimension: MqmDimension::Fluency,
        severity,
        message,
        snippet,
    }
}

fn sentence_spans(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if matches!(ch, '.' | '!' | '?' | '…' | '\n') {
            let end = idx + ch.len_utf8();
            let seg = &text[start..end];
            if !seg.trim().is_empty() {
                out.push(seg);
            }
            start = end;
        }
    }
    if start < text.len() {
        let seg = &text[start..];
        if !seg.trim().is_empty() {
            out.push(seg);
        }
    }
    out
}

fn is_second_person_singular(morph: &crate::morph_qa::MorphEngine, token: &str) -> bool {
    let lower = token.to_lowercase();
    if matches!(lower.as_str(), "ты" | "тебя" | "тебе" | "тобой" | "тобою") {
        return true;
    }
    morph.ru_dict().analyze(&lower).iter().any(|p| {
        morph.ru_dict().ud_tag(p.ud).is_some_and(|tag| {
            matches!(tag.pos(), "VERB" | "AUX")
                && tag.feat("Person") == Some("2")
                && tag.feat("Number") == Some("Sing")
        })
    })
}

fn is_masculine_gender_cue(morph: &crate::morph_qa::MorphEngine, token: &str) -> bool {
    let lower = token.to_lowercase();
    if MASC_SHORT_ADJECTIVES.contains(&lower.as_str()) {
        return true;
    }
    if !is_ru_past_verb_or_short_adj(&lower, morph) {
        return false;
    }
    slavic_form_gender(&lower) == Some("Masc")
}

fn dash_replicas(sentence: &str) -> Vec<&str> {
    let mut replicas = Vec::new();
    let mut chars: Vec<(usize, char)> = sentence.char_indices().collect();
    // Sentinel stops the end-of-replica scan without extra bounds checks.
    chars.push((sentence.len(), '\0'));
    let mut i = 0usize;
    while i < chars.len() {
        let (idx, ch) = chars[i];
        if matches!(ch, '—' | '–') {
            let prev_ok = idx == 0
                || sentence[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_whitespace() || matches!(c, ':' | '…' | '«' | '"'));
            let next_ok = sentence[idx + ch.len_utf8()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace());
            if prev_ok && next_ok {
                let body_start = idx + ch.len_utf8();
                let mut end = sentence.len();
                for &(next_idx, next_ch) in chars.iter().skip(i + 1) {
                    if matches!(next_ch, '—' | '–') {
                        end = next_idx;
                        break;
                    }
                }
                let body = sentence[body_start..end].trim();
                if !body.is_empty() {
                    replicas.push(body);
                }
            }
        }
        i += 1;
    }
    replicas
}

fn replica_has_masc_self_reference(
    replica: &str,
    morph: &crate::morph_qa::MorphEngine,
) -> Option<String> {
    let words: Vec<&str> = WORD_RE.find_iter(replica).map(|m| m.as_str()).collect();
    for (i, word) in words.iter().enumerate() {
        let lower = word.to_lowercase();
        if lower == "я" {
            for cand in words.iter().skip(i + 1).take(4) {
                let c_low = cand.to_lowercase();
                if is_ru_past_verb_or_short_adj(&c_low, morph)
                    && slavic_form_gender(&c_low) == Some("Masc")
                {
                    return Some(cand.to_string());
                }
            }
        }
    }
    if let Some(first) = words.first() {
        let lower = first.to_lowercase();
        if MASC_SHORT_ADJECTIVES.contains(&lower.as_str()) && !replica.contains('?') {
            return Some(first.to_string());
        }
    }
    None
}

/// Flag masculine self-reference in a female narrator's own direct speech and
/// masculine address directed at a female narrator (`W2-02`).
pub fn check_pair_and_addressee_gender_slips(
    text: &str,
    narrator_gender: &str,
    pair_gender: Option<&str>,
) -> Vec<RuQaFinding> {
    match crate::morph_qa::MorphEngine::bundled() {
        Ok(morph) => check_pair_and_addressee_gender_slips_with_morph(
            text,
            narrator_gender,
            pair_gender,
            &morph,
        ),
        Err(_) => Vec::new(),
    }
}

pub fn check_pair_and_addressee_gender_slips_with_morph(
    text: &str,
    narrator_gender: &str,
    pair_gender: Option<&str>,
    morph: &crate::morph_qa::MorphEngine,
) -> Vec<RuQaFinding> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if pair_gender.is_some_and(is_female_pair) {
        for m in PAIR_MASC_RE.find_iter(text) {
            let clause = clause_around(text, m.start(), m.end());
            if clause_has_male_cue(clause) {
                continue;
            }
            let hit = m.as_str();
            findings.push(finding(
                "PAIR-GENDER-SLIP",
                Severity::Warning,
                format!(
                    "Masculine dual/collective '{hit}' for an f+f narrator pair; use 'мы обе / обе из нас / ни одна из нас / каждая из нас'"
                ),
                hit.to_string(),
            ));
        }
    }
    if normalize_gender(narrator_gender) == Some("she") {
        for sentence in sentence_spans(text) {
            let has_male_attr = MALE_ATTRIBUTION_RE.is_match(sentence);
            let has_female_attr = FEMALE_ATTRIBUTION_RE.is_match(sentence);
            let has_male_pronoun = MALE_PRONOUN_RE.is_match(sentence);
            let mut sentence_flagged = false;
            if !has_male_attr && !has_male_pronoun {
                for replica in dash_replicas(sentence) {
                    if has_female_attr {
                        if let Some(hit) = replica_has_masc_self_reference(replica, morph) {
                            findings.push(finding(
                                "ADDRESSEE-GENDER-SLIP",
                                Severity::Warning,
                                format!(
                                    "Female narrator's own direct speech has a masculine form '{hit}'"
                                ),
                                snippet_truncate(sentence),
                            ));
                            sentence_flagged = true;
                            break;
                        }
                        continue;
                    }
                    let words: Vec<&str> = WORD_RE.find_iter(replica).map(|m| m.as_str()).collect();
                    let has_you = words.iter().any(|w| is_second_person_singular(morph, w));
                    let masc_hit = words.iter().find_map(|w| {
                        let lower = w.to_lowercase();
                        if lower == "сам"
                            && (has_you || replica.contains('?') || replica.contains('.'))
                        {
                            return Some(w.to_string());
                        }
                        if is_masculine_gender_cue(morph, w) {
                            return Some(w.to_string());
                        }
                        None
                    });
                    if let Some(hit) = masc_hit
                        && (has_you || {
                            let first = words.first().map(|w| w.to_lowercase());
                            first.is_some_and(|f| MASC_SHORT_ADJECTIVES.contains(&f.as_str()))
                        })
                    {
                        findings.push(finding(
                            "ADDRESSEE-GENDER-SLIP",
                            Severity::Warning,
                            format!(
                                "Masculine address '{hit}' inside dialogue addressed to a female narrator"
                            ),
                            snippet_truncate(replica),
                        ));
                        sentence_flagged = true;
                        break;
                    }
                }
            }
            if sentence_flagged || has_male_attr || has_male_pronoun || has_female_attr {
                continue;
            }
            let words: Vec<&str> = WORD_RE.find_iter(sentence).map(|m| m.as_str()).collect();
            for (i, word) in words.iter().enumerate() {
                if !is_second_person_singular(morph, word) {
                    continue;
                }
                let window_start = i.saturating_sub(2);
                let window_end = (i + 6).min(words.len());
                let mut hit: Option<String> = None;
                for cand in &words[window_start..window_end] {
                    let lower = cand.to_lowercase();
                    if lower == "сам" || is_masculine_gender_cue(morph, cand) {
                        hit = Some(cand.to_string());
                        break;
                    }
                }
                if let Some(hit) = hit {
                    findings.push(finding(
                        "ADDRESSEE-GENDER-SLIP",
                        Severity::Warning,
                        format!(
                            "Masculine address '{hit}' to a female narrator (narrator_gender=f)"
                        ),
                        snippet_truncate(sentence),
                    ));
                    break;
                }
            }
        }
    }
    findings
}

fn snippet_truncate(text: &str) -> String {
    text.trim().chars().take(120).collect()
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
        let segment = last_word
            .rsplit('-')
            .find(|part| !part.is_empty())
            .unwrap_or(last_word);
        if segment.chars().count() < 4 {
            continue;
        }
        let segment_lower = segment.to_lowercase();
        if segment_lower
            .chars()
            .last()
            .is_none_or(|c| !SLAVIC_CONSONANTS.contains(&c))
        {
            continue;
        }
        let segment_escaped = regex::escape(&segment_lower);
        let full_lower = last_word.to_lowercase();
        let stem_alt = if last_word.contains('-') && full_lower != segment_lower {
            format!("{}|{}", regex::escape(&full_lower), segment_escaped)
        } else {
            segment_escaped
        };
        let Ok(re) = Regex::new(&format!(
            r"(?iu)\b((?:{stem_alt})(?:а|я|у|ю|е|ом|ем|ым|ою))\b"
        )) else {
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

    #[test]
    fn w2_02_pair_gender_and_female_addressee_regressions() {
        let morph = crate::morph_qa::MorphEngine::bundled().expect("bundled NLP");
        // [0480]: female narrator saying a masculine self-predicate.
        let said = check_pair_and_addressee_gender_slips_with_morph(
            "Я кивнула… и сказала: — Готов.",
            "f",
            None,
            &morph,
        );
        assert!(
            said.iter().any(|f| f.code == "ADDRESSEE-GENDER-SLIP"),
            "{said:?}"
        );
        // [1070]: masculine address directed at a female narrator.
        let addressed = check_pair_and_addressee_gender_slips_with_morph(
            "Можешь и сам прилечь.",
            "f",
            None,
            &morph,
        );
        assert!(
            addressed.iter().any(|f| f.code == "ADDRESSEE-GENDER-SLIP"),
            "{addressed:?}"
        );
        // [1208, 1243]: masculine dual/collective for an f+f pair.
        for text in [
            "Ни один из нас не был готов.",
            "Мы оба пойдём.",
            "Каждый из нас знал это.",
        ] {
            let pair =
                check_pair_and_addressee_gender_slips_with_morph(text, "f", Some("f+f"), &morph);
            assert!(
                pair.iter().any(|f| f.code == "PAIR-GENDER-SLIP"),
                "expected PAIR-GENDER-SLIP on {text:?}: {pair:?}"
            );
        }
        // Negatives: male speaker / male addressee / masculine pragmatics.
        assert!(
            check_pair_and_addressee_gender_slips_with_morph(
                "Он ответил: «Я готов».",
                "f",
                Some("f+f"),
                &morph
            )
            .is_empty()
        );
        assert!(
            check_pair_and_addressee_gender_slips_with_morph(
                "«Мы оба пойдём», — сказал Бартох.",
                "f",
                Some("f+f"),
                &morph
            )
            .is_empty()
        );
    }

    #[test]
    fn w2_06_hyphenated_indeclinable_surnames_are_flagged() {
        let names = vec!["Сте-Этьен".to_string(), "Фенцзюан".to_string()];
        let hits = check_indeclinable_female_surnames(
            "Сте-Этьена и Сте-Этьену я видел рядом с Фенцзюаню.",
            &names,
        );
        let snippets: Vec<&str> = hits.iter().map(|h| h.snippet.as_str()).collect();
        assert!(
            snippets.iter().any(|s| s.contains("Сте-Этьена")),
            "{hits:?}"
        );
        assert!(
            snippets.iter().any(|s| s.contains("Сте-Этьену")),
            "{hits:?}"
        );
        assert!(snippets.iter().any(|s| s.contains("Фенцзюаню")), "{hits:?}");
        assert!(hits.iter().all(|h| h.code == "NAME-BAD-DECLENSION"));
    }

    #[test]
    fn t_b16_remarks_stay_checked_and_foreign_ya_is_isolated() {
        // Remark `сказал я` stays under gender checking.
        let remark = check_first_person_gender_slips("— Подожди, — сказал я.", "f");
        assert_eq!(remark.len(), 1, "{remark:?}");
        assert_eq!(remark[0].verb, "сказал");

        // Another character's replica is isolated: no false slip.
        assert!(
            check_first_person_gender_slips("— Я устал, — сказал он.", "f").is_empty()
        );
        // Shroud 3.56: Bartokh's male replica is not the female narrator.
        assert!(
            check_first_person_gender_slips("— Отдал я ему ключ, — сказал Бартох.", "f")
                .is_empty()
        );
        // Shroud 18.35: both coordinated predicates of Juna are flagged.
        let both = check_first_person_gender_slips(
            "Я уловил порыв ветра и сверился с картой.",
            "f",
        );
        let verbs: Vec<&str> = both.iter().map(|i| i.verb.as_str()).collect();
        assert!(verbs.contains(&"уловил"), "{both:?}");
        assert!(verbs.contains(&"сверился"), "{both:?}");

        // Shroud 1.3: elliptical first person (`Помню, как проснулся`).
        let elliptical =
            check_first_person_gender_slips("Помню, как проснулся вместе со всеми.", "f");
        assert_eq!(elliptical.len(), 1, "{elliptical:?}");
        assert_eq!(elliptical[0].verb, "проснулся");
        assert!(
            check_first_person_gender_slips("Помню, как проснулась вместе со всеми.", "f")
                .is_empty()
        );
        // Cautious: a following nominative noun is the subject, not `я`.
        assert!(
            check_first_person_gender_slips("Помню, как проснулся ветер.", "f").is_empty()
        );
        assert!(
            check_first_person_gender_slips("Помню, как он проснулся.", "f").is_empty()
        );
    }
}
