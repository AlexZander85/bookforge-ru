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
            r"(?i)\bпериод времени\b|\bглавн\w+ приоритет\w*|\bсам\w+ оптимальн\w+|\bнаиболее оптимальн\w+|\bдруг\w+ альтернатив\w+|\bответн\w+ реакци\w+|\bкратк\w+ резюме\b|\bпредварительн\w+ планировани\w+|\bсовместн\w+ сотрудничеств\w+|\bсведени\w+\s+к\s+сведени\w+"
        ),
        // Calqued abstractions (`STYLE-01`)
        rule!(
            "CALQUE-ABSTRACT",
            "calque",
            "hint",
            r"(?iu)\bизбегани\w+|\bприняти\w+\s+решени\w+|\bдостиг(?:ш\w+|нуть)\s+эт\w+\s+точк\w+|\bневозможност\w+\s+сделать|\bпозвол(?:яли|яло|ило)\s+(?:им|ему|ей|нам)\s+\w+ски\s+"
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

#[derive(Debug, Clone, Default)]
pub struct StyleBookOptions<'a> {
    pub austere_register: bool,
    pub allowed_register_tone: Option<&'a str>,
    pub narrator_register: Option<&'a str>,
    pub strict_echo_guard: bool,
    pub allowed_refrains: &'a [String],
    pub is_nonfiction: bool,
}

pub fn check_style(src: &str, tgt: &str) -> Vec<StyleFinding> {
    check_style_inner(src, tgt, None, false, None, None, false, &[], false)
}

/// Morphology-aware style check: `CALQUE-LONG-NOUN-CHAIN` requires 4+
/// consecutive `NOUN + Gen` tokens via `rumorph` (`LIT-20`), `COGNATE-REPEAT`
/// uses `rumorph` lemmas, and `POSSESSIVE-BLOAT` checks possessive density.
pub fn check_style_with_morph(src: &str, tgt: &str, morph: &MorphEngine) -> Vec<StyleFinding> {
    check_style_inner(src, tgt, Some(morph), false, None, None, false, &[], false)
}

/// Full morphology-aware style check with optional austere/alien register guard
/// (`REGISTER-CLASH`).
pub fn check_style_with_options(
    src: &str,
    tgt: &str,
    morph: &MorphEngine,
    austere_register: bool,
) -> Vec<StyleFinding> {
    check_style_inner(
        src,
        tgt,
        Some(morph),
        austere_register,
        None,
        None,
        false,
        &[],
        false,
    )
}

/// Style check with book-level register tone and refrain guard (`STYLE-03/04`).
pub fn check_style_with_book_options(
    src: &str,
    tgt: &str,
    morph: Option<&MorphEngine>,
    options: &StyleBookOptions<'_>,
) -> Vec<StyleFinding> {
    check_style_inner(
        src,
        tgt,
        morph,
        options.austere_register,
        options.allowed_register_tone,
        options.narrator_register,
        options.strict_echo_guard,
        options.allowed_refrains,
        options.is_nonfiction,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_style_inner(
    src: &str,
    tgt: &str,
    morph: Option<&MorphEngine>,
    austere_register: bool,
    allowed_register_tone: Option<&str>,
    narrator_register: Option<&str>,
    strict_echo_guard: bool,
    allowed_refrains: &[String],
    is_nonfiction: bool,
) -> Vec<StyleFinding> {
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
    let mirrored = crate::literary::motifs::mirrored_positions(src, tgt, allowed_refrains);
    out.extend(check_cognate_repeats(tgt, morph, is_nonfiction, &mirrored));
    out.extend(check_pleo_root_duplicates(tgt, morph));
    out.extend(check_possessive_bloat(src, tgt, morph));
    if austere_register {
        out.extend(check_register_clash(tgt));
        out.extend(
            check_register_tone_clash(tgt, None, Some("austere"))
                .into_iter()
                .filter(|f| f.code == "REGISTER-COLLOQUIAL"),
        );
    }
    if allowed_register_tone.is_some() || narrator_register.is_some() {
        out.extend(check_register_tone_clash(
            tgt,
            allowed_register_tone,
            narrator_register,
        ));
    }
    let colloquial_tone = allowed_register_tone.is_some_and(is_colloquial_ironic_tone)
        || narrator_register.is_some_and(is_colloquial_ironic_tone);
    if colloquial_tone {
        let max_kanc_stamp = tgt.split('\n').map(kanc_stamp_count).max().unwrap_or(0);
        if max_kanc_stamp >= 2 {
            for f in out.iter_mut() {
                if f.code.starts_with("KANC-") || f.code.starts_with("STAMP-") {
                    f.severity = "major";
                }
            }
        }
    }
    let paragraphs: Vec<&str> = tgt
        .split('\n')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if paragraphs.len() >= 3 {
        out.extend(check_style_echo(
            &paragraphs,
            morph,
            strict_echo_guard,
            allowed_refrains,
        ));
    }
    out.extend(check_style_debt(src, tgt, morph));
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
static EN_POSSESSIVE_CONTRAST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bnot\s+(?:my|your|his|her|their|our|mine|yours|hers|theirs|ours)\b")
        .expect("valid regex")
});
static REGISTER_CLASH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?iu)\b(?:кот\s+наплакал|кабы|небось|ежели|тут\s+как\s+тут|с\s+бухты-барахты|на\s+авось|как\s+пить\s+дать|за\s+милую\s+душу|ёлки-палки|по\s+ходу\s+дела|ну\s+да\s+ладно|фигн[яиюей]|чувак\w*|бабк(?:и|ах|ам)|норм|короче|ага|мол|вообще-то|ёпрст|епрст)\b",
    )
    .expect("valid regex")
});

const COGNATE_STOP_LEMMAS: &[&str] = &[
    "быть",
    "стать",
    "мочь",
    "хотеть",
    "свой",
    "этот",
    "тот",
    "такой",
    "какой",
    "один",
    "весь",
    "который",
    "самый",
    "более",
    "менее",
    "очень",
    "только",
    "еще",
    "уже",
    "другой",
    "наш",
    "ваш",
    "мой",
    "твой",
    "себя",
    "как",
    "что",
    "так",
    "где",
    "когда",
    "или",
    "для",
    "при",
    "под",
    "над",
    "про",
    "без",
    "через",
    "после",
    "перед",
    "между",
    "чтобы",
    "потому",
    "просто",
    "здесь",
    "там",
    "туда",
    "сюда",
    "всегда",
    "никогда",
    "можно",
    "нужно",
    "надо",
    "сказать",
    "говорить",
    "год",
    "день",
    "раз",
    "дело",
    "дом",
    "рука",
    "глаз",
    "лицо",
    "голова",
    "голос",
    "слово",
    "жизнь",
    "мир",
    "время",
    "место",
    "человек",
    "люди",
    "работа",
    "система",
    "случай",
    "вопрос",
    "ответ",
    "часть",
    "группа",
    "число",
    "конец",
    "начало",
    "сторона",
    "образ",
    "уровень",
    "сила",
    "форма",
    "способ",
    "пример",
    "модель",
    "данные",
    "книга",
    "глава",
    "автор",
    "сделать",
    "делать",
    "иметь",
    "знать",
    "думать",
    "видеть",
    "увидеть",
    "смотреть",
    "посмотреть",
    "понять",
    "понимать",
    "спросить",
    "ответить",
    "работать",
    "получить",
    "найти",
    "дать",
    "взять",
    "прийти",
    "пойти",
    "выйти",
    "войти",
    "остаться",
    "вернуться",
    "начать",
    "продолжить",
    "должен",
];

