//! Surgical editorial patch + fail-closed blind judge verification, ported from
//! `d:\translator\new\app\quality\patch_judge.py`.
//!
//! Protects natural Russian prose from full blind rewrites:
//! - Editor proposes minimal verbatim patches (`bad_ru` → `fixed_ru`, `reason`).
//! - Only unique verbatim substrings are eligible.
//! - Each candidate patch is verified independently by a judge against EN source.
//! - Parse errors or malformed payloads fail closed (reject patch, keep intact prose).

use std::collections::{HashMap, HashSet};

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
            !p.bad_ru.trim().is_empty()
                && !p.fixed_ru.trim().is_empty()
                && p.bad_ru != p.fixed_ru
                && !p.reason.trim().is_empty()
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

/// One flagged block in a batched `patch_propose` request (H7-02).
#[derive(Debug, Clone)]
pub struct PatchProposalBlock<'a> {
    pub block_id: &'a str,
    pub source: &'a str,
    pub draft_ru: &'a str,
    pub critic_feedback: &'a str,
    pub style_card: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockPatchProposal {
    pub block_id: String,
    pub patch: EditorialPatch,
}

/// Batched patch proposal prompt: packs many flagged blocks into one request
/// while keeping each `block_id`, its critic feedback, and its style card.
pub fn build_propose_patches_batch_prompt(
    blocks: &[PatchProposalBlock<'_>],
    glossary_block: &str,
    max_patches_per_block: usize,
) -> String {
    let cap = max_patches_per_block.max(1);
    let mut parts = vec![
        "ROLE: Surgical Russian Literary Editor.".to_string(),
        "TASK: Propose ONLY minimal targeted patches to fix concrete errors in DRAFT_RU against ORIGINAL_EN for EACH flagged block.".to_string(),
        "RULES:".to_string(),
        format!("- Return at most {cap} patches per block as STRICT JSON: {{\"patches\": [{{\"block_id\":\"...\",\"src_quote\":\"...\",\"bad_ru\":\"...\",\"fixed_ru\":\"...\",\"reason\":\"...\",\"category\":\"accuracy|terminology|style|grammar|omission\",\"severity\":\"LOW|MEDIUM|HIGH|CRITICAL\"}}]}}."),
        "- Every patch MUST carry the exact `block_id` of the block it fixes.".to_string(),
        "- Do NOT rewrite paragraphs that are already natural and accurate.".to_string(),
        "- `bad_ru` MUST be an exact, unique verbatim substring copied from that block's DRAFT_RU.".to_string(),
        "- Do NOT alter approved glossary terms.".to_string(),
        "- If no concrete fixes are needed for a block, emit no patch for it; return {\"patches\": []} if none anywhere.".to_string(),
    ];
    if !glossary_block.trim().is_empty() {
        parts.push(format!("\nGLOSSARY (STRICT):\n{}", glossary_block.trim()));
    }
    parts.push("\nFLAGGED_BLOCKS:".to_string());
    for block in blocks {
        parts.push(format!("\n<<<BLOCK block_id=\"{}\">>>", block.block_id));
        if !block.style_card.trim().is_empty() {
            parts.push(format!("STYLE CARD:\n{}", block.style_card.trim()));
        }
        parts.push(format!("ORIGINAL_EN:\n{}", block.source.trim()));
        parts.push(format!("DRAFT_RU:\n{}", block.draft_ru.trim()));
        if !block.critic_feedback.trim().is_empty() {
            parts.push(format!(
                "CRITIC FEEDBACK:\n{}",
                block.critic_feedback.trim()
            ));
        }
        parts.push("<<<END BLOCK>>>".to_string());
    }
    parts.push("\nReturn JSON only.".to_string());
    parts.join("\n")
}

#[derive(Deserialize)]
struct WireBatchedPatch {
    #[serde(default)]
    block_id: String,
    bad_ru: String,
    fixed_ru: String,
    reason: String,
    #[serde(default)]
    src_quote: String,
    #[serde(default = "default_category")]
    category: String,
    #[serde(default = "default_severity")]
    severity: String,
}

/// Parses batched patch proposals while preserving each `block_id`. A missing
/// `block_id` is only tolerated for a single-block batch (legacy response
/// shape); multi-block responses without IDs fail closed.
pub fn parse_batched_patches(
    raw: &str,
    default_block_id: Option<&str>,
    max_patches_per_block: usize,
) -> Vec<BlockPatchProposal> {
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        patches: Vec<WireBatchedPatch>,
    }
    let Ok(env) = serde_json::from_str::<Envelope>(strip_json_object(raw)) else {
        return Vec::new();
    };
    let cap = max_patches_per_block.max(1);
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for wire in env.patches {
        let block_id = if wire.block_id.trim().is_empty() {
            match default_block_id.map(str::trim).filter(|id| !id.is_empty()) {
                Some(id) => id.to_string(),
                None => continue,
            }
        } else {
            wire.block_id.trim().to_string()
        };
        if wire.bad_ru.trim().is_empty()
            || wire.fixed_ru.trim().is_empty()
            || wire.bad_ru == wire.fixed_ru
            || wire.reason.trim().is_empty()
        {
            continue;
        }
        let count = counts.entry(block_id.clone()).or_insert(0);
        if *count >= cap {
            continue;
        }
        *count += 1;
        out.push(BlockPatchProposal {
            block_id,
            patch: EditorialPatch {
                bad_ru: wire.bad_ru,
                fixed_ru: wire.fixed_ru,
                reason: wire.reason,
                src_quote: wire.src_quote,
                category: wire.category,
                severity: wire.severity,
            },
        });
    }
    out
}

