//! Number & time preservation checks adapted from `Biga73/translator`
//! (`audit.py`): handles thousands separators (`1:24,000` vs `1:24 000`),
//! decimal commas/dots, `5:39 P.M.` ↔ `17:39`, skips `3D`/`MP3`, and treats
//! spelled-out Russian number words (`#1` → `первой`, `24` → `круглосуточн`)
//! as preserved.

use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

static NUMBER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<num>\d{1,3}(?:[ \u{00a0}\u{202f}\u{2009},]\d{3})+(?:[.,]\d+)?|\d+(?:[.,]\d+)?)(?P<suf>[KkMB])?")
        .expect("valid regex")
});
static TIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?P<h>\d{1,2}):(?P<m>\d{2})(?:\s*(?P<ampm>[ap]\.?\s*m\.?|утра|дня|вечера|ночи))?",
    )
    .expect("valid regex")
});
static RU_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[а-яё]+").expect("valid regex"));
static RU_ONE_AND_HALF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:полтор[аы]|полутора)\s+(десятк(?:а|ов|ам|ами|ах)|сот(?:ни|ен|ням|нями|нях)|тысяч(?:и|ам|ами|ах)?)\b")
        .expect("valid regex")
});
static COLLOQUIAL_HALF_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bпол(?:овин[аы])?\s*([а-яё]+)(?:\s+(утра|ночи|дня|вечера))?")
        .expect("valid regex")
});
static COLLOQUIAL_BEZ_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bбез\s+([а-яё]+|\d+)\s+([а-яё]+)(?:\s+(утра|ночи|дня|вечера))?")
        .expect("valid regex")
});

const NUMBER_WORDS: &[(&str, &[&str])] = &[
    ("0", &["zero", "ноль", "нулев", "нулю", "нуле", "нуль"]),
    (
        "1",
        &[
            "one",
            "first",
            "single",
            "один",
            "одна",
            "одно",
            "одной",
            "одного",
            "одним",
            "одну",
            "перв",
        ],
    ),
    (
        "2",
        &[
            "two",
            "second",
            "два",
            "две",
            "двух",
            "двум",
            "двумя",
            "втор",
        ],
    ),
    (
        "3",
        &[
            "three",
            "third",
            "три",
            "трех",
            "трёх",
            "тремя",
            "трем",
            "трём",
            "трет",
        ],
    ),
    ("4", &["four", "fourth", "четыр", "четвер"]),
    ("5", &["five", "fifth", "пять", "пяти", "пятью", "пят"]),
    ("6", &["six", "sixth", "шесть", "шести", "шестью", "шест"]),
    ("7", &["seven", "seventh", "семь", "семи", "семью", "седьм"]),
    ("8", &["eight", "eighth", "восемь", "восьми", "восьм"]),
    (
        "9",
        &["nine", "ninth", "девять", "девяти", "девятью", "девят"],
    ),
    (
        "10",
        &["ten", "tenth", "десять", "десяти", "десятью", "десят"],
    ),
    ("11", &["eleven", "одиннадцат"]),
    ("12", &["twelve", "двенадцат"]),
    ("13", &["thirteen", "тринадцат"]),
    ("14", &["fourteen", "четырнадцат"]),
    ("15", &["fifteen", "пятнадцат"]),
    ("16", &["sixteen", "шестнадцат"]),
    ("17", &["seventeen", "семнадцат"]),
    ("18", &["eighteen", "восемнадцат"]),
    ("19", &["nineteen", "девятнадцат"]),
    ("20", &["twenty", "двадцат"]),
    (
        "24",
        &[
            "twenty-four",
            "двадцать четыр",
            "двадцати четыр",
            "круглосуточн",
            "суточн",
        ],
    ),
    ("30", &["thirty", "тридцат"]),
    ("40", &["forty", "сорок"]),
    ("50", &["fifty", "пятьдесят", "пятидесят"]),
    ("60", &["sixty", "шестьдесят", "шестидесят"]),
    ("70", &["seventy", "семьдесят", "семидесят"]),
    ("80", &["eighty", "восемьдесят", "восьмидесят"]),
    ("90", &["ninety", "девяносто"]),
    ("100", &["hundred", "сто", "ста", "сотн", "сотен", "сотни"]),
    ("1000", &["thousand", "тысяч"]),
    ("1000000", &["million", "миллион"]),
];

