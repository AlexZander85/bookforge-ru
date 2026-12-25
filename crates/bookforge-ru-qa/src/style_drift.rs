//! Paired EN↔RU style, calque, grammar, bureaucracy, and semantic-drift checks.
//! Combines `Crabbb/book-translate` (`style.yaml` + `qa.py`) with our own
//! `d:\translator\new` (`NEGATIVE_RULES_BLOCK`, `foundation.py` calque rules).

use crate::morph_qa::MorphEngine;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Clone)]
pub struct StyleFinding {
    pub code: &'static str,
    pub category: &'static str,
    pub severity: &'static str,
    pub snippet: String,
    pub mirrored_from_source: bool,
}

struct PairedRule {
    code: &'static str,
    category: &'static str,
    severity: &'static str,
    ru: LazyLock<Regex>,
    en: Option<LazyLock<Regex>>,
}

macro_rules! rule {
    ($code:expr, $cat:expr, $sev:expr, $ru:expr) => {
        PairedRule {
            code: $code,
            category: $cat,
            severity: $sev,
            ru: LazyLock::new(|| Regex::new($ru).expect("valid ru regex")),
            en: None,
        }
    };
    ($code:expr, $cat:expr, $sev:expr, $ru:expr, $en:expr) => {
        PairedRule {
            code: $code,
            category: $cat,
            severity: $sev,
            ru: LazyLock::new(|| Regex::new($ru).expect("valid ru regex")),
            en: Some(LazyLock::new(|| Regex::new($en).expect("valid en regex"))),
        }
    };
}