/// One patch item in a batched blind-judge request (H7-02).
#[derive(Debug, Clone)]
pub struct PatchJudgeBlock<'a> {
    pub block_id: &'a str,
    pub src_text: &'a str,
    pub draft_ru: &'a str,
    pub patch: &'a EditorialPatch,
    pub style_card: &'a str,
}

/// Batched judge prompt with per-patch ±1 sentence context and style card.
pub fn build_judge_patches_batch_prompt(
    items: &[PatchJudgeBlock<'_>],
    glossary_block: &str,
) -> String {
    let mut parts = vec![
        "ROLE: Strict Translation Judge (EN -> RU).".to_string(),
        "TASK: For EACH patch item decide whether replacing BAD_RU with FIXED_RU genuinely improves faithfulness, terminology, or natural Russian WITHOUT distorting meaning, dropping facts, or breaking grammar.".to_string(),
        "Approve ONLY if FIXED_RU is clearly better or fixes a real error. Otherwise reject.".to_string(),
        r#"OUTPUT: Strict JSON {"verdicts": [{"block_id": "...", "bad_ru": "...", "fixed_ru": "...", "approved": true/false, "confidence": 0.0..1.0, "reason": "..."}]}."#.to_string(),
        "- Every verdict MUST echo the item's block_id, bad_ru, and fixed_ru.".to_string(),
    ];
    if !glossary_block.trim().is_empty() {
        parts.push(format!("\nGLOSSARY:\n{}", glossary_block.trim()));
    }
    parts.push("\nPATCH_ITEMS:".to_string());
    for item in items {
        parts.push(format!("\n<<<PATCH block_id=\"{}\">>>", item.block_id));
        if !item.style_card.trim().is_empty() {
            parts.push(format!("STYLE CARD:\n{}", item.style_card.trim()));
        }
        if !item.patch.src_quote.trim().is_empty() {
            parts.push(format!(
                "RELEVANT ORIGINAL_EN QUOTE:\n{}",
                item.patch.src_quote.trim()
            ));
        } else {
            let preview: String = item.src_text.trim().chars().take(4000).collect();
            parts.push(format!("ORIGINAL_EN:\n{preview}"));
        }
        if !item.draft_ru.trim().is_empty() {
            let window = patch_context_window(item.draft_ru, &item.patch.bad_ru, 1);
            if !window.trim().is_empty() {
                parts.push(format!(
                    "NEIGHBORING_CONTEXT (±1 sentence around BAD_RU):\n{window}"
                ));
            }
        }
        parts.push(format!("BAD_RU:\n{}", item.patch.bad_ru));
        parts.push(format!("FIXED_RU:\n{}", item.patch.fixed_ru));
        parts.push(format!("EDITOR_REASON:\n{}", item.patch.reason));
        parts.push("<<<END PATCH>>>".to_string());
    }
    parts.push("\nReturn JSON only.".to_string());
    parts.join("\n")
}

/// Parses batched judge verdicts keyed by `(block_id, bad_ru, fixed_ru)`.
/// Missing/malformed entries are simply absent so callers fail closed.
pub fn parse_batched_judge_verdicts(
    raw: &str,
    items: &[PatchJudgeBlock<'_>],
) -> HashMap<(String, String, String), JudgeVerdict> {
    #[derive(Deserialize)]
    struct WireVerdict {
        #[serde(default)]
        block_id: String,
        #[serde(default)]
        bad_ru: String,
        #[serde(default)]
        fixed_ru: String,
        approved: bool,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        confidence: f64,
    }

    let mut out = HashMap::new();
    if raw.trim().is_empty() || items.is_empty() {
        return out;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(strip_json_object(raw)) else {
        return out;
    };
    if let Some(entries) = value.get("verdicts").and_then(|v| v.as_array()) {
        for entry in entries {
            let Ok(wire) = serde_json::from_value::<WireVerdict>(entry.clone()) else {
                continue;
            };
            let mut block_id = wire.block_id.trim().to_string();
            let mut bad_ru = wire.bad_ru;
            let mut fixed_ru = wire.fixed_ru;
            if items.len() == 1 {
                if block_id.is_empty() {
                    block_id = items[0].block_id.to_string();
                }
                if bad_ru.trim().is_empty() {
                    bad_ru = items[0].patch.bad_ru.clone();
                }
                if fixed_ru.trim().is_empty() {
                    fixed_ru = items[0].patch.fixed_ru.clone();
                }
            }
            if block_id.is_empty() || bad_ru.trim().is_empty() || fixed_ru.trim().is_empty() {
                continue;
            }
            out.insert(
                (block_id, bad_ru, fixed_ru),
                JudgeVerdict {
                    approved: wire.approved,
                    reason: if wire.reason.trim().is_empty() {
                        "no_reason".to_string()
                    } else {
                        wire.reason
                    },
                    confidence: wire.confidence.clamp(0.0, 1.0),
                },
            );
        }
        return out;
    }
    // Legacy single-verdict response shape for a one-patch batch.
    if items.len() == 1 {
        let item = &items[0];
        out.insert(
            (
                item.block_id.to_string(),
                item.patch.bad_ru.clone(),
                item.patch.fixed_ru.clone(),
            ),
            parse_judge_verdict(raw),
        );
    }
    out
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

/// Inline marker signature: per-id occurrence count (open + close) plus
/// whether the `<mN>`/`</mN>` nesting is well-formed.
fn inline_marker_signature(text: &str) -> (HashMap<String, usize>, bool) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    let mut balanced = true;
    let mut i = 0usize;
    while i < text.len() {
        if !text[i..].starts_with('<') {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let Some(rel_end) = text[i..].find('>') else {
            break;
        };
        let end = i + rel_end;
        let inner = &text[i + 1..end];
        let (closing, id) = match inner.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, inner),
        };
        let is_marker = id.len() >= 2
            && id.starts_with('m')
            && id[1..].chars().all(|c| c.is_ascii_digit());
        if !is_marker {
            i = end + 1;
            continue;
        }
        *counts.entry(id.to_string()).or_insert(0) += 1;
        if closing {
            match stack.pop() {
                Some(open) if open == id => {}
                _ => balanced = false,
            }
        } else {
            stack.push(id.to_string());
        }
        i = end + 1;
    }
    if !stack.is_empty() {
        balanced = false;
    }
    (counts, balanced)
}

/// Numeric tokens (with decimal/thousands separators) that a patch must not
/// silently alter.
fn protected_number_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut token = String::new();
        while i < chars.len() {
            let c = chars[i];
            let is_digit = c.is_ascii_digit();
            let is_decimal_sep =
                matches!(c, '.' | ',') && i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
            let is_thousands_sep = matches!(c, ' ' | '\u{00a0}')
                && i + 3 < chars.len()
                && chars[i + 1..i + 4].iter().all(char::is_ascii_digit)
                && (i + 4 >= chars.len() || !chars[i + 4].is_ascii_digit());
            if is_digit || is_decimal_sep || is_thousands_sep {
                token.push(c);
                i += 1;
            } else {
                break;
            }
        }
        out.push(token);
    }
    out.sort();
    out
}