fn normalize_number(raw: &str) -> String {
    let mut s = raw
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{00a0}' | '\u{202f}' | '\u{2009}'))
        .collect::<String>();
    if s.contains(',') && s.contains('.') {
        s = s.replace(',', "");
    } else if s.contains(',') {
        let parts: Vec<&str> = s.split(',').collect();
        if parts.len() > 1 && parts[1..].iter().all(|p| p.len() == 3) {
            s = s.replace(',', "");
        } else {
            s = s.replace(',', ".");
        }
    }
    s
}

fn is_embedded_in_latin_term(text: &str, start: usize, end: usize) -> bool {
    let prev = text[..start].chars().next_back();
    let next = text[end..].chars().next();
    let prev_alnum = prev.is_some_and(|c| c.is_ascii_alphabetic());
    let next_latin = next.is_some_and(|c| c.is_ascii_alphabetic() && !matches!(c, 'K' | 'k' | 'M' | 'B'));
    prev_alnum || next_latin
}

/// Sign immediately before a numeric match (`-20`, `−20`), ignoring hyphens
/// that join tokens (`5-10`, `well-known`). Both `-` and Unicode `−` normalize
/// to `-`.
fn sign_before(text: &str, start: usize) -> Option<char> {
    let before = &text[..start];
    let sign = before.chars().next_back()?;
    if sign != '-' && sign != '\u{2212}' {
        return None;
    }
    let prev = before[..before.len() - sign.len_utf8()].chars().next_back();
    match prev {
        None => Some('-'),
        Some(c) if !c.is_alphanumeric() => Some('-'),
        _ => None,
    }
}

/// Canonical key for a numeric mention: sign + scaled value (`50K` → `50000`,
/// `50 000` → `50000`, `50` → `50`, `−20` → `-20`).
fn number_key(text: &str, num: &str, suf: Option<&str>, start: usize) -> String {
    let base = normalize_number(num);
    let scaled = match suf {
        Some("K" | "k") => scale_decimal(&base, 1_000.0),
        _ => base,
    };
    match sign_before(text, start) {
        Some(sign) => format!("{sign}{scaled}"),
        None => scaled,
    }
}