fn is_content_pos(pos: &str) -> bool {
    matches!(pos, "NOUN" | "PROPN" | "VERB" | "ADJ" | "ADV")
}

fn is_derived_tautology(a_lemma: &str, b_lemma: &str, a_pos: &str, b_pos: &str) -> bool {
    if a_pos != "ADJ" || b_pos != "NOUN" {
        return false;
    }
    let common = a_lemma
        .chars()
        .zip(b_lemma.chars())
        .take_while(|(x, y)| x == y)
        .count();
    if common < 3 {
        return false;
    }
    let b_rest: String = b_lemma.chars().skip(common).collect();
    matches!(
        b_rest.as_str(),
        "шество"
            | "ство"
            | "ость"
            | "есть"
            | "ота"
            | "ета"
            | "ина"
            | "изм"
            | "ение"
            | "ание"
    ) || b_rest.starts_with("шеств")
        || b_rest.starts_with("ост")
        || b_rest.starts_with("ств")
}

/// Detect nearby repeated lemmas (`земли на Земле`, `примет сведения к сведению`)
/// and shared-root cognates (`перевёл перевод`, `новых новшеств`) using
/// `rumorph` lemmas when available, skipping function words and intentional
/// cross-sentence anaphora.
fn check_cognate_repeats(
    tgt: &str,
    morph: Option<&MorphEngine>,
    is_nonfiction: bool,
    mirrored: &[(usize, usize)],
) -> Vec<StyleFinding> {
    struct Tok {
        offset: usize,
        surface: String,
        lemma: String,
        pos: String,
        sent_idx: usize,
        sent_start: bool,
    }
    let mut tokens: Vec<Tok> = Vec::new();
    let mut sent_idx = 0usize;
    let mut prev_end = 0usize;
    for m in CYR_WORD_RE.find_iter(tgt) {
        let gap = &tgt[prev_end..m.start()];
        if prev_end > 0
            && gap
                .chars()
                .any(|c| matches!(c, '.' | '!' | '?' | '…' | '\n'))
        {
            sent_idx += 1;
        }
        prev_end = m.end();
        let before = &tgt[..m.start()];
        let sent_start = before
            .trim_end()
            .chars()
            .next_back()
            .is_none_or(|c| matches!(c, '.' | '!' | '?' | '…' | '\n'));
        let surface = m.as_str().to_lowercase().replace('ё', "е");
        if let Some(engine) = morph {
            let analyses = engine.ru_dict().analyze(&surface);
            if let Some(top) = analyses.first() {
                let pos = engine
                    .ru_dict()
                    .ud_tag(top.ud)
                    .map(|t| t.pos().to_string())
                    .unwrap_or_default();
                let lemma = top.lemma.to_lowercase().replace('ё', "е");
                if (!pos.is_empty() && !is_content_pos(&pos))
                    || COGNATE_STOP_LEMMAS.contains(&lemma.as_str())
                {
                    continue;
                }
                tokens.push(Tok {
                    offset: m.start(),
                    surface,
                    lemma,
                    pos,
                    sent_idx,
                    sent_start,
                });
            } else if !COGNATE_STOP_LEMMAS.contains(&surface.as_str()) {
                tokens.push(Tok {
                    offset: m.start(),
                    surface: surface.clone(),
                    lemma: surface,
                    pos: String::new(),
                    sent_idx,
                    sent_start,
                });
            }
        } else if !COGNATE_STOP_LEMMAS.contains(&surface.as_str()) {
            tokens.push(Tok {
                offset: m.start(),
                surface: surface.clone(),
                lemma: surface,
                pos: String::new(),
                sent_idx,
                sent_start,
            });
        }
    }

    let mut out = Vec::new();
    let window = if morph.is_some() { 8 } else { 10 };
    for i in 0..tokens.len() {
        for j in (i + 1)..tokens.len().min(i + window) {
            let a = &tokens[i];
            let b = &tokens[j];
            if mirrored.binary_search(&(a.offset, b.offset)).is_ok() {
                continue;
            }
            if a.sent_idx != b.sent_idx && (a.sent_start || b.sent_start) {
                continue;
            }
            // In nonfiction, repeating a domain noun (`нейросеть … нейросети`)
            // is required terminology consistency, not a tautology.
            let skip_noun_lemma =
                is_nonfiction && a.pos == "NOUN" && b.pos == "NOUN" && a.surface != b.surface;
            let same_lemma = morph.is_some()
                && !skip_noun_lemma
                && a.lemma == b.lemma
                && a.lemma.chars().count() >= 5
                && j <= i + 6;
            let common = a
                .surface
                .chars()
                .zip(b.surface.chars())
                .take_while(|(x, y)| x == y)
                .count();
            let min_len = a.surface.chars().count().min(b.surface.chars().count());
            let max_len = a.surface.chars().count().max(b.surface.chars().count());
            let same_stem = (common >= 6 && !skip_noun_lemma)
                || (common == 5 && min_len <= 7 && max_len <= 9 && !skip_noun_lemma)
                || (j == i + 1 && is_derived_tautology(&a.lemma, &b.lemma, &a.pos, &b.pos));
            if !same_lemma && !same_stem {
                continue;
            }
            out.push(StyleFinding {
                code: "COGNATE-REPEAT",
                category: "style",
                severity: "minor",
                snippet: format!("{} … {}", a.surface, b.surface),
                mirrored_from_source: false,
            });
            break;
        }
    }
    out
}

fn stem_prefix_common(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count()
}

/// Extended `PLEO-01` (`STYLE-02`): adjacent same-root `ADJ + NOUN`
/// (`новых новшеств`), `VERB + NOUN` (`работал работу`) and repeated noun
/// lemmas (`сведения к сведению`) are tautologies, not honest emphasis.
fn check_pleo_root_duplicates(tgt: &str, morph: Option<&MorphEngine>) -> Vec<StyleFinding> {
    let Some(engine) = morph else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for sentence in engine.split_sentences_ru(tgt) {
        struct Tok {
            surface: String,
            lemma: String,
            pos: String,
        }
        let mut tokens: Vec<Tok> = Vec::new();
        for m in CYR_WORD_RE.find_iter(&sentence) {
            let surface = m.as_str().to_lowercase().replace('ё', "е");
            if COGNATE_STOP_LEMMAS.contains(&surface.as_str()) {
                continue;
            }
            let analyses = engine.ru_dict().analyze(&surface);
            if let Some(top) = analyses.first() {
                let pos = engine
                    .ru_dict()
                    .ud_tag(top.ud)
                    .map(|t| t.pos().to_string())
                    .unwrap_or_default();
                if matches!(pos.as_str(), "NOUN" | "VERB" | "ADJ") {
                    tokens.push(Tok {
                        surface,
                        lemma: top.lemma.to_lowercase().replace('ё', "е"),
                        pos,
                    });
                }
            }
        }
        for pair in tokens.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            let same_lemma = a.lemma == b.lemma && a.lemma.chars().count() >= 4;
            let derived = (a.pos == "ADJ" && b.pos == "NOUN")
                && is_derived_tautology(&a.lemma, &b.lemma, &a.pos, &b.pos);
            let same_root = same_lemma
                || derived
                || ((a.pos == "VERB" && b.pos == "NOUN") || (a.pos == "NOUN" && b.pos == "VERB"))
                    && stem_prefix_common(&a.lemma, &b.lemma) >= 4;
            if same_root {
                out.push(StyleFinding {
                    code: "PLEO-01",
                    category: "style",
                    severity: "hint",
                    snippet: format!("{} {}", a.surface, b.surface),
                    mirrored_from_source: false,
                });
            }
        }
    }
    out
}

