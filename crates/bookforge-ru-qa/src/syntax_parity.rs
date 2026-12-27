//! `rusyntax` (`ru-syntax.bin`) + `ensyntax` (`en-syntax.bin`) parity and
//! long-sentence quality checks (N8-04/N8-05). Findings are advisory.

use crate::{MorphEngine, MqmDimension, RuQaFinding, Severity};
use regex::Regex;
use rusyntax::{Parser as RuParser, Word as RuWord};
use std::collections::HashMap;
use std::sync::LazyLock;

pub mod transfer;

static WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[^\W\d_]+").expect("valid regex"));

const CLAUSE_RELS: &[&str] = &["advcl", "acl", "ccomp", "xcomp", "conj"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyntaxParityStats {
    pub en_clauses: usize,
    pub ru_clauses: usize,
    pub en_max_depth: usize,
    pub ru_max_depth: usize,
}

type PosFeatTuple = (String, Option<String>, Option<String>, Option<String>);

#[derive(Debug, Clone)]
struct SyntaxToken {
    raw: String,
    start: usize,
    end: usize,
    lemma: String,
    upos: String,
    feats: String,
    case: Option<String>,
    number: Option<String>,
    gender: Option<String>,
    all_feats: Vec<PosFeatTuple>,
}

fn tokenize_sentence(morph: &MorphEngine, text: &str, english: bool) -> Vec<SyntaxToken> {
    let mut out = Vec::new();
    for m in WORD_RE.find_iter(text) {
        let raw = m.as_str();
        if english && !raw.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if !english && !raw.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) {
            continue;
        }
        let lower = raw.to_lowercase();
        let mut lemma = lower.clone();
        let mut upos = "X".to_string();
        let mut feats = String::new();
        let mut case = None;
        let mut number = None;
        let mut gender = None;
        let mut all_feats = Vec::new();
        if english {
            let analyses = morph.en_dict().analyze(&lower);
            let mut first = true;
            for analysis in analyses {
                let Some(tag) = morph.en_dict().ud_tag(analysis.ud) else {
                    continue;
                };
                let p = tag.pos().to_string();
                let c = tag.feat("Case").map(str::to_string);
                let n = tag.feat("Number").map(str::to_string);
                let g = tag.feat("Gender").map(str::to_string);
                all_feats.push((p.clone(), c.clone(), n.clone(), g.clone()));
                if first {
                    lemma = analysis.lemma.to_lowercase();
                    upos = p;
                    feats = tag.feats_string();
                    case = c;
                    number = n;
                    gender = g;
                    first = false;
                }
            }
        } else {
            let analyses = morph.ru_dict().analyze(&lower);
            let mut first = true;
            for analysis in analyses {
                let Some(tag) = morph.ru_dict().ud_tag(analysis.ud) else {
                    continue;
                };
                let p = tag.pos().to_string();
                let c = tag.feat("Case").map(str::to_string);
                let n = tag.feat("Number").map(str::to_string);
                let g = tag.feat("Gender").map(str::to_string);
                all_feats.push((p.clone(), c.clone(), n.clone(), g.clone()));
                if first {
                    lemma = analysis.lemma.to_lowercase();
                    upos = p;
                    feats = tag.feats_string();
                    case = c;
                    number = n;
                    gender = g;
                    first = false;
                }
            }
        }
        out.push(SyntaxToken {
            raw: raw.to_string(),
            start: m.start(),
            end: m.end(),
            lemma,
            upos,
            feats,
            case,
            number,
            gender,
            all_feats,
        });
    }
    out
}

fn parse_ru<'a>(parser: &'a RuParser, tokens: &'a [SyntaxToken]) -> Vec<rusyntax::Relation<'a>> {
    let words: Vec<RuWord<'_>> = tokens
        .iter()
        .map(|t| {
            RuWord::new(t.raw.as_str(), t.upos.as_str(), t.feats.as_str())
                .with_lemma(t.lemma.as_str())
        })
        .collect();
    parser.parse(&words)
}

fn parse_en<'a>(
    parser: &'a ensyntax::Parser,
    tokens: &'a [SyntaxToken],
) -> Vec<ensyntax::Relation<'a>> {
    let words: Vec<ensyntax::Word<'_>> = tokens
        .iter()
        .map(|t| {
            ensyntax::Word::new(t.raw.as_str(), t.upos.as_str(), t.feats.as_str())
                .with_lemma(t.lemma.as_str())
        })
        .collect();
    parser.parse(&words)
}

#[cfg(feature = "embed-idiom-syntax")]
pub(crate) fn linked_words(
    sentence: &str,
    span: std::ops::Range<usize>,
    parser: &ensyntax::Parser,
    morph: &MorphEngine,
) -> Vec<String> {
    let tokens = tokenize_sentence(morph, sentence, true);
    if !(2..=64).contains(&tokens.len()) {
        return Vec::new();
    }
    let inside = |tok: &SyntaxToken| tok.start >= span.start && tok.end <= span.end;
    let mut words = Vec::new();
    for (tok, arc) in tokens.iter().zip(parse_en(parser, &tokens)) {
        let Some(head) = arc.head.checked_sub(1).and_then(|j| tokens.get(j)) else {
            continue;
        };
        if inside(tok) == inside(head) {
            continue;
        }
        let outside = if inside(tok) { head } else { tok };
        words.push(outside.lemma.clone());
        words.push(outside.raw.to_lowercase());
    }
    words
}

pub(crate) fn nominal_span(
    sentence: &str,
    span: std::ops::Range<usize>,
    parser: &ensyntax::Parser,
    morph: &MorphEngine,
) -> bool {
    let tokens = tokenize_sentence(morph, sentence, true);
    if !(2..=60).contains(&tokens.len()) {
        return false;
    }
    let start = tokens.partition_point(|t| t.start < span.start);
    let end = tokens.partition_point(|t| t.end <= span.end);
    if end < start + 2 {
        return false;
    }
    let arcs = parse_en(parser, &tokens);
    let Some(part) = arcs.get(start..end) else {
        return false;
    };
    part.iter()
        .filter(|r| {
            (start + 1..=end).contains(&r.head)
                && matches!(
                    r.deprel,
                    "compound" | "amod" | "flat" | "nummod" | "name" | "fixed"
                )
        })
        .count()
        == part.len() - 1
}

/// Sentence-local CoNLL-style heads (one-based, root = zero) for offline induction.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TrainingToken {
    pub(crate) form: String,
    pub(crate) lemma: String,
    pub(crate) pos: String,
    #[serde(default)]
    pub(crate) feats: String,
    pub(crate) head: usize,
    pub(crate) rel: String,
}