fn scale_decimal(base: &str, multiplier: f64) -> String {
    let Ok(value) = base.parse::<f64>() else {
        return base.to_string();
    };
    let scaled = value * multiplier;
    if !scaled.is_finite() {
        return base.to_string();
    }
    if (scaled - scaled.round()).abs() < 1e-9 {
        format!("{:.0}", scaled)
    } else {
        let s = format!("{scaled:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TimeMention {
    h: u32,
    m: u32,
    /// `Some(true)` = PM/evening/day, `Some(false)` = AM/morning/night, `None` = 24h/no marker.
    marker: Option<bool>,
}

fn extract_times(text: &str) -> Vec<TimeMention> {
    let mut out = Vec::new();
    for cap in TIME_RE.captures_iter(text) {
        let Ok(mut h) = cap["h"].parse::<u32>() else {
            continue;
        };
        let Ok(m) = cap["m"].parse::<u32>() else {
            continue;
        };
        if h > 23 || m > 59 {
            continue;
        }
        let mut marker = None;
        if let Some(ampm) = cap.name("ampm").map(|m| m.as_str().to_lowercase()) {
            let is_pm = ampm.starts_with('p') || ampm.contains("вечера") || ampm.contains("дня");
            let is_am = ampm.starts_with('a') || ampm.contains("утра") || ampm.contains("ночи");
            if is_pm {
                marker = Some(true);
                if h < 12 {
                    h += 12;
                }
            } else if is_am {
                marker = Some(false);
                if h == 12 {
                    h = 0;
                }
            }
        }
        out.push(TimeMention { h, m, marker });
    }
    out
}

fn time_matches(src: &TimeMention, tgt: &TimeMention) -> bool {
    if src.m != tgt.m {
        return false;
    }
    match tgt.marker {
        // Explicit AM/PM/time-of-day in Russian: strict equality, no +12 slack.
        Some(_) => tgt.h == src.h,
        // 24h or unmarked: allow 12h↔24h conversion.
        None => tgt.h == src.h || (tgt.h + 12) % 24 == src.h || (src.h + 12) % 24 == tgt.h,
    }
}

fn ru_number_word(word: &str) -> Option<u32> {
    let w = word.to_lowercase().replace('ё', "е");
    let n = match w.as_str() {
        "один" | "одного" | "одной" | "первого" | "час" | "часа" | "часов" => {
            1
        }
        "два" | "двух" | "второго" => 2,
        "три" | "трех" | "третьего" => 3,
        "четыре" | "четырех" | "четвертого" | "четверти" => 4,
        "пять" | "пяти" | "пятого" => 5,
        "шесть" | "шести" | "шестого" => 6,
        "семь" | "семи" | "седьмого" => 7,
        "восемь" | "восьми" | "восьмого" => 8,
        "девять" | "девяти" | "девятого" => 9,
        "десять" | "десяти" | "десятого" => 10,
        "одиннадцать" | "одиннадцати" | "одиннадцатого" => 11,
        "двенадцать" | "двенадцати" | "двенадцатого" => 12,
        "пятнадцать" | "пятнадцати" => 15,
        "двадцать" | "двадцати" => 20,
        "тридцать" | "тридцати" => 30,
        _ => word.parse::<u32>().ok()?,
    };
    Some(n)
}

fn time_of_day_marker(raw: Option<&str>) -> Option<bool> {
    let s = raw?.to_lowercase();
    if s.contains("вечер") || s.contains("дн") {
        Some(true)
    } else if s.contains("утр") || s.contains("ноч") {
        Some(false)
    } else {
        None
    }
}

/// Colloquial Russian time (`полшестого вечера`, `без двадцати шести вечера`).
fn colloquial_time_matches(src: &TimeMention, tgt: &str) -> bool {
    let src_h12 = src.h % 12;
    for cap in COLLOQUIAL_HALF_RE.captures_iter(tgt) {
        let Some(ord) = ru_number_word(&cap[1]) else {
            continue;
        };
        let hour12 = ord.saturating_sub(1) % 12;
        let marker = time_of_day_marker(cap.get(2).map(|m| m.as_str()));
        if hour12 != src_h12 {
            continue;
        }
        if let (Some(s), Some(t)) = (src.marker, marker)
            && s != t
        {
            continue;
        }
        return true;
    }
    for cap in COLLOQUIAL_BEZ_RE.captures_iter(tgt) {
        let Some(minus) = ru_number_word(&cap[1]) else {
            continue;
        };
        let Some(ord) = ru_number_word(&cap[2]) else {
            continue;
        };
        let hour12 = ord.saturating_sub(1) % 12;
        let minute = (60u32).saturating_sub(minus);
        let marker = time_of_day_marker(cap.get(3).map(|m| m.as_str()));
        if hour12 != src_h12 || src.m.abs_diff(minute) > 5 {
            continue;
        }
        if let (Some(s), Some(t)) = (src.marker, marker)
            && s != t
        {
            continue;
        }
        return true;
    }
    false
}

fn normalize_yo_lower(s: &str) -> String {
    s.to_lowercase().replace('ё', "е")
}

fn token_matches_stem(token: &str, stem: &str) -> bool {
    let t = normalize_yo_lower(token);
    let s = normalize_yo_lower(stem);
    if t == s {
        return true;
    }
    let soft_stem = s.len() >= 4
        && s.chars().next_back().is_some_and(|c| {
            matches!(
                c,
                'б' | 'в'
                    | 'г'
                    | 'д'
                    | 'ж'
                    | 'з'
                    | 'к'
                    | 'л'
                    | 'м'
                    | 'н'
                    | 'п'
                    | 'р'
                    | 'с'
                    | 'т'
                    | 'ф'
                    | 'х'
                    | 'ц'
                    | 'ч'
                    | 'ш'
                    | 'щ'
            )
        });
    soft_stem && t.starts_with(&s) && t.chars().count() <= s.chars().count() + 4
}

/// Consume one still-unused Russian word token matching `norm_num`'s stems.
/// Consuming prevents two source numbers (`12 ... 12`) from being closed by a
/// single spelled-out word (`двенадцать`).
fn spelled_in_russian_consume(norm_num: &str, pool: &mut [Option<String>]) -> bool {
    for (key, stems) in NUMBER_WORDS {
        if *key != norm_num {
            continue;
        }
        for slot in pool.iter_mut() {
            let Some(token) = slot.as_deref() else {
                continue;
            };
            if stems.iter().any(|stem| token_matches_stem(token, stem)) {
                *slot = None;
                return true;
            }
        }
        return false;
    }
    false
}

/// Returns numbers present in EN source that could not be matched in RU target
/// (neither numerically, nor as equivalent 24h time, nor spelled out in words).
pub fn missing_numbers(src: &str, tgt: &str) -> Vec<String> {
    let src_times = extract_times(src);
    let tgt_times = extract_times(tgt);

    let mut time_spans = Vec::new();
    for m in TIME_RE.find_iter(src) {
        time_spans.push((m.start(), m.end()));
    }

    let mut tgt_counts: HashMap<String, usize> = HashMap::new();
    for cap in NUMBER_RE.captures_iter(tgt) {
        let Some(m) = cap.name("num") else { continue };
        let full = cap.get(0).expect("group 0");
        let key = number_key(tgt, m.as_str(), cap.name("suf").map(|s| s.as_str()), full.start());
        *tgt_counts.entry(key).or_insert(0) += 1;
    }

    let tgt_lower = tgt.to_lowercase();
    // Reserve the whole expression: «полторы сотни» cannot also satisfy a second 100.
    let remaining = RU_ONE_AND_HALF.replace_all(&tgt_lower, |c: &regex::Captures<'_>| {
        let key = match c[1].chars().next() {
            Some('д') => "15",
            Some('с') => "150",
            _ => "1500",
        };
        *tgt_counts.entry(key.to_owned()).or_default() += 1;
        " "
    });
    let mut ru_word_pool: Vec<Option<String>> = RU_WORD_RE
        .find_iter(&remaining)
        .map(|m| Some(normalize_yo_lower(m.as_str())))
        .collect();
    let mut missing = Vec::new();

    let mut tgt_time_used = vec![false; tgt_times.len()];
    for src_time in &src_times {
        let mut matched = false;
        for (idx, tgt_time) in tgt_times.iter().enumerate() {
            if !tgt_time_used[idx] && time_matches(src_time, tgt_time) {
                tgt_time_used[idx] = true;
                matched = true;
                break;
            }
        }
        if !matched && colloquial_time_matches(src_time, tgt) {
            matched = true;
        }
        if !matched {
            missing.push(format!("{}:{:02}", src_time.h, src_time.m));
        }
    }

    for cap in NUMBER_RE.captures_iter(src) {
        let Some(m) = cap.name("num") else { continue };
        let full = cap.get(0).expect("group 0");
        if time_spans
            .iter()
            .any(|(s, e)| m.start() >= *s && m.end() <= *e)
        {
            continue;
        }
        if is_embedded_in_latin_term(src, full.start(), full.end()) {
            continue;
        }
        let norm = number_key(
            src,
            m.as_str(),
            cap.name("suf").map(|s| s.as_str()),
            full.start(),
        );
        if let Some(cnt) = tgt_counts.get_mut(&norm)
            && *cnt > 0
        {
            *cnt -= 1;
            continue;
        }
        if spelled_in_russian_consume(&norm, &mut ru_word_pool) {
            continue;
        }
        if !missing.contains(&norm) {
            missing.push(norm);
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit11_time_marker_and_colloquial_contract() {
        assert_eq!(
            missing_numbers("At 5:39 P.M. she left.", "В 5:39 утра она ушла."),
            vec!["17:39"]
        );
        assert!(missing_numbers("At 5:39 P.M. she left.", "В 17:39 она ушла.").is_empty());
        assert!(
            missing_numbers(
                "At 5:39 P.M. she left.",
                "Около полшестого вечера она ушла."
            )
            .is_empty()
        );
        assert!(
            missing_numbers(
                "At 5:39 P.M. she left.",
                "Около без двадцати шести вечера она ушла."
            )
            .is_empty()
        );
    }

    #[test]
    fn f41_spelled_in_russian_uses_word_boundaries() {
        assert_eq!(
            missing_numbers("Over 100 people.", "За столом люди."),
            vec!["100"]
        );
        assert_eq!(
            missing_numbers("There were 2 men.", "Двадцать мужчин пришли."),
            vec!["2"]
        );
        assert!(missing_numbers("There were 2 men.", "Два мужчины пришли.").is_empty());
    }

    #[test]
    fn scaled_numerals_are_consumed_once() {
        assert!(missing_numbers("150 people", "Полторы сотни человек").is_empty());
        assert!(missing_numbers("1500", "к полутора тысячам").is_empty());
        assert!(missing_numbers("15", "полтора десятка").is_empty());
        assert_eq!(missing_numbers("150 and 150", "полторы сотни"), ["150"]);
        assert_eq!(missing_numbers("100 and 150", "полторы сотни"), ["100"]);
        for text in ["полторы тысячи", "полторы. Сотни", "полторы минуты"]
        {
            assert_eq!(missing_numbers("150", text), ["150"]);
        }
        assert_eq!(missing_numbers("-150", "полторы сотни"), ["-150"]);
    }

    #[test]
    fn t_b05_sign_scale_and_consumed_numeral_words() {
        // Sign: `-20` must not be closed by `20`; `−20` (U+2212) is a sign too.
        assert_eq!(missing_numbers("It was -20 degrees.", "Было 20 градусов."), vec!["-20"]);
        assert!(missing_numbers("It was -20 degrees.", "Было -20 градусов.").is_empty());
        assert!(missing_numbers("It was −20 °C.", "Было −20 °C.").is_empty());
        assert!(missing_numbers("It was −20 °C.", "Было -20 °C.").is_empty());
        assert_eq!(missing_numbers("It was −20 °C.", "Было 20 °C."), vec!["-20"]);

        // Scale: `50K` matches `50 000`, never bare `50`.
        assert_eq!(missing_numbers("We had 50K units.", "У нас было 50 единиц."), vec!["50000"]);
        assert!(missing_numbers("We had 50K units.", "У нас было 50 000 единиц.").is_empty());
        assert_eq!(missing_numbers("We had 50K units.", "У нас было 50 000 единиц."), Vec::<String>::new());
        assert_eq!(missing_numbers("We had 50 units.", "У нас было 50K единиц."), vec!["50"]);

        // Spelled-out numerals are consumed: two `12` need two words.
        assert_eq!(
            missing_numbers("There were 12 and 12.", "Было двенадцать."),
            vec!["12"]
        );
        assert!(
            missing_numbers("There were 12 and 12.", "Было двенадцать и двенадцать.").is_empty()
        );

        // Times are consumed too: two `7:15` need two mentions.
        assert_eq!(
            missing_numbers("At 7:15 and 7:15.", "В 7:15."),
            vec!["7:15"]
        );
        assert!(missing_numbers("At 7:15 and 7:15.", "В 7:15 и 7:15.").is_empty());

        // Control: 42 → 43 is still flagged; zero spelled out is accepted.
        assert_eq!(missing_numbers("There were 42.", "Было 43."), vec!["42"]);
        assert!(missing_numbers("There were 0.", "Было ноль.").is_empty());
    }
}
