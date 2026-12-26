//! STYLE-08: pre-translation pilot calibration (`pilot_calibrate`).
//!
//! Translates 2-3 saturated opening paragraphs (one per POV in `pov_map`)
//! with the draft provider, edits them once with the premium editor
//! (Helium), and renders compact `EN → Было → Стало` voice anchors that are
//! appended once to the static system block for every remaining segment.

use bookforge_core::segment::Segment;
use bookforge_core::style::{StyleSheet, active_pov_for_chapter};

use crate::provider::{
    AttemptPhase, CompletionRequest, LlmError, LlmProvider, RequestMetadata, ResponseFormat,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PilotSource {
    pub label: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceAnchor {
    pub label: String,
    pub source: String,
    pub draft: String,
    pub edited: String,
}

/// Pick 2-3 saturated starting paragraphs: one per POV from `pov_map`
/// (first matching segment for each pattern), falling back to the opening
/// substantive paragraphs when no POV map exists.
pub fn select_pilot_sources(segments: &[Segment], sheet: Option<&StyleSheet>) -> Vec<PilotSource> {
    let mut out: Vec<PilotSource> = Vec::new();
    if let Some(sheet) = sheet {
        let mut patterns: Vec<(String, String)> = Vec::new();
        for rule in &sheet.pov_map {
            if rule.chapter_pattern.trim().is_empty() {
                continue;
            }
            if patterns
                .iter()
                .any(|(pattern, _)| pattern == &rule.chapter_pattern)
            {
                continue;
            }
            let label = rule
                .narrator
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|narrator| format!("{}: {narrator}", rule.chapter_pattern))
                .unwrap_or_else(|| rule.chapter_pattern.clone());
            patterns.push((rule.chapter_pattern.clone(), label));
        }
        for (pattern, label) in patterns.into_iter().take(3) {
            let matching = segments.iter().find(|segment| {
                segment
                    .metadata
                    .section_title
                    .as_deref()
                    .and_then(|title| active_pov_for_chapter(sheet, title))
                    .is_some_and(|rule| rule.chapter_pattern == pattern)
            });
            if let Some(segment) = matching
                && let Some(paragraph) = best_paragraph(segment)
            {
                push_unique_source(&mut out, label, paragraph);
            }
        }
    }
    if out.len() < 2 {
        for segment in segments {
            if out.len() >= 3 {
                break;
            }
            let Some(paragraph) = best_paragraph(segment) else {
                continue;
            };
            let label = segment
                .metadata
                .section_title
                .clone()
                .unwrap_or_else(|| "opening".to_string());
            push_unique_source(&mut out, label, paragraph);
        }
    }
    out.truncate(3);
    out
}

fn push_unique_source(out: &mut Vec<PilotSource>, label: String, source: String) {
    if source.trim().is_empty() || out.iter().any(|existing| existing.source == source) {
        return;
    }
    out.push(PilotSource { label, source });
}

fn best_paragraph(segment: &Segment) -> Option<String> {
    let mut fallback: Option<String> = None;
    for block in &segment.source.blocks {
        if !matches!(block.kind.as_str(), "paragraph" | "quote") {
            continue;
        }
        let text = block.text.trim();
        if text.is_empty() {
            continue;
        }
        let words = text.split_whitespace().count();
        if words >= 25 {
            return Some(text.to_string());
        }
        if fallback
            .as_ref()
            .is_none_or(|current| words > current.split_whitespace().count())
        {
            fallback = Some(text.to_string());
        }
    }
    fallback
}

fn pilot_draft_system() -> String {
    "You are a professional literary translator. Translate each English paragraph into fluent Russian. Return strict JSON only: {\"items\":[{\"id\":\"p0\",\"translation\":\"...\"}]}. Keep every fact and paragraph clean; no commentary.".to_string()
}

fn pilot_edit_system() -> String {
    "Ты главный литературный редактор русского перевода. Отредактируй черновики: живой русский синтаксис, без калек и канцелярита, идиомы — живыми русскими образами, сохраняя факты и голос книги. Return strict JSON only: {\"items\":[{\"id\":\"p0\",\"translation\":\"...\"}]}.".to_string()
}

fn build_items_json(sources: &[PilotSource], drafts: Option<&[String]>) -> String {
    let items: Vec<serde_json::Value> = sources
        .iter()
        .enumerate()
        .map(|(idx, source)| match drafts.and_then(|d| d.get(idx)) {
            Some(draft) => serde_json::json!({
                "id": format!("p{idx}"),
                "en": source.source,
                "draft": draft,
            }),
            None => serde_json::json!({
                "id": format!("p{idx}"),
                "en": source.source,
            }),
        })
        .collect();
    serde_json::to_string(&serde_json::json!({ "items": items }))
        .unwrap_or_else(|_| "{}".to_string())
}

fn parse_pilot_translations(content: &str, expected: usize) -> Result<Vec<String>, LlmError> {
    let trimmed = content
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let start = trimmed.find('{').unwrap_or(0);
    let end = trimmed.rfind('}').map(|i| i + 1).unwrap_or(trimmed.len());
    let value: serde_json::Value = serde_json::from_str(&trimmed[start..end])
        .map_err(|e| LlmError::InvalidResponse(format!("pilot JSON parse failed: {e}")))?;
    let items = value
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| LlmError::InvalidResponse("pilot response missing `items` array".into()))?;
    let mut by_id: Vec<(String, String)> = Vec::new();
    for item in items {
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let text = item
            .get("translation")
            .or_else(|| item.get("text"))
            .or_else(|| item.get("ru"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !text.is_empty() {
            by_id.push((id, text));
        }
    }
    if by_id.len() < expected {
        return Err(LlmError::InvalidResponse(format!(
            "pilot expected {expected} translations, got {}",
            by_id.len()
        )));
    }
    let mut out = Vec::with_capacity(expected);
    for idx in 0..expected {
        let wanted = format!("p{idx}");
        if let Some((_, text)) = by_id.iter().find(|(id, _)| id == &wanted) {
            out.push(text.clone());
        } else if let Some((_, text)) = by_id.get(idx) {
            out.push(text.clone());
        }
    }
    Ok(out)
}

fn request_metadata(template: &str) -> RequestMetadata {
    RequestMetadata {
        prompt_template: Some(template.to_string()),
        phase: Some(AttemptPhase::Primary),
        segment_id: Some("pilot".to_string()),
        batch_id: Some("pilot".to_string()),
        ..RequestMetadata::default()
    }
}

/// Run the STYLE-08 calibration: one draft pass + one premium edit pass.
pub async fn pilot_calibrate<P: LlmProvider, E: LlmProvider>(
    draft_provider: &P,
    editor_provider: &E,
    sources: &[PilotSource],
    style_context: &str,
) -> Result<Vec<VoiceAnchor>, LlmError> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let style_block = if style_context.trim().is_empty() {
        String::new()
    } else {
        format!("\nBook style context:\n{}\n", style_context.trim())
    };
    let draft_user = format!(
        "{style_block}Translate these paragraphs to Russian.\nInput:\n{}",
        build_items_json(sources, None)
    );
    let draft_response = draft_provider
        .complete(CompletionRequest {
            system: pilot_draft_system(),
            user: draft_user,
            response_format: ResponseFormat::Json,
            temperature: 0.2,
            max_output_tokens: Some(4096),
            metadata: request_metadata("pilot_draft"),
        })
        .await?;
    let drafts = parse_pilot_translations(&draft_response.content, sources.len())?;

    let edit_user = format!(
        "{style_block}Отредактируй черновики и верни эталонный русский вариант.\nInput:\n{}",
        build_items_json(sources, Some(&drafts))
    );
    let edit_response = editor_provider
        .complete(CompletionRequest {
            system: pilot_edit_system(),
            user: edit_user,
            response_format: ResponseFormat::Json,
            temperature: 0.1,
            max_output_tokens: Some(4096),
            metadata: request_metadata("pilot_edit"),
        })
        .await?;
    let edited = parse_pilot_translations(&edit_response.content, sources.len())?;

    let anchors = sources
        .iter()
        .zip(drafts)
        .zip(edited)
        .map(|((source, draft), edited)| VoiceAnchor {
            label: source.label.clone(),
            source: source.source.clone(),
            draft,
            edited,
        })
        .collect();
    Ok(anchors)
}

fn compact_field(value: &str, max_chars: usize) -> String {
    let single_line: String = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= max_chars {
        return single_line;
    }
    let mut truncated: String = single_line.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

/// Compact `EN → Было → Стало` block appended to the static system style
/// block exactly once (preserves prompt caching for every batch).
pub fn build_voice_anchors_block(anchors: &[VoiceAnchor], max_chars: usize) -> String {
    if anchors.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "=== VOICE ANCHORS (эталонный голос книги: EN → Было → Стало; держи тот же ритм, регистр и синтаксис) ===\n",
    );
    for anchor in anchors {
        let line = format!(
            "[POV: {}]\nEN: {}\nБыло: {}\nСтало: {}\n\n",
            anchor.label,
            compact_field(&anchor.source, 360),
            compact_field(&anchor.draft, 360),
            compact_field(&anchor.edited, 360),
        );
        if out.len() + line.len() > max_chars {
            break;
        }
        out.push_str(&line);
    }
    out.trim_end().to_string()
}

/// Append the anchors block to the rendered style block exactly once.
pub fn append_voice_anchors(rendered_block: &mut String, anchors_block: &str) -> bool {
    let trimmed = anchors_block.trim();
    if trimmed.is_empty() || rendered_block.contains(trimmed) {
        return false;
    }
    if !rendered_block.is_empty() {
        rendered_block.push('\n');
    }
    rendered_block.push_str(trimmed);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{CompletionResponse, ProviderCapabilities};

    struct ScriptedProvider {
        responses: std::sync::Mutex<Vec<String>>,
    }

    impl LlmProvider for ScriptedProvider {
        async fn complete(
            &self,
            _request: CompletionRequest,
        ) -> std::result::Result<CompletionResponse, LlmError> {
            let content = self.responses.lock().expect("lock").remove(0);
            Ok(CompletionResponse {
                content,
                input_tokens: None,
                input_cached_tokens: None,
                output_tokens: None,
                finish_reason: crate::provider::FinishReason::Stop,
                provider_latency_ms: 0,
                raw: serde_json::Value::Null,
            })
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                supports_json_response_format: true,
                supports_usage_tokens: false,
            }
        }
    }

    #[test]
    fn anchors_render_compact_three_line_pairs() {
        let anchors = vec![VoiceAnchor {
            label: "LIGHT: Джуна".to_string(),
            source: "The ridge hummed like a wire under wind.".to_string(),
            draft: "Хребет гудел, как провод под ветром.".to_string(),
            edited: "Хребет звенел, как провод на ветру.".to_string(),
        }];
        let block = build_voice_anchors_block(&anchors, 4_000);
        assert!(block.contains("VOICE ANCHORS"));
        assert!(block.contains("EN: "));
        assert!(block.contains("Было: "));
        assert!(block.contains("Стало: "));
        let mut style = "=== Active style guide ===\nGenre: sci_fi.".to_string();
        assert!(append_voice_anchors(&mut style, &block));
        assert!(!append_voice_anchors(&mut style, &block));
    }

    #[tokio::test]
    async fn pilot_calibrate_runs_two_calls_and_builds_anchors() {
        let draft = ScriptedProvider {
            responses: std::sync::Mutex::new(vec![
                r#"{"items":[{"id":"p0","translation":"Хребет гудел."}]}"#.to_string(),
            ]),
        };
        let editor = ScriptedProvider {
            responses: std::sync::Mutex::new(vec![
                r#"{"items":[{"id":"p0","translation":"Хребет звенел."}]}"#.to_string(),
            ]),
        };
        let sources = vec![PilotSource {
            label: "LIGHT".to_string(),
            source: "The ridge hummed.".to_string(),
        }];
        let anchors = pilot_calibrate(&draft, &editor, &sources, "")
            .await
            .expect("pilot");
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].draft, "Хребет гудел.");
        assert_eq!(anchors[0].edited, "Хребет звенел.");
    }
}
