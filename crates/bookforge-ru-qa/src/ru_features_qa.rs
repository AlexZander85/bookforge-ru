//! Embedded pure-Rust morphological QA on top of `rumorph` (RU) and `enmorph`
//! (EN): `ты`/`вы` drift, tense and aspect jumps, animacy and prepositional
//! case slips. Every finding starts at `Hint`/`Warning` so an editorial
//! reviewer, never a hard gate, decides what to patch.

use crate::{MorphEngine, MqmDimension, RuQaFinding, Severity};
use bookforge_core::style::TuVyRule;
use regex::Regex;
use std::sync::LazyLock;

static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?u)\p{L}+").expect("valid regex"));

const GROUP_ADDRESS_WORDS: &[&str] = &[
    "все",
    "всех",
    "всем",
    "всеми",
    "ребята",
    "друзья",
    "коллеги",
    "господа",
    "дамы",
    "товарищи",
    "братья",
    "сёстры",
    "сестры",
    "люди",
    "дети",
    "двое",
    "трое",
    "четверо",
    "пятеро",
    "оба",
    "обе",
];

const SPEECH_MENTAL_VERBS: &[&str] = &[
    "сказать",
    "говорить",
    "рассказать",
    "рассказывать",
    "спросить",
    "спрашивать",
    "ответить",
    "отвечать",
    "подумать",
    "думать",
    "вспомнить",
    "вспоминать",
    "забыть",
    "забывать",
    "мечтать",
    "писать",
    "написать",
    "читать",
    "прочитать",
    "сообщить",
    "сообщать",
    "предупредить",
    "предупреждать",
    "знать",
    "узнать",
    "слышать",
    "услышать",
    "помнить",
    "рассуждать",
    "упомянуть",
    "упоминать",
    "шептать",
    "прошептать",
    "кричать",
    "крикнуть",
];

#[derive(Debug, Clone, Default)]
pub struct RuFeatureOptions<'a> {
    /// StyleSheet `tu_vy_pairs` lines; a pair explicitly permitting a scene
    /// transition suppresses `RU-TUVY-DRIFT` inside that book.
    pub tu_vy_pairs: &'a [String],
    /// Book Bible `do_not_translate` tokens (proper names/indeclinables).
    pub do_not_translate: &'a [String],
    /// Enable austere/alien POV register-clash guard (`REGISTER-CLASH`).
    pub austere_register: bool,
    /// Active Book Bible register tone preset (`STYLE-04`).
    pub allowed_register_tone: Option<&'a str>,
    /// Book-level narrator register description (`W2-05`).
    pub narrator_register: Option<&'a str>,
    /// Strict anti-echo guard (`STYLE-03`).
    pub strict_echo_guard: bool,
    /// Intentional refrains exempt from the echo guard.
    pub allowed_refrains: &'a [String],
}

#[derive(Debug, Clone)]
struct RuTag {
    lemma: String,
    pos: String,
    case: Option<String>,
    number: Option<String>,
    gender: Option<String>,
    animacy: Option<String>,
    tense: Option<String>,
    aspect: Option<String>,
    person: Option<String>,
    infl_class: Option<String>,
}

#[derive(Debug, Clone)]
struct RuToken {
    raw: String,
    tags: Vec<RuTag>,
}

impl RuToken {
    fn top(&self) -> Option<&RuTag> {
        self.tags.first()
    }

    fn top_lemma(&self) -> Option<&str> {
        self.top().map(|tag| tag.lemma.as_str())
    }

    fn any_case_lemma_has(&self, case: &str) -> bool {
        let Some(top_lemma) = self.top_lemma() else {
            return false;
        };
        self.tags
            .iter()
            .any(|tag| tag.lemma == top_lemma && tag.case.as_deref() == Some(case))
    }

    fn is_indeclinable(&self) -> bool {
        self.tags
            .iter()
            .any(|tag| tag.infl_class.as_deref() == Some("Ind"))
    }

    fn is_verb_like(&self) -> bool {
        self.top()
            .is_some_and(|tag| matches!(tag.pos.as_str(), "VERB" | "AUX"))
    }
}

