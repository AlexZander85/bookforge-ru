use super::{Entry, MorphEngine, Term, Token};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize)]
pub struct Variant {
    pub text: String,
    pub count: usize,
    pub basis: &'static str,
}

pub(super) fn plural_acronym(text: &str) -> Option<&str> {
    let stem = text.strip_suffix('s')?;
    ((2..=6).contains(&stem.len()) && stem.bytes().all(|b| b.is_ascii_uppercase())).then_some(stem)
}

fn abbreviation(t: &Token<'_>) -> bool {
    (2..=4).contains(&t.raw.len()) && t.raw.bytes().all(|c| c.is_ascii_uppercase())
}

fn expansion(s: &str, words: &[Token<'_>], short: &str) -> Option<String> {
    if words
        .iter()
        .any(|t| !t.raw.bytes().all(|c| c.is_ascii_alphabetic()) || t.raw.len() < 2)
    {
        return None;
    }
    if !words
        .windows(2)
        .all(|w| s[w[0].end..w[1].start].chars().all(char::is_whitespace))
    {
        return None;
    }
    let initials = words
        .iter()
        .map(|t| t.raw.as_bytes()[0].to_ascii_uppercase());
    initials.eq(short.bytes()).then(|| {
        words
            .iter()
            .map(|t| t.lower.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    })
}

pub(super) fn definitions(s: &str, ts: &[Token<'_>], out: &mut HashMap<String, HashSet<String>>) {
    for (i, short) in ts.iter().enumerate().filter(|(_, t)| abbreviation(t)) {
        let n = short.raw.len();
        let left = &s[..short.start];
        let right = &s[short.end..];
        let phrase = if i >= n
            && s[ts[i - 1].end..short.start].trim() == "("
            && right.trim_start().starts_with(')')
        {
            expansion(s, &ts[i - n..i], short.raw)
        } else if i + n < ts.len()
            && s[short.end..ts[i + 1].start].trim() == "("
            && s[ts[i + n].end..].trim_start().starts_with(')')
            && !left.ends_with('-')
        {
            expansion(s, &ts[i + 1..=i + n], short.raw)
        } else {
            None
        };
        if let Some(key) = phrase {
            out.entry(short.raw.to_owned()).or_default().insert(key);
        }
    }
}

fn normalized(term: &Term, m: &MorphEngine) -> String {
    if term.kind == "technical" || term.kind == "name" {
        return term.text.clone();
    }
    let lower = term.text.to_ascii_lowercase();
    let Some(head) = term.text.split([' ', '-']).next_back() else {
        return lower;
    };
    if !term.text.contains([' ', '-'])
        || !term
            .text
            .bytes()
            .all(|c| c.is_ascii_alphabetic() || c == b'-' || c == b' ')
    {
        return lower;
    }
    let mut key = lower.replace('-', " ");
    if head.len() < 4 || !head.ends_with('s') || head.starts_with(char::is_uppercase) {
        return key;
    }
    let d = m.en_dict();
    let singular = d.analyze(head).into_iter().find(|a| {
        d.ud_tag(a.ud)
            .is_some_and(|tag| tag.pos() == "NOUN" && tag.feat("Number") == Some("Plur"))
            && a.lemma.len() >= 3
            && a.lemma != head
            && a.lemma.bytes().all(|c| c.is_ascii_lowercase())
    });
    if let Some(a) = singular {
        key.truncate(key.len() - head.len());
        key.push_str(&a.lemma);
    }
    key
}

fn combine(main: &mut Entry, other: Entry, basis: &'static str) {
    let t = &mut main.term;
    let u = other.term;
    t.variants.push(Variant {
        text: u.text,
        count: u.count,
        basis,
    });
    t.first_block = t.first_block.min(u.first_block);
    t.count += u.count;
    t.occurrences.extend(u.occurrences);
    main.neighbors.extend(other.neighbors);
}

pub(super) fn pool(
    entries: HashMap<String, Entry>,
    definitions: HashMap<String, HashSet<String>>,
    m: &MorphEngine,
) -> Vec<Entry> {
    let aliases: HashMap<_, _> = definitions
        .into_iter()
        .filter_map(|(short, long)| {
            if long.len() != 1 {
                return None;
            }
            let name = long.into_iter().next()?;
            let key = normalized(&entries.get(&name)?.term, m);
            Some((short, key))
        })
        .collect();
    let plurals: HashMap<_, _> = entries
        .keys()
        .filter_map(|text| {
            let stem = plural_acronym(text)?;
            entries
                .contains_key(stem)
                .then(|| (text.clone(), stem.to_owned()))
        })
        .collect();
    let mut groups = HashMap::<String, Vec<Entry>>::new();
    for entry in entries.into_values() {
        let base = plurals.get(&entry.term.text).unwrap_or(&entry.term.text);
        let key = aliases
            .get(base)
            .or_else(|| plurals.get(&entry.term.text))
            .cloned()
            .unwrap_or_else(|| normalized(&entry.term, m));
        groups.entry(key).or_default().push(entry);
    }
    let mut result = Vec::with_capacity(groups.len());
    for (_, mut group) in groups {
        group.sort_by_key(|e| {
            (
                aliases.contains_key(&e.term.text) || plurals.contains_key(&e.term.text),
                plurals.contains_key(&e.term.text),
                std::cmp::Reverse(e.term.count),
                e.term.first_block,
                e.term.text.clone(),
            )
        });
        let mut it = group.into_iter();
        let mut main = it.next().expect("nonempty variant group");
        main.term.main_sentences = main.term.sentences;
        for e in it {
            let basis = if plurals.contains_key(&e.term.text) {
                "plural_acronym"
            } else if aliases.contains_key(&e.term.text) {
                "expansion"
            } else if e.term.text.contains('-') || main.term.text.contains('-') {
                "hyphen"
            } else {
                "inflection"
            };
            combine(&mut main, e, basis);
        }
        if !main.term.variants.is_empty() {
            main.term.occurrences.sort_unstable();
            main.term.occurrences.dedup();
            main.term.sentences = main.term.occurrences.len();
        }
        result.push(main);
    }
    result
}

pub(super) fn features(t: &Term, focus: f64, spread: f64, z: f64, n: usize) -> [f64; 18] {
    let chars = t.text.len().max(1) as f64;
    let count = t.count as f64;
    let span = t.occurrences.last().unwrap() - t.occurrences[0];
    [
        count.ln_1p(),
        t.blocks as f64 / count,
        spread,
        focus,
        z,
        t.text.split_whitespace().count() as f64,
        chars,
        t.text.bytes().filter(u8::is_ascii_uppercase).count() as f64 / chars,
        f64::from(t.text.contains('-')),
        f64::from(t.text.bytes().any(|b| b.is_ascii_digit())),
        f64::from(t.kind == "name"),
        f64::from(t.kind == "entity"),
        f64::from(t.kind == "technical"),
        f64::from(t.kind == "possible_coinage"),
        span as f64 / n.max(1) as f64,
        0.,
        t.variants.len() as f64,
        0.,
    ]
}

// Keep modifiers distinct even if the surrounding discourse is nearly identical.
fn siblings(a: &str, b: &str) -> bool {
    let (Some((am, ah)), Some((bm, bh))) = (a.rsplit_once(' '), b.rsplit_once(' ')) else {
        return false;
    };
    ah.eq_ignore_ascii_case(bh) && !am.eq_ignore_ascii_case(bm)
}

type Context<'a> = BTreeMap<&'a str, f64>;

fn vector<'a>(term: &Term, context: &'a [Vec<String>], df: &HashMap<&str, usize>) -> Context<'a> {
    let mut result = Context::new();
    let own: HashSet<_> = std::iter::once(&term.text)
        .chain(term.variants.iter().map(|v| &v.text))
        .flat_map(|v| v.split([' ', '-']))
        .map(str::to_ascii_lowercase)
        .collect();
    for &index in &term.occurrences {
        for word in &context[index] {
            if !own.contains(word) {
                *result.entry(word.as_str()).or_default() += 1.;
            }
        }
    }
    for (w, n) in &mut result {
        *n = n.ln_1p() * ((context.len() + 1) as f64 / (df[w] + 1) as f64).ln();
    }
    let norm = result.values().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 0. {
        for x in result.values_mut() {
            *x /= norm;
        }
    }
    result
}

fn cosine(a: &Context<'_>, b: &Context<'_>) -> f64 {
    let (small, big) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let mut common = 0;
    let mut sum = 0.;
    for (w, x) in small {
        if let Some(y) = big.get(w)
            && *x > 0.
            && *y > 0.
        {
            common += 1;
            sum += x * y;
        }
    }
    if common >= 3 { sum.min(1.) } else { 0. }
}

fn distinct(a: &Term, b: &Term) -> bool {
    if siblings(&a.text, &b.text) {
        return true;
    }
    if a.kind == "technical" || b.kind == "technical" {
        return true;
    }
    if a.kind == "name" && b.kind == "name" {
        return true;
    }
    a.text
        .bytes()
        .filter(u8::is_ascii_digit)
        .ne(b.text.bytes().filter(u8::is_ascii_digit))
}

pub(super) fn cluster(terms: &mut [Term], sentences: &[Vec<String>]) {
    if terms.is_empty() {
        return;
    }
    let mut df = HashMap::new();
    for sentence in sentences {
        for word in sentence.iter().map(String::as_str).collect::<HashSet<_>>() {
            *df.entry(word).or_insert(0) += 1;
        }
    }
    let size = terms.len().min(256);
    let vecs: Vec<_> = terms[..size]
        .iter()
        .map(|t| vector(t, sentences, &df))
        .collect();
    let mut clusters: Vec<Vec<usize>> = Vec::new();
    for i in 0..size {
        let group = clusters.iter_mut().find(|g| {
            g.len() < 6
                && g.iter()
                    .all(|&j| !distinct(&terms[i], &terms[j]) && cosine(&vecs[i], &vecs[j]) >= 0.38)
        });
        if let Some(c) = group {
            c.push(i);
        } else {
            clusters.push(vec![i]);
        }
    }
    for group in clusters {
        for &i in &group {
            terms[i].related = group
                .iter()
                .filter(|&&j| i != j)
                .map(|&j| terms[j].text.clone())
                .collect();
        }
    }
    for i in 0..size {
        let t = &terms[i];
        let parts = t.text.to_ascii_lowercase();
        let nested = terms[..size]
            .iter()
            .filter(|o| {
                o.text.len() > parts.len()
                    && format!(" {} ", o.text.to_ascii_lowercase()).contains(&format!(" {parts} "))
            })
            .map(|o| {
                t.occurrences
                    .iter()
                    .filter(|id| o.occurrences.binary_search(id).is_ok())
                    .count()
            })
            .max()
            .unwrap_or(0);
        terms[i].features[17] = nested as f64 / t.sentences.max(1) as f64;
    }
}
