//! Surgical editorial patch + fail-closed blind judge verification, ported from
//! `d:\translator\new\app\quality\patch_judge.py`.
//!
//! Protects natural Russian prose from full blind rewrites:
//! - Editor proposes minimal verbatim patches (`bad_ru` → `fixed_ru`, `reason`).
//! - Only unique verbatim substrings are eligible.
//! - Each candidate patch is verified independently by a judge against EN source.
//! - Parse errors or malformed payloads fail closed (reject patch, keep intact prose).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorialPatch {
    pub bad_ru: String,
    pub fixed_ru: String,
    pub reason: String,
    #[serde(default)]
    pub src_quote: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default = "default_severity")]
    pub severity: String,
}

fn default_category() -> String {
    "style".to_string()
}

fn default_severity() -> String {
    "MEDIUM".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeVerdict {
    pub approved: bool,
    pub reason: String,
    #[serde(default)]
    pub confidence: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchStatus {
    Applied,
    Rejected,
    SkippedMissing,
    SkippedAmbiguous,
    SkippedNoop,
}

#[derive(Debug, Clone)]
pub struct PatchOutcome {
    pub patch: EditorialPatch,
    pub status: PatchStatus,
    pub verdict: Option<JudgeVerdict>,
}

#[derive(Debug, Clone)]
pub struct PatchApplyResult {
    pub text: String,
    pub applied: usize,
    pub rejected: usize,
    pub skipped: usize,
    pub outcomes: Vec<PatchOutcome>,
}

fn strip_json_object(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return trimmed;
    }
    if let (Some(s), Some(e)) = (trimmed.find('{'), trimmed.rfind('}'))
        && e > s
    {
        return &trimmed[s..=e];
    }
    trimmed
}

pub fn build_propose_patches_prompt(
    src_text: &str,
    draft_ru: &str,
    critic_feedback: &str,
    glossary_block: &str,
    max_patches: usize,
) -> String {
    let cap = max_patches.max(1);
    let mut parts = vec![
        "ROLE: Surgical Russian Literary Editor.".to_string(),
        "TASK: Propose ONLY minimal targeted patches to fix concrete errors in DRAFT_RU against ORIGINAL_EN.".to_string(),
        "RULES:".to_string(),
        format!("- Return at most {cap} patches as STRICT JSON: {{\"patches\": [{{\"src_quote\":\"...\",\"bad_ru\":\"...\",\"fixed_ru\":\"...\",\"reason\":\"...\",\"category\":\"accuracy|terminology|style|grammar|omission\",\"severity\":\"LOW|MEDIUM|HIGH|CRITICAL\"}}]}}."),
        "- Do NOT rewrite paragraphs that are already natural and accurate.".to_string(),
        "- `bad_ru` MUST be an exact, unique verbatim substring copied from DRAFT_RU.".to_string(),
        "- Do NOT alter approved glossary terms.".to_string(),
        "- If no concrete fixes are needed, return {\"patches\": []}.".to_string(),
    ];
    if !glossary_block.trim().is_empty() {
        parts.push(format!("\nGLOSSARY (STRICT):\n{}", glossary_block.trim()));
    }
    if !critic_feedback.trim().is_empty() {
        parts.push(format!("\nCRITIC FEEDBACK:\n{}", critic_feedback.trim()));
    }
    parts.push(format!("\nORIGINAL_EN:\n{}", src_text.trim()));
    parts.push(format!("\nDRAFT_RU:\n{}", draft_ru.trim()));
    parts.push("\nReturn JSON only.".to_string());
    parts.join("\n")
}

pub fn parse_patches(raw: &str, max_patches: usize) -> Vec<EditorialPatch> {
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        patches: Vec<EditorialPatch>,
    }
    let Ok(env) = serde_json::from_str::<Envelope>(strip_json_object(raw)) else {
        return Vec::new();
    };
    env.patches
        .into_iter()
        .filter(|p| {
            !p.bad_ru.trim().is_empty() && p.bad_ru != p.fixed_ru && !p.reason.trim().is_empty()
        })
        .take(max_patches.max(1))
        .collect()
}

