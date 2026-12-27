use super::{BibleContext, ReviewBlock, ReviewFinding, SectionRole};
use bookforge_llm::{EditorialPatch, JudgeVerdict};
use bookforge_ru_qa::MorphEngine;
use bookforge_ru_qa::literary::{
    adaptive::{self, Window},
    events,
    guard::Guard,
    motifs,
    speakers::{self, Attribution, Turn},
    utility::{EditRisk, edit_violation},
};

pub(super) fn analyze(
    blocks: &[ReviewBlock],
    bible: &BibleContext,
    morph: &MorphEngine,
    nonfiction: bool,
) -> (Vec<Attribution>, Vec<Window>) {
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
    let windows = adaptive::analyze(&turns, &notes, nonfiction, morph);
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
    (notes, windows)
}

pub(super) fn local_findings(blocks: &[ReviewBlock], windows: &[Window]) -> Vec<ReviewFinding> {
    let mut out = Vec::new();
    for window in windows {
        let block = &blocks[window.first];
        for &code in &window.flags {
            if matches!(code, "STYLE-TRANSFER" | "SEMANTIC-STYLE") {
                let message = if code == "SEMANTIC-STYLE" {
                    let Some(reason) = window.bilingual.review else {
                        continue;
                    };
                    format!(
                        "Блоки {}–{}. {reason} Сигнал по лексике, требуется сверка с оригиналом.",
                        window.first + 1,
                        window.last + 1
                    )
                } else {
                    let Some(t) = &window.transfer else { continue };
                    format!(
                        "Блоки {}–{}. Проверьте ритм и границы фраз. Длина и разброс в переводе {:.1} и {:.2}, прогноз по эталонам {:.1} и {:.2}. Авторская вариация допустима.",
                        window.first + 1,
                        window.last + 1,
                        window.ru_mean,
                        window.ru_spread,
                        t.expected_mean,
                        t.expected_spread
                    )
                };
                out.push(ReviewFinding {
                    segment_id: block.segment_id.clone(),
                    block_id: block.block_id.clone(),
                    kind: code.into(),
                    severity: "low".into(),
                    message,
                    snippet: block.target.chars().take(100).collect(),
                    suggested_translation: None,
                    reviewer_model: "bookforge-ru-qa/literary-local".into(),
                });
                continue;
            }
            let (detail, band) = match code {
                "COHESION-DROP" => (
                    format!(
                        "Проверьте цепочку отсылок. Пересечение имён и существительных {:.3} → {:.3}. Потеря {:.3}",
                        window.en_cohesion.unwrap_or_default(),
                        window.ru_cohesion.unwrap_or_default(),
                        window.en_cohesion.unwrap_or_default()
                            - window.ru_cohesion.unwrap_or_default()
                    ),
                    window.cohesion_loss_range,
                ),
                "RHYTHM-FLAT" => (
                    format!(
                        "Возможно сглаживание ритма. Расстояние распределений {:.2}, потеря контраста {:.2}",
                        window.distance, window.flattening
                    ),
                    window.flattening_range,
                ),
                _ => (
                    format!(
                        "Проверьте смену темпа. Отношение средней длины фразы RU/EN {:.2}",
                        window.ru_mean / window.en_mean
                    ),
                    window.length_ratio,
                ),
            };
            let Some(band) = band else { continue };
            let who = window.speaker.as_deref().unwrap_or(match window.register {
                "dialogue" => "диалог",
                "nonfiction" => "нон-фикшен",
                _ => "повествование",
            });
            let message = format!(
                "{who}, блоки {}–{}. {detail}. Ориентир {:.2}–{:.2} по {} другим фрагментам.",
                window.first + 1,
                window.last + 1,
                band.low,
                band.high,
                band.n
            );
            out.push(ReviewFinding {
                segment_id: block.segment_id.clone(),
                block_id: block.block_id.clone(),
                kind: code.into(),
                severity: "low".into(),
                message,
                snippet: block.target.chars().take(100).collect(),
                suggested_translation: None,
                reviewer_model: "bookforge-ru-qa/literary-local".into(),
            });
        }
    }
    out
}

pub(super) fn epub_windows(
    book: &bookforge_core::ir::Book,
    sources: &[String],
    targets: &[String],
    names: &[(String, String)],
    nonfiction: bool,
    morph: &MorphEngine,
) -> Vec<Window> {
    use bookforge_core::ir::BlockKind;
    if sources.len() != targets.len() || sources.len() != book.blocks.len() {
        return Vec::new();
    }
    let body: std::collections::HashSet<_> = book
        .sections
        .iter()
        .filter(|s| {
            super::classify_section_role(&s.href, None, s.title.as_deref()) == SectionRole::Body
        })
        .map(|s| &s.id)
        .collect();
    let turns: Vec<_> = book
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let prose = body.contains(&b.section_id)
                && matches!(b.kind, BlockKind::Paragraph | BlockKind::Quote);
            Turn {
                section: &b.section_id.0,
                source: if prose { &sources[i] } else { "" },
                target: if prose { &targets[i] } else { "" },
                narrator: None,
            }
        })
        .collect();
    let notes = speakers::attribute(&turns, names, &[], morph);
    adaptive::analyze(&turns, &notes, nonfiction, morph)
}

pub(super) fn review_reason(
    block: &ReviewBlock,
    guard: &Guard<'_>,
    patch: &EditorialPatch,
    verdict: &JudgeVerdict,
    floor: f64,
) -> Option<&'static str> {
    let draft = &block.target;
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
    let candidate = draft.replacen(&patch.bad_ru, &patch.fixed_ru, 1);
    edit_violation(draft, &candidate).or_else(|| guard.regression(&block.source, draft, &candidate))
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
