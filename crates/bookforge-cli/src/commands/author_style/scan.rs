use anyhow::Result;
use bookforge_core::{
    BookGenre, StyleSheet,
    ir::{BlockKind, Book},
    style::PovRule,
};
use bookforge_epub::reader::{SectionRole, classify_section_role};
use bookforge_ru_qa::MorphEngine;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
struct Counts {
    sentences: usize,
    words: usize,
    squared: f64,
    short: usize,
    long: usize,
    first: usize,
    english: usize,
    quoted: usize,
    themself: usize,
}

impl Counts {
    fn observe(&mut self, words: &[&str], quoted: bool) {
        let n = words.len();
        self.sentences += 1;
        self.words += n;
        self.squared += (n as f64).powi(2);
        self.short += usize::from(n <= 5);
        self.long += usize::from(n >= 25);
        if quoted {
            self.quoted += n;
        }
        for word in words {
            self.first +=
                usize::from(!quoted && matches!(*word, "i" | "my" | "me" | "mine" | "myself"));
            self.english += usize::from(matches!(
                *word,
                "the"
                    | "and"
                    | "of"
                    | "was"
                    | "that"
                    | "they"
                    | "his"
                    | "her"
                    | "she"
                    | "he"
                    | "with"
                    | "for"
                    | "you"
                    | "my"
                    | "from"
                    | "to"
                    | "this"
                    | "would"
                    | "it"
                    | "their"
            ));
            self.themself += usize::from(*word == "themself");
        }
    }

    fn length(&self) -> f64 {
        self.words as f64 / self.sentences.max(1) as f64
    }

    fn first_rate(&self) -> f64 {
        self.first as f64 / (self.words - self.quoted).max(1) as f64
    }

    fn cue(&self, whole: &Self) -> Option<&'static str> {
        if self.words < 400 || self.sentences < 20 {
            return None;
        }
        let enough = self.words - self.quoted >= 300;
        if enough && self.first_rate() >= 0.035 && self.first_rate() > whole.first_rate() + 0.025 {
            Some("Здесь заметнее первое лицо. Сохрани переход к личной речи")
        } else if enough && whole.first_rate() >= 0.030 && self.first_rate() < 0.005 {
            Some("Проверь смену перспективы по текущей сцене")
        } else if self.length() > 1.55 * whole.length() && self.long * 100 > 15 * self.sentences {
            Some("Сохрани протяжённые фразы и внутренние паузы")
        } else if self.length() < 0.65 * whole.length() && self.short * 100 > 38 * self.sentences {
            Some("Выдержи рубленый ритм коротких фраз")
        } else {
            None
        }
    }

    fn guidance(&self, nonfiction: bool) -> String {
        let length = self.length();
        let cv = (self.squared / self.sentences as f64 - length * length)
            .max(0.0)
            .sqrt()
            / length;
        let view = if nonfiction {
            "Различай авторский вывод, пример и цитату."
        } else if self.themself >= 3 {
            "Для they проверяй число и избегай догадок о поле персонажа."
        } else if self.first_rate() >= 0.025 {
            "Сохрани личную перспективу там, где звучит «я»."
        } else if self.quoted * 4 >= self.words {
            "Сохрани разницу между интонацией реплик и голосом рассказчика."
        } else {
            "Сохрани дистанцию рассказчика."
        };
        // Rounded author-style-v1 fiction cutoffs (median + scaled MAD).
        let rhythm = if cv > 0.82 {
            "Береги контраст обрывков речи и длинных периодов."
        } else if self.short * 100 >= 34 * self.sentences {
            "Не склеивай краткие фразы."
        } else if length > 12.9 {
            "Не дроби длинную фразу механически. Сохрани смысловые связи."
        } else {
            "Передай смену темпа и паузы в сцене."
        };
        format!("{view} {rhythm}")
    }
}

#[derive(Default)]
struct Openings {
    previous: Vec<String>,
    streak: [usize; 4],
    protected: BTreeSet<String>,
}