/// Sentence boundaries used for the ±1 sentence judge context.
fn sentence_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut iter = text.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        let boundary = matches!(ch, '.' | '!' | '?' | '…');
        if !boundary {
            continue;
        }
        let mut end = idx + ch.len_utf8();
        while let Some(&(next_idx, next_ch)) = iter.peek() {
            if matches!(next_ch, '.' | '!' | '?' | '…') {
                end = next_idx + next_ch.len_utf8();
                iter.next();
            } else {
                break;
            }
        }
        let next_is_space = iter.peek().is_none_or(|(_, c)| c.is_whitespace());
        if next_is_space && end > start {
            ranges.push((start, end));
            start = end;
        }
    }
    if start < text.len() {
        ranges.push((start, text.len()));
    }
    if ranges.is_empty() && !text.is_empty() {
        ranges.push((0, text.len()));
    }
    ranges
}

/// Verbatim ±`radius` sentence window around `needle` inside `draft_ru`.
pub fn patch_context_window(draft_ru: &str, needle: &str, radius: usize) -> String {
    let Some(needle_start) = draft_ru.find(needle) else {
        return draft_ru.trim().to_string();
    };
    let needle_end = needle_start + needle.len();
    let ranges = sentence_ranges(draft_ru);
    if ranges.is_empty() {
        return draft_ru.trim().to_string();
    }
    let first = ranges
        .iter()
        .position(|(_, end)| *end > needle_start)
        .unwrap_or(0);
    let last = ranges
        .iter()
        .rposition(|(start, _)| *start < needle_end)
        .unwrap_or(ranges.len() - 1)
        .max(first);
    let from = first.saturating_sub(radius);
    let to = (last + radius).min(ranges.len() - 1);
    draft_ru[ranges[from].0..ranges[to].1].trim().to_string()
}

pub fn build_judge_patch_prompt(
    src_text: &str,
    patch: &EditorialPatch,
    glossary_block: &str,
) -> String {
    build_judge_patch_prompt_with_context(src_text, None, patch, glossary_block)
}

/// Judge prompt with the ±1 sentence draft context and the compressed style
/// card/glossary carried in `glossary_block`.
pub fn build_judge_patch_prompt_with_context(
    src_text: &str,
    draft_ru: Option<&str>,
    patch: &EditorialPatch,
    glossary_block: &str,
) -> String {
    let mut parts = vec![
        "ROLE: Strict Translation Judge (EN -> RU).".to_string(),
        "TASK: Decide whether replacing BAD_RU with FIXED_RU genuinely improves faithfulness, terminology, or natural Russian WITHOUT distorting meaning, dropping facts, or breaking grammar.".to_string(),
        "Approve ONLY if FIXED_RU is clearly better or fixes a real error. Otherwise reject.".to_string(),
        r#"OUTPUT: Strict JSON {"approved": true/false, "confidence": 0.0..1.0, "reason": "..."}."#.to_string(),
    ];
    if !glossary_block.trim().is_empty() {
        parts.push(format!(
            "\nGLOSSARY / STYLE CARD:\n{}",
            glossary_block.trim()
        ));
    }
    if !patch.src_quote.trim().is_empty() {
        parts.push(format!(
            "\nRELEVANT ORIGINAL_EN QUOTE:\n{}",
            patch.src_quote.trim()
        ));
    } else {
        let preview: String = src_text.trim().chars().take(4000).collect();
        parts.push(format!("\nORIGINAL_EN:\n{preview}"));
    }
    if let Some(draft) = draft_ru {
        let window = patch_context_window(draft, &patch.bad_ru, 1);
        if !window.trim().is_empty() {
            parts.push(format!(
                "\nNEIGHBORING_CONTEXT (±1 sentence around BAD_RU):\n{window}"
            ));
        }
    }
    parts.push(format!("\nBAD_RU:\n{}", patch.bad_ru));
    parts.push(format!("\nFIXED_RU:\n{}", patch.fixed_ru));
    parts.push(format!("\nEDITOR_REASON:\n{}", patch.reason));
    parts.push("\nReturn JSON only.".to_string());
    parts.join("\n")
}