fn is_unambiguous_possessive(word: &str) -> bool {
    let w = word.to_lowercase().replace('ё', "е");
    w.starts_with("сво")
        || matches!(
            w.as_str(),
            "мой"
                | "моя"
                | "мое"
                | "мои"
                | "моего"
                | "моей"
                | "моему"
                | "моим"
                | "моих"
                | "моими"
                | "мою"
                | "твой"
                | "твоя"
                | "твое"
                | "твои"
                | "твоего"
                | "твоей"
                | "твоему"
                | "твоим"
                | "твоих"
                | "твоими"
                | "твою"
                | "наш"
                | "наша"
                | "наше"
                | "наши"
                | "нашего"
                | "нашей"
                | "нашему"
                | "нашим"
                | "наших"
                | "нашими"
                | "нашу"
                | "ваш"
                | "ваша"
                | "ваше"
                | "ваши"
                | "вашего"
                | "вашей"
                | "вашему"
                | "вашим"
                | "ваших"
                | "вашими"
                | "вашу"
        )
}

/// Flag sentences overloaded with Russian possessive pronouns (>= 3 in one
/// sentence when EN has no contrastive possessive like `not my`).
fn check_possessive_bloat(src: &str, tgt: &str, morph: Option<&MorphEngine>) -> Vec<StyleFinding> {
    if EN_POSSESSIVE_CONTRAST_RE.is_match(src) {
        return Vec::new();
    }
    let sentences: Vec<String> = match morph {
        Some(engine) => engine.split_sentences_ru(tgt),
        None => tgt
            .split(['.', '!', '?', '…', '\n'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    };
    let mut out = Vec::new();
    for sent in sentences {
        let words: Vec<&str> = CYR_WORD_RE.find_iter(&sent).map(|m| m.as_str()).collect();
        let mut count = 0usize;
        let mut hits: Vec<String> = Vec::new();
        for (i, w) in words.iter().enumerate() {
            let low = w.to_lowercase().replace('ё', "е");
            let is_poss = if is_unambiguous_possessive(&low) {
                true
            } else if matches!(low.as_str(), "его" | "ее" | "их") {
                words.get(i + 1).is_some_and(|next| match morph {
                    Some(engine) => {
                        engine
                            .ru_dict()
                            .analyze(&next.to_lowercase())
                            .iter()
                            .any(|p| {
                                engine
                                    .ru_dict()
                                    .ud_tag(p.ud)
                                    .is_some_and(|tag| matches!(tag.pos(), "NOUN" | "ADJ"))
                            })
                    }
                    None => true,
                })
            } else {
                false
            };
            if is_poss {
                count += 1;
                if hits.len() < 4 {
                    hits.push(low);
                }
            }
        }
        if count >= 3 {
            out.push(StyleFinding {
                code: "POSSESSIVE-BLOAT",
                category: "style",
                severity: "minor",
                snippet: format!("{count}x ({})", hits.join(", ")),
                mirrored_from_source: false,
            });
        }
    }
    out
}

/// Detect folksy/colloquial Russian idioms and particles leaking into an
/// austere or alien POV (`кот наплакал`, `кабы`, `небось`, etc.).
pub fn check_register_clash(tgt: &str) -> Vec<StyleFinding> {
    REGISTER_CLASH_RE
        .find_iter(tgt)
        .map(|m| StyleFinding {
            code: "REGISTER-CLASH",
            category: "register",
            severity: "major",
            snippet: m.as_str().to_string(),
            mirrored_from_source: false,
        })
        .collect()
}

static CRUTCH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?iu)\b(?:в\s+конце\s+концов|в\s+целом|по\s+сути|на\s+самом\s+деле)\b")
        .expect("valid regex")
});

fn is_detached_narrator_register(register: &str) -> bool {
    let low = register.to_lowercase();
    ["отстран", "чужд", "биологич", "alien", "austere"]
        .iter()
        .any(|needle| low.contains(needle))
}

fn is_elevated_register_tone(tone: &str) -> bool {
    let low = tone.to_ascii_lowercase().replace('-', "_");
    low.contains("austere_alien") || low.contains("high_literary") || low.contains("formal")
}

fn is_colloquial_ironic_tone(tone: &str) -> bool {
    let low = tone.to_ascii_lowercase().replace('-', "_");
    low.contains("colloquial") && (low.contains("iron") || low.contains("ирон"))
}

fn kanc_stamp_count(para: &str) -> usize {
    RULES
        .iter()
        .filter(|r| r.code.starts_with("KANC-") || r.code.starts_with("STAMP-"))
        .map(|r| r.ru.find_iter(para).count())
        .sum()
}

/// Unified `STYLE-04` register guard: elevated/alien tone flags colloquialisms
/// (`REGISTER-COLLOQUIAL` for detached narrator registers, `REGISTER-CLASH`
/// for `allowed_register_tone`), while `colloquial_ironic` escalates
/// bureaucratic/slop markers to `REGISTER-CLASH` at >= 2 per paragraph.
pub fn check_register_tone_clash(
    tgt: &str,
    allowed_register_tone: Option<&str>,
    narrator_register: Option<&str>,
) -> Vec<StyleFinding> {
    if tgt.trim().is_empty() {
        return Vec::new();
    }
    let detached_narrator = narrator_register.is_some_and(is_detached_narrator_register);
    let elevated_tone = allowed_register_tone.is_some_and(is_elevated_register_tone);
    let mut codes: Vec<&'static str> = Vec::new();
    if detached_narrator {
        codes.push("REGISTER-COLLOQUIAL");
    }
    if elevated_tone {
        codes.push("REGISTER-CLASH");
    }
    let mut out = Vec::new();
    if !codes.is_empty() {
        for m in REGISTER_CLASH_RE.find_iter(tgt) {
            for code in &codes {
                out.push(StyleFinding {
                    code,
                    category: "register",
                    severity: "major",
                    snippet: m.as_str().to_string(),
                    mirrored_from_source: false,
                });
            }
        }
    }
    let colloquial_ironic = allowed_register_tone.is_some_and(is_colloquial_ironic_tone)
        || narrator_register.is_some_and(is_colloquial_ironic_tone);
    if colloquial_ironic {
        for para in tgt.split('\n') {
            let count = kanc_stamp_count(para);
            if count >= 2 {
                out.push(StyleFinding {
                    code: "REGISTER-CLASH",
                    category: "register",
                    severity: "major",
                    snippet: format!("KANC/STAMP x{count} in colloquial paragraph"),
                    mirrored_from_source: false,
                });
            }
        }
    }
    out
}

fn style_echo_lemma(morph: Option<&MorphEngine>, surface: &str) -> String {
    if let Some(engine) = morph {
        let analyses = engine.ru_dict().analyze(surface);
        if let Some(top) = analyses.first() {
            let lemma = top.lemma.to_lowercase().replace('ё', "е");
            if lemma.chars().count() >= 4 && !COGNATE_STOP_LEMMAS.contains(&lemma.as_str()) {
                return lemma;
            }
        }
    }
    surface.to_string()
}

