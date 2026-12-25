//! Number & time preservation checks adapted from `Biga73/translator`
//! (`audit.py`): handles thousands separators (`1:24,000` vs `1:24 000`),
//! decimal commas/dots, `5:39 P.M.` ↔ `17:39`, skips `3D`/`MP3`, and treats
//! spelled-out Russian number words (`#1` → `первой`, `24` → `круглосуточн`)
//! as preserved.

use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

static NUMBER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<num>\d{1,3}(?:[ \u{00a0}\u{202f}\u{2009},]\d{3})+(?:[.,]\d+)?|\d+(?:[.,]\d+)?)(?P<suf>[KMB])?")
        .expect("valid regex")
});
static TIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?P<h>\d{1,2}):(?P<m>\d{2})(?:\s*(?P<ampm>[ap]\.?\s*m\.?|утра|дня|вечера|ночи))?",
    )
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
    ("100", &["hundred", "сто", "сотн", "сотен", "сотни"]),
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
    let next_latin = next.is_some_and(|c| c.is_ascii_alphabetic() && !matches!(c, 'K' | 'M' | 'B'));
    prev_alnum || next_latin
}

fn extract_times(text: &str) -> Vec<(u32, u32)> {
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
        if let Some(ampm) = cap.name("ampm").map(|m| m.as_str().to_lowercase()) {
            let is_pm = ampm.starts_with('p') || ampm.contains("вечера") || ampm.contains("дня");
            let is_am = ampm.starts_with('a') || ampm.contains("утра") || ampm.contains("ночи");
            if is_pm && h < 12 {
                h += 12;
            } else if is_am && h == 12 {
                h = 0;
            }
        }
        out.push((h, m));
    }
    out
}

fn spelled_in_russian(norm_num: &str, ru_lower: &str) -> bool {
    for (key, stems) in NUMBER_WORDS {
        if *key == norm_num {
            return stems.iter().any(|stem| ru_lower.contains(stem));
        }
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
        let key = normalize_number(m.as_str());
        *tgt_counts.entry(key).or_insert(0) += 1;
    }

    let tgt_lower = tgt.to_lowercase();
    let mut missing = Vec::new();

    for (h, m) in &src_times {
        let matched = tgt_times
            .iter()
            .any(|(th, tm)| tm == m && (th == h || (*th + 12) % 24 == *h));
        if !matched {
            missing.push(format!("{h}:{m:02}"));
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
        let norm = normalize_number(m.as_str());
        if let Some(cnt) = tgt_counts.get_mut(&norm)
            && *cnt > 0
        {
            *cnt -= 1;
            continue;
        }
        if spelled_in_russian(&norm, &tgt_lower) {
            continue;
        }
        // Single-digit numbers are frequently rewritten idiomatically in prose.
        if norm.len() == 1 && !m.as_str().contains('.') {
            continue;
        }
        if !missing.contains(&norm) {
            missing.push(norm);
        }
    }
    missing
}