/// Validate the whole resulting block after a candidate patch: non-empty,
/// marker multiset preserved and balanced, protected numbers unchanged.
fn validate_patched_block(before: &str, after: &str) -> Result<(), &'static str> {
    if after.trim().is_empty() {
        return Err("empty_result_block");
    }
    let (before_markers, _) = inline_marker_signature(before);
    let (after_markers, after_balanced) = inline_marker_signature(after);
    if !after_balanced {
        return Err("inline_marker_unbalanced");
    }
    if before_markers != after_markers {
        return Err("inline_marker_mismatch");
    }
    let mut after_numbers = protected_number_tokens(after);
    for token in protected_number_tokens(before) {
        if let Some(pos) = after_numbers.iter().position(|candidate| *candidate == token) {
            after_numbers.remove(pos);
        } else {
            return Err("protected_number_changed");
        }
    }
    Ok(())
}

/// Indices of patches whose unique `bad_ru` spans overlap in the original
/// draft. Overlapping patches are rejected together (no partial application).
fn overlapping_patch_indices(draft: &str, patches: &[EditorialPatch]) -> HashSet<usize> {
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (idx, patch) in patches.iter().enumerate() {
        if patch.bad_ru.is_empty() || patch.bad_ru == patch.fixed_ru {
            continue;
        }
        if draft.matches(&patch.bad_ru).count() != 1 {
            continue;
        }
        if let Some(start) = draft.find(&patch.bad_ru) {
            spans.push((start, start + patch.bad_ru.len(), idx));
        }
    }
    let mut conflicts = HashSet::new();
    for i in 0..spans.len() {
        for j in (i + 1)..spans.len() {
            let (s1, e1, _) = spans[i];
            let (s2, e2, _) = spans[j];
            if s1 < e2 && s2 < e1 {
                conflicts.insert(spans[i].2);
                conflicts.insert(spans[j].2);
            }
        }
    }
    conflicts
}