/// `STYLE-ECHO` (`STYLE-03`): a non-terminology word repeated across three
/// adjacent paragraphs. Intentional refrains listed in `allowed_refrains` are
/// exempt when `strict_echo_guard` is enabled.
pub fn check_style_echo(
    paragraphs: &[&str],
    morph: Option<&MorphEngine>,
    strict_echo_guard: bool,
    allowed_refrains: &[String],
) -> Vec<StyleFinding> {
    if paragraphs.len() < 3 {
        return Vec::new();
    }
    let exempt: std::collections::HashSet<String> = allowed_refrains
        .iter()
        .map(|w| w.trim().to_lowercase().replace('ё', "е"))
        .filter(|w| !w.is_empty())
        .collect();
    let mut sets: Vec<std::collections::HashSet<String>> = Vec::with_capacity(paragraphs.len());
    for para in paragraphs {
        let mut set = std::collections::HashSet::new();
        for m in CYR_WORD_RE.find_iter(para) {
            let raw = m.as_str();
            let lower = raw.to_lowercase().replace('ё', "е");
            if lower.chars().count() < 4 || COGNATE_STOP_LEMMAS.contains(&lower.as_str()) {
                continue;
            }
            let before = &para[..m.start()];
            let sentence_start = before
                .trim_end()
                .chars()
                .next_back()
                .is_none_or(|c| matches!(c, '.' | '!' | '?' | '…' | '\n'));
            if raw.chars().next().is_some_and(char::is_uppercase) && !sentence_start {
                continue;
            }
            let lemma = style_echo_lemma(morph, &lower);
            if lemma.chars().count() < 4 {
                continue;
            }
            set.insert(lemma);
        }
        sets.push(set);
    }
    let mut out = Vec::new();
    let mut reported: std::collections::HashSet<String> = std::collections::HashSet::new();
    for i in 0..sets.len().saturating_sub(2) {
        let mut common: Vec<&String> = sets[i]
            .iter()
            .filter(|w| sets[i + 1].contains(*w) && sets[i + 2].contains(*w))
            .collect();
        common.sort();
        for word in common {
            if strict_echo_guard && exempt.contains(word) {
                continue;
            }
            if !reported.insert(word.clone()) {
                continue;
            }
            out.push(StyleFinding {
                code: "STYLE-ECHO",
                category: "style",
                severity: "minor",
                snippet: format!("'{word}' in paragraphs {}-{}", i + 1, i + 3),
                mirrored_from_source: false,
            });
        }
    }
    out
}

/// `STYLE-01` style-debt aggregator: per paragraph count of bureaucratic,
/// calque, long noun-chain, and possessive-bloat markers; at
/// `style_debt >= 3 && word_count >= 50` emit a single Warning `STYLE-DEBT`.
pub fn check_style_debt(src: &str, tgt: &str, morph: Option<&MorphEngine>) -> Vec<StyleFinding> {
    let mut out = Vec::new();
    for para in tgt.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
        let word_count = para.split_whitespace().count();
        let mut debt = 0usize;
        for r in RULES.iter() {
            if r.code.starts_with("KANC-") || r.code.starts_with("CALQUE-") || r.code == "CALQ-16" {
                debt += r.ru.find_iter(para).count();
            }
        }
        if let Some(engine) = morph {
            debt += long_noun_chains(para, engine).len();
        }
        debt += check_possessive_bloat(src, para, morph).len();
        let crutches = CRUTCH_RE.find_iter(para).count();
        if crutches >= 2 {
            out.push(StyleFinding {
                code: "STYLE-CRUTCH",
                category: "style",
                severity: "hint",
                snippet: format!(
                    "{crutches} crutches: {}",
                    para.chars().take(60).collect::<String>()
                ),
                mirrored_from_source: false,
            });
        }
        if debt >= 3 && word_count >= 50 {
            out.push(StyleFinding {
                code: "STYLE-DEBT",
                category: "style",
                severity: "major",
                snippet: format!(
                    "debt={debt}, words={word_count}: {}",
                    para.chars().take(60).collect::<String>()
                ),
                mirrored_from_source: false,
            });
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
static NEG_RU_EXPLICIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:не|нет|ни|никогда|нельзя|никто|ничто|никого|ничего|некому|нечего)\b",
    )
    .expect("regex")
});
// Lexical negation equivalents that may legitimately render an EN negation,
// excluding `без`/`вместо`/`недо*` so they never mask a dropped explicit `не`.
static NEG_RU_EXPLICIT_LEGACY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:не|нет|никогда|нельзя)\b").expect("regex"));
static NEG_RU_LEXICAL_OK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:отсутств\w+|едва(?:\s+ли|-еле)?|еле(?:-еле)?|вряд\s+ли|лиш(?:ён|ен|ена|ено|ены|ить|ил\w*)|отказ\w*|переста\w*|прекрат\w*|избег\w*|избеж\w*|запрет\w*|запрещ\w*|бессмысл\w*|бесполез\w*|безнад\w*|бессил\w*|безуспешн\w*|безусловн\w*|беспрерывн\w*|невозможн\w*|неполн\w*|неэффектив\w*|неудоб\w*|неясн\w*|ненужн\w*|неверн\w*|неточн\w*|неизвестн\w*|недоступн\w*|недостаточн\w*)\b",
    )
    .expect("regex")
});
static NEG_RU_BEZ: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:без|безо)\b").expect("regex"));
static NEG_EN_EXPLICIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:not|never|no|none|nothing|nobody|nowhere|neither|nor|cannot|can['’]t|won['’]t|don['’]t|doesn['’]t|didn['’]t|isn['’]t|aren['’]t|wasn['’]t|weren['’]t|haven['’]t|hasn['’]t|hadn['’]t|wouldn['’]t|couldn['’]t|shouldn['’]t|mustn['’]t)\b",
    )
    .expect("regex")
});
static NEG_EN_WITHOUT_OR_NO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:without|lack\w*|no)\b").expect("regex"));
static NEG_RU_NE_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bне[а-яё]{2,}\b").expect("regex"));
// Words starting with `не` that are not negations (or that must stay masked:
// `недо*` per CAL-01). Stripped before the soft `не-` prefix check.
static NEG_RU_NE_PREFIX_NONNEG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:него|нему|неё|нее|ней|нем|нею|небо\w*|неб\w*|недел\w*|недр\w*|недуг\w*|недо\w*|несмотря|немного|несколько|недавно|нередко|некий|некая|некое|некие|некоем|некотор\w*|некогда|непременно|неважно|незачем|нечто|некто|немало|неужели|невеста\w*|невзрачн\w*|нелеп\w*|неплох\w*|нехорош\w*|ненавист\w*)\b",
    )
    .expect("regex")
});
static NEG_RU_IDIOM_SKIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:как\s+бы\s+то\s+ни\s+было|кто\s+бы\s+ни|что\s+ни\s+на\s+есть|где\s+бы\s+ни|сколько\s+бы\s+ни|ни\s+пуха|без\s+труда|без\s+сомнения|без\s+разницы|без\s+толку)\b",
    )
    .expect("regex")
});
static NEG_EN_IDIOM_SKIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:not\s+only|no\s+doubt|no\s+wonder|no\s+matter|not\s+to\s+mention|nothing\s+but|more\s+often\s+than\s+not|whether\s+or\s+not)\b|,\s*(?:isn['’]t|aren['’]t|wasn['’]t|weren['’]t|don['’]t|doesn['’]t|didn['’]t|can['’]t|couldn['’]t|won['’]t|wouldn['’]t|shouldn['’]t|hasn['’]t|haven['’]t|hadn['’]t)\s+(?:it|you|he|she|we|they|i|there)\s*\?",
    )
    .expect("regex")
});
// Phrases frequently paraphrased positively in Russian (`not now` -> `потом`,
// `not long` -> `скоро`); excluded only from DRIFT-NEG-DROP, never from
// DRIFT-NEG-ADD (otherwise `not even` -> `даже не ... ни` triggers NEG-ADD).
static NEG_EN_DROP_SKIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:not\s+only|no\s+doubt|no\s+wonder|no\s+matter|not\s+to\s+mention|nothing\s+but|more\s+often\s+than\s+not|whether\s+or\s+not|not\s+long|not\s+now|no\s+longer|not\s+yet|not\s+even|not\s+at\s+all|why\s+not|if\s+not|no\s+problem|no\s+idea|not\s+bad|not\s+really|not\s+just|or\s+not)\b|,\s*(?:isn['’]t|aren['’]t|wasn['’]t|weren['’]t|don['’]t|doesn['’]t|didn['’]t|can['’]t|couldn['’]t|won['’]t|wouldn['’]t|shouldn['’]t|hasn['’]t|haven['’]t|hadn['’]t)\s+(?:it|you|he|she|we|they|i|there)\s*\?",
    )
    .expect("regex")
});
static OBLIG_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:must|required|have to|has to)\b").expect("regex"));
static OBLIG_EN_MUST_NOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:must\s+not|mustn['’]t)\b").expect("regex"));
static NEGATIVE_INFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:must\s+not|mustn['’]t)\s+(?:know|understand|remember|realize|realise|recognize|recognise|believe|have\s+been)\b").expect("regex")
});
static RU_NEGATIVE_INFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:видимо|видно|должно\s+быть|вероятно|похоже|наверное|наверняка|скорее\s+всего)\b(?:[,\s]+\p{L}+){0,4}[,\s]+не\s+(?:зна|понима|помн|осозна|узна|вер|бы)[а-яё]*\b").expect("regex")
});
static CHOICE_QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:does|did|should|would|can|could|will)\s+(?:the\s+[\w-]+\s+(?:in|at|on|from|to)\s+)?which\b[^.!?]{1,180}\b(?:matter|make\s+(?:a|any|much|no)\s+difference|affect|change|influence)\b").expect("regex")
});
static RU_FACT_QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:то|тот\s+факт|факт|тем|того)\s*,\s*что\b").expect("regex")
});
static RU_CHOICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:как(?:ой|ая|ие|ое|ом|их|ую|ого|ому|ими|им)|котор\w+|выбор\w*|именно|где|куда|откуда|кто|чей|мест[аоеу]|разниц\w+)\b").expect("regex")
});
static SHOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:was|were|is|been|got|gets?)\s+shot\b").expect("regex"));
static FATAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:dead|death|died|killed|fatal\w*|murder\w*|assassinat\w*|lethal\w*)\b")
        .expect("regex")
});
static RU_FATAL_SHOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:застрел(?:или|ил[ао]?|ен[аыо]?)|убит[аыо]?|расстрелян[аыо]?)\b")
        .expect("regex")
});

