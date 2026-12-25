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

pub fn build_judge_patch_prompt(
    src_text: &str,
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
        parts.push(format!("\nGLOSSARY:\n{}", glossary_block.trim()));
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
