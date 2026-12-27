//! Repeated nominal lemmas measure topic continuity, not bilingual word identity.
use crate::{MorphEngine, morph_qa::WORD_TOKEN_RE};
use std::collections::BTreeSet;

fn nouns(m: &MorphEngine, sentence: &str, english: bool) -> BTreeSet<String> {
    WORD_TOKEN_RE
        .find_iter(sentence)
        .filter_map(|word| {
            let w = word.as_str().to_lowercase();
            if english {
                let d = m.en_dict();
                let analyses = d.analyze(&w);
                let top = analyses.first()?;
                return matches!(d.ud_tag(top.ud)?.pos(), "NOUN" | "PROPN")
                    .then(|| top.lemma.to_lowercase());
            }
            let d = m.ru_dict();
            let analyses = d.analyze(&w);
            let top = analyses.first()?;
            matches!(d.ud_tag(top.ud)?.pos(), "NOUN" | "PROPN")
                .then(|| top.lemma.to_lowercase().replace('ё', "е"))
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct Links {
    pub pairs: usize,
    pub shared: usize,
    sum: f64,
}

impl Links {
    pub fn mean(&self) -> Option<f64> {
        (self.pairs > 0).then(|| self.sum / self.pairs as f64)
    }

    fn observe(&mut self, left: &BTreeSet<String>, right: &BTreeSet<String>) {
        let both = left.intersection(right).count();
        let either = left.len() + right.len() - both;
        if either > 0 {
            self.pairs += 1;
            self.shared += usize::from(both > 0);
            self.sum += both as f64 / either as f64;
        }
    }

    pub fn add_paragraph(&mut self, sentences: &[String], m: &MorphEngine, english: bool) {
        if sentences.len() < 2 {
            return;
        }
        let mut sets = sentences.iter().map(|s| nouns(m, s, english));
        let Some(mut previous) = sets.next() else {
            return;
        };
        for current in sets {
            self.observe(&previous, &current);
            previous = current;
        }
    }
}

pub fn lost_term(
    source: &str,
    before: &str,
    after: &str,
    terms: &[(String, String)],
    m: &MorphEngine,
) -> bool {
    if terms.is_empty() {
        return false;
    }
    let old = m.check_glossary_compliance(source, before, terms);
    if old.matched == 0 {
        return false;
    }
    let new = m.check_glossary_compliance(source, after, terms);
    new.missing.iter().any(|term| !old.missing.contains(term))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_pairs_abstain_and_boundaries_reset() {
        let mut links = Links::default();
        let set = |s: &str| {
            s.split_whitespace()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        };
        links.observe(&set(""), &set(""));
        assert_eq!(links.mean(), None);
        links.observe(&set("дом снег"), &set("дом"));
        assert_eq!(links.mean(), Some(0.5));
        links.observe(&set("дом"), &set("поле"));
        assert_eq!(
            (links.shared, links.pairs, links.mean()),
            (1, 2, Some(0.25))
        );
        let morph = MorphEngine::bundled().unwrap();
        links.add_paragraph(&["Дом стоял.".into()], &morph, false);
        assert_eq!(links.pairs, 2);
    }
    #[test]
    fn compare_term_identity_even_when_total_matches_stay_identical() {
        let m = MorphEngine::bundled().unwrap();
        let terms = [
            ("book".into(), "книга".into()),
            ("house".into(), "дом".into()),
        ];
        assert!(!lost_term("A book.", "Книга.", "Нет книги.", &terms, &m));
        assert!(lost_term("Book and house.", "Книга.", "Дом.", &terms, &m));
        assert!(!lost_term("The house.", "Книга.", "Текст.", &terms, &m));
    }
}