static RULES: LazyLock<Vec<PairedRule>> = LazyLock::new(|| {
    vec![
        // Grammar errors (Crabbb GOV-01)
        rule!(
            "GOV-01",
            "grammar",
            "major",
            r"(?i)\bпо окончанию\b|\bпо приезду\b|\bв течении (?:года|месяца|дня|недели|часа|времени)|\bиметь ввиду\b|\bне смотря на\b"
        ),
        // Direct English calques (Crabbb CALQ-01)
        rule!(
            "CALQ-01",
            "calque",
            "major",
            r"(?i)\bадресова\w+\s+(?:проблем|вопрос|задач)\w*|\bдостав\w+\s+ценност\w*|\bна (?:ежедневной|регулярной|ежемесячной) основе\b|\bсдела\w+ разницу\b|\bв конце дня\b|\bна одной странице с\b|\bимплементир\w+|\bвстрети\w+ дедлайн\w*|\bделает смысл\b",
            r"(?i)address|deliver.*value|daily basis|regular basis|make a difference|end of the day|same page|implement|meet.*deadline|makes sense"
        ),
        // Our own foundation.py calques
        rule!(
            "CALQUE-RELATIVE-WAS",
            "calque",
            "minor",
            r"(?i)\bкотор(?:ый|ая|ое|ые)\s+был(?:а|о|и)?\b"
        ),
        rule!(
            "CALQUE-PASSIVE-PARTICIPLE",
            "calque",
            "minor",
            r"(?i)\bбыл[аио]?\s+(?:принят|сделан|создан|проведен|проведён|выполнен|реализован|осуществлён|осуществлен|написан|построен|обнаружен|обучен|обучена|нормализован|нормализована|проверен|проверена|разработан|разработана|определён|определен)\w*\b"
        ),
        rule!(
            "CALQUE-PASSIVE-REFL",
            "calque",
            "minor",
            r"(?i)\b(?:выполня|проводя|осуществля|производя|создава|использу|применя|рассматрива|обсужда|исследу)\w*(?:ется|ются)\b"
        ),
        // AI slop / Russian stamps (Crabbb STAMP-01..08)
        rule!(
            "STAMP-01",
            "slop",
            "major",
            r"(?i)\bв современном (?:динамичн\w+ )?мире\b|\b(?:ни для кого )?не секрет,?\s+что\b|\bв быстро меняющемся\b",
            r"(?i)in today's|modern world|no secret|fast-changing|rapidly"
        ),
        rule!(
            "STAMP-02",
            "slop",
            "minor",
            r"(?i)\b(?:стоит|важно|следует|необходимо|нужно) (?:отметить|подчеркнуть|упомянуть)\b|\bнельзя не (?:отметить|упомянуть)\b",
            r"(?i)worth (?:noting|mentioning)|important to|should note|note that"
        ),
        rule!(
            "STAMP-03",
            "slop",
            "minor",
            r"(?i)\bигра(?:ет|ют|ть|л|ла|ли)\s+(?:\w+\s+)?(?:важн|ключев|решающ|значим|центральн|огромн)\w+\s+роль\b",
            r"(?i)role|crucial|vital|key"
        ),
        rule!(
            "STAMP-04",
            "slop",
            "major",
            r"(?i)\bраскры(?:ть|ва\w+)\s+(?:\w+\s+)?потенциал|\bвыв(?:ести|одит|одят)\s+на\s+новый\s+уровень|\bоткрыва(?:ет|ют)\s+новые\s+(?:горизонт|перспектив|возможност)|\bпроклады\w+ путь\b",
            r"(?i)unlock|potential|next level|new (?:horizons|possibilities|opportunities)|pave the way"
        ),
        rule!(
            "STAMP-06",
            "slop",
            "hint",
            r"(?i)\bне просто\b[^.!?\n]{1,40}?\bа\b|\bне только\b[^.!?\n]{1,50}?\bно и\b",
            r"(?i)not (?:just|only|simply|merely)"
        ),
        // Bureaucratese (Crabbb KANC-01..04 + our NEGATIVE_RULES_BLOCK)
        rule!("KANC-01", "bureaucracy", "minor", r"(?i)\bосуществл\w+"),
        rule!(
            "KANC-02",
            "bureaucracy",
            "minor",
            r"(?i)\b(?:произв(?:ести|одить|одит|одится)|оказ(?:ать|ывать|ывает|ывают))\s+(?:оплат|ремонт|влияни|содействи|воздействи)\w*|\bиме(?:ет|ют|ть)\s+место\b"
        ),
        rule!(
            "KANC-03",
            "bureaucracy",
            "minor",
            r"(?i)\bв настоящее время\b|\bна сегодняшний день\b|\bна данный момент\b|\bв целях\b|\bв связи с тем,?\s+что\b|\bпо причине того,?\s+что\b|\bввиду того,?\s+что\b|\bвышеуказанн\w+|\bнижеследующ\w+"
        ),
        rule!(
            "KANC-04",
            "bureaucracy",
            "hint",
            r"(?i)\bданн(?:ый|ая|ое|ого|ой|ом|ую)\b"
        ),
        // Pleonasms (Crabbb PLEO-01)
        rule!(
            "PLEO-01",
            "style",
            "hint",
            r"(?i)\bпериод времени\b|\bглавн\w+ приоритет\w*|\bсам\w+ оптимальн\w+|\bнаиболее оптимальн\w+|\bдруг\w+ альтернатив\w+|\bответн\w+ реакци\w+|\bкратк\w+ резюме\b|\bпредварительн\w+ планировани\w+|\bсовместн\w+ сотрудничеств\w+"
        ),
        // Double "который" chain (Crabbb CALQ-16)
        rule!(
            "CALQ-16",
            "calque",
            "hint",
            r"(?i)\bкотор\w+[^.!?\n]{1,60}\bкотор\w+"
        ),
        // English-style "Однако," at sentence start (Crabbb PUNC-01)
        rule!(
            "PUNC-01",
            "punctuation",
            "minor",
            r"(?i)(?:^|[.!?]\s+)однако,"
        ),
    ]
});

pub fn check_style(src: &str, tgt: &str) -> Vec<StyleFinding> {
    check_style_inner(src, tgt, None)
}

/// Morphology-aware style check: `CALQUE-LONG-NOUN-CHAIN` requires 4+
/// consecutive `NOUN + Gen` tokens via `rumorph` (`LIT-20`).
pub fn check_style_with_morph(src: &str, tgt: &str, morph: &MorphEngine) -> Vec<StyleFinding> {
    check_style_inner(src, tgt, Some(morph))
}

fn check_style_inner(src: &str, tgt: &str, morph: Option<&MorphEngine>) -> Vec<StyleFinding> {
    let mut out = Vec::new();
    for r in RULES.iter() {
        for m in r.ru.find_iter(tgt) {
            let mirrored = r.en.as_ref().is_some_and(|en_re| en_re.is_match(src));
            // `LIT-07`: mirrored CALQ-*/STAMP-* findings must stay visible
            // (Warning), never be downgraded to a discarded Hint.
            let keep_major = r.code.starts_with("CALQ") || r.code.starts_with("STAMP");
            let severity = if mirrored && r.severity == "major" && !keep_major {
                "hint"
            } else {
                r.severity
            };
            out.push(StyleFinding {
                code: r.code,
                category: r.category,
                severity,
                snippet: m.as_str().to_string(),
                mirrored_from_source: mirrored,
            });
        }
    }
    if let Some(morph) = morph {
        for snippet in long_noun_chains(tgt, morph) {
            out.push(StyleFinding {
                code: "CALQUE-LONG-NOUN-CHAIN",
                category: "calque",
                severity: "hint",
                snippet,
                mirrored_from_source: false,
            });
        }
    }
    out.extend(check_cognate_repeats(tgt));
    out
}

