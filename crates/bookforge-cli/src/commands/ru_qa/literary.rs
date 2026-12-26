use super::{BibleContext, ReviewBlock, ReviewFinding, SectionRole};
use bookforge_llm::{EditorialPatch, JudgeVerdict};
use bookforge_ru_qa::MorphEngine;
use bookforge_ru_qa::literary::{
    events, motifs,
    speakers::{self, Attribution, Turn},
    utility::{EditRisk, edit_violation},
};

pub(super) fn analyze(
    blocks: &[ReviewBlock],
    bible: &BibleContext,
    morph: &MorphEngine,
) -> Vec<Attribution> {
    let style = bible.style_sheet.as_ref();
    let turns: Vec<_> = blocks
        .iter()
        .map(|b| {
            let prose = b.section_role == SectionRole::Body
                && !matches!(b.kind.as_str(), "heading" | "code" | "page_furniture");
            Turn {
                section: &b.section_label,
                source: if prose { &b.source } else { "" },
                target: if prose { &b.target } else { "" },
                narrator: style
                    .and_then(|s| {
                        bookforge_core::style::effective_narrator_gender(s, &b.section_label)
                    })
                    .or(bible.narrator_gender.as_deref()),
            }
        })
        .collect();
    let mut notes = speakers::attribute(&turns, &bible.name_pairs, &bible.characters, morph);
    if let Some(sheet) = style {
        for (index, finding) in motifs::trace(&turns, sheet, morph) {
            notes[index].findings.push(finding);
        }
    }
    if !bible.name_pairs.is_empty() {
        for (turn, note) in turns.iter().zip(&mut notes) {
            if turn.source.chars().next().is_some_and(char::is_uppercase) {
                note.findings.extend(
                    events::compare(turn.source, turn.target, &bible.name_pairs, morph)
                        .into_iter()
                        .filter(|f| f.code == "EVENT-ROLES"),
                );
            }
        }
    }
    notes
}

pub(super) fn review_reason(
    draft: &str,
    patch: &EditorialPatch,
    verdict: &JudgeVerdict,
    floor: f64,
) -> Option<&'static str> {
    if !verdict.approved || verdict.confidence < floor {
        return None;
    }
    if !EditRisk::from_category(&patch.category).permits(verdict.confidence, floor) {
        return Some("insufficient confidence for this kind of edit");
    }
    if patch.bad_ru.trim().is_empty()
        || patch.fixed_ru.trim().is_empty()
        || draft.matches(&patch.bad_ru).count() != 1
    {
        return Some("empty or ambiguous fragment");
    }
    edit_violation(draft, &draft.replacen(&patch.bad_ru, &patch.fixed_ru, 1))
}

pub(super) fn held(block: &ReviewBlock, reason: &str) -> ReviewFinding {
    ReviewFinding {
        segment_id: block.segment_id.clone(),
        block_id: block.block_id.clone(),
        kind: "patch_held".into(),
        severity: "medium".into(),
        message: format!("Правка оставлена на проверку: {reason}"),
        snippet: String::new(),
        suggested_translation: None,
        reviewer_model: "bookforge-ru-qa".into(),
    }
}
