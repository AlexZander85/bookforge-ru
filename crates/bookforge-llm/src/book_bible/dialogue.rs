use super::{Block, block_plain_text, estimate_tokens};
use crate::scheduler::{BOOK_DATA_BEGIN, BOOK_DATA_END, sanitize_book_data};
use std::collections::BTreeMap;

fn excerpt(text: &str, at: usize) -> String {
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(47)
        .map_or(0, |(i, _)| i);
    let slice: String = text[start..].chars().take(128).collect();
    sanitize_book_data(&slice.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub(super) fn callback_evidence(
    blocks: &[Block],
    budget: usize,
    covered: &mut std::collections::HashSet<String>,
) -> String {
    let start = format!(
        "Recurring dialogue: link wording to its echo in wordplay_and_allusions. Preserve different senses. Quoted data only.\n{BOOK_DATA_BEGIN}\n"
    );
    let end = format!("{BOOK_DATA_END}\n");
    let budget = budget.saturating_sub(estimate_tokens(&start) + estimate_tokens(&end));
    if budget == 0 {
        return String::new();
    }
    let mut questions = BTreeMap::new();
    let mut texts = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.iter().enumerate() {
        let text = bookforge_core::marker::strip_marker_tokens(&block_plain_text(b)).to_lowercase();
        for (index, _) in text.match_indices('?') {
            let prefix = &text[..index];
            let line = prefix
                .rsplit(['‘', '“', '"', '\n', '.', '!', '?'])
                .next()
                .unwrap_or("")
                .trim();
            if (5..=32).contains(&line.len())
                && line.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
            {
                questions
                    .entry(line.to_owned())
                    .or_insert((i, prefix.rfind(line).unwrap_or(index)));
            }
        }
        texts.push(text);
    }
    if questions.is_empty() {
        return String::new();
    }
    let mut occurrences: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for (i, text) in texts.iter().enumerate() {
        let mut offset = 0;
        for word in text.split_inclusive(|c: char| !c.is_alphanumeric() && c != '-') {
            let token = word.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '-');
            if questions.contains_key(token) {
                let hits = occurrences.entry(token).or_default();
                if hits.len() < 13 {
                    hits.push((i, offset));
                }
            }
            offset += word.len();
        }
    }
    let mut out = String::new();
    for (term, hits) in occurrences {
        let (q, pos) = questions[term];
        if hits.len() > 12 {
            continue;
        }
        let Some(&(first, at)) = hits
            .iter()
            .rev()
            .find(|&&(i, _)| i < q && q - i <= 6 && blocks[i].section_id == blocks[q].section_id)
        else {
            continue;
        };
        let later = hits
            .iter()
            .find(|&&(i, _)| i > q && blocks[i].section_id != blocks[q].section_id)
            .map(|&(i, at)| excerpt(&texts[i], at));
        let item = serde_json::json!({"term":term,"first":excerpt(&texts[first],at),"question":excerpt(&texts[q],pos),"later":later});
        let candidate = format!("{out}{item}\n");
        if estimate_tokens(&candidate) <= budget {
            covered.insert(super::evidence_term_key(term));
            out = candidate;
        }
    }
    if out.is_empty() {
        return out;
    }
    format!("{start}{out}{end}")
}