fn long_noun_chains(tgt: &str, morph: &MorphEngine) -> Vec<String> {
    let words: Vec<&str> = tgt
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    let is_gen_noun = |word: &str| -> bool {
        let lower = word.to_lowercase();
        morph.ru_dict().analyze(&lower).iter().any(|p| {
            morph
                .ru_dict()
                .ud_tag(p.ud)
                .is_some_and(|tag| tag.pos() == "NOUN" && tag.feat("Case") == Some("Gen"))
        })
    };
    let flags: Vec<bool> = words.iter().map(|w| is_gen_noun(w)).collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < words.len() {
        if !flags[start] {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < words.len() && flags[end] {
            end += 1;
        }
        if end - start >= 4 {
            out.push(words[start..end].join(" "));
        }
        start = end;
    }
    out
}

static CYR_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[А-Яа-яЁё]{3,}").expect("valid regex"));

fn check_cognate_repeats(tgt: &str) -> Vec<StyleFinding> {
    let mut tokens: Vec<(String, bool)> = Vec::new();
    for (idx, m) in CYR_WORD_RE.find_iter(tgt).enumerate() {
        let before = &tgt[..m.start()];
        let sentence_start = before
            .trim_end()
            .chars()
            .next_back()
            .is_none_or(|c| matches!(c, '.' | '!' | '?' | '…' | '\n'));
        tokens.push((m.as_str().to_lowercase().replace('ё', "е"), sentence_start));
        let _ = idx;
    }
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        for j in (i + 1)..tokens.len().min(i + 16) {
            let (a, a_start) = &tokens[i];
            let (b, b_start) = &tokens[j];
            if a == b {
                continue;
            }
            let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
            if common < 4 {
                continue;
            }
            // Intentional anaphora: repeated stem at sentence starts is allowed.
            if *a_start && *b_start {
                continue;
            }
            out.push(StyleFinding {
                code: "COGNATE-REPEAT",
                category: "style",
                severity: "minor",
                snippet: format!("{a} … {b}"),
                mirrored_from_source: false,
            });
            break;
        }
    }
    out
}

// --- Semantic-drift heuristics (`Crabbb/book-translate` qa.py) ---

static NEG_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:not|no|never|none|neither|nor|cannot|hardly|barely|lack(?:s|ed|ing)?|fail(?:s|ed)?\s+to)\b|n['\u{2019}]t\b").expect("regex")
});
static NEG_RU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:не|нет|ни|никогда|без|нельзя|невозможно|отсутств\w+|вместо|едва\s+ли|вряд\s+ли|лиш(?:ён|ен|ена|ено|ены)|недо[а-яё]+|не[а-яё]*(?:возможн|достат|полн|эффектив|удоб|ясн|нужн|верн|точн|извест|доступ)\w*)\b")
        .expect("regex")
});
static NEG_RU_EXPLICIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:не|нет|никогда|нельзя)\b").expect("regex"));
static NEG_RU_IDIOM_SKIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:как\s+бы\s+то\s+ни\s+было|кто\s+бы\s+ни|что\s+ни\s+на\s+есть|где\s+бы\s+ни|сколько\s+бы\s+ни|ни\s+пуха|без\s+труда|без\s+сомнения|без\s+разницы|без\s+толку)\b",
    )
    .expect("regex")
});
static OBLIG_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:must|required|have to|has to)\b").expect("regex"));
static OBLIG_RU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:долж\w+|обязан\w*|необходим\w+|нужно|требу\w+|надо|приходит\w+)\b")
        .expect("regex")
});
static RECOM_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:should|recommended|ought to)\b").expect("regex"));
static RECOM_RU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:следует|стоит|рекоменд\w+|лучше|желательно)\b").expect("regex")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftIssue {
    pub code: &'static str,
    pub detail: String,
}