/// Fail-closed judge verdict parser: invalid JSON always rejects the patch.
pub fn parse_judge_verdict(raw: &str) -> JudgeVerdict {
    if raw.trim().is_empty() {
        return JudgeVerdict {
            approved: false,
            reason: "empty_judge_response".into(),
            confidence: 0.0,
        };
    }
    let Ok(mut v) = serde_json::from_str::<JudgeVerdict>(strip_json_object(raw)) else {
        return JudgeVerdict {
            approved: false,
            reason: "invalid_judge_json".into(),
            confidence: 0.0,
        };
    };
    v.confidence = v.confidence.clamp(0.0, 1.0);
    if v.reason.trim().is_empty() {
        v.reason = "no_reason".into();
    }
    v
}

/// Apply patches using pre-computed verdicts keyed by the stable patch
/// identity `(bad_ru, fixed_ru)` instead of positional indices. A missing
/// verdict fails closed and rejects the patch.
pub fn apply_verified_patches_with_verdicts(
    draft_ru: &str,
    patches: Vec<EditorialPatch>,
    verdicts: &std::collections::HashMap<(String, String), JudgeVerdict>,
    min_confidence: f64,
) -> PatchApplyResult {
    apply_verified_patches(
        draft_ru,
        patches,
        |patch| {
            verdicts
                .get(&(patch.bad_ru.clone(), patch.fixed_ru.clone()))
                .cloned()
                .unwrap_or_else(|| JudgeVerdict {
                    approved: false,
                    reason: "missing_verdict".into(),
                    confidence: 0.0,
                })
        },
        min_confidence,
    )
}