fn analyze_ru_token(morph: &MorphEngine, raw: &str) -> RuToken {
    let lower = raw.to_lowercase();
    let mut tags = Vec::new();
    for analysis in morph.ru_dict().analyze(&lower) {
        if let Some(tag) = morph.ru_dict().ud_tag(analysis.ud) {
            let feat = |name: &str| tag.feat(name).map(str::to_string);
            tags.push(RuTag {
                lemma: analysis.lemma.to_lowercase(),
                pos: tag.pos().to_string(),
                case: feat("Case"),
                number: feat("Number"),
                gender: feat("Gender"),
                animacy: feat("Animacy"),
                tense: feat("Tense"),
                aspect: feat("Aspect"),
                person: feat("Person"),
                infl_class: feat("InflClass"),
            });
        }
    }
    RuToken {
        raw: raw.to_string(),
        tags,
    }
}

fn ru_tokens(morph: &MorphEngine, text: &str) -> Vec<RuToken> {
    WORD_RE
        .find_iter(text)
        .filter(|m| m.as_str().chars().any(is_cyrillic))
        .map(|m| analyze_ru_token(morph, m.as_str()))
        .collect()
}

fn is_cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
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

/// Strip quoted direct speech and dash-led dialogue lines so narrative-only
/// heuristics (`RU-TENSE-DRIFT`, `RU-ASPECT-HINT`) never fire on dialogue.
pub fn strip_direct_speech(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut quote_stack: Vec<char> = Vec::new();
    for &(_, ch) in &chars {
        match ch {
            '«' => {
                quote_stack.push('»');
            }
            '»' | '“' | '”' | '"' => {
                if let Some(expected) = quote_stack.last().copied() {
                    if ch == expected || ch == '»' || ch == '”' || ch == '"' {
                        quote_stack.pop();
                    }
                } else if ch == '“' || ch == '"' {
                    quote_stack.push(if ch == '“' { '”' } else { '"' });
                }
            }
            _ if quote_stack.is_empty() => out.push(ch),
            _ => {}
        }
    }
    // Drop dash-led dialogue lines, including any attribution on the same line.
    out.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !(trimmed.starts_with('—') || trimmed.starts_with("- "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_replica_spans(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut stack: Vec<(char, usize)> = Vec::new();
    for &(idx, ch) in &chars {
        let open_for = match ch {
            '«' => Some('»'),
            '“' => Some('”'),
            '"' => Some('"'),
            _ => None,
        };
        if let Some(close) = open_for {
            if ch == '"' && stack.last().is_some_and(|(c, _)| *c == '"') {
                let (_, start) = stack.pop().expect("checked");
                spans.push(text[start..idx].to_string());
            } else {
                stack.push((close, idx + ch.len_utf8()));
            }
        } else if let Some((close, start)) = stack.last().copied()
            && ch == close
        {
            stack.pop();
            spans.push(text[start..idx].to_string());
        }
    }
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('—') {
            let body = rest.trim();
            if body.chars().count() >= 2 {
                spans.push(body.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("- ") {
            let body = rest.trim();
            if body.chars().count() >= 2 {
                spans.push(body.to_string());
            }
        }
    }
    spans
}

fn token_marks_second_person(morph: &MorphEngine, token: &str) -> (bool, bool, bool) {
    // Returns (singular, plural, group_address).
    let lower = token.to_lowercase();
    if GROUP_ADDRESS_WORDS.contains(&lower.as_str()) {
        return (false, false, true);
    }
    let info = analyze_ru_token(morph, token);
    let mut sing = matches!(lower.as_str(), "ты" | "тебя" | "тебе" | "тобой" | "тобою");
    let mut plur = matches!(lower.as_str(), "вы" | "вас" | "вам" | "вами");
    if let Some(top) = info.top()
        && top.person.as_deref() == Some("2")
    {
        match top.number.as_deref() {
            Some("Sing") => sing = true,
            Some("Plur") => plur = true,
            _ => {}
        }
    }
    (sing, plur, false)
}

fn tu_vy_pairs_allow_switch(pairs: &[String]) -> bool {
    pairs.iter().any(|pair| {
        let lower = pair.to_lowercase();
        lower.contains("переход")
            || lower.contains("switch")
            || lower.contains("allowed")
            || lower.contains("разреш")
    })
}

/// Detect ungrammatical nonbinary Russian 1st-person plural agreement (`я обеспокоены`,
/// `я запрограммировали`, `я попадали`).
pub fn check_nonbinary_first_person_slips(target: &str, morph: &MorphEngine) -> Vec<RuQaFinding> {
    if target.trim().is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for clause in target.split(['.', '!', '?', '…', '\n', ';', ':', ',']) {
        let tokens: Vec<&str> = WORD_RE.find_iter(clause).map(|m| m.as_str()).collect();
        for (i, tok) in tokens.iter().enumerate() {
            if tok.to_lowercase() != "я" {
                continue;
            }
            for cand in tokens.iter().skip(i + 1).take(3) {
                let low = cand.to_lowercase();
                if matches!(
                    low.as_str(),
                    "мы" | "они" | "вы" | "все" | "оба" | "обе" | "люди" | "коллеги"
                ) {
                    break;
                }
                let is_plural_past_or_short = morph.ru_dict().analyze(&low).iter().any(|p| {
                    let Some(tag) = morph.ru_dict().ud_tag(p.ud) else {
                        return false;
                    };
                    tag.feat("Number") == Some("Plur")
                        && match tag.pos() {
                            "VERB" | "AUX" => {
                                tag.feat("Tense") == Some("Past")
                                    && tag.feat("VerbForm") == Some("Fin")
                            }
                            "ADJ" => tag.feat("Variant") == Some("Short"),
                            _ => false,
                        }
                });
                let has_sing_reading = morph.ru_dict().analyze(&low).iter().any(|p| {
                    morph
                        .ru_dict()
                        .ud_tag(p.ud)
                        .is_some_and(|tag| tag.feat("Number") == Some("Sing"))
                });
                if is_plural_past_or_short && !has_sing_reading {
                    findings.push(finding(
                        "NONBINARY-1P-PL",
                        Severity::Warning,
                        format!("Ungrammatical 'я' + plural form '{cand}'; rephrase impersonally"),
                        clause.trim().chars().take(120).collect(),
                    ));
                    break;
                }
            }
        }
    }
    findings
}

fn replica_tu_vy_drift(target: &str, morph: &MorphEngine) -> Vec<RuQaFinding> {
    let mut findings = Vec::new();
    for replica in extract_replica_spans(target) {
        let mut sing_cue: Option<String> = None;
        let mut plur_cue: Option<String> = None;
        let mut group_address = false;
        for word in WORD_RE.find_iter(&replica) {
            let (sing, plur, group) = token_marks_second_person(morph, word.as_str());
            group_address |= group;
            if sing && sing_cue.is_none() {
                sing_cue = Some(word.as_str().to_string());
            }
            if plur && plur_cue.is_none() {
                plur_cue = Some(word.as_str().to_string());
            }
            if sing_cue.is_some() && plur_cue.is_some() {
                break;
            }
        }
        if group_address {
            continue;
        }
        if let (Some(sing), Some(plur)) = (sing_cue, plur_cue) {
            findings.push(finding(
                "RU-TUVY-DRIFT",
                Severity::Warning,
                format!(
                    "Address register drifts inside one replica: singular '{sing}' vs plural '{plur}'"
                ),
                replica.trim().chars().take(120).collect(),
            ));
        }
    }
    findings
}

fn narrative_tu_vy_drift(target: &str, morph: &MorphEngine) -> Vec<RuQaFinding> {
    let narrative = strip_direct_speech(target);
    if narrative.trim().is_empty() {
        return Vec::new();
    }
    let mut sing_cue: Option<String> = None;
    let mut plur_cue: Option<String> = None;
    let mut group_address = false;
    for word in WORD_RE.find_iter(&narrative) {
        let (sing, plur, group) = token_marks_second_person(morph, word.as_str());
        group_address |= group;
        if sing && sing_cue.is_none() {
            sing_cue = Some(word.as_str().to_string());
        }
        if plur && plur_cue.is_none() {
            plur_cue = Some(word.as_str().to_string());
        }
    }
    if group_address {
        return Vec::new();
    }
    match (sing_cue, plur_cue) {
        (Some(sing), Some(plur)) => vec![finding(
            "RU-TUVY-DRIFT",
            Severity::Warning,
            format!(
                "Narrator↔reader address drifts outside direct speech: singular '{sing}' vs plural '{plur}'"
            ),
            narrative.trim().chars().take(120).collect(),
        )],
        _ => Vec::new(),
    }
}

/// N8-01: `RU-TUVY-DRIFT` — singular `ты` and plural `вы` address inside one
/// dialogue replica, ignoring group address and scene-level transitions.
pub fn check_tu_vy_drift(
    target: &str,
    morph: &MorphEngine,
    tu_vy_pairs: &[String],
) -> Vec<RuQaFinding> {
    if target.trim().is_empty() {
        return Vec::new();
    }
    let mut findings = if tu_vy_pairs_allow_switch(tu_vy_pairs) {
        Vec::new()
    } else {
        replica_tu_vy_drift(target, morph)
    };
    findings.extend(narrative_tu_vy_drift(target, morph));
    findings
}

/// Structured `tu_vy_matrix` check (`W2-05`): an `allow_switch = true` pair
/// for one speaker pair must not globally silence drift elsewhere in the book.
pub fn check_tu_vy_matrix_drift(
    target: &str,
    morph: &MorphEngine,
    matrix: &[TuVyRule],
) -> Vec<RuQaFinding> {
    if target.trim().is_empty() {
        return Vec::new();
    }
    let strict_rules: Vec<&TuVyRule> = matrix.iter().filter(|rule| !rule.allow_switch).collect();
    let mut findings = replica_tu_vy_drift(target, morph);
    findings.extend(narrative_tu_vy_drift(target, morph));
    if let (Some(rule), Some(first)) = (strict_rules.first(), findings.first_mut()) {
        first.message = format!(
            "{} (active register {} → {}: {})",
            first.message, rule.from, rule.to, rule.register
        );
    }
    findings
}

/// `REGISTER-COLLOQUIAL` (`W2-05`): flag colloquialisms in a detached/alien
/// narrator register (e.g. `DARKNESS`). Shares the lexicon with
/// `style_drift::check_register_tone_clash` (`STYLE-04`).
pub fn check_register_colloquial(
    target: &str,
    narrator_register: Option<&str>,
) -> Vec<RuQaFinding> {
    if target.trim().is_empty() {
        return Vec::new();
    }
    let Some(register) = narrator_register else {
        return Vec::new();
    };
    crate::style_drift::check_register_tone_clash(target, None, Some(register))
        .into_iter()
        .filter(|f| f.code == "REGISTER-COLLOQUIAL")
        .map(|f| {
            finding(
                "REGISTER-COLLOQUIAL",
                Severity::Warning,
                format!(
                    "Colloquialism '{}' clashes with detached narrator register '{register}'",
                    f.snippet
                ),
                f.snippet,
            )
        })
        .collect()
}

fn en_top_tense(morph: &MorphEngine, token: &str) -> Option<&'static str> {
    let lower = token.to_lowercase();
    let analysis = morph.en_dict().analyze(&lower).into_iter().next()?;
    let tag = morph.en_dict().ud_tag(analysis.ud)?;
    if !matches!(tag.pos(), "VERB" | "AUX") {
        return None;
    }
    match tag.feat("Tense") {
        Some("Past") => Some("Past"),
        Some("Pres") => Some("Pres"),
        _ => None,
    }
}

fn ru_top_tense(token: &RuToken) -> Option<&'static str> {
    let top = token.top()?;
    if !matches!(top.pos.as_str(), "VERB" | "AUX") {
        return None;
    }
    match top.tense.as_deref() {
        Some("Past") => Some("Past"),
        Some("Pres") => Some("Pres"),
        _ => None,
    }
}

/// N8-02: `RU-TENSE-DRIFT` — clear EN past narration rendered as Russian
/// present tense. Dialogue and direct speech are ignored.
pub fn check_tense_drift(src: &str, tgt: &str, morph: &MorphEngine) -> Vec<RuQaFinding> {
    let src_narrative = strip_direct_speech(src);
    let tgt_narrative = strip_direct_speech(tgt);
    if src_narrative.trim().is_empty() || tgt_narrative.trim().is_empty() {
        return Vec::new();
    }
    let mut en_past = 0usize;
    let mut en_pres = 0usize;
    for word in WORD_RE.find_iter(&src_narrative) {
        match en_top_tense(morph, word.as_str()) {
            Some("Past") => en_past += 1,
            Some("Pres") => en_pres += 1,
            _ => {}
        }
    }
    if en_past == 0 || en_pres > 0 {
        return Vec::new();
    }
    let mut ru_past = 0usize;
    let mut ru_pres = 0usize;
    let mut example_verb = String::new();
    for token in ru_tokens(morph, &tgt_narrative) {
        match ru_top_tense(&token) {
            Some("Past") => ru_past += 1,
            Some("Pres") => {
                ru_pres += 1;
                if example_verb.is_empty() {
                    example_verb = token.raw.clone();
                }
            }
            _ => {}
        }
    }
    if ru_pres > 0 && ru_past == 0 {
        vec![finding(
            "RU-TENSE-DRIFT",
            Severity::Warning,
            format!(
                "EN past-tense narration ({en_past} past verb(s)) rendered as Russian present ({example_verb})"
            ),
            tgt_narrative.trim().chars().take(120).collect(),
        )]
    } else {
        Vec::new()
    }
}

/// N8-02: `RU-ASPECT-HINT` — suspicious rapid SV/NSV switching inside one
/// narrative paragraph, skipping dialogue and direct speech.
pub fn check_aspect_hint(target: &str, morph: &MorphEngine) -> Vec<RuQaFinding> {
    let narrative = strip_direct_speech(target);
    if narrative.trim().is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for paragraph in narrative.split('\n') {
        let tokens = ru_tokens(morph, paragraph);
        let mut aspects: Vec<(&str, String)> = Vec::new();
        for token in &tokens {
            let Some(top) = token.top() else { continue };
            if !matches!(top.pos.as_str(), "VERB" | "AUX") {
                continue;
            }
            let Some(aspect) = top.aspect.as_deref() else {
                continue;
            };
            if !matches!(aspect, "Perf" | "Imp") {
                continue;
            }
            aspects.push((aspect, token.raw.clone()));
        }
        let switches = aspects
            .windows(2)
            .filter(|pair| pair[0].0 != pair[1].0)
            .count();
        if aspects.len() >= 4 && switches >= 3 {
            findings.push(finding(
                "RU-ASPECT-HINT",
                Severity::Hint,
                format!(
                    "Rapid SV/NSV alternation in narrative paragraph ({switches} aspect switches across {} verbs)",
                    aspects.len()
                ),
                aspects
                    .iter()
                    .take(6)
                    .map(|(_, word)| word.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            ));
        }
    }
    findings
}

/// N8-03: `RU-ANIMACY` — an inanimate-looking adjective form attached to an
/// animate accusative noun after a transitive verb (`увидел мёртвый солдат`).
pub fn check_animacy(target: &str, morph: &MorphEngine) -> Vec<RuQaFinding> {
    const COPULA_VERBS: &[&str] = &["быть", "стать", "казаться", "являться", "остаться"];
    let mut findings = Vec::new();
    for sentence in morph.split_sentences_ru(target) {
        let tokens = ru_tokens(morph, &sentence);
        for i in 0..tokens.len().saturating_sub(1) {
            let adj = &tokens[i];
            let noun = &tokens[i + 1];
            // Nominative-looking clauses (`каков наш враг`, `кто наш друг`) are
            // not accusative objects.
            if i > 0
                && matches!(
                    tokens[i - 1].raw.to_lowercase().as_str(),
                    "каков"
                        | "какова"
                        | "каково"
                        | "каковы"
                        | "кто"
                        | "что"
                        | "это"
                        | "вот"
                )
            {
                continue;
            }
            let Some(top_noun) = noun.top() else {
                continue;
            };
            // Skip prepositions/particles (`по`, `ли`) that carry rare homonymous
            // animate noun readings in `rumorph`.
            if !matches!(top_noun.pos.as_str(), "NOUN" | "PROPN")
                || matches!(
                    noun.raw.to_lowercase().as_str(),
                    "по" | "ли" | "же" | "бы" | "то" | "не" | "ни" | "уж" | "да" | "ну"
                )
            {
                continue;
            }
            let noun_lemma = top_noun.lemma.as_str();
            let noun_tags: Vec<&RuTag> = noun
                .tags
                .iter()
                .filter(|t| t.lemma == noun_lemma && matches!(t.pos.as_str(), "NOUN" | "PROPN"))
                .collect();
            if noun_tags.is_empty() {
                continue;
            }
            // Reject nouns that have any inanimate reading (`свет`, `мир`).
            let any_inan = noun_tags
                .iter()
                .any(|tag| tag.animacy.as_deref() == Some("Inan"));
            let any_anim_acc = noun_tags.iter().any(|tag| {
                tag.animacy.as_deref() == Some("Anim") && tag.case.as_deref() == Some("Acc")
            });
            // Russian accusative animacy distinction applies only to Masc Sing
            // and Plural nouns (never Fem/Neut singular).
            let animacy_relevant = noun_tags.iter().any(|tag| {
                tag.number.as_deref() == Some("Plur")
                    || (tag.number.as_deref() == Some("Sing")
                        && tag.gender.as_deref() == Some("Masc"))
            });
            if any_inan || !any_anim_acc || !animacy_relevant {
                continue;
            }
            let adj_has_inan_acc = adj.tags.iter().any(|tag| {
                matches!(tag.pos.as_str(), "ADJ" | "DET")
                    && tag.case.as_deref() == Some("Acc")
                    && tag.animacy.as_deref() == Some("Inan")
                    && noun_tags.iter().any(|nt| {
                        (tag.number.is_none() || nt.number.is_none() || tag.number == nt.number)
                            && (tag.number.as_deref() == Some("Plur")
                                || tag.gender.is_none()
                                || nt.gender.is_none()
                                || tag.gender == nt.gender)
                    })
            });
            let adj_has_anim_acc = adj.tags.iter().any(|tag| {
                matches!(tag.pos.as_str(), "ADJ" | "DET")
                    && tag.case.as_deref() == Some("Acc")
                    && tag.animacy.as_deref() == Some("Anim")
            });
            if !adj_has_inan_acc || adj_has_anim_acc {
                continue;
            }
            let verb_before = tokens[..i]
                .iter()
                .rev()
                .take(2)
                .find(|token| token.is_verb_like());
            if let Some(verb) = verb_before
                && !verb.top_lemma().is_some_and(|l| COPULA_VERBS.contains(&l))
            {
                findings.push(finding(
                    "RU-ANIMACY",
                    Severity::Warning,
                    format!(
                        "Animate noun '{}' takes an animate accusative adjective form, got '{}'",
                        noun.raw, adj.raw
                    ),
                    format!("{} {}", adj.raw, noun.raw),
                ));
            }
        }
    }
    findings
}

fn in_do_not_translate(token: &str, list: &[String]) -> bool {
    let lower = token.to_lowercase();
    list.iter().any(|entry| {
        let entry_lower = entry.trim().to_lowercase();
        !entry_lower.is_empty()
            && (entry_lower == lower
                || entry_lower
                    .split_whitespace()
                    .any(|part| part.trim_matches(|c: char| !c.is_alphanumeric()) == lower))
    })
}

/// N8-03: `RU-PREP-CASE` — preposition government slips (`о проблему` after a
/// speech verb, `у Артон` for a declinable proper name outside
/// `do_not_translate`). Indeclinables (`в пальто`, `у Дюма`) stay silent.
pub fn check_prep_case(
    target: &str,
    morph: &MorphEngine,
    do_not_translate: &[String],
) -> Vec<RuQaFinding> {
    let mut findings = Vec::new();
    for sentence in morph.split_sentences_ru(target) {
        let tokens = ru_tokens(morph, &sentence);
        for (i, prep) in tokens.iter().enumerate() {
            let lemma = prep.top_lemma().unwrap_or("");
            if !matches!(lemma, "у" | "о" | "об" | "обо") {
                continue;
            }
            let Some(next) = tokens.get(i + 1) else {
                continue;
            };
            if !next
                .tags
                .iter()
                .any(|tag| matches!(tag.pos.as_str(), "NOUN" | "PROPN"))
            {
                continue;
            }
            match lemma {
                "у" => {
                    let gen_ok = next.any_case_lemma_has("Gen");
                    let listed = in_do_not_translate(&next.raw, do_not_translate);
                    if !gen_ok && !listed && !next.is_indeclinable() {
                        // `у` governs Genitive and its object must be a Genitive
                        // form; declinable nouns and proper names that only
                        // surface as Nom/Acc are clear slips.
                        findings.push(finding(
                            "RU-PREP-CASE",
                            Severity::Warning,
                            format!(
                                "Preposition '{}' requires Genitive, but '{}' has no Genitive form",
                                prep.raw, next.raw
                            ),
                            format!("{} {}", prep.raw, next.raw),
                        ));
                    }
                }
                "о" | "об" | "обо" => {
                    let loc_ok = next.any_case_lemma_has("Loc");
                    let acc_ok = next.any_case_lemma_has("Acc");
                    if loc_ok || !acc_ok {
                        continue;
                    }
                    let governing = tokens[..i]
                        .iter()
                        .rev()
                        .take(4)
                        .find(|token| token.is_verb_like());
                    let speech_verb = governing
                        .and_then(|token| token.top_lemma())
                        .is_some_and(|lemma| SPEECH_MENTAL_VERBS.contains(&lemma));
                    if speech_verb {
                        findings.push(finding(
                            "RU-PREP-CASE",
                            Severity::Warning,
                            format!(
                                "Preposition '{}' after a speech/mental verb requires Prepositional, got Accusative '{}'",
                                prep.raw, next.raw
                            ),
                            format!("{} {}", prep.raw, next.raw),
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    findings
}

/// Combined N8-01..N8-03 feature audit for one source/target pair.
pub fn check_ru_features(
    src: &str,
    tgt: &str,
    morph: &MorphEngine,
    options: &RuFeatureOptions<'_>,
) -> Vec<RuQaFinding> {
    let mut findings = check_tu_vy_drift(tgt, morph, options.tu_vy_pairs);
    if !src.trim().is_empty() && !tgt.trim().is_empty() {
        findings.extend(check_tense_drift(src, tgt, morph));
    }
    findings.extend(check_aspect_hint(tgt, morph));
    findings.extend(check_animacy(tgt, morph));
    findings.extend(check_prep_case(tgt, morph, options.do_not_translate));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_pair;
    use std::collections::HashSet;

    fn morph() -> MorphEngine {
        MorphEngine::bundled().expect("bundled NLP")
    }

    fn codes(findings: &[RuQaFinding]) -> Vec<&str> {
        findings.iter().map(|f| f.code.as_str()).collect()
    }

    fn assert_advisory(findings: &[RuQaFinding], code: &str) {
        let found = findings.iter().find(|f| f.code == code);
        assert!(found.is_some(), "missing {code}: {:?}", codes(findings));
        assert_ne!(found.expect("checked").severity, Severity::Error);
    }

    #[test]
    fn n8_01_tuvy_drift_positive_and_negative() {
        let m = morph();
        let positive = check_tu_vy_drift("«Вы пришли вчера, а ты забыл ключ.»", &m, &[]);
        assert_advisory(&positive, "RU-TUVY-DRIFT");
        assert_eq!(positive[0].severity, Severity::Warning);

        let report = audit_pair(
            "You came yesterday, but you forgot the key.",
            "«Вы пришли вчера, а ты забыл ключ.»",
            &[],
            &HashSet::new(),
            &m,
        );
        assert!(report.findings.iter().any(|f| f.code == "RU-TUVY-DRIFT"));
        assert_eq!(
            report
                .findings
                .iter()
                .find(|f| f.code == "RU-TUVY-DRIFT")
                .expect("finding")
                .severity,
            Severity::Warning
        );

        // Two separate replicas addressed to different people.
        let two_replicas = check_tu_vy_drift(
            "«Вы пришли?» — спросил он. «А ты забыл?» — спросила она.",
            &m,
            &[],
        );
        assert!(two_replicas.is_empty(), "{two_replicas:?}");

        // Group address is not a singular/plural drift.
        let group = check_tu_vy_drift("«Вы все пришли вовремя.»", &m, &[]);
        assert!(group.is_empty(), "{group:?}");

        // Short parcellations and headings never carry replica drift.
        assert!(check_tu_vy_drift("Тишина. Темнота.", &m, &[]).is_empty());
        assert!(check_tu_vy_drift("Глава 1. Вы пришли", &m, &[]).is_empty());

        // A style-sheet scene transition explicitly permits the switch.
        let pair = vec!["Мария ↔ читатель: переход с вы на ты разрешён".to_string()];
        assert!(check_tu_vy_drift("«Вы пришли, а ты забыл.»", &m, &pair).is_empty());
    }

    #[test]
    fn n8_02_tense_and_aspect_positive_and_negative() {
        let m = morph();
        let positive = check_tense_drift(
            "The fund outperformed its benchmark.",
            "Фонд обгоняет индекс.",
            &m,
        );
        assert_advisory(&positive, "RU-TENSE-DRIFT");
        assert_eq!(positive[0].severity, Severity::Warning);

        // Dialogue inside past-tense narration is ignored.
        let dialogue = check_tense_drift(
            "He entered the room. \"Did you see it?\" she asked.",
            "Он вошёл в комнату. — Ты видишь это? — спросила она.",
            &m,
        );
        assert!(dialogue.is_empty(), "{dialogue:?}");

        let aspect_positive = check_aspect_hint(
            "Он включал свет, выключил его, открывал окно, закрыл ставни.",
            &m,
        );
        assert_advisory(&aspect_positive, "RU-ASPECT-HINT");
        assert_eq!(aspect_positive[0].severity, Severity::Hint);

        let aspect_normal = check_aspect_hint(
            "Он вошёл в комнату и закрыл дверь. Потом сел за стол и открыл книгу.",
            &m,
        );
        assert!(aspect_normal.is_empty(), "{aspect_normal:?}");

        let aspect_dialogue = check_aspect_hint(
            "«Он включал свет, выключил его, открывал окно, закрыл ставни.»",
            &m,
        );
        assert!(aspect_dialogue.is_empty(), "{aspect_dialogue:?}");
    }

    #[test]
    fn n8_03_animacy_and_prep_case_positive_and_negative() {
        let m = morph();
        let animacy = check_animacy("Увидел мёртвый солдат.", &m);
        assert_advisory(&animacy, "RU-ANIMACY");

        let prep_o = check_prep_case("Он сказал о проблему.", &m, &[]);
        assert_advisory(&prep_o, "RU-PREP-CASE");
        assert!(prep_o[0].snippet.contains("о проблему"));

        let prep_u = check_prep_case("У Артон был замок.", &m, &[]);
        assert_advisory(&prep_u, "RU-PREP-CASE");

        // Indeclinables / listed names / correct forms are quiet.
        assert!(check_animacy("Увидела кино.", &m).is_empty());
        assert!(check_animacy("Я увидел мёртвого солдата.", &m).is_empty());
        // Live pilot regressions from The Mercy of Gods (Chapter 2).
        for clean in [
            "Мы не разглядели, каков наш враг на самом деле, и впустили его в собственный дом.",
            "Эти два древа жизни обычно не обращали внимания — разве что соперничали за солнечный свет.",
            "Она напоминала ту, какой Джессин хотела бы быть.",
            "Эти два древа жизни, покрывающие весь мир, не обращали внимания.",
            "Он шёл сам по себе.",
            "Все ли вернулись?",
        ] {
            let found = check_animacy(clean, &m);
            assert!(found.is_empty(), "false RU-ANIMACY on {clean:?}: {found:?}");
        }
        assert!(check_prep_case("Она была в пальто.", &m, &[]).is_empty());
        assert!(check_prep_case("У Дюма был замок.", &m, &[]).is_empty());
        assert!(check_prep_case("Он сказал о проблеме.", &m, &[]).is_empty());
        assert!(check_prep_case("Он ударился о стену.", &m, &[]).is_empty());
        let listed = vec!["Артон".to_string()];
        assert!(check_prep_case("У Артон был замок.", &m, &listed).is_empty());

        // Short parcellations and headings yield no feature findings.
        let short = audit_pair(
            "Silence. Darkness.",
            "Тишина. Темнота.",
            &[],
            &HashSet::new(),
            &m,
        );
        assert!(
            short.findings.iter().all(|f| !matches!(
                f.code.as_str(),
                "RU-TUVY-DRIFT"
                    | "RU-TENSE-DRIFT"
                    | "RU-ASPECT-HINT"
                    | "RU-ANIMACY"
                    | "RU-PREP-CASE"
            )),
            "{:?}",
            short.findings
        );
    }

    #[test]
    fn n8_06_en_lemma_term_matching_and_island_boundary() {
        let m = morph();
        assert!(m.en_term_present("The alien ships landed near the base.", "alien ship"));
        assert!(!m.en_term_present("The island was quiet and far away.", "land"));
        assert!(m.en_term_present("The islands were quiet.", "island"));

        let gl = vec![("alien ship".to_string(), "чужой корабль".to_string())];
        let report = m.check_glossary_compliance(
            "Alien ships approached the station.",
            "Чужие корабли приближались к станции.",
            &gl,
        );
        assert_eq!(report.expected, 1, "{report:?}");
        assert_eq!(report.matched, 1, "{report:?}");

        let land = vec![("land".to_string(), "земля".to_string())];
        let none = m.check_glossary_compliance("The island was quiet.", "Остров был тих.", &land);
        assert_eq!(none.expected, 0, "{none:?}");

        let short = m.check_glossary_compliance("Alien ships.", "Чужие корабли.", &gl);
        assert_eq!(short.expected, 1);
        assert_eq!(short.matched, 1);
    }

    #[test]
    fn w2_05_matrix_drift_and_colloquial_register() {
        let m = morph();
        let allow_pair = vec![TuVyRule {
            from: "A".to_string(),
            to: "B".to_string(),
            register: "ты".to_string(),
            allow_switch: true,
        }];
        let drift = check_tu_vy_matrix_drift(
            "— Если бы вы попробовали, прежде чем это убьёт тебя.",
            &m,
            &allow_pair,
        );
        assert_advisory(&drift, "RU-TUVY-DRIFT");

        let narrative = check_tu_vy_matrix_drift("А ты знаешь? Вы понимаете.", &m, &[]);
        assert_advisory(&narrative, "RU-TUVY-DRIFT");

        let alien =
            check_register_colloquial("Там кот наплакал.", Some("отстранённый, биологичный голос"));
        assert_advisory(&alien, "REGISTER-COLLOQUIAL");
        assert!(check_register_colloquial("Там кот наплакал.", Some("живой, лёгкий")).is_empty());
    }
}
