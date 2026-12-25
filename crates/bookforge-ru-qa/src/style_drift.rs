//! Paired EN↔RU style, calque, grammar, bureaucracy, and semantic-drift checks.
//! Combines `Crabbb/book-translate` (`style.yaml` + `qa.py`) with our own
//! `d:\translator\new` (`NEGATIVE_RULES_BLOCK`, `foundation.py` calque rules).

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
            r"(?i)\bбыл[аио]?\s+(?:принят|сделан|создан|проведен|проведён|выполнен|реализован|осуществлён|осуществлен)\b"
        ),
        rule!(
            "CALQUE-LONG-NOUN-CHAIN",
            "calque",
            "hint",
            r"(?:\b[А-Яа-яЁё]{4,}\b\s+){5,}\b[А-Яа-яЁё]{4,}\b"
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
    let mut out = Vec::new();
    for r in RULES.iter() {
        if let Some(m) = r.ru.find(tgt) {
            let mirrored = r.en.as_ref().is_some_and(|en_re| en_re.is_match(src));
            out.push(StyleFinding {
                code: r.code,
                category: r.category,
                severity: if mirrored && r.severity == "major" {
                    "hint"
                } else {
                    r.severity
                },
                snippet: m.as_str().to_string(),
                mirrored_from_source: mirrored,
            });
        }
    }
    out
}

// --- Semantic-drift heuristics (`Crabbb/book-translate` qa.py) ---

static NEG_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:not|no|never|none|neither|nor|cannot)\b|n['\u{2019}]t\b").expect("regex")
});
static NEG_RU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:не|нет|ни|никогда|без|нельзя|невозможно|отсутств\w+|вместо|не[а-яё]*(?:возможн|достат|полн|эффектив|удоб|ясн|нужн|верн|точн|извест|доступ)\w*)\b")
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
    let ru_neg = NEG_RU.find_iter(tgt).count();
    if en_neg >= 2 && ru_neg == 0 {
        issues.push(DriftIssue {
            code: "DRIFT-NEG-DROP",
            detail: format!("EN has {en_neg} negations, RU has 0"),
        });
    } else if en_neg == 0 && ru_neg >= 2 {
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