pub fn training_sentences(
    text: &str,
    english: bool,
    en: &ensyntax::Parser,
    ru: &RuParser,
    morph: &MorphEngine,
) -> Vec<Vec<TrainingToken>> {
    let sentences = if english {
        morph.split_sentences_en(text)
    } else {
        morph.split_sentences_ru(text)
    };
    let mut result = Vec::new();
    for sentence in sentences {
        let tokens = tokenize_sentence(morph, &sentence, english);
        if tokens.is_empty() {
            continue;
        }
        let arcs: Vec<_> = if english {
            parse_en(en, &tokens)
                .iter()
                .map(|r| (r.head, r.deprel.to_owned()))
                .collect()
        } else {
            parse_ru(ru, &tokens)
                .iter()
                .map(|r| (r.head, r.deprel.to_owned()))
                .collect()
        };
        result.push(with_arcs(tokens, arcs));
    }
    result
}

fn with_arcs(tokens: Vec<SyntaxToken>, arcs: Vec<(usize, String)>) -> Vec<TrainingToken> {
    assert_eq!(tokens.len(), arcs.len(), "dependency/token length mismatch");
    tokens
        .into_iter()
        .zip(arcs)
        .map(|(t, (head, rel))| TrainingToken {
            form: t.raw.to_lowercase(),
            lemma: t.lemma,
            pos: t.upos,
            feats: t.feats,
            head,
            rel,
        })
        .collect()
}

fn is_clause_rel(deprel: &str) -> bool {
    let base = deprel.split(':').next().unwrap_or(deprel);
    CLAUSE_RELS.contains(&base)
}

fn relation_depth(rels: &[rusyntax::Relation<'_>]) -> usize {
    let mut depths: Vec<Option<usize>> = vec![None; rels.len()];
    fn resolve(index: usize, rels: &[impl RelationHead], depths: &mut [Option<usize>]) -> usize {
        if let Some(depth) = depths[index] {
            return depth;
        }
        let head = rels[index].head();
        if head == 0 || head > rels.len() {
            depths[index] = Some(0);
            return 0;
        }
        let parent = head - 1;
        if parent == index {
            depths[index] = Some(0);
            return 0;
        }
        depths[index] = Some(0);
        let depth = 1 + resolve(parent, rels, depths);
        depths[index] = Some(depth);
        depth
    }
    for i in 0..rels.len() {
        resolve(i, rels, &mut depths);
    }
    depths.into_iter().flatten().max().unwrap_or(0)
}

trait RelationHead {
    fn head(&self) -> usize;
}

impl RelationHead for rusyntax::Relation<'_> {
    fn head(&self) -> usize {
        self.head
    }
}