fn rejected_outcome(patch: EditorialPatch, reason: &str) -> PatchOutcome {
    PatchOutcome {
        patch,
        status: PatchStatus::Rejected,
        verdict: Some(JudgeVerdict {
            approved: false,
            reason: reason.to_string(),
            confidence: 0.0,
        }),
    }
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
    let conflicts = overlapping_patch_indices(draft_ru, &patches);
    let mut result = PatchApplyResult {
        text: String::new(),
        applied: 0,
        rejected: 0,
        skipped: 0,
        outcomes: Vec::new(),
    };

    for (idx, patch) in patches.into_iter().enumerate() {
        if patch.bad_ru.is_empty() || patch.bad_ru == patch.fixed_ru {
            result.skipped += 1;
            result.outcomes.push(PatchOutcome {
                patch,
                status: PatchStatus::SkippedNoop,
                verdict: None,
            });
            continue;
        }
        if patch.fixed_ru.trim().is_empty() {
            result.rejected += 1;
            result.outcomes.push(rejected_outcome(patch, "empty_fixed_ru"));
            continue;
        }
        if conflicts.contains(&idx) {
            result.rejected += 1;
            result.outcomes.push(rejected_outcome(patch, "overlapping_patches"));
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
        let candidate = current.replacen(&patch.bad_ru, &patch.fixed_ru, 1);
        if let Err(reason) = validate_patched_block(&current, &candidate) {
            result.rejected += 1;
            result.outcomes.push(rejected_outcome(patch, reason));
            continue;
        }
        let verdict = judge_fn(&patch);
        if verdict.approved && verdict.confidence >= threshold {
            current = candidate;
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
    fn batched_patch_prompts_keep_block_ids_context_and_style_card() {
        let blocks: Vec<PatchProposalBlock<'_>> = (0..20)
            .map(|_| PatchProposalBlock {
                block_id: "block_a",
                source: "Vashti said yes.",
                draft_ru: "Вашти сказал да.",
                critic_feedback: "gender_slip",
                style_card: "Мари говорит отрывисто",
            })
            .collect();
        let prompt = build_propose_patches_batch_prompt(&blocks, "alien → чужой", 6);
        assert!(prompt.contains("block_id=\"block_a\""));
        assert!(prompt.contains("Мари говорит отрывисто"));
        assert!(prompt.contains("gender_slip"));
        assert!(prompt.contains("alien → чужой"));

        let parsed = parse_batched_patches(
            r#"{"patches":[
                {"block_id":"b1","bad_ru":"сказал","fixed_ru":"сказала","reason":"gender"},
                {"block_id":"b2","bad_ru":"да","fixed_ru":"нет","reason":"wrong"}
            ]}"#,
            None,
            6,
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].block_id, "b1");
        assert_eq!(parsed[1].block_id, "b2");
        // A multi-block response without block_id fails closed.
        assert!(
            parse_batched_patches(
                r#"{"patches":[{"bad_ru":"a","fixed_ru":"b","reason":"r"}]}"#,
                None,
                6
            )
            .is_empty()
        );
        // Single-block legacy response is still tied to the sole block id.
        let legacy = parse_batched_patches(
            r#"{"patches":[{"bad_ru":"сказал","fixed_ru":"сказала","reason":"gender"}]}"#,
            Some("only_block"),
            6,
        );
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].block_id, "only_block");
    }

    #[test]
    fn batched_judge_prompt_and_verdicts_preserve_block_identity() {
        let patch_a = patch("сказал", "сказала");
        let patch_b = patch("сказал", "ответил");
        let draft = "Нулевое далеко. Первое фраза. Вашти сказал да. Последняя фраза.";
        let items = vec![
            PatchJudgeBlock {
                block_id: "b1",
                src_text: "Vashti said yes.",
                draft_ru: draft,
                patch: &patch_a,
                style_card: "речь Мари отрывиста",
            },
            PatchJudgeBlock {
                block_id: "b2",
                src_text: "Vashti answered yes.",
                draft_ru: draft,
                patch: &patch_b,
                style_card: "речь Мари отрывиста",
            },
        ];
        let prompt = build_judge_patches_batch_prompt(&items, "alien → чужой");
        assert!(prompt.contains("block_id=\"b1\""));
        assert!(prompt.contains("block_id=\"b2\""));
        assert!(prompt.contains("речь Мари отрывиста"));
        assert!(prompt.contains("NEIGHBORING_CONTEXT"));
        assert!(!prompt.contains("Нулевое далеко"));
        assert!(prompt.contains("Первое фраза."));
        assert!(prompt.contains("Последняя фраза."));

        let verdicts = parse_batched_judge_verdicts(
            r#"{"verdicts":[
                {"block_id":"b1","bad_ru":"сказал","fixed_ru":"сказала","approved":true,"confidence":0.9,"reason":"ok"},
                {"block_id":"b2","bad_ru":"сказал","fixed_ru":"ответил","approved":false,"confidence":0.8,"reason":"bad"}
            ]}"#,
            &items,
        );
        assert!(verdicts[&("b1".into(), "сказал".into(), "сказала".into())].approved);
        assert!(!verdicts[&("b2".into(), "сказал".into(), "ответил".into())].approved);
        // A legacy single verdict maps onto the only item.
        let single = parse_batched_judge_verdicts(
            r#"{"approved":true,"confidence":0.95,"reason":"ok"}"#,
            &items[..1],
        );
        assert!(single[&("b1".into(), "сказал".into(), "сказала".into())].approved);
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

    #[test]
    fn t_a02_rejects_empty_fixed_and_marker_loss_even_at_high_confidence() {
        let parsed = parse_patches(
            r#"{"patches":[
                {"bad_ru":"a","fixed_ru":"","reason":"r"},
                {"bad_ru":"b","fixed_ru":"   ","reason":"r"},
                {"bad_ru":"c","fixed_ru":"d","reason":"r"}
            ]}"#,
            10,
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].bad_ru, "c");
        let batched = parse_batched_patches(
            r#"{"patches":[
                {"block_id":"b1","bad_ru":"a","fixed_ru":"","reason":"r"},
                {"block_id":"b1","bad_ru":"c","fixed_ru":"d","reason":"r"}
            ]}"#,
            Some("b1"),
            10,
        );
        assert_eq!(batched.len(), 1);

        let high = |_p: &EditorialPatch| JudgeVerdict {
            approved: true,
            reason: "ok".into(),
            confidence: 0.99,
        };
        let empty = apply_verified_patches("Текст.", vec![patch("Текст", "   ")], high, 0.6);
        assert_eq!(empty.applied, 0);
        assert_eq!(empty.rejected, 1);
        assert_eq!(empty.text, "Текст.");
        assert_eq!(
            empty.outcomes[0].verdict.as_ref().unwrap().reason,
            "empty_fixed_ru"
        );

        let draft = "Я <m1>не</m1> вернусь.";
        let marker_loss = apply_verified_patches(
            draft,
            vec![patch("Я <m1>не</m1> вернусь.", "Я вернусь.")],
            high,
            0.6,
        );
        assert_eq!(marker_loss.applied, 0);
        assert_eq!(marker_loss.rejected, 1);
        assert_eq!(marker_loss.text, draft);
        assert_eq!(
            marker_loss.outcomes[0].verdict.as_ref().unwrap().reason,
            "inline_marker_mismatch"
        );

        let unbalanced = apply_verified_patches(
            draft,
            vec![patch("Я <m1>не</m1> вернусь.", "Я <m1>вернусь.")],
            high,
            0.6,
        );
        assert_eq!(unbalanced.applied, 0);
        assert_eq!(
            unbalanced.outcomes[0].verdict.as_ref().unwrap().reason,
            "inline_marker_unbalanced"
        );

        let number_change = apply_verified_patches("Было 42.", vec![patch("42", "43")], high, 0.6);
        assert_eq!(number_change.applied, 0);
        assert_eq!(
            number_change.outcomes[0].verdict.as_ref().unwrap().reason,
            "protected_number_changed"
        );
    }

    #[test]
    fn t_a02_conflicting_overlapping_patches_rejected_without_partial_apply() {
        let draft = "Он сказал привет.";
        let patches = vec![
            patch("Он сказал", "Он произнёс"),
            patch("сказал привет", "сказал здравствуй"),
        ];
        let res = apply_verified_patches(
            draft,
            patches,
            |_| JudgeVerdict {
                approved: true,
                reason: "ok".into(),
                confidence: 0.99,
            },
            0.6,
        );
        assert_eq!(res.applied, 0);
        assert_eq!(res.rejected, 2);
        assert_eq!(res.text, draft);
        assert!(res.outcomes.iter().all(|o| {
            o.verdict.as_ref().unwrap().reason == "overlapping_patches"
        }));

        // Batched verdict path runs the same whole-block validation.
        let mut verdicts = HashMap::new();
        verdicts.insert(
            ("Я <m1>не</m1> вернусь.".to_string(), "Я вернусь.".to_string()),
            JudgeVerdict {
                approved: true,
                reason: "ok".into(),
                confidence: 0.99,
            },
        );
        let batched = apply_verified_patches_with_verdicts(
            "Я <m1>не</m1> вернусь.",
            vec![patch("Я <m1>не</m1> вернусь.", "Я вернусь.")],
            &verdicts,
            0.6,
        );
        assert_eq!(batched.applied, 0);
        assert_eq!(batched.rejected, 1);
        assert_eq!(batched.text, "Я <m1>не</m1> вернусь.");
    }
}