/// Flags likely polarity/modality drift candidates between EN source and RU translation.
/// These are advisory candidates (never proof of an error on their own).
pub fn check_semantic_drift(src: &str, tgt: &str) -> Vec<DriftIssue> {
    let mut issues = Vec::new();
    let en_neg = NEG_EN.find_iter(src).count();
    let tgt_clean = NEG_RU_IDIOM_SKIP.replace_all(tgt, " ");
    let ru_neg = NEG_RU.find_iter(&tgt_clean).count();
    let ru_explicit = NEG_RU_EXPLICIT.find_iter(&tgt_clean).count();
    if en_neg >= 2 && ru_neg == 0 {
        issues.push(DriftIssue {
            code: "DRIFT-NEG-DROP",
            detail: format!("EN has {en_neg} negations, RU has 0"),
        });
    } else if en_neg == 0 && (ru_neg >= 3 || (ru_neg >= 2 && ru_explicit >= 1)) {
        issues.push(DriftIssue {
            code: "DRIFT-NEG-ADD",
            detail: format!("EN has 0 negations, RU has {ru_neg}"),
        });
    }

    if OBLIG_EN.find_iter(src).count() >= 1
        && OBLIG_RU.find_iter(tgt).count() == 0
        && RECOM_RU.find_iter(tgt).count() == 0
    {
        issues.push(DriftIssue {
            code: "DRIFT-MODAL-OBLIG",
            detail: "EN has obligation (must/have to/required), RU lacks obligation marker".into(),
        });
    }
    if RECOM_EN.find_iter(src).count() >= 1
        && RECOM_RU.find_iter(tgt).count() == 0
        && OBLIG_RU.find_iter(tgt).count() == 0
    {
        issues.push(DriftIssue {
            code: "DRIFT-MODAL-RECOM",
            detail: "EN has recommendation (should/ought to), RU lacks recommendation marker"
                .into(),
        });
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit07_mirrored_calque_stays_visible() {
        let findings = check_style("It will make a difference.", "Это сделает разницу.");
        let calq = findings
            .iter()
            .find(|f| f.code == "CALQ-01")
            .expect("CALQ-01");
        assert!(calq.mirrored_from_source);
        assert_eq!(calq.severity, "major");
    }

    #[test]
    fn lit20_passives_count_all_and_long_chain_uses_morph() {
        let findings = check_style(
            "The decision was made and the plan was fulfilled.",
            "Решение было принято, а план был выполнен.",
        );
        let passive = findings
            .iter()
            .filter(|f| f.code == "CALQUE-PASSIVE-PARTICIPLE")
            .count();
        assert_eq!(passive, 2, "both passives must be reported");

        let morph = MorphEngine::bundled().expect("morph");
        let clean = check_style_with_morph(
            "The old master slowly put down the heavy hammer.",
            "Старый мастер медленно отложил тяжёлый молоток.",
            &morph,
        );
        assert!(
            !clean.iter().any(|f| f.code == "CALQUE-LONG-NOUN-CHAIN"),
            "no false long noun chain: {clean:?}"
        );
        let chain = check_style_with_morph(
            "evaluation of quality of effectiveness of assessment of problem",
            "проблема повышения качества оценки эффективности системы",
            &morph,
        );
        assert!(
            chain.iter().any(|f| f.code == "CALQUE-LONG-NOUN-CHAIN"),
            "4+ NOUN+Gen must be flagged: {chain:?}"
        );
    }

    #[test]
    fn lit20_cognate_repeat_detected_but_anaphora_allowed() {
        let rep = check_style("He translated the translation.", "Он перевёл перевод.");
        assert!(rep.iter().any(|f| f.code == "COGNATE-REPEAT"), "{rep:?}");
        let anaphora = check_style(
            "He wanted a quiet life. He wanted quiet walls. He wanted a quiet death.",
            "Ему хотелось тихой жизни. Тихих стен. Тихой смерти.",
        );
        assert!(
            !anaphora.iter().any(|f| f.code == "COGNATE-REPEAT"),
            "anaphora must be allowed: {anaphora:?}"
        );
    }

    #[test]
    fn lit20_negation_vocabulary_extended() {
        let drift = check_semantic_drift(
            "He hardly moved and barely spoke.",
            "Он едва ли двинулся и вряд ли говорил.",
        );
        assert!(drift.is_empty(), "extended negations must match: {drift:?}");
    }
}