impl Openings {
    fn observe(&mut self, words: &[&str]) {
        if self.protected.len() >= 24 {
            return;
        }
        let shared = words
            .iter()
            .zip(&self.previous)
            .take_while(|(a, b)| **a == b.as_str())
            .count();
        let mut selected = None;
        for n in 3..=6 {
            self.streak[n - 3] = if shared >= n {
                self.streak[n - 3] + 1
            } else {
                1
            };
            if self.streak[n - 3] < 3 && !(shared >= n && n >= 5) {
                continue;
            }
            if words[..n].iter().all(|w| w.len() <= 24)
                && words[..n].iter().filter(|w| w.len() > 1).count() >= 2
            {
                selected = Some(format!("en:{}", words[..n].join(" ")));
            }
        }
        if let Some(key) = selected {
            self.protected.insert(key);
        }
        self.previous = words.iter().take(6).map(|w| (*w).to_owned()).collect();
    }
}

pub(super) fn profile(
    book: &Book,
    genre: Option<BookGenre>,
    detect_english: bool,
) -> Result<Option<(StyleSheet, usize)>> {
    let morph = MorphEngine::bundled().map_err(anyhow::Error::msg)?;
    let sections: HashMap<_, _> = book
        .sections
        .iter()
        .filter(|s| classify_section_role(&s.href, None, s.title.as_deref()) == SectionRole::Body)
        .map(|s| (&s.id, s.href.as_str()))
        .collect();
    let mut counts = BTreeMap::<&str, Counts>::new();
    let mut whole = Counts::default();
    let mut openings = Openings::default();
    let mut last = None;
    for block in &book.blocks {
        if !matches!(block.kind, BlockKind::Paragraph | BlockKind::Quote) {
            continue;
        }
        let Some(&href) = sections.get(&block.section_id) else {
            continue;
        };
        if last != Some(href) {
            openings.previous.clear();
            last = Some(href);
        }
        let local = counts.entry(href).or_default();
        let text = block
            .text_runs
            .iter()
            .map(|t| t.text.as_str())
            .collect::<String>();
        let quoted =
            block.kind == BlockKind::Quote || text.trim_start().starts_with(['“', '‘', '"', '—']);
        for sentence in morph.split_sentences_en(&text) {
            let lower = sentence.to_ascii_lowercase();
            let words: Vec<_> = lower
                .split(|c: char| !c.is_ascii_lowercase())
                .filter(|w| !w.is_empty())
                .collect();
            if words.is_empty() {
                continue;
            }
            local.observe(&words, quoted);
            whole.observe(&words, quoted);
            openings.observe(&words);
        }
    }
    if whole.words < 200
        || whole.sentences < 10
        || (detect_english && whole.english * 100 < whole.words * 6)
    {
        return Ok(None);
    }
    let mut sheet = super::super::style::parse_style_toml(
        "[meta]\nschema_version=1\ntarget_language='ru'\n[meta.scope]\nkind='book'\nid='local-author-style'",
    )?;
    sheet.free_text_instructions =
        Some(whole.guidance(genre.is_some_and(BookGenre::is_nonfiction)));
    sheet.echo_exceptions = openings.protected.into_iter().collect();
    let mut grouped = BTreeMap::<&str, Vec<&str>>::new();
    let mut budget = 640usize;
    for (href, stats) in counts {
        if href.is_empty()
            || href.len() > budget.min(120)
            || !href
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
        {
            continue;
        }
        if let Some(cue) = stats.cue(&whole) {
            grouped.entry(cue).or_default().push(href);
            budget -= href.len();
        }
    }
    sheet.pov_map = grouped
        .into_iter()
        .map(|(cue, patterns)| PovRule {
            chapter_pattern: patterns.join("|"),
            rhythm_target: Some(cue.to_string()),
            ..Default::default()
        })
        .collect();
    Ok(Some((sheet, whole.sentences)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refrain_needs_support_and_resets() {
        let mut s = Openings::default();
        for end in ["cold", "bright"] {
            s.observe(&["i", "remember", "the", end]);
        }
        assert!(s.protected.is_empty());
        s.observe(&["i", "remember", "the", "rain"]);
        assert!(s.protected.contains("en:i remember the"));
        s.observe(&["go"]);
        s.observe(&["back"]);
        assert_eq!(s.protected.len(), 1);
    }

    #[test]
    fn quotes_do_not_determine_narrator_and_prompts_have_no_quotas() {
        let mut c = Counts::default();
        c.observe(&["i", "remember", "my", "room"], true);
        assert_eq!(c.first_rate(), 0.0);
        c.observe(&["i", "am", "alone"], false);
        assert!(c.guidance(false).contains("личную"));
        assert!(!c.guidance(false).contains(char::is_numeric));
    }
}