fn en_relation_depth(rels: &[ensyntax::Relation<'_>]) -> usize {
    let mut depths: Vec<Option<usize>> = vec![None; rels.len()];
    fn resolve(
        index: usize,
        rels: &[ensyntax::Relation<'_>],
        depths: &mut [Option<usize>],
    ) -> usize {
        if let Some(depth) = depths[index] {
            return depth;
        }
        let head = rels[index].head;
        if head == 0 || head > rels.len() {
            depths[index] = Some(0);
            return 0;
        }
        let parent = head - 1;
        if parent == index {
            depths[index] = Some(0);
            return 0;
        }
        depths[index] = Some(0);
        let depth = 1 + resolve(parent, rels, depths);
        depths[index] = Some(depth);
        depth
    }
    for i in 0..rels.len() {
        resolve(i, rels, &mut depths);
    }
    depths.into_iter().flatten().max().unwrap_or(0)
}

/// Whole-block EN↔RU clause/depth statistics (splits are aggregated before
/// comparison, so a 1→2 sentence split still sees every clause).
pub fn analyze_syntax_parity(
    en_text: &str,
    ru_text: &str,
    en_parser: &ensyntax::Parser,
    ru_parser: &RuParser,
    morph: &MorphEngine,
) -> SyntaxParityStats {
    analyze_with_collocations(en_text, ru_text, en_parser, ru_parser, morph, None)
}

fn analyze_with_collocations(
    en_text: &str,
    ru_text: &str,
    en_parser: &ensyntax::Parser,
    ru_parser: &RuParser,
    morph: &MorphEngine,
    mut hints: Option<&mut Vec<RuQaFinding>>,
) -> SyntaxParityStats {
    use crate::literary::naturalness;
    let cues = if hints.is_some() {
        naturalness::cues(en_text).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mut stats = SyntaxParityStats::default();
    for sentence in morph.split_sentences_en(en_text) {
        let tokens = tokenize_sentence(morph, &sentence, true);
        if tokens.is_empty() {
            continue;
        }
        let rels = parse_en(en_parser, &tokens);
        stats.en_clauses += rels.iter().filter(|rel| is_clause_rel(rel.deprel)).count();
        stats.en_max_depth = stats.en_max_depth.max(en_relation_depth(&rels));
    }
    for sentence in morph.split_sentences_ru(ru_text) {
        let tokens = tokenize_sentence(morph, &sentence, false);
        if tokens.is_empty() {
            continue;
        }
        let rels = parse_ru(ru_parser, &tokens);
        stats.ru_clauses += rels.iter().filter(|rel| is_clause_rel(rel.deprel)).count();
        stats.ru_max_depth = stats.ru_max_depth.max(relation_depth(&rels));
        if !cues.is_empty()
            && let Some(found) = hints.as_deref_mut()
        {
            let arcs = rels
                .into_iter()
                .map(|r| (r.head, r.deprel.to_owned()))
                .collect();
            let words = with_arcs(tokens, arcs);
            if let Some(note) = naturalness::review(&cues, &words) {
                found.push(note);
                hints = None;
            }
        }
    }
    stats
}

fn finding(code: &str, severity: Severity, message: String, snippet: String) -> RuQaFinding {
    RuQaFinding {
        code: code.to_string(),
        dimension: MqmDimension::Accuracy,
        severity,
        message,
        snippet,
    }
}

const OMIT_SIZE_MIN_EN_CHARS: usize = 40;
const OMIT_SIZE_MAX_RATIO: f64 = 0.85;

fn approx_sentence_count(text: &str) -> usize {
    let mut count = 0usize;
    let mut has_word = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() {
            has_word = true;
            continue;
        }
        if has_word && matches!(c, '.' | '!' | '?' | '…') {
            while matches!(chars.peek(), Some('.' | '!' | '?' | '…')) {
                chars.next();
            }
            let boundary = chars.peek().is_none_or(|next| next.is_whitespace());
            if boundary {
                count += 1;
                has_word = false;
            }
        }
    }
    if has_word {
        count += 1;
    }
    count
}

/// Soft omission signal: EN has multiple sentences but RU is shorter in both
/// characters and sentence count. Advisory only (`Severity::Hint`).
pub fn omit_size_outlier(en_text: &str, ru_text: &str) -> bool {
    let en_chars = en_text.chars().count();
    if en_chars < OMIT_SIZE_MIN_EN_CHARS {
        return false;
    }
    let en_sentences = approx_sentence_count(en_text);
    if en_sentences < 2 {
        return false;
    }
    let ru_sentences = approx_sentence_count(ru_text);
    if ru_sentences >= en_sentences {
        return false;
    }
    let ru_chars = ru_text.chars().count();
    (ru_chars as f64 / en_chars as f64) < OMIT_SIZE_MAX_RATIO
}

/// N8-04: whole-block clause parity and tree-depth checks.
pub fn check_clause_parity(
    en_text: &str,
    ru_text: &str,
    en_parser: &ensyntax::Parser,
    ru_parser: &RuParser,
    morph: &MorphEngine,
) -> Vec<RuQaFinding> {
    let stats = analyze_syntax_parity(en_text, ru_text, en_parser, ru_parser, morph);
    check_clause_parity_stats(stats, en_text, ru_text)
}

/// Reuse the parsed block when both feature vectors and findings are needed.
pub fn check_clause_parity_stats(
    stats: SyntaxParityStats,
    en_text: &str,
    ru_text: &str,
) -> Vec<RuQaFinding> {
    let mut findings = Vec::new();
    let src = en_text.chars().count();
    let tgt = ru_text.chars().count();
    // Length corroborates moderate syntactic drift. Extreme gaps retain priority.
    let ratio = tgt as f64 / src.max(1) as f64;
    if stats.en_clauses >= 3 && stats.ru_clauses <= 1 {
        let strong = ratio < 0.90 || stats.en_clauses - stats.ru_clauses >= 6;
        findings.push(finding(
            "SYN-CLAUSE-GAP",
            if strong {
                Severity::Warning
            } else {
                Severity::Hint
            },
            format!(
                "EN block has {} clause arcs and RU has {} — check for omission or restructuring",
                stats.en_clauses, stats.ru_clauses
            ),
            format!(
                "en_clauses={} ru_clauses={}",
                stats.en_clauses, stats.ru_clauses
            ),
        ));
    }
    if stats.ru_max_depth >= 7 && stats.ru_max_depth > stats.en_max_depth + 2 {
        let strong = ratio > 1.10 || stats.ru_max_depth - stats.en_max_depth >= 6;
        findings.push(finding(
            "SYN-HEAVY-TREE",
            if strong {
                Severity::Warning
            } else {
                Severity::Hint
            },
            format!(
                "RU dependency depth {} exceeds EN depth {} by more than 2",
                stats.ru_max_depth, stats.en_max_depth
            ),
            format!(
                "ru_depth={} en_depth={}",
                stats.ru_max_depth, stats.en_max_depth
            ),
        ));
    }
    if omit_size_outlier(en_text, ru_text) {
        findings.push(finding(
            "OMIT-SIZE-OUTLIER",
            Severity::Hint,
            format!(
                "RU is shorter than EN in both sentences and length (ratio {ratio:.2}) — check for omission"
            ),
            format!(
                "en_chars={src} ru_chars={tgt} en_sentences={} ru_sentences={}",
                approx_sentence_count(en_text),
                approx_sentence_count(ru_text)
            ),
        ));
    }
    findings
}

type FeatTriple = (Option<String>, Option<String>, Option<String>);

fn feature_triples(
    token: &SyntaxToken,
    allowed_pos: &[&str],
    allow_cased_verb: bool,
) -> Vec<FeatTriple> {
    let filtered: Vec<FeatTriple> = token
        .all_feats
        .iter()
        .filter(|(p, c, _, _)| {
            allowed_pos.contains(&p.as_str()) || (allow_cased_verb && p == "VERB" && c.is_some())
        })
        .map(|(_, c, n, g)| (c.clone(), n.clone(), g.clone()))
        .collect();
    if !filtered.is_empty() {
        return filtered;
    }
    vec![(
        token.case.clone(),
        token.number.clone(),
        token.gender.clone(),
    )]
}

fn has_clause_boundary_between(sentence: &str, a: &SyntaxToken, b: &SyntaxToken) -> bool {
    let (lo, hi) = if a.end <= b.start {
        (a.end, b.start)
    } else if b.end <= a.start {
        (b.end, a.start)
    } else {
        return false;
    };
    let Some(between) = sentence.get(lo..hi) else {
        return false;
    };
    between
        .chars()
        .any(|c| matches!(c, ',' | ';' | ':' | '—' | '–' | '(' | ')'))
}

fn is_hyphenated_po_adverb(sentence: &str, tok: &SyntaxToken) -> bool {
    let Some(prefix) = sentence.get(..tok.start) else {
        return false;
    };
    let lower = prefix.to_lowercase();
    lower.ends_with("по-")
        && !lower
            .strip_suffix("по-")
            .and_then(|s| s.chars().next_back())
            .is_some_and(char::is_alphabetic)
}

fn is_vsego_particle(tokens: &[SyntaxToken], dep_index: usize) -> bool {
    tokens[dep_index].raw.to_lowercase() == "всего"
        && tokens
            .get(dep_index + 1)
            .is_some_and(|next| matches!(next.raw.to_lowercase().as_str(), "лишь" | "только"))
}

fn is_genitive_complement_after_quantifier(tokens: &[SyntaxToken], head_index: usize) -> bool {
    if matches!(
        tokens[head_index].raw.to_lowercase().as_str(),
        "один"
            | "одна"
            | "одно"
            | "тысяча"
            | "сотня"
            | "пара"
            | "несколько"
            | "много"
            | "мало"
    ) {
        return true;
    }
    tokens
        .get(head_index + 1)
        .is_some_and(|next| next.raw.eq_ignore_ascii_case("из") || next.raw.to_lowercase() == "из")
}

fn is_impersonal_predicative(token: &SyntaxToken) -> bool {
    let low = token.raw.to_lowercase().replace('ё', "е");
    matches!(
        low.as_str(),
        "достаточно"
            | "необходимо"
            | "можно"
            | "нужно"
            | "надо"
            | "нельзя"
            | "важно"
            | "трудно"
            | "легко"
            | "просто"
            | "сложно"
            | "пора"
            | "жаль"
            | "стыдно"
            | "страшно"
            | "больно"
            | "приятно"
            | "хорошо"
            | "плохо"
            | "полезно"
            | "вредно"
            | "возможно"
            | "невозможно"
            | "вероятно"
            | "очевидно"
            | "известно"
            | "понятно"
            | "ясно"
            | "видно"
            | "слышно"
            | "хватит"
            | "довольно"
            | "стоит"
            | "следует"
            | "приходится"
            | "пришлось"
    )
}

fn is_russian_preposition(token: &SyntaxToken) -> bool {
    let low = token.raw.to_lowercase();
    token.upos == "ADP"
        || matches!(
            low.as_str(),
            "в" | "во"
                | "на"
                | "о"
                | "об"
                | "обо"
                | "по"
                | "из"
                | "от"
                | "до"
                | "для"
                | "с"
                | "со"
                | "к"
                | "ко"
                | "у"
                | "при"
                | "без"
                | "под"
                | "над"
                | "за"
                | "перед"
                | "между"
        )
}

/// Skip `rusyntax` mis-attachments where a modifier (`другой` in `на ветру
/// другой плакат`) sits immediately before a compatible nominal head while the
/// predicted head is incompatible.
fn has_closer_compatible_nominal(
    tokens: &[SyntaxToken],
    dep_index: usize,
    head_index: usize,
) -> bool {
    let dep = &tokens[dep_index];
    for (idx, cand) in tokens
        .iter()
        .enumerate()
        .take(tokens.len().min(dep_index + 3))
        .skip(dep_index + 1)
    {
        if idx == head_index {
            continue;
        }
        if matches!(cand.upos.as_str(), "NOUN" | "PROPN" | "PRON")
            && compatible_features(dep, cand)
        {
            return true;
        }
    }
    false
}

/// Skip elided prepositional phrases (`в каждом главную роль играл`), where the
/// modifier right after a preposition acts as the nominal head of the PP.
fn is_elided_prepositional_nominal(tokens: &[SyntaxToken], dep_index: usize) -> bool {
    dep_index > 0
        && is_russian_preposition(&tokens[dep_index - 1])
        && !has_closer_compatible_nominal(tokens, dep_index, dep_index)
}

fn looks_like_ru_active_participle(word: &str) -> bool {
    let low = word.to_lowercase();
    let stem = [
        "ущего", "ющего", "ащего", "ящего", "ущему", "ющему", "ащему", "ящему", "ущей", "ющей",
        "ащей", "ящей", "ущую", "ющую", "ащую", "ящую", "ущим", "ющим", "ащим", "ящим", "ущих",
        "ющих", "ащих", "ящих", "ущие", "ющие", "ащие", "ящие", "ущая", "ющая", "ащая", "ящая",
        "ущее", "ющее", "ащее", "ящее", "ущий", "ющий", "ащий", "ящий", "вшего", "вшему", "вшей",
        "вшую", "вшим", "вших", "вшие", "вшая", "вшее", "вший",
    ];
    low.chars().count() >= 6 && stem.iter().any(|s| low.ends_with(s))
}

/// Skip `rusyntax` mis-attachments where a participle (`противостоящей` in
/// `руководителя команды, противостоящей вирусу`) is attached to its following
/// object instead of its preceding compatible noun head.
fn is_participle_with_adjacent_object(
    tokens: &[SyntaxToken],
    dep_index: usize,
    head_index: usize,
) -> bool {
    let dep = &tokens[dep_index];
    if head_index != dep_index + 1 {
        return false;
    }
    let is_participle = dep.feats.contains("VerbForm=Part")
        || (dep.upos == "VERB" && dep.case.is_some())
        || dep.all_feats.iter().any(|(p, ..)| p == "VERB")
        || looks_like_ru_active_participle(&dep.raw);
    if !is_participle {
        return false;
    }
    let start = dep_index.saturating_sub(2);
    tokens[start..dep_index]
        .iter()
        .any(|prev| matches!(prev.upos.as_str(), "NOUN" | "PROPN") && compatible_features(dep, prev))
}

fn is_predicative_or_appositive_pair(
    tokens: &[SyntaxToken],
    dep_index: usize,
    head_index: usize,
) -> bool {
    let dep = &tokens[dep_index];
    let head = &tokens[head_index];
    head.upos == "PRON" && dep.case.as_deref() == Some("Ins")
}

fn is_hyphenated_apposition(sentence: &str, a: &SyntaxToken, b: &SyntaxToken) -> bool {
    let (lo, hi) = if a.end <= b.start {
        (a.end, b.start)
    } else if b.end <= a.start {
        (b.end, a.start)
    } else {
        return false;
    };
    let Some(between) = sentence.get(lo..hi) else {
        return false;
    };
    matches!(between, "-" | "‐" | "‑")
}

fn is_paucal_numeral_word(word: &str) -> bool {
    matches!(
        word.to_lowercase().as_str(),
        "два" | "две" | "три" | "четыре" | "полтора" | "полторы" | "оба" | "обе"
    )
}

fn is_paucal_numeral_construction(
    sentence: &str,
    tokens: &[SyntaxToken],
    dep_index: usize,
    head_index: usize,
) -> bool {
    let dep = &tokens[dep_index];
    let head = &tokens[head_index];
    let has_prev_paucal_word =
        (dep_index.saturating_sub(2)..dep_index).any(|i| is_paucal_numeral_word(&tokens[i].raw));
    let has_prev_paucal_digit = sentence
        .get(..dep.start)
        .and_then(|prefix| {
            let trimmed = prefix.trim_end();
            let digits: String = trimmed
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            let num: String = digits.chars().rev().collect();
            num.parse::<u32>().ok()
        })
        .is_some_and(|n| matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14));
    if !has_prev_paucal_word && !has_prev_paucal_digit {
        return false;
    }
    let dep_ok = dep.all_feats.iter().any(|(_, c, n, _)| {
        n.as_deref() == Some("Plur") && matches!(c.as_deref(), Some("Gen") | Some("Nom"))
    });
    let head_ok = head
        .all_feats
        .iter()
        .any(|(_, c, n, _)| n.as_deref() == Some("Sing") && c.as_deref() == Some("Gen"));
    dep_ok && head_ok
}

fn compatible_features(dep: &SyntaxToken, head: &SyntaxToken) -> bool {
    if dep.upos == "X" || head.upos == "X" {
        return true;
    }
    // Non-agreeing pronominal forms (`то`, `это`) frequently trigger false
    // `det` arcs in `rusyntax` across long clauses.
    if matches!(
        dep.raw.to_lowercase().as_str(),
        "то" | "это" | "всё" | "все"
    ) && dep.upos == "PRON"
    {
        return true;
    }
    let dep_triples = feature_triples(dep, &["ADJ", "DET", "PRON", "NUM"], true);
    let head_is_lower_noun =
        head.upos == "NOUN" && head.raw.chars().next().is_some_and(char::is_lowercase);
    let head_pos: &[&str] = if head_is_lower_noun {
        &["NOUN", "PRON", "NUM", "ADJ"]
    } else {
        &["NOUN", "PROPN", "PRON", "NUM", "ADJ"]
    };
    let head_triples = feature_triples(head, head_pos, false);
    for (dc, dn, dg) in &dep_triples {
        for (hc, hn, hg) in &head_triples {
            let case_ok = dc.is_none() || hc.is_none() || dc == hc;
            let number_ok = dn.is_none() || hn.is_none() || dn == hn;
            let plural = dn.as_deref() == Some("Plur") || hn.as_deref() == Some("Plur");
            let gender_ok = plural || dg.is_none() || hg.is_none() || dg == hg;
            if case_ok && number_ok && gender_ok {
                return true;
            }
        }
    }
    false
}

fn punctuation_tokens(text: &str) -> usize {
    text.chars()
        .filter(|c| matches!(c, ',' | ';' | ':' | '.' | '!' | '?' | '…' | '—'))
        .count()
}

fn is_heading_like(tokens: &[SyntaxToken]) -> bool {
    tokens.len() <= 2
}

fn has_subordinate_marker(tokens: &[SyntaxToken]) -> bool {
    tokens.iter().any(|t| {
        t.lemma == "который"
            || t.lemma == "чей"
            || matches!(
                t.raw.to_lowercase().as_str(),
                "где" | "куда" | "откуда" | "когда" | "пока"
            )
    })
}

const INDECLINABLE_POSSESSIVES: &[&str] = &["его", "её", "ее", "их"];
const CHAIN_STOPWORDS: &[&str] = &[
    "что", "кто", "как", "когда", "где", "куда", "откуда", "пока", "если", "чтобы", "хотя",
    "ведь", "даже", "только", "именно", "который", "которая", "которое", "которые", "которого",
    "которой", "которых", "этого", "всех",
];

fn modifier_case_readings(token: &SyntaxToken) -> Vec<FeatTriple> {
    let mut out = Vec::new();
    for (pos, case, number, gender) in &token.all_feats {
        if !matches!(pos.as_str(), "ADJ" | "DET" | "PRON") || case.is_none() {
            continue;
        }
        let reading = (case.clone(), number.clone(), gender.clone());
        if !out.contains(&reading) {
            out.push(reading);
        }
    }
    out
}

fn nominal_case_readings(token: &SyntaxToken) -> Vec<FeatTriple> {
    let mut out = Vec::new();
    for (pos, case, number, gender) in &token.all_feats {
        if !matches!(pos.as_str(), "NOUN" | "PROPN") || case.is_none() {
            continue;
        }
        let reading = (case.clone(), number.clone(), gender.clone());
        if !out.contains(&reading) {
            out.push(reading);
        }
    }
    out
}

fn readings_compatible(left: &FeatTriple, right: &FeatTriple) -> bool {
    let (Some(left_case), Some(right_case)) = (&left.0, &right.0) else {
        return false;
    };
    if left_case != right_case {
        return false;
    }
    if let (Some(left_num), Some(right_num)) = (&left.1, &right.1)
        && left_num != right_num
    {
        return false;
    }
    let plural = left.1.as_deref() == Some("Plur") || right.1.as_deref() == Some("Plur");
    if plural {
        return true;
    }
    match (&left.2, &right.2) {
        (Some(left_gender), Some(right_gender)) => left_gender == right_gender,
        _ => true,
    }
}

fn readings_overlap(left: &[FeatTriple], right: &[FeatTriple]) -> bool {
    left.iter()
        .any(|a| right.iter().any(|b| readings_compatible(a, b)))
}

fn reading_cases_overlap(left: &[FeatTriple], right: &[FeatTriple]) -> bool {
    left.iter().any(|a| {
        a.0.as_deref().is_some_and(|left_case| {
            right
                .iter()
                .any(|b| b.0.as_deref() == Some(left_case))
        })
    })
}

fn has_chain_boundary(sentence: &str, a: &SyntaxToken, b: &SyntaxToken) -> bool {
    let (lo, hi) = if a.end <= b.start {
        (a.end, b.start)
    } else if b.end <= a.start {
        (b.end, a.start)
    } else {
        return true;
    };
    sentence.get(lo..hi).is_none_or(|between| {
        between
            .chars()
            .any(|c| matches!(c, ',' | ';' | ':' | '—' | '–' | '-' | '(' | ')' | '«' | '»' | '„' | '“' | '!' | '?' | '.'))
    })
}

/// Adds `SYN-CASE-GOV` mismatches for contiguous modifier chains ending in a
/// nominal (`в этой большом городе`), using every dictionary reading in
/// `all_feats` instead of only the first parse.
fn collect_modifier_chain_mismatches(
    sentence: &str,
    tokens: &[SyntaxToken],
    mismatches: &mut HashMap<usize, usize>,
) {
    for (noun_index, noun) in tokens.iter().enumerate() {
        if !matches!(noun.upos.as_str(), "NOUN" | "PROPN") {
            continue;
        }
        // Hyphenated compounds (`пресс-конференции`) split into two word tokens.
        let next_to_hyphen = sentence
            .get(..noun.start)
            .is_some_and(|prefix| prefix.ends_with('-'))
            || sentence
                .get(noun.end..)
                .is_some_and(|suffix| suffix.starts_with('-'));
        if next_to_hyphen {
            continue;
        }
        let noun_readings = nominal_case_readings(noun);
        if noun_readings.is_empty() {
            continue;
        }
        let mut chain: Vec<usize> = Vec::new();
        for step in 1..=3 {
            if noun_index < step {
                break;
            }
            let index = noun_index - step;
            if has_chain_boundary(sentence, &tokens[index], &tokens[index + 1]) {
                break;
            }
            let token = &tokens[index];
            let raw_lower = token.raw.to_lowercase();
            if INDECLINABLE_POSSESSIVES.contains(&raw_lower.as_str())
                || CHAIN_STOPWORDS.contains(&raw_lower.as_str())
                || raw_lower.starts_with("котор")
            {
                break;
            }
            if !matches!(token.upos.as_str(), "ADJ" | "DET")
                || token.feats.contains("VerbForm=Part")
                || token
                    .all_feats
                    .iter()
                    .any(|(pos, ..)| matches!(pos.as_str(), "VERB" | "NOUN" | "PROPN"))
                || looks_like_ru_active_participle(&token.raw)
                || modifier_case_readings(token).is_empty()
            {
                break;
            }
            chain.insert(0, index);
        }
        if chain.len() < 2 {
            continue;
        }
        let mut previous: Option<usize> = None;
        for &index in &chain {
            if let Some(prev) = previous {
                let left = modifier_case_readings(&tokens[prev]);
                let right = modifier_case_readings(&tokens[index]);
                if !readings_overlap(&left, &right)
                    && reading_cases_overlap(&left, &right)
                    && !is_paucal_numeral_construction(sentence, tokens, prev, index)
                {
                    mismatches.entry(prev).or_insert(index);
                }
            }
            previous = Some(index);
        }
        if let Some(last) = previous {
            let last_readings = modifier_case_readings(&tokens[last]);
            if !readings_overlap(&last_readings, &noun_readings)
                && reading_cases_overlap(&last_readings, &noun_readings)
                && !is_paucal_numeral_construction(sentence, tokens, last, noun_index)
            {
                mismatches.entry(last).or_insert(noun_index);
            }
        }
    }
}

fn subject_gender_mismatch(verb: &SyntaxToken, noun: &SyntaxToken) -> bool {
    if verb.upos != "VERB"
        || !verb.feats.contains("Tense=Past")
        || !verb.feats.contains("VerbForm=Fin")
        || verb.number.as_deref() != Some("Sing")
        || noun.upos != "NOUN"
    {
        return false;
    }
    // A parser can label an accusative object as nsubj («взгляд заволокло»).
    if !matches!(
        verb.lemma.as_str(),
        "витать"
            | "царить"
            | "господствовать"
            | "преобладать"
            | "звучать"
            | "раздаваться"
            | "раздаться"
            | "возникнуть"
            | "появиться"
            | "исчезнуть"
            | "наступить"
            | "воцариться"
            | "доноситься"
            | "разноситься"
            | "царствовать"
    ) || noun
        .all_feats
        .iter()
        .any(|(p, c, _, _)| p == "NOUN" && c.as_deref() == Some("Gen"))
    {
        return false;
    }
    let Some(gender) = &verb.gender else {
        return false;
    };
    let mut nominative = false;
    for (pos, case, number, g) in &noun.all_feats {
        if pos != "NOUN" || case.as_deref() != Some("Nom") {
            continue;
        }
        if number.as_deref() != Some("Sing") || g.is_none() || g.as_ref() == Some(gender) {
            return false;
        }
        nominative = true;
    }
    // Feminine semantic agreement with a masculine profession («врач пришла») is valid.
    nominative && (gender == "Neut" || noun.gender.as_deref() == Some("Neut"))
}

fn sentence_checks(
    sentence: &str,
    tokens: &[SyntaxToken],
    rels: &[rusyntax::Relation<'_>],
) -> Vec<RuQaFinding> {
    let mut findings = Vec::new();
    let word_count = tokens.len();
    let punct = punctuation_tokens(sentence);
    if word_count == 0 || is_heading_like(tokens) {
        return findings;
    }
    for (i, rel) in rels.iter().enumerate() {
        if rel.deprel != "nsubj"
            || rel.head == 0
            || rel.head > tokens.len()
            || i.abs_diff(rel.head - 1) != 1
        {
            continue;
        }
        let verb = &tokens[rel.head - 1];
        let noun = &tokens[i];
        if subject_gender_mismatch(verb, noun) && !has_clause_boundary_between(sentence, verb, noun)
        {
            findings.push(finding(
                "SYN-SUBJECT-GENDER",
                Severity::Warning,
                format!(
                    "Проверьте согласование в роде: «{}» и «{}»",
                    noun.raw, verb.raw
                ),
                sentence.trim().chars().take(140).collect(),
            ));
            break;
        }
    }
    let subordinate = has_subordinate_marker(tokens);
    let long_for_root = word_count >= 8 || (word_count + punct >= 8 && subordinate);
    // Allow direct adjacent mismatches in short clauses (>= 4 words) to catch `в этой биоме`.
    let long_for_case = word_count >= 4;

    let has_predicate = tokens.iter().any(|t| {
        matches!(t.upos.as_str(), "VERB" | "AUX")
            && (t.feats.contains("VerbForm=Fin") || t.feats.contains("Mood="))
            || (t.upos == "ADJ" && t.feats.contains("Variant=Short"))
    });
    if long_for_root && !has_predicate {
        let root_index = rels
            .iter()
            .position(|rel| rel.head == 0 || rel.deprel == "root")
            .unwrap_or(0);
        let root = &tokens[root_index];
        let nominal = matches!(root.upos.as_str(), "NOUN" | "PROPN" | "PRON");
        let predicate_root =
            matches!(root.upos.as_str(), "VERB" | "AUX" | "ADJ") || is_impersonal_predicative(root);
        let broken = if predicate_root {
            false
        } else if nominal {
            subordinate
        } else {
            true
        };
        if broken {
            findings.push(finding(
                "SYN-BROKEN-ROOT",
                Severity::Warning,
                format!(
                    "Long sentence has no predicate; root '{}' ({}) is not a finite verb/copula and a subordinate clause is left dangling",
                    root.raw, root.upos
                ),
                sentence.trim().chars().take(140).collect(),
            ));
        }
    }

    if long_for_case {
        let mut mismatches: HashMap<usize, usize> = HashMap::new();
        for (index, rel) in rels.iter().enumerate() {
            let base = rel.deprel.split(':').next().unwrap_or(rel.deprel);
            if !matches!(base, "amod" | "det") {
                continue;
            }
            if rel.head == 0 || rel.head > tokens.len() || rel.head - 1 == index {
                continue;
            }
            let head_index = rel.head - 1;
            let dist = index.abs_diff(head_index);
            if dist > 4 || (word_count < 8 && dist > 1) {
                continue;
            }
            let dep = &tokens[index];
            let head = &tokens[head_index];
            if !matches!(
                head.upos.as_str(),
                "NOUN" | "PROPN" | "PRON" | "NUM" | "ADJ"
            ) {
                continue;
            }
            if is_hyphenated_po_adverb(sentence, dep)
                || is_vsego_particle(tokens, index)
                || is_hyphenated_apposition(sentence, dep, head)
                || is_paucal_numeral_construction(sentence, tokens, index, head_index)
                || has_clause_boundary_between(sentence, dep, head)
                || is_genitive_complement_after_quantifier(tokens, head_index)
                || is_predicative_or_appositive_pair(tokens, index, head_index)
                || has_closer_compatible_nominal(tokens, index, head_index)
                || (is_elided_prepositional_nominal(tokens, index)
                    && !(head_index == index + 1
                        && dep.upos == "ADJ"
                        && head.upos == "NOUN"
                        && matches!(tokens[index - 1].lemma.as_str(), "к" | "ко")
                        && modifier_case_readings(dep)
                            .iter()
                            .any(|r| r.0.as_deref() == Some("Dat"))
                        && nominal_case_readings(head)
                            .iter()
                            .any(|r| r.0.as_deref() == Some("Dat"))))
                || is_participle_with_adjacent_object(tokens, index, head_index)
            {
                continue;
            }
            if !compatible_features(dep, head) {
                mismatches.entry(index).or_insert(head_index);
            }
        }
        collect_modifier_chain_mismatches(sentence, tokens, &mut mismatches);
        if !mismatches.is_empty() {
            let pairs: Vec<String> = mismatches
                .iter()
                .take(3)
                .map(|(dep, head)| format!("{}/{}", tokens[*dep].raw, tokens[*head].raw))
                .collect();
            findings.push(finding(
                "SYN-CASE-GOV",
                Severity::Warning,
                format!(
                    "Agreement mismatch between modifier and head in long sentence ({})",
                    pairs.join(", ")
                ),
                sentence.trim().chars().take(140).collect(),
            ));
        }
    }
    findings
}

/// N8-05: long-sentence root/predicate and amod/det agreement checks.
pub fn check_ru_syntax_quality(
    ru_text: &str,
    ru_parser: &RuParser,
    morph: &MorphEngine,
) -> Vec<RuQaFinding> {
    let narrative = crate::ru_features_qa::strip_direct_speech(ru_text);
    if narrative.trim().is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for sentence in morph.split_sentences_ru(&narrative) {
        let tokens = tokenize_sentence(morph, &sentence, false);
        if tokens.is_empty() {
            continue;
        }
        let rels = parse_ru(ru_parser, &tokens);
        findings.extend(sentence_checks(&sentence, &tokens, &rels));
    }
    findings
}

/// N8-04 + N8-05 with optional models: missing `ru-syntax.bin` /
/// `en-syntax.bin` silently yields no findings.
pub fn check_syntax_parity_checks(
    src: &str,
    tgt: &str,
    ru_parser: Option<&RuParser>,
    en_parser: Option<&ensyntax::Parser>,
    morph: &MorphEngine,
) -> Vec<RuQaFinding> {
    let mut findings = Vec::new();
    if let (Some(ru), Some(en)) = (ru_parser, en_parser)
        && !src.trim().is_empty()
        && !tgt.trim().is_empty()
    {
        let stats = analyze_with_collocations(src, tgt, en, ru, morph, Some(&mut findings));
        findings.extend(check_clause_parity_stats(stats, src, tgt));
    }
    if let Some(ru) = ru_parser {
        findings.extend(check_ru_syntax_quality(tgt, ru, morph));
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn morph() -> MorphEngine {
        MorphEngine::bundled().expect("bundled NLP")
    }

    fn models() -> Option<(RuParser, ensyntax::Parser)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("models");
        let ru_path = dir.join("ru-syntax.bin");
        let en_path = dir.join("en-syntax.bin");
        if !ru_path.exists() || !en_path.exists() {
            return None;
        }
        Some((
            RuParser::from_path(&ru_path).expect("load ru-syntax.bin"),
            ensyntax::Parser::from_path(&en_path).expect("load en-syntax.bin"),
        ))
    }

    #[test]
    fn naturalness_uses_both_languages_and_never_forces_a_patch() {
        let Some((ru, en)) = models() else { return };
        let m = morph();
        let notes = |a, b| {
            check_syntax_parity_checks(a, b, Some(&ru), Some(&en), &m)
                .into_iter()
                .filter(|f| f.code == crate::literary::naturalness::CODE)
                .collect::<Vec<_>>()
        };
        let english = "He made a decision.";
        let bad = notes(english, "Он взял решение.");
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].severity, Severity::Hint);
        assert!(bad[0].message.contains("принять решение"));
        assert!(notes(english, "Он принял решение.").is_empty());
        assert!(notes(english, "Суд вынес решение.").is_empty());
        assert!(notes("He took the document.", "Он взял решение.").is_empty());
        assert!(notes(english, "Он взял карандаш. Решение было простым.").is_empty());
    }

    #[test]
    fn calibrated_parity_keeps_borderline_and_extreme_findings() {
        let en = "abcdefghij";
        let both = SyntaxParityStats {
            en_clauses: 3,
            ru_clauses: 1,
            en_max_depth: 4,
            ru_max_depth: 7,
        };
        let predict = |s, n| {
            check_clause_parity_stats(s, en, &"я".repeat(n))
                .into_iter()
                .map(|f| f.severity)
                .collect::<Vec<_>>()
        };
        use Severity::{Hint, Warning};
        assert_eq!(predict(both, 8), [Warning, Hint]);
        assert_eq!(predict(both, 9), [Hint, Hint]);
        assert_eq!(predict(both, 11), [Hint, Hint]);
        assert_eq!(predict(both, 12), [Hint, Warning]);
        assert_eq!(
            predict(
                SyntaxParityStats {
                    en_clauses: 7,
                    ru_max_depth: 10,
                    ..both
                },
                10
            ),
            [Warning, Warning]
        );
        assert!(predict(SyntaxParityStats::default(), 0).is_empty());
    }

    #[test]
    fn n8_04_05_missing_syntax_models_skip_silently() {
        let m = morph();
        assert!(
            check_syntax_parity_checks(
                "The man who came told us that the ship had arrived.",
                "Корабль, который медленно по орбите вокруг.",
                None,
                None,
                &m
            )
            .is_empty()
        );
    }

    #[test]
    fn n8_04_clause_gap_positive_and_split_negative() {
        let Some((ru, en)) = models() else {
            return;
        };
        let m = morph();
        let src = "The man who came here told us that the ship had arrived, and then he left.";
        let gap = check_clause_parity(src, "Мужчина сказал о корабле.", &en, &ru, &m);
        assert!(
            gap.iter().any(|f| f.code == "SYN-CLAUSE-GAP"),
            "expected SYN-CLAUSE-GAP, got {gap:?}"
        );
        assert!(
            gap.iter()
                .filter(|f| f.code == "SYN-CLAUSE-GAP")
                .all(|f| f.severity != Severity::Error)
        );

        // Split 1→2 keeps every clause across the whole block.
        let split = check_clause_parity(
            src,
            "Мужчина, который пришёл сюда, сказал нам, что корабль прибыл. А потом он ушёл.",
            &en,
            &ru,
            &m,
        );
        assert!(
            !split.iter().any(|f| f.code == "SYN-CLAUSE-GAP"),
            "split kept clauses: {split:?}, stats={:?}",
            analyze_syntax_parity(
                src,
                "Мужчина, который пришёл сюда, сказал нам, что корабль прибыл. А потом он ушёл.",
                &en,
                &ru,
                &m
            )
        );
    }

    #[test]
    fn n8_04_heavy_tree_positive() {
        let Some((ru, en)) = models() else {
            return;
        };
        let m = morph();
        let src = "The house stood by the road.";
        let heavy = "Дом, в котором жил человек, который знал женщину, которая любила мужчину, который построил корабль, стоял у дороги.";
        let stats = analyze_syntax_parity(src, heavy, &en, &ru, &m);
        let findings = check_clause_parity(src, heavy, &en, &ru, &m);
        assert!(
            findings.iter().any(|f| f.code == "SYN-HEAVY-TREE"),
            "expected SYN-HEAVY-TREE, stats={stats:?}, findings={findings:?}"
        );
    }

    #[test]
    fn past_subject_and_modifier_agreement() {
        let Some((ru, _)) = models() else { return };
        let m = morph();
        let flagged = |text, code| {
            check_ru_syntax_quality(text, &ru, &m)
                .iter()
                .any(|f| f.code == code)
        };
        assert!(flagged(
            "В воздухе витало дух соперничества.",
            "SYN-SUBJECT-GENDER"
        ));
        for text in [
            "В воздухе витало напряжение.",
            "В воздухе витал дух соперничества.",
            "К вечеру врач пришла.",
            "В окно светило солнце.",
            "В зале стояли люди.",
            "В мастерской собралось человек сорок.",
            "На миг взгляд заволокло красным.",
            "Он молча покинул собрание жильцов.",
            "На улице показалось несколько человек.",
        ] {
            assert!(!flagged(text, "SYN-SUBJECT-GENDER"), "{text}");
        }
        assert!(flagged(
            "Всё сводилось к неуклюжему возне с экранами.",
            "SYN-CASE-GOV"
        ));
        assert!(!flagged(
            "Всё сводилось к неуклюжей возне с экранами.",
            "SYN-CASE-GOV"
        ));
    }

    #[test]
    fn n8_05_broken_root_positive_and_short_parcels_negative() {
        let Some((ru, _en)) = models() else {
            return;
        };
        let m = morph();
        let broken =
            check_ru_syntax_quality("Корабль, который медленно по орбите вокруг.", &ru, &m);
        assert!(
            broken.iter().any(|f| f.code == "SYN-BROKEN-ROOT"),
            "expected SYN-BROKEN-ROOT, got {broken:?}"
        );
        assert!(broken.iter().all(|f| f.severity != Severity::Error));

        for quiet in [
            "Тишина. Темнота. Ни звука.",
            "Глава 1. Корабль",
            "«Корабль, который медленно по орбите вокруг.»",
            "Корабль медленно летел по орбите вокруг планеты.",
            "Он подошёл к двери, открыл её и вышел в коридор, где было темно.",
        ] {
            let found = check_ru_syntax_quality(quiet, &ru, &m);
            assert!(found.is_empty(), "false positive on {quiet:?}: {found:?}");
        }
    }

    #[test]
    fn n8_05_case_government_positive_and_clean_sentence_negative() {
        let Some((ru, _en)) = models() else {
            return;
        };
        let m = morph();
        let bad = check_ru_syntax_quality(
            "Он увидел вчера на улице очень красивый красный машина.",
            &ru,
            &m,
        );
        assert!(
            bad.iter().any(|f| f.code == "SYN-CASE-GOV"),
            "expected SYN-CASE-GOV, got {bad:?}"
        );

        let clean = check_ru_syntax_quality(
            "Старый моряк с седой бородой медленно шёл по длинной каменной набережной.",
            &ru,
            &m,
        );
        assert!(
            !clean.iter().any(|f| f.code == "SYN-CASE-GOV"),
            "false SYN-CASE-GOV on clean sentence: {clean:?}"
        );

        // Live pilot regressions from The Mercy of Gods (Chapter 2) and Shroud v2.
        for sample in [
            "Но и науки умеют рассказывать историю, пусть даже несовершенная человеческая память размазала все подробности.",
            "А потом, три с половиной тысячи лет назад, люди появились в летописи окаменелостей и заняли большую часть суши.",
            "Вы желаете знать о первой нашей встрече с врагом, но мне куда вероятнее, что никакая одновременность невозможна.",
            "В безсветной, сокрушающей, леденящей бездне, которая и была миром Пелены.",
            "Потому что творилось что-то странное, а спектрографический анализ атмосферы луны сулил любопытное чтиво.",
            "Глядишь, там найдётся что-нибудь по-настоящему полезное, что можно выгрести.",
            "Глубинный дрон четырнадцатый — предыдущие тринадцать сгинули в непроглядной ночи внизу.",
            "Все мы сидели в темноте — в буквальном смысле — и ждали, вырвется ли на сей раз хоть что-нибудь из вопящего забвения там, внизу.",
            "В извлечённом ядре данных дрона хранилось четыре часа записей.",
            "И те же самые книжки сводились к жестяному, чуть надтреснутому гимну предопределённой судьбе: мол, все эти страдания и отчаяние были, разумеется, к лучшему.",
            "Я была всего лишь административным помощником директора Бартоха.",
            "Модуль на судном-пиршеством, способным перестраиваться под что угодно.",
            "В конце концов, однако, мы вытащили три пригодных блока данных, три комплекта проб атмосферы и один дрон.",
            "Я всего лишь бедный инженер, а эти придурки всё время требуют от меня невозможного.",
        ] {
            let found = check_ru_syntax_quality(sample, &ru, &m);
            assert!(
                !found.iter().any(|f| f.code == "SYN-CASE-GOV"),
                "false SYN-CASE-GOV on {sample:?}: {found:?}"
            );
        }
    }

    #[test]
    fn cal02_modifier_chain_agreement_catches_bad_and_skips_good() {
        let Some((ru, _en)) = models() else {
            return;
        };
        let m = morph();
        let bad = check_ru_syntax_quality("В этой большом городе было тихо.", &ru, &m);
        assert!(
            bad.iter().any(|f| f.code == "SYN-CASE-GOV"),
            "expected SYN-CASE-GOV, got {bad:?}"
        );
        for good in [
            "В этом большом городе было тихо.",
            "В этой большой комнате было тихо.",
            "В этом большом старом городе было тихо.",
            "В его большом городе было тихо.",
        ] {
            let found = check_ru_syntax_quality(good, &ru, &m);
            assert!(
                !found.iter().any(|f| f.code == "SYN-CASE-GOV"),
                "false SYN-CASE-GOV on {good:?}: {found:?}"
            );
        }
    }

    #[test]
    fn cal05_omit_size_outlier_requires_multi_sentence_and_length_drop() {
        assert!(omit_size_outlier(
            "The old sailor walked along the quiet embankment. He stopped and looked at the grey water.",
            "Старый моряк."
        ));
        assert!(!omit_size_outlier(
            "The old sailor walked along the quiet embankment.",
            "Старый моряк шёл."
        ));
        assert!(!omit_size_outlier(
            "The old sailor walked along the quiet embankment. He stopped and looked at the grey water.",
            "Старый моряк шёл по тихой набережной. Он остановился и посмотрел на серую воду."
        ));
    }

    #[test]
    fn ref15_calibration_orwell_and_gone_girl_false_positives_suppressed() {
        let Some((ru_parser, _en)) = models() else {
            return;
        };
        let morph = MorphEngine::bundled().expect("morph");
        for sample in [
            "Ниже бился на ветру другой плакат, с оторванным углом, то открывая, то закрывая единственное слово.",
            "Программы Двухминуток Ненависти каждый день менялись, но в каждом главную роль играл Гольдштейн.",
        ] {
            let found = check_ru_syntax_quality(sample, &ru_parser, &morph);
            assert!(
                !found.iter().any(|f| f.code == "SYN-CASE-GOV"),
                "false SYN-CASE-GOV on 1984 sentence {sample:?}: {found:?}"
            );
        }
        let gone_girl =
            "Чтобы упасть в ее глазах, достаточно показаться похожим на всех остальных.";
        let found = check_ru_syntax_quality(gone_girl, &ru_parser, &morph);
        assert!(
            !found.iter().any(|f| f.code == "SYN-BROKEN-ROOT"),
            "false SYN-BROKEN-ROOT on Gone Girl sentence: {found:?}"
        );
        let code_breaker = "Пионеру CRISPR как нельзя лучше подходила роль руководителя команды, противостоящей вирусу.";
        let found = check_ru_syntax_quality(code_breaker, &ru_parser, &morph);
        assert!(
            !found.iter().any(|f| f.code == "SYN-CASE-GOV"),
            "false SYN-CASE-GOV on Code_Breaker participle sentence: {found:?}"
        );
    }
}