pub fn apply_verified_patches<F>(
    draft_ru: &str,
    patches: Vec<EditorialPatch>,
    mut judge_fn: F,
    min_confidence: f64,
) -> PatchApplyResult
where
    F: FnMut(&EditorialPatch) -> JudgeVerdict,
{
    let mut current = draft_ru.to_string();
    let threshold = min_confidence.clamp(0.0, 1.0);
    let mut result = PatchApplyResult {
        text: String::new(),
        applied: 0,
        rejected: 0,
        skipped: 0,
        outcomes: Vec::new(),
    };

    for patch in patches {
        if patch.bad_ru.is_empty() || patch.bad_ru == patch.fixed_ru {
            result.skipped += 1;
            result.outcomes.push(PatchOutcome {
                patch,
                status: PatchStatus::SkippedNoop,
                verdict: None,
            });
            continue;
        }
        let count = current.matches(&patch.bad_ru).count();
        if count == 0 {
            result.skipped += 1;
            result.outcomes.push(PatchOutcome {
                patch,
                status: PatchStatus::SkippedMissing,
                verdict: None,
            });
            continue;
        }
        if count > 1 {
            result.skipped += 1;
            result.outcomes.push(PatchOutcome {
                patch,
                status: PatchStatus::SkippedAmbiguous,
                verdict: None,
            });
            continue;
        }
        let verdict = judge_fn(&patch);
        if verdict.approved && verdict.confidence >= threshold {
            current = current.replacen(&patch.bad_ru, &patch.fixed_ru, 1);
            result.applied += 1;
            result.outcomes.push(PatchOutcome {
                patch,
                status: PatchStatus::Applied,
                verdict: Some(verdict),
            });
        } else {
            result.rejected += 1;
            result.outcomes.push(PatchOutcome {
                patch,
                status: PatchStatus::Rejected,
                verdict: Some(verdict),
            });
        }
    }
    result.text = current;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judge_parser_fails_closed_on_bad_json() {
        assert!(!parse_judge_verdict("not json").approved);
        assert!(!parse_judge_verdict("").approved);
        let ok = parse_judge_verdict(
            r#"```json {"approved": true, "confidence": 0.9, "reason": "fixes gender"} ```"#,
        );
        assert!(ok.approved);
        assert_eq!(ok.confidence, 0.9);
    }

    #[test]
    fn verdicts_are_matched_by_patch_identity_not_by_index() {
        let draft = "Альфа. Бета. Бета. Гамма.";
        let patches = vec![
            patch("Альфа", "Альфа2"),
            patch("Бета", "Бета2"),
            patch("Гамма", "Гамма2"),
        ];
        let mut verdicts = std::collections::HashMap::new();
        verdicts.insert(
            ("Альфа".into(), "Альфа2".into()),
            JudgeVerdict {
                approved: true,
                reason: "A ok".into(),
                confidence: 0.95,
            },
        );
        verdicts.insert(
            ("Бета".into(), "Бета2".into()),
            JudgeVerdict {
                approved: true,
                reason: "B ok".into(),
                confidence: 0.99,
            },
        );
        verdicts.insert(
            ("Гамма".into(), "Гамма2".into()),
            JudgeVerdict {
                approved: false,
                reason: "C rejected".into(),
                confidence: 0.95,
            },
        );
        let result = apply_verified_patches_with_verdicts(draft, patches, &verdicts, 0.6);
        assert_eq!(result.applied, 1);
        assert_eq!(result.skipped, 1);
        assert_eq!(result.rejected, 1);
        assert_eq!(result.text, "Альфа2. Бета. Бета. Гамма.");
        let outcome = |bad: &str| {
            result
                .outcomes
                .iter()
                .find(|o| o.patch.bad_ru == bad)
                .unwrap_or_else(|| panic!("missing outcome for {bad}"))
        };
        assert_eq!(outcome("Альфа").status, PatchStatus::Applied);
        assert_eq!(outcome("Бета").status, PatchStatus::SkippedAmbiguous);
        let c = outcome("Гамма");
        assert_eq!(c.status, PatchStatus::Rejected);
        assert_eq!(c.verdict.as_ref().unwrap().reason, "C rejected");
        assert!(!c.verdict.as_ref().unwrap().approved);
    }

    #[test]
    fn judge_prompt_includes_one_sentence_context_and_style_card() {
        let draft =
            "Первое далёкое предложение. Второе предложение. Вашти сказал да. Четвёртое тут.";
        let patch = patch("Вашти сказал", "Вашти сказала");
        let prompt = build_judge_patch_prompt_with_context(
            "Vashti said yes.",
            Some(draft),
            &patch,
            "Style card: Мари говорит отрывисто, с героем на вы.",
        );
        assert!(prompt.contains("NEIGHBORING_CONTEXT"));
        assert!(prompt.contains("Второе предложение."));
        assert!(prompt.contains("Вашти сказал да."));
        assert!(prompt.contains("Четвёртое тут."));
        assert!(!prompt.contains("Первое далёкое"));
        assert!(prompt.contains("Мари говорит отрывисто"));
        let window = patch_context_window(draft, "Вашти сказал", 1);
        assert!(window.contains("Второе предложение."));
        assert!(window.contains("Четвёртое тут."));
    }

    fn patch(bad: &str, fixed: &str) -> EditorialPatch {
        EditorialPatch {
            bad_ru: bad.into(),
            fixed_ru: fixed.into(),
            reason: "fix".into(),
            src_quote: String::new(),
            category: "grammar".into(),
            severity: "HIGH".into(),
        }
    }

    #[test]
    fn applies_only_unique_approved_patches() {
        let draft = "Он сказал привет. Вашти сказал да. Привет!";
        let patches = vec![
            EditorialPatch {
                bad_ru: "Вашти сказал".into(),
                fixed_ru: "Вашти сказала".into(),
                reason: "female gender".into(),
                src_quote: "Vashti said".into(),
                category: "grammar".into(),
                severity: "HIGH".into(),
            },
            EditorialPatch {
                bad_ru: "привет".into(),
                fixed_ru: "здравствуй".into(),
                reason: "style".into(),
                src_quote: String::new(),
                category: "style".into(),
                severity: "LOW".into(),
            },
        ];
        let res = apply_verified_patches(
            draft,
            patches,
            |p| JudgeVerdict {
                approved: p.category == "grammar",
                reason: "checked".into(),
                confidence: 0.95,
            },
            0.6,
        );
        assert_eq!(res.applied, 1);
        assert_eq!(res.rejected, 1);
        assert_eq!(res.text, "Он сказал привет. Вашти сказала да. Привет!");
    }
}