pub fn possible_negative_inference(src: &str) -> bool {
    NEGATIVE_INFERENCE.is_match(src)
}

pub fn choice_question(src: &str) -> bool {
    src.contains('?') && CHOICE_QUESTION.is_match(src)
}

pub fn shot_without_outcome(src: &str) -> bool {
    SHOT.is_match(src) && !FATAL.is_match(src)
}

static OBLIG_EN_NOT_REQUIRED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:do(?:es)?\s+not\s+have\s+to|don['’]t\s+have\s+to|doesn['’]t\s+have\s+to|(?:is|are|was|were)\s+not\s+required|not\s+required|no\s+need\s+to)\b",
    )
    .expect("regex")
});
static OBLIG_RU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:долж\w+|обязан\w*|необходим\w+|нужно|требу\w+|надо|приходит\w+)\b")
        .expect("regex")
});
static OBLIG_RU_NOT_REQUIRED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bне\s+(?:обязан\w*|требу\w+|нужно|надо|необходим\w*)\b").expect("regex")
});
static OBLIG_RU_MUST_NOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:обязан\w*|долж\w*)\s+не\b|\bне\s+долж\w*\b|\bнельзя\b").expect("regex")
});
static OBLIG_EN_EPISTEMIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bmust\s+have\s+been\b").expect("regex"));
static OBLIG_RU_EPISTEMIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:должно\s+быть|наверняка|похоже|видимо|вероятно|скорее\s+всего)\b")
        .expect("regex")
});
static RECOM_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:should|recommended|ought to)\b").expect("regex"));
static RECOM_RU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:следует|стоит|рекоменд\w+|лучше|желательно)\b").expect("regex")
});

