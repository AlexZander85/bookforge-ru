//! W2-03: deterministic heading translation memory.
//!
//! Short recurring headings/navigation labels (`PART ONE: ABOVE / BELOW`,
//! `Contents`, chapter titles reused in `toc.xhtml` / `contents.xhtml` /
//! `part001..006.xhtml`) are translated once and reused everywhere, so two
//! occurrences always yield identical Russian and duplicate headings cost no
//! second LLM call.

use std::collections::HashMap;

use crate::SegmentTranslation;
use bookforge_core::segment::{BlockTranslation, Segment};

/// Only short headings/navigation labels enter the memory.
pub const MAX_HEADING_TM_CHARS: usize = 80;

/// Normalize a heading for lookup: collapse whitespace, strip surrounding
/// markup-free punctuation, ASCII-casefold. Returns `None` for non-headings
/// or empty text.
pub fn normalize_heading_key(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.chars().count() > MAX_HEADING_TM_CHARS {
        return None;
    }
    Some(collapsed.to_lowercase())
}

/// Synthetic navigation / table-of-contents documents have lower priority
/// than the real spine chapter when the same heading is translated twice.
pub fn is_navigation_href(href: &str) -> bool {
    let file = href
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(href)
        .to_ascii_lowercase();
    let stem = file.split(['.', '#']).next().unwrap_or("");
    matches!(
        stem,
        "toc" | "contents" | "nav" | "table-of-contents" | "table_of_contents" | "navigation"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HeadingEntry {
    target: String,
    priority: u8,
}

/// In-memory normalized-source → target memory for recurring headings.
#[derive(Debug, Clone, Default)]
pub struct HeadingTm {
    entries: HashMap<String, HeadingEntry>,
}

impl HeadingTm {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Record `source -> target`. Higher `priority` (spine = 1, toc/contents/nav
    /// = 0) wins over an existing entry; equal priority keeps the first one so
    /// output is deterministic and document-order stable.
    pub fn record(&mut self, source: &str, target: &str, priority: u8) -> bool {
        let Some(key) = normalize_heading_key(source) else {
            return false;
        };
        let target = target.trim();
        if target.is_empty() || target.eq_ignore_ascii_case(source.trim()) {
            return false;
        }
        match self.entries.get(&key) {
            Some(existing) if existing.priority >= priority => false,
            _ => {
                self.entries.insert(
                    key,
                    HeadingEntry {
                        target: target.to_string(),
                        priority,
                    },
                );
                true
            }
        }
    }

    pub fn get(&self, source: &str) -> Option<&str> {
        let key = normalize_heading_key(source)?;
        self.entries.get(&key).map(|entry| entry.target.as_str())
    }

    /// Rewrite every heading block of a finalized segment translation so all
    /// duplicates share one canonical Russian rendering. Returns `true` when
    /// at least one block was rewritten.
    pub fn apply_to_translation(
        &mut self,
        segment: &Segment,
        translation: &mut SegmentTranslation,
        priority: u8,
    ) -> bool {
        let mut changed = false;
        for block in &segment.source.blocks {
            if !is_heading_block(segment, block) {
                continue;
            }
            let Some(translated) = translation
                .blocks
                .iter_mut()
                .find(|candidate| candidate.block_id == block.block_id)
            else {
                continue;
            };
            let translated_text = translated.text.clone();
            if let Some(canonical) = self.get(&block.text) {
                if canonical != translated_text {
                    translated.text = canonical.to_string();
                    changed = true;
                }
            } else {
                self.record(&block.text, &translated_text, priority);
            }
        }
        changed
    }
}

/// Priority of a segment's section: real spine chapters win over the
/// machine-generated `toc.xhtml` / `contents.xhtml` / nav labels. Synthetic
/// reader sections use `sec_nav_*`, `sec_toc_*` or `sec_metadata_*` ids.
pub fn segment_section_priority(segment: &Segment) -> u8 {
    let id = segment.section_id.0.as_str();
    if id.starts_with("sec_nav_") || id.starts_with("sec_toc_") || id.starts_with("sec_metadata_") {
        0
    } else {
        1
    }
}

/// Final reconciliation pass over all segment translations: collect the
/// canonical heading targets (preferring spine sections over TOC/contents),
/// then rewrite duplicate headings to the same Russian text.
pub fn reconcile_heading_translations(
    segments: &[Segment],
    translations: &mut [SegmentTranslation],
) -> usize {
    let segments_by_id: HashMap<&str, &Segment> = segments
        .iter()
        .map(|segment| (segment.id.0.as_str(), segment))
        .collect();

    // First pass: canonical entries in document order, spine priority.
    let mut tm = HeadingTm::new();
    let mut order: Vec<&Segment> = segments.iter().collect();
    order.sort_by_key(|segment| (segment_section_priority(segment) == 0, segment.ordinal));
    let translations_by_segment: HashMap<&str, &SegmentTranslation> = translations
        .iter()
        .map(|translation| (translation.segment_id.0.as_str(), translation))
        .collect();
    for segment in order {
        let Some(translation) = translations_by_segment.get(segment.id.0.as_str()) else {
            continue;
        };
        let priority = segment_section_priority(segment);
        for block in &segment.source.blocks {
            if !is_heading_block(segment, block) {
                continue;
            }
            if let Some(translated) = translation
                .blocks
                .iter()
                .find(|candidate| candidate.block_id == block.block_id)
            {
                tm.record(&block.text, &translated.text, priority);
            }
        }
    }

    // Second pass: rewrite any duplicate that differs from the canonical.
    let mut rewritten = 0usize;
    for translation in translations.iter_mut() {
        let Some(segment) = segments_by_id.get(translation.segment_id.0.as_str()) else {
            continue;
        };
        for block in &segment.source.blocks {
            if !is_heading_block(segment, block) {
                continue;
            }
            let Some(canonical) = tm.get(&block.text).map(str::to_string) else {
                continue;
            };
            if let Some(translated) = translation
                .blocks
                .iter_mut()
                .find(|candidate| candidate.block_id == block.block_id)
                && translated.text != canonical
            {
                translated.text = canonical;
                rewritten += 1;
            }
        }
    }
    rewritten
}

/// Whether a block participates in heading translation memory: real
/// headings plus navigation labels (nav `li`/`a` and NCX `<text>` blocks are
/// extracted as paragraph/list_item blocks in synthetic `sec_nav_*`,
/// `sec_toc_*` or `sec_metadata_*` sections).
pub fn is_heading_block(segment: &Segment, block: &bookforge_core::segment::SegmentBlock) -> bool {
    block.kind == "heading"
        || (segment_section_priority(segment) == 0
            && matches!(block.kind.as_str(), "paragraph" | "list_item"))
}

/// Whether a batch item is a short heading/navigation label eligible for the
/// heading translation memory. `BlockKind::Heading(_)` maps to the segment
/// label `"heading"`; navigation sections additionally accept their
/// paragraph/list_item link labels.
pub fn is_heading_item(kind: &str, source_text: &str) -> bool {
    kind == "heading" && normalize_heading_key(source_text).is_some()
}

/// Section-aware variant used by the batch dispatcher: navigation labels in
/// `sec_nav_*`/`sec_toc_*`/`sec_metadata_*` sections are eligible too.
pub fn is_heading_item_for_section(kind: &str, source_text: &str, priority: u8) -> bool {
    (kind == "heading" || (priority == 0 && matches!(kind, "paragraph" | "list_item")))
        && normalize_heading_key(source_text).is_some()
}

/// Build a block translation for a skipped duplicate heading.
pub fn cached_heading_block(
    block_id: &bookforge_core::ir::BlockId,
    target: &str,
) -> BlockTranslation {
    BlockTranslation {
        block_id: block_id.clone(),
        text: target.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_rejects_long_or_empty_headings() {
        assert_eq!(
            normalize_heading_key("  PART ONE:  ABOVE / BELOW ").as_deref(),
            Some("part one: above / below")
        );
        assert_eq!(normalize_heading_key("   "), None);
        assert_eq!(normalize_heading_key(&"x".repeat(81)), None);
    }

    #[test]
    fn spine_priority_beats_toc_and_keeps_first_equal() {
        let mut tm = HeadingTm::new();
        assert!(tm.record("PART ONE: ABOVE / BELOW", "ЧАСТЬ ПЕРВАЯ: ВЕРХ / НИЗ", 0));
        // Higher priority (spine) replaces the TOC rendering.
        assert!(tm.record("PART ONE: ABOVE / BELOW", "ЧАСТЬ ПЕРВАЯ: ВЕРХ И НИЗ", 1));
        assert_eq!(
            tm.get("PART ONE: ABOVE / BELOW"),
            Some("ЧАСТЬ ПЕРВАЯ: ВЕРХ И НИЗ")
        );
        // Lower priority cannot overwrite the spine canonical.
        assert!(!tm.record("PART ONE: ABOVE / BELOW", "ЧАСТЬ ПЕРВАЯ: ВЕРХ / НИЗ", 0));
        assert_eq!(
            tm.get("PART ONE: ABOVE / BELOW"),
            Some("ЧАСТЬ ПЕРВАЯ: ВЕРХ И НИЗ")
        );
    }

    #[test]
    fn recognizes_navigation_hrefs() {
        assert!(is_navigation_href("OEBPS/toc.xhtml"));
        assert!(is_navigation_href("Text/contents.xhtml"));
        assert!(is_navigation_href("nav.xhtml"));
        assert!(!is_navigation_href("Text/part001.xhtml"));
        assert!(!is_navigation_href("Text/ch_6_10.xhtml"));
    }

    #[test]
    fn navigation_paragraph_labels_share_heading_memory() {
        use bookforge_core::{
            ir::{BlockId, SectionId},
            segment::{
                SegmentBlock, SegmentConstraints, SegmentContext, SegmentId, SegmentMetadata,
                SegmentSource, SegmentTextRun, SegmentStatus,
            },
        };
        let make = |id: &str, section: &str, ordinal: usize, kind: &str, text: &str| Segment {
            id: SegmentId(id.to_string()),
            section_id: SectionId(section.to_string()),
            ordinal,
            block_ids: vec![BlockId(format!("{id}_b"))],
            source: SegmentSource {
                text: text.to_string(),
                blocks: vec![SegmentBlock {
                    block_id: BlockId(format!("{id}_b")),
                    kind: kind.to_string(),
                    text: text.to_string(),
                    text_runs: vec![SegmentTextRun {
                        id: format!("{id}_r"),
                        text: text.to_string(),
                    }],
                    protected_spans: Vec::new(),
                }],
                token_estimate: 2,
            },
            context: SegmentContext::default(),
            metadata: SegmentMetadata::default(),
            constraints: SegmentConstraints::default(),
            checksum: format!("sum_{id}"),
        };
        let spine = make("spine", "sec_000001", 0, "heading", "Contents");
        let nav = make("nav", "sec_nav_000000", 1, "paragraph", "Contents");
        let ncx = make("ncx", "sec_toc_000000", 2, "paragraph", "Contents");
        let segments = vec![spine.clone(), nav.clone(), ncx.clone()];
        let translation = |segment: &Segment, text: &str| SegmentTranslation {
            segment_id: segment.id.clone(),
            ordinal: segment.ordinal,
            block_ids: segment.block_ids.clone(),
            blocks: vec![BlockTranslation {
                block_id: segment.block_ids[0].clone(),
                text: text.to_string(),
            }],
            checksum: segment.checksum.clone(),
            status: SegmentStatus::Succeeded,
            template: "batch".to_string(),
            error: None,
            input_tokens: None,
            input_cached_tokens: None,
            output_tokens: None,
            tokens_estimated: false,
            findings: Vec::new(),
        };
        let mut translations = vec![
            translation(&spine, "Содержание"),
            translation(&nav, "Оглавление"),
            translation(&ncx, "Содержание NCX"),
        ];
        let rewritten = reconcile_heading_translations(&segments, &mut translations);
        assert_eq!(rewritten, 2);
        for translation in &translations {
            assert_eq!(translation.blocks[0].text, "Содержание");
        }
    }
}
