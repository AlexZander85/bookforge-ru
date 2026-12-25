//! `rusyntax` (`ru-syntax.bin`) + `ensyntax` (`en-syntax.bin`) parity and
//! long-sentence quality checks (N8-04/N8-05). All findings are advisory
//! `Warning`s; when either model is missing the checks silently skip.

use crate::{MorphEngine, MqmDimension, RuQaFinding, Severity};
use regex::Regex;
use rusyntax::{Parser as RuParser, Word as RuWord};
use std::collections::HashMap;
use std::sync::LazyLock;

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

/// N8-04: whole-block clause parity and tree-depth checks.
pub fn check_clause_parity(
    en_text: &str,
    ru_text: &str,
    en_parser: &ensyntax::Parser,
    ru_parser: &RuParser,
    morph: &MorphEngine,
) -> Vec<RuQaFinding> {
    let stats = analyze_syntax_parity(en_text, ru_text, en_parser, ru_parser, morph);
    let mut findings = Vec::new();
    if stats.en_clauses >= 3 && stats.ru_clauses <= 1 {
        findings.push(finding(
            "SYN-CLAUSE-GAP",
            Severity::Warning,
            format!(
                "EN block has {} clause arcs but RU has only {} — likely hidden omission",
                stats.en_clauses, stats.ru_clauses
            ),
            format!(
                "en_clauses={} ru_clauses={}",
                stats.en_clauses, stats.ru_clauses
            ),
        ));
    }
    if stats.ru_max_depth >= 7 && stats.ru_max_depth > stats.en_max_depth + 2 {
        findings.push(finding(
            "SYN-HEAVY-TREE",
            Severity::Warning,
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
        let predicate_root = matches!(root.upos.as_str(), "VERB" | "AUX" | "ADJ");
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
            {
                continue;
            }
            if !compatible_features(dep, head) {
                mismatches.entry(index).or_insert(head_index);
            }
        }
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
        findings.extend(check_clause_parity(src, tgt, en, ru, morph));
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
}