fn fallback_split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '.' | '!' | '?' | '…') {
            let mut end = i + c.len_utf8();
            while let Some(&(j, next)) = chars.peek() {
                if matches!(next, '.' | '!' | '?' | '…') {
                    end = j + next.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            if chars.peek().is_none_or(|(_, next)| next.is_whitespace()) {
                let piece = text[start..end].trim();
                if !piece.is_empty() {
                    out.push(piece.to_string());
                }
                start = end;
            }
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

fn sentence_neg_drop(src: &str, tgt: &str, multi_sentence: bool) -> bool {
    let src_clean = NEG_EN_DROP_SKIP.replace_all(src, " ");
    let en_neg = if multi_sentence {
        NEG_EN_EXPLICIT.find_iter(&src_clean).count()
    } else {
        NEG_EN.find_iter(&src_clean).count()
    };
    if en_neg == 0 {
        return false;
    }
    let tgt_clean = NEG_RU_IDIOM_SKIP.replace_all(tgt, " ");
    let ru_explicit = NEG_RU_EXPLICIT.find_iter(&tgt_clean).count();
    let ru_lexical = NEG_RU_LEXICAL_OK.find_iter(&tgt_clean).count();
    let tgt_no_nonneg = NEG_RU_NE_PREFIX_NONNEG.replace_all(&tgt_clean, " ");
    let ru_ne_prefix = NEG_RU_NE_PREFIX.find_iter(&tgt_no_nonneg).count();
    if ru_explicit > 0 || ru_lexical > 0 || ru_ne_prefix > 0 {
        return false;
    }
    // Allow `без`/`безо` only when every EN negation in the sentence is
    // `without`/`lack*`/`no`, so `"He did not come." -> "Он пришёл без пальто."`
    // is still caught while `"without trouble" -> "без забот"` stays quiet.
    if NEG_RU_BEZ.is_match(&tgt_clean) {
        let en_total = NEG_EN.find_iter(&src_clean).count();
        let en_bez_ok = NEG_EN_WITHOUT_OR_NO.find_iter(&src_clean).count();
        if en_bez_ok >= 1 && en_total == en_bez_ok {
            return false;
        }
    }
    true
}

fn modal_obligation_issue(src: &str, tgt: &str) -> Option<DriftIssue> {
    let en_must_not = OBLIG_EN_MUST_NOT.find_iter(src).count();
    let en_not_required = OBLIG_EN_NOT_REQUIRED.find_iter(src).count();
    let en_epistemic = OBLIG_EN_EPISTEMIC.find_iter(src).count();
    let en_oblig_total = OBLIG_EN.find_iter(src).count();
    let en_pos_oblig = en_oblig_total.saturating_sub(en_must_not + en_not_required + en_epistemic);

    let ru_epistemic = OBLIG_RU_EPISTEMIC.find_iter(tgt).count();
    let ru_not_required = OBLIG_RU_NOT_REQUIRED.find_iter(tgt).count();
    let ru_must_not = OBLIG_RU_MUST_NOT.find_iter(tgt).count();
    let ru_oblig_total = OBLIG_RU.find_iter(tgt).count();
    let ru_pos_oblig = ru_oblig_total.saturating_sub(ru_not_required + ru_must_not);

    if en_pos_oblig >= 1 && ru_pos_oblig == 0 && ru_epistemic == 0 {
        let detail = if ru_not_required >= 1 {
            "EN obligation negated in RU (не обязан / не требуется)"
        } else if ru_must_not >= 1 {
            "EN obligation rendered as prohibition (обязан не / нельзя)"
        } else {
            "EN has obligation (must/have to/required), RU lacks obligation marker"
        };
        return Some(DriftIssue {
            code: "DRIFT-MODAL-OBLIG",
            detail: detail.into(),
        });
    }
    let inferred =
        en_must_not == 1 && possible_negative_inference(src) && RU_NEGATIVE_INFERENCE.is_match(tgt);
    if en_must_not >= 1 && ru_must_not == 0 && !inferred {
        let detail = if ru_not_required >= 1 {
            "EN prohibition (must not) rendered as non-obligation (не обязан)"
        } else if ru_pos_oblig >= 1 {
            "EN prohibition (must not) rendered as positive obligation"
        } else {
            "EN prohibition (must not) lacks RU prohibition marker"
        };
        return Some(DriftIssue {
            code: "DRIFT-MODAL-OBLIG",
            detail: detail.into(),
        });
    }
    if en_not_required >= 1 && ru_not_required == 0 {
        let detail = if ru_must_not >= 1 {
            "EN non-obligation (not required) rendered as prohibition"
        } else if ru_pos_oblig >= 1 {
            "EN non-obligation (not required) rendered as obligation"
        } else {
            "EN non-obligation (not required) lacks RU marker"
        };
        return Some(DriftIssue {
            code: "DRIFT-MODAL-OBLIG",
            detail: detail.into(),
        });
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftIssue {
    pub code: &'static str,
    pub detail: String,
}

/// Flags likely polarity/modality drift candidates between EN source and RU translation.
/// These are advisory candidates (never proof of an error on their own).
pub fn check_semantic_drift(src: &str, tgt: &str) -> Vec<DriftIssue> {
    let en = fallback_split_sentences(src);
    let ru = fallback_split_sentences(tgt);
    check_semantic_drift_parts(src, tgt, &en, &ru)
}

/// Sentence-aware variant used by the pipeline (`MorphEngine` sentence
/// splitter), so a single lost `не` is not hidden by negation elsewhere in the
/// paragraph.
pub fn check_semantic_drift_with_morph(
    src: &str,
    tgt: &str,
    morph: &MorphEngine,
) -> Vec<DriftIssue> {
    let en = morph.split_sentences_en(src);
    let ru = morph.split_sentences_ru(tgt);
    check_semantic_drift_parts(src, tgt, &en, &ru)
}

fn check_semantic_drift_parts(
    src: &str,
    tgt: &str,
    en_sentences: &[String],
    ru_sentences: &[String],
) -> Vec<DriftIssue> {
    let mut issues = Vec::new();
    let aligned = en_sentences.len() == ru_sentences.len() && !en_sentences.is_empty();
    if aligned {
        for (en, ru) in en_sentences.iter().zip(ru_sentences) {
            if choice_question(en) && RU_FACT_QUESTION.is_match(ru) && !RU_CHOICE.is_match(ru) {
                issues.push(DriftIssue {
                    code: "DRIFT-CHOICE",
                    detail: "Проверьте, сохранился ли вопрос о выборе конкретного варианта.".into(),
                });
            }
            if shot_without_outcome(en) && RU_FATAL_SHOT.is_match(ru) {
                issues.push(DriftIssue {
                    code: "DRIFT-SHOT-OUTCOME",
                    detail: "Проверьте по контексту, подтверждена ли гибель от выстрела.".into(),
                });
            }
        }
    }
    let src_clean = NEG_EN_IDIOM_SKIP.replace_all(src, " ");
    let en_neg = NEG_EN.find_iter(&src_clean).count();
    let tgt_clean = NEG_RU_IDIOM_SKIP.replace_all(tgt, " ");
    let ru_neg = NEG_RU.find_iter(&tgt_clean).count();
    let ru_explicit_legacy = NEG_RU_EXPLICIT_LEGACY.find_iter(&tgt_clean).count();

    let multi = en_sentences.len() > 1;
    if aligned {
        let dropped = en_sentences
            .iter()
            .zip(ru_sentences)
            .enumerate()
            .find(|(_, (en, ru))| sentence_neg_drop(en, ru, multi));
        if let Some((index, _)) = dropped {
            let en_s = &en_sentences[index];
            let en_clean_s = NEG_EN_DROP_SKIP.replace_all(en_s, " ");
            let en_neg_s = NEG_EN.find_iter(&en_clean_s).count();
            issues.push(DriftIssue {
                code: "DRIFT-NEG-DROP",
                detail: format!(
                    "EN sentence {} has {en_neg_s} negation(s), RU dropped it (ru_explicit=0)",
                    index + 1
                ),
            });
        }
    } else if sentence_neg_drop(src, tgt, false) {
        issues.push(DriftIssue {
            code: "DRIFT-NEG-DROP",
            detail: format!("EN has {en_neg} negation(s), RU has 0 explicit negation"),
        });
    }
    if en_neg == 0 && (ru_neg >= 3 || (ru_neg >= 2 && ru_explicit_legacy >= 1)) {
        issues.push(DriftIssue {
            code: "DRIFT-NEG-ADD",
            detail: format!("EN has 0 negations, RU has {ru_neg}"),
        });
    }

    // Obligation vs recommendation are distinct modalities: `следует` never
    // satisfies `must`, and `обязан` never satisfies `should`.
    if aligned {
        let modal = en_sentences
            .iter()
            .zip(ru_sentences)
            .enumerate()
            .find_map(|(index, (en, ru))| {
                modal_obligation_issue(en, ru).map(|issue| DriftIssue {
                    detail: format!("{} (sentence {})", issue.detail, index + 1),
                    ..issue
                })
            });
        if let Some(issue) = modal {
            issues.push(issue);
        }
    } else if let Some(issue) = modal_obligation_issue(src, tgt) {
        issues.push(issue);
    }
    if RECOM_EN.is_match(src)
        && !RECOM_RU.is_match(tgt)
        && !(en_sentences.len() == 1
            && choice_question(src)
            && RECOM_EN.find_iter(src).count() == 1)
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
    fn inference_choice_and_outcome_require_local_evidence() {
        let has = |en, ru, code| check_semantic_drift(en, ru).iter().any(|f| f.code == code);
        let modal = "DRIFT-MODAL-OBLIG";
        for ru in [
            "Она его, видимо, ещё не знает.",
            "Она, должно быть, его не знает.",
            "Она, видно, не знает его.",
        ] {
            assert!(!has("She must not know him.", ru, modal), "{ru}");
        }
        assert!(has("She must not know him.", "Она его знает.", modal));
        assert!(has("You must not leave.", "Ты, видимо, не знаешь.", modal));
        assert!(has("You must not leave.", "Ты не обязан уходить.", modal));
        let en = "Should the store in which he was shot make a difference?";
        let ru = "Важно ли то, что его застрелили в магазине?";
        assert!(has(en, ru, "DRIFT-CHOICE"));
        assert!(has(en, ru, "DRIFT-SHOT-OUTCOME"));
        assert!(!has(
            en,
            "Важно ли, в каком магазине в него стреляли?",
            "DRIFT-CHOICE"
        ));
        assert!(!has(
            "He was shot dead.",
            "Его застрелили.",
            "DRIFT-SHOT-OUTCOME"
        ));
        assert!(!has(
            "He was shot.",
            "В него стреляли.",
            "DRIFT-SHOT-OUTCOME"
        ));
        assert!(!has(
            "Does it matter that he left?",
            "Важно ли то, что он ушёл?",
            "DRIFT-CHOICE"
        ));
    }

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
    fn refrain_exempts_only_the_mirrored_words() {
        let src = "I remember how we met. I remember how we left. He repeated it.";
        let tgt = "Я вспоминаю встречу. Я вспоминаю дорогу. Он повторил повторение.";
        let allowed = ["en:i remember how".to_owned()];
        let pairs = crate::literary::motifs::mirrored_positions(src, tgt, &allowed);
        assert!(
            check_cognate_repeats(tgt, None, false, &[])
                .iter()
                .any(|r| r.snippet.contains("вспоминаю"))
        );
        let checked = check_cognate_repeats(tgt, None, false, &pairs);
        assert!(!checked.iter().any(|r| r.snippet.contains("вспоминаю")));
        assert!(checked.iter().any(|r| r.snippet.contains("повтор")));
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

    #[test]
    fn lemma_cognate_repeat_catches_shroud_tautologies_and_skips_anaphora() {
        let morph = MorphEngine::bundled().expect("morph");
        for bad in [
            "Они высадились на плодородной земле на Земле.",
            "Нам не нужно новых новшеств в системе.",
            "Совет примет эти сведения к сведению.",
        ] {
            let found = check_style_with_morph("text", bad, &morph);
            assert!(
                found.iter().any(|f| f.code == "COGNATE-REPEAT"),
                "expected COGNATE-REPEAT on {bad:?}: {found:?}"
            );
        }
        let anaphora = check_style_with_morph(
            "He wanted a quiet life. He wanted quiet walls. He wanted a quiet death.",
            "Ему хотелось тихой жизни. Тихих стен. Тихой смерти.",
            &morph,
        );
        assert!(
            !anaphora.iter().any(|f| f.code == "COGNATE-REPEAT"),
            "anaphora must stay allowed: {anaphora:?}"
        );
    }

    #[test]
    fn register_clash_and_possessive_bloat_guards() {
        let morph = MorphEngine::bundled().expect("morph");
        let clash = check_style_with_options(
            "Little of the edible remained, save that they are oddly distributed.",
            "Съедобного в этой вони — кот наплакал, кабы не распределены они странно.",
            &morph,
            true,
        );
        let hits: Vec<&str> = clash
            .iter()
            .filter(|f| f.code == "REGISTER-CLASH")
            .map(|f| f.snippet.as_str())
            .collect();
        assert!(
            hits.contains(&"кот наплакал") && hits.contains(&"кабы"),
            "{clash:?}"
        );
        assert!(
            !check_style_with_options("Little remained.", "Кот наплакал.", &morph, false)
                .iter()
                .any(|f| f.code == "REGISTER-CLASH")
        );

        let bloat = check_style_with_morph(
            "He lifted his hand to his helmet over his chest.",
            "Он поднял свою руку к своему шлему на своей груди.",
            &morph,
        );
        assert!(
            bloat.iter().any(|f| f.code == "POSSESSIVE-BLOAT"),
            "{bloat:?}"
        );

        let contrast = check_style_with_morph(
            "He took his bag, not my bag, and put it in his locker.",
            "Он взял свою сумку, а не мою сумку, и положил её в свой шкафчик.",
            &morph,
        );
        assert!(
            !contrast.iter().any(|f| f.code == "POSSESSIVE-BLOAT"),
            "contrastive possessive must stay quiet: {contrast:?}"
        );
    }

    #[test]
    fn style01_debt_aggregator_and_calque_abstracts() {
        let long = "В настоящее время осуществляется принятие решения в целях повышения качества работы всех сотрудников отдела, которые каждый день собирают данные, проверяют отчёты, обсуждают планы, готовят документы, проводят встречи, обсуждают риски и следят за сроками выполнения задач, чтобы итоговый результат соответствовал ожиданиям руководства, потребностям пользователей, требованиям заказчика, стандартам качества, внутренним правилам компании и установленным нормам безопасности на всех этапах производства и сопровождения.";
        let findings = check_style("We work on quality.", long);
        assert!(
            findings.iter().any(|f| f.code == "STYLE-DEBT"),
            "{findings:?}"
        );
        let short = check_style(
            "We work on quality.",
            "В настоящее время осуществляется принятие решения в целях.",
        );
        assert!(!short.iter().any(|f| f.code == "STYLE-DEBT"), "{short:?}");
        let abstract_calque = check_style("avoiding responsibility", "избегании ответственности");
        assert!(
            abstract_calque.iter().any(|f| f.code == "CALQUE-ABSTRACT"),
            "{abstract_calque:?}"
        );
        let crutches = check_style(
            "In general it is so, essentially right, and really so.",
            "В целом это так, по сути верно, и на самом деле так.",
        );
        assert!(
            crutches.iter().any(|f| f.code == "STYLE-CRUTCH"),
            "{crutches:?}"
        );
    }

    #[test]
    fn style02_pleo01_catches_same_root_tautologies() {
        let morph = MorphEngine::bundled().expect("morph");
        for bad in ["Он работал работу.", "Нам не нужно новых новшеств."]
        {
            let findings = check_style_with_morph("text", bad, &morph);
            assert!(
                findings.iter().any(|f| f.code == "PLEO-01"),
                "expected PLEO-01 on {bad:?}: {findings:?}"
            );
        }
    }

    #[test]
    fn style03_echo_guard_and_style04_register_tones() {
        let paras = [
            "Над водой висел маяк.",
            "Маяк мигал во тьме.",
            "Он обогнул маяк.",
        ];
        let echo = check_style_echo(&paras, None, false, &[]);
        assert!(echo.iter().any(|f| f.code == "STYLE-ECHO"), "{echo:?}");
        let guarded = check_style_echo(&paras, None, true, &["маяк".to_string()]);
        assert!(
            !guarded.iter().any(|f| f.code == "STYLE-ECHO"),
            "{guarded:?}"
        );

        let elevated = check_register_tone_clash("Там кот наплакал.", Some("austere_alien"), None);
        assert!(
            elevated.iter().any(|f| f.code == "REGISTER-CLASH"),
            "{elevated:?}"
        );
        let alien = check_register_tone_clash(
            "Там кот наплакал.",
            None,
            Some("отстранённый биологичный голос"),
        );
        assert!(
            alien.iter().any(|f| f.code == "REGISTER-COLLOQUIAL"),
            "{alien:?}"
        );

        let morph = MorphEngine::bundled().expect("morph");
        let opts = StyleBookOptions {
            austere_register: false,
            allowed_register_tone: Some("colloquial_ironic"),
            narrator_register: None,
            strict_echo_guard: false,
            allowed_refrains: &[],
            is_nonfiction: false,
        };
        let ironic = check_style_with_book_options(
            "The system works.",
            "В настоящее время это осуществляется.",
            Some(&morph),
            &opts,
        );
        assert!(
            ironic.iter().any(|f| f.code == "REGISTER-CLASH"),
            "{ironic:?}"
        );
        assert!(
            ironic
                .iter()
                .any(|f| f.code.starts_with("KANC-") && f.severity == "major"),
            "{ironic:?}"
        );
    }

    #[test]
    fn t_b18_modality_and_single_negation_drift() {
        let codes = |src: &str, tgt: &str| -> Vec<&'static str> {
            check_semantic_drift(src, tgt)
                .into_iter()
                .map(|i| i.code)
                .collect()
        };

        // must vs should: recommendation never satisfies obligation and vice versa.
        assert!(
            codes("You must go.", "Тебе следует пойти.").contains(&"DRIFT-MODAL-OBLIG"),
            "RECOM_RU must not satisfy OBLIG_EN"
        );
        assert!(
            codes("You should go.", "Ты обязан пойти.").contains(&"DRIFT-MODAL-RECOM"),
            "OBLIG_RU must not satisfy RECOM_EN"
        );
        assert!(codes("You must go.", "Ты должен пойти.").is_empty());
        assert!(codes("You should go.", "Тебе следует пойти.").is_empty());

        // `не обязан` (not required) vs `обязан не` (must not).
        assert!(
            codes("You must go.", "Ты не обязан идти.").contains(&"DRIFT-MODAL-OBLIG"),
            "positive obligation negated in RU"
        );
        assert!(
            codes("You must not go.", "Ты не обязан идти.").contains(&"DRIFT-MODAL-OBLIG"),
            "prohibition rendered as non-obligation"
        );
        assert!(codes("You must not go.", "Ты обязан не ходить.").is_empty());
        assert!(codes("You are not required to go.", "Ты не обязан идти.").is_empty());

        // `никто не` counts as one negation; a single lost `not` is flagged.
        assert!(codes("No one came.", "Никто не пришёл.").is_empty());
        assert!(
            codes("No one came.", "Кто-то пришёл.").contains(&"DRIFT-NEG-DROP"),
            "single lost negation must be flagged"
        );
        assert!(codes("He did not come.", "Он не пришёл.").is_empty());
        assert!(codes("He did not come.", "Он пришёл.").contains(&"DRIFT-NEG-DROP"));
        // Idiom exceptions still suppress the RU negation marker.
        assert!(codes("He did not come.", "Он не пришёл, как бы то ни было.").is_empty());
        assert!(
            codes("He did not come.", "Как бы то ни было, он пришёл.")
                .contains(&"DRIFT-NEG-DROP")
        );
    }

    #[test]
    fn cal01_single_neg_drop_not_masked_by_soft_words() {
        let codes = |src: &str, tgt: &str| -> Vec<&'static str> {
            check_semantic_drift(src, tgt)
                .into_iter()
                .map(|i| i.code)
                .collect()
        };
        // `вместо`, `без`, and `недо*` must not hide a dropped `не`.
        for masked in [
            "Он пришёл вместо брата.",
            "Он пришёл без пальто.",
            "Он пришёл, несмотря на недостаток времени.",
        ] {
            assert!(
                codes("He did not come.", masked).contains(&"DRIFT-NEG-DROP"),
                "{masked}"
            );
        }
        // A different sentence's explicit `не` must not hide a single dropped one.
        let multi = codes(
            "He did not come. He did not write.",
            "Он не пришёл. Он отправил письмо без адреса.",
        );
        assert!(multi.contains(&"DRIFT-NEG-DROP"), "{multi:?}");
        assert!(
            !codes(
                "He did not come. He did not write.",
                "Он не пришёл. Он не написал письма."
            )
            .contains(&"DRIFT-NEG-DROP")
        );
        // Soft-but-valid lexical equivalents (`лишён`, `отсутствует`, `едва ли`) stay quiet.
        assert!(!codes("He lacks money.", "Он лишён денег.").contains(&"DRIFT-NEG-DROP"));
        // Matched `without` -> `без` stays quiet (unlike `did not` -> `без`).
        assert!(
            !codes(
                "Things were bad enough without extra trouble.",
                "Дела были плохи и без лишних забот."
            )
            .contains(&"DRIFT-NEG-DROP")
        );
        assert!(
            !codes(
                "I barely managed to hold back. He smiled.",
                "Я еле-еле сдержался. Он улыбнулся."
            )
            .contains(&"DRIFT-NEG-DROP")
        );
        // Russian negative concord is never DRIFT-NEG-ADD.
        assert!(codes("Nobody came.", "Никто не пришёл.").is_empty());
        // `not only` / `не только` stays quiet.
        assert!(
            !codes(
                "Not only did he come, but he stayed.",
                "Он не только пришёл, но и остался."
            )
            .contains(&"DRIFT-NEG-DROP")
        );
        // Already-negative English verbs stay matched.
        assert!(codes("He cannot speak and hardly moves.", "Он не говорит и едва движется.").is_empty());
        // Morph-based variant agrees on the multi-sentence case.
        let morph = MorphEngine::bundled().expect("morph");
        assert!(
            check_semantic_drift_with_morph(
                "He did not come. He did not write.",
                "Он не пришёл. Он отправил письмо без адреса.",
                &morph,
            )
            .iter()
            .any(|i| i.code == "DRIFT-NEG-DROP")
        );
    }

    #[test]
    fn cal04_modality_must_be_and_permission_drift() {
        let codes = |src: &str, tgt: &str| -> Vec<&'static str> {
            check_semantic_drift(src, tgt)
                .into_iter()
                .map(|i| i.code)
                .collect()
        };
        // `must be`/`must` weakened to permission/advice is caught per sentence.
        assert!(codes("You must be quiet.", "Вам можно помолчать.").contains(&"DRIFT-MODAL-OBLIG"));
        assert!(
            codes("You must go.", "Тебе следует пойти.").contains(&"DRIFT-MODAL-OBLIG")
        );
        let masked = codes(
            "You must go. You must be quiet.",
            "Вам можно пойти. Здесь надо соблюдать тишину.",
        );
        assert!(masked.contains(&"DRIFT-MODAL-OBLIG"), "{masked:?}");
        // Epistemic must stays quiet with epistemic RU hedges.
        for epistemic in ["Он, должно быть, устал.", "Он, наверняка, устал.", "Он, похоже, устал.", "Он, видимо, устал."] {
            assert!(
                !codes("He must be tired.", epistemic).contains(&"DRIFT-MODAL-OBLIG"),
                "{epistemic}"
            );
        }
        assert!(
            !codes("He must have been tired.", "Он устал.").contains(&"DRIFT-MODAL-OBLIG")
        );
        // Prohibition vs non-obligation remains distinct.
        assert!(codes("You must not go.", "Ты не обязан идти.").contains(&"DRIFT-MODAL-OBLIG"));
    }
}
