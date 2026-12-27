//! Google Gemini Decisions API client (`gemini-decision-2` / `POST /v1beta/decisions`)
//! built on top of `KeyManagerV106` with a sliding 50,000 TPM/key token bucket.
//!
//! Zero output tokens, calibrated probabilities in `[0, 1]`, shared input billed once
//! per multi-question batch.
//!
//! Proxy resolution order (no personal proxy URL is ever committed to source):
//! 1. Explicit `--gemini-proxy` argument
//! 2. `BOOKFORGE_GEMINI_PROXY` environment variable
//! 3. `HTTPS_PROXY` / `HTTP_PROXY` environment variables (handled automatically by reqwest)
//! 4. Optional build-time `option_env!("BOOKFORGE_DEFAULT_GEMINI_PROXY")`

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LlmError;
use crate::multi_key::{
    AcquireOutcome, GEMINI_FREE_TIER_TPM_PER_KEY, KeyManagerV106, KeySecret,
    estimate_request_tokens_pessimistic, gemini_free_tier_pool_config,
};

pub const DECISIONS_ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta/decisions";
pub const DEFAULT_DECISION_MODEL: &str = "gemini-decision-2";
pub const FREE_TIER_TPM_PER_KEY: u64 = GEMINI_FREE_TIER_TPM_PER_KEY;

/// Contract guard for `gemini-decision-2` (`D2`/`F35`): HTTP 404 on the
/// Decisions endpoint or an invalid decision-response schema must trigger a
/// warning + automatic fallback to `semantic_judge`, never fail `review-job`.
pub fn decision_contract_fallback_reason(err: &LlmError) -> Option<&'static str> {
    match err {
        LlmError::InvalidResponse(msg) if msg.contains("decision response") => {
            Some("invalid decision response schema")
        }
        LlmError::Provider(msg) if msg.contains("HTTP 404") => Some("HTTP 404 from decision API"),
        LlmError::Http(err) if err.status().map(|s| s.as_u16()) == Some(404) => {
            Some("HTTP 404 from decision API")
        }
        _ => None,
    }
}

/// Resolve the proxy URL for Gemini requests without hardcoding personal addresses in git.
pub fn resolve_gemini_proxy(explicit: Option<&str>) -> Option<String> {
    if let Some(p) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(p.to_string());
    }
    if let Ok(p) = std::env::var("BOOKFORGE_GEMINI_PROXY") {
        let t = p.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(p) = option_env!("BOOKFORGE_DEFAULT_GEMINI_PROXY") {
        let t = p.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    None
}

pub fn build_gemini_http_client(
    explicit_proxy: Option<&str>,
    timeout_secs: u64,
) -> Result<reqwest::Client, LlmError> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(timeout_secs));
    if let Some(proxy_url) = resolve_gemini_proxy(explicit_proxy) {
        let proxy = reqwest::Proxy::all(&proxy_url)
            .map_err(|e| LlmError::Provider(format!("invalid Gemini proxy URL: {e}")))?;
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(LlmError::Http)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionAnswer {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub noul: Option<f64>,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub probabilities: HashMap<String, f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DecisionUsage {
    #[serde(default)]
    pub total_input_tokens: u64,
    #[serde(default)]
    pub total_output_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionResponse {
    #[serde(default)]
    pub answers: HashMap<String, DecisionAnswer>,
    #[serde(default)]
    pub usage: DecisionUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationDecisionReport {
    pub has_omission: f64,
    pub has_hallucination: f64,
    pub gender_error: f64,
    pub glossary_violation: f64,
    pub style_score: f64, // 0..3
    /// Authorial voice / anti-generalization axis (`F21`). `None` means the
    /// endpoint did not evaluate it — never silently copied from `style_score`.
    #[serde(default)]
    pub voice_score: Option<f64>, // 0..3
    /// Probability that RU contains a literal idiom calque, pun loss, false
    /// friend, or missed literary allusion (`0..1`). `None` means not evaluated
    /// — never silently treated as `0.0`.
    #[serde(default)]
    pub literal_idiom_or_missed_allusion: Option<f64>,
    pub needs_patch: f64,
    pub input_tokens: u64,
}

impl TranslationDecisionReport {
    /// One calibrated aggregate: `max` over the clamped probability axes plus
    /// the clamped `style_score` axis. Any non-finite input fails closed.
    /// Missing optional axes are skipped (not evaluated), never treated as 0.0.
    pub fn has_issue(&self, min_risk: f64, min_style: f64) -> bool {
        let mut clamps = vec![
            self.has_omission,
            self.has_hallucination,
            self.gender_error,
            self.glossary_violation,
            self.needs_patch,
        ];
        if let Some(value) = self.literal_idiom_or_missed_allusion {
            clamps.push(value);
        }
        if !min_risk.is_finite()
            || !min_style.is_finite()
            || !self.style_score.is_finite()
            || self.voice_score.is_some_and(|value| !value.is_finite())
            || clamps.iter().any(|value| !value.is_finite())
        {
            return true;
        }
        let risk = clamps
            .into_iter()
            .map(|value| value.clamp(0.0, 1.0))
            .fold(0.0_f64, f64::max);
        let style = self.style_score.clamp(0.0, 3.0);
        let min_risk = min_risk.clamp(0.0, 1.0);
        let min_style = min_style.clamp(0.0, 3.0);
        // `voice_score` runs lower on neutral/short headings and transitions
        // than `style_quality`; keep a looser floor so clean prose isn't
        // over-flagged (calibrated from live Mercy of Gods pilot: 51/53).
        let min_voice = (min_style - 0.7).clamp(0.0, 3.0);
        let style_flag = min_style > 0.0
            && (style < min_style
                || self
                    .voice_score
                    .is_some_and(|value| min_voice > 0.0 && value.clamp(0.0, 3.0) < min_voice));
        let idiom_flag = self
            .literal_idiom_or_missed_allusion
            .is_some_and(|value| value.clamp(0.0, 1.0) >= 0.70);
        risk >= min_risk || style_flag || idiom_flag
    }

    /// STYLE-06: route a long artistic paragraph with a dry voice
    /// (`voice_score < 1.8`) to Helium, excluding headings/short replies.
    pub fn wants_helium_idiom_review(&self, word_count: usize, is_heading_or_short: bool) -> bool {
        let idiom_hit = self
            .literal_idiom_or_missed_allusion
            .is_some_and(|value| value.is_finite() && value >= 0.70);
        let dry_voice = self
            .voice_score
            .is_some_and(|value| value.is_finite() && value < 1.8);
        idiom_hit || (!is_heading_or_short && word_count >= 50 && dry_voice)
    }

    pub fn voice_evaluated(&self) -> bool {
        self.voice_score.is_some()
    }

    pub fn idiom_evaluated(&self) -> bool {
        self.literal_idiom_or_missed_allusion.is_some()
    }

    /// Optional axes the endpoint did not evaluate (coverage accounting).
    pub fn missing_axes(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.voice_score.is_none() {
            out.push("voice_score");
        }
        if self.literal_idiom_or_missed_allusion.is_none() {
            out.push("literal_idiom_or_missed_allusion");
        }
        out
    }

    /// Fraction of the 8 decision axes that were actually evaluated.
    pub fn coverage(&self) -> f64 {
        let optional = usize::from(self.voice_score.is_some())
            + usize::from(self.literal_idiom_or_missed_allusion.is_some());
        (6 + optional) as f64 / 8.0
    }

    pub fn summary(&self) -> String {
        let fmt_opt = |value: Option<f64>| {
            value
                .map(|v| format!("{v:.2}"))
                .unwrap_or_else(|| "n/a".to_string())
        };
        format!(
            "style={:.2}/3 voice={}/3 omission={:.2} halluc={:.2} gender={:.2} glossary={:.2} idiom={} needs_patch={:.2}",
            self.style_score,
            fmt_opt(self.voice_score),
            self.has_omission,
            self.has_hallucination,
            self.gender_error,
            self.glossary_violation,
            fmt_opt(self.literal_idiom_or_missed_allusion),
            self.needs_patch
        )
    }
}

pub struct GeminiDecisionClient {
    client: reqwest::Client,
    keys: Vec<KeySecret>,
    manager: KeyManagerV106,
    model: String,
    max_attempts: usize,
    endpoint: String,
}

impl GeminiDecisionClient {
    pub fn new(
        keys: Vec<KeySecret>,
        model: impl Into<String>,
        explicit_proxy: Option<&str>,
    ) -> Result<Self, LlmError> {
        let cfg = gemini_free_tier_pool_config(keys.len());
        let manager = KeyManagerV106::new(keys.len(), cfg);
        Self::with_manager(keys, model, explicit_proxy, manager)
    }

    /// Build a decision client over a shared key manager (`F27`): translate,
    /// review-job and decision calls then share one 50K TPM window per key.
    pub fn with_manager(
        keys: Vec<KeySecret>,
        model: impl Into<String>,
        explicit_proxy: Option<&str>,
        manager: KeyManagerV106,
    ) -> Result<Self, LlmError> {
        let client = build_gemini_http_client(explicit_proxy, 30)?;
        let max_attempts = manager.max_attempts_per_call();
        Ok(Self {
            client,
            keys,
            manager,
            model: model.into(),
            max_attempts,
            endpoint: DECISIONS_ENDPOINT.to_string(),
        })
    }

    /// Test seam: override the Decisions endpoint (production stays on
    /// [`DECISIONS_ENDPOINT`]).
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    pub fn manager(&self) -> &KeyManagerV106 {
        &self.manager
    }

    pub async fn decide(
        &self,
        input_text: &str,
        questions: Value,
    ) -> Result<DecisionResponse, LlmError> {
        let questions_text = questions.to_string();
        let est_tokens = estimate_request_tokens_pessimistic(input_text)
            .saturating_add(estimate_request_tokens_pessimistic(&questions_text))
            .max(120);

        let body = json!({
            "model": self.model,
            "input": [{ "type": "text", "text": input_text }],
            "questions": questions,
        });

        const MAX_COOLDOWN_WAITS: usize = 6;
        let mut last_err = String::new();
        let mut wire_attempts = 0usize;
        let mut cooldown_waits = 0usize;
        while wire_attempts < self.max_attempts {
            let (key_idx, wait) = match self.manager.acquire_with_tokens(&self.model, est_tokens) {
                AcquireOutcome::Ready { key_idx, wait } => (key_idx, wait),
                AcquireOutcome::AllCoolingDown { shortest_wait } => {
                    if cooldown_waits >= MAX_COOLDOWN_WAITS {
                        return Err(LlmError::Provider(format!(
                            "QUOTA_EXHAUSTED: cooldown wait budget exhausted for {} (last: {last_err})",
                            self.model
                        )));
                    }
                    cooldown_waits += 1;
                    tokio::time::sleep(shortest_wait.min(Duration::from_secs(60))).await;
                    continue;
                }
                AcquireOutcome::AllExhausted { model, total_keys } => {
                    return Err(LlmError::Provider(format!(
                        "QUOTA_EXHAUSTED: all {total_keys} Gemini keys exhausted for {model} (last: {last_err})"
                    )));
                }
                AcquireOutcome::CircuitOpen => {
                    return Err(LlmError::Provider(format!(
                        "QUOTA_EXHAUSTED: circuit breaker open for {} (last: {last_err})",
                        self.model
                    )));
                }
                AcquireOutcome::RequestExceedsTpmCap {
                    estimated_tokens,
                    cap,
                } => {
                    return Err(LlmError::RequestTooLarge(format!(
                        "decision request estimate {estimated_tokens} tokens exceeds per-key TPM cap {cap}"
                    )));
                }
            };
            wire_attempts += 1;
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let resp = self
                .client
                .post(&self.endpoint)
                .header("x-goog-api-key", self.keys[key_idx].expose())
                .json(&body)
                .send()
                .await;
            match resp {
                Ok(r) if r.status().is_success() => {
                    let text = r.text().await.map_err(LlmError::Http)?;
                    let parsed: DecisionResponse = serde_json::from_str(&text).map_err(|err| {
                        LlmError::InvalidResponse(format!(
                            "decision response schema invalid: {err}"
                        ))
                    })?;
                    self.manager.report_token_usage(
                        &self.model,
                        key_idx,
                        est_tokens,
                        parsed.usage.total_input_tokens,
                    );
                    self.manager.report_success(&self.model, key_idx);
                    return Ok(parsed);
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    let retry_after = r
                        .headers()
                        .get("retry-after")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_string);
                    let text = r.text().await.unwrap_or_default();
                    let err_msg = match retry_after {
                        Some(value) => format!("HTTP {status}: retry-after: {value} {text}"),
                        None => format!("HTTP {status}: {text}"),
                    };
                    let cls = self.manager.report_error(&self.model, key_idx, &err_msg);
                    last_err = err_msg;
                    if !cls.is_retryable && !cls.is_daily_quota {
                        return Err(LlmError::Provider(last_err));
                    }
                }
                Err(e) => {
                    let err_msg = e.to_string();
                    let cls = self.manager.report_error(&self.model, key_idx, &err_msg);
                    last_err = err_msg;
                    if !cls.is_retryable {
                        return Err(LlmError::Http(e));
                    }
                }
            }
        }
        Err(LlmError::Provider(format!(
            "QUOTA_EXHAUSTED: exhausted attempts for {} (last: {last_err})",
            self.model
        )))
    }

    /// Evaluates one EN→RU pair across 6 calibrated quality axes in a single
    /// request (shared input billed once, zero output tokens).
    /// `glossary_hint` carries the glossary + compressed Book Bible style card.
    pub async fn evaluate_translation_pair(
        &self,
        src_en: &str,
        tgt_ru: &str,
        glossary_hint: &str,
    ) -> Result<TranslationDecisionReport, LlmError> {
        let input = build_decision_input(src_en, tgt_ru, glossary_hint);
        let questions = json!({
            "has_omission": {
                "type": "noul",
                "instructions": "Is any meaningful sentence, fact, or clause from EN missing in RU?"
            },
            "has_hallucination": {
                "type": "noul",
                "instructions": "Does RU invent facts, commentary, or meaning not present in EN?"
            },
            "gender_error": {
                "type": "noul",
                "instructions": "Does RU contain any grammatical gender error for a character or narrator?"
            },
            "glossary_violation": {
                "type": "noul",
                "instructions": "Does RU violate an explicit term or name rule in GLOSSARY/GENDER?"
            },
            "style_quality": {
                "type": "score",
                "instructions": "Rate the natural literary Russian translation quality, rewarding authorial voice, rhythm, and concrete imagery and penalizing sterile generalization or bureaucratese.",
                "criteria": [
                    "Broken or mistranslated",
                    "Major error or heavy translationese",
                    "Minor flaw or slightly stiff phrasing",
                    "Natural publishable Russian with the author's voice"
                ]
            },
            "voice_score": {
                "type": "score",
                "instructions": "Rate how well the Russian preserves the author's voice, idiolect, irony, and specificity instead of flattening it into generic smooth prose.",
                "criteria": [
                    "Flattened into generic AI prose",
                    "Mostly generic with some voice",
                    "Voice mostly preserved",
                    "Distinct, living authorial voice"
                ]
            },
            "literal_idiom_or_missed_allusion": {
                "type": "noul",
                "instructions": "Does RU contain a literal word-for-word translation of an English idiom, pun, false friend, or literary allusion that sounds unnatural or wrong in Russian?"
            },
            "needs_patch": {
                "type": "noul",
                "instructions": "Does RU need a targeted editorial patch to fix a real error or awkward calque?"
            }
        });
        let resp = self.decide(&input, questions).await?;
        parse_translation_decision(&resp)
    }

    /// Blind calibrated patch judge returning a true probability in `[0, 1]`.
    pub async fn judge_patch_calibrated(
        &self,
        src_en: &str,
        bad_ru: &str,
        fixed_ru: &str,
        reason: &str,
    ) -> Result<(bool, f64), LlmError> {
        self.judge_patch_calibrated_with_context(src_en, bad_ru, fixed_ru, reason, "")
            .await
    }

    /// Calibrated patch judge with the glossary, compressed style card, and
    /// ±1 sentence context serialized into the request input.
    pub async fn judge_patch_calibrated_with_context(
        &self,
        src_en: &str,
        bad_ru: &str,
        fixed_ru: &str,
        reason: &str,
        context_hint: &str,
    ) -> Result<(bool, f64), LlmError> {
        let input = build_patch_judge_input(src_en, bad_ru, fixed_ru, reason, context_hint);
        let questions = json!({
            "approve_patch": {
                "type": "noul",
                "instructions": "Does replacing BAD_RU with FIXED_RU clearly improve accuracy, grammar, or natural Russian without distorting EN meaning?"
            }
        });
        let resp = self.decide(&input, questions).await?;
        parse_patch_judge(&resp)
    }
}

fn required_noul(resp: &DecisionResponse, key: &str) -> Result<f64, LlmError> {
    match resp.answers.get(key).and_then(|answer| answer.noul) {
        Some(value) if value.is_finite() => Ok(value),
        _ => Err(LlmError::InvalidResponse(format!(
            "decision response incomplete: missing finite `{key}` noul"
        ))),
    }
}

/// Fail-closed decision report parser: every calibrated axis must be present
/// and finite; an empty/partial `answers` object is a schema error (`F30`).
pub(crate) fn parse_translation_decision(
    resp: &DecisionResponse,
) -> Result<TranslationDecisionReport, LlmError> {
    let style_score = match resp.answers.get("style_quality").and_then(|a| a.score) {
        Some(value) if value.is_finite() => value,
        _ => {
            return Err(LlmError::InvalidResponse(
                "decision response incomplete: missing finite `style_quality` score".to_string(),
            ));
        }
    };
    let voice_score = match resp.answers.get("voice_score").and_then(|a| a.score) {
        Some(value) if value.is_finite() => Some(value),
        Some(_) => {
            return Err(LlmError::InvalidResponse(
                "decision response has non-finite `voice_score`".to_string(),
            ));
        }
        None => None,
    };
    let literal_idiom_or_missed_allusion = match resp
        .answers
        .get("literal_idiom_or_missed_allusion")
        .and_then(|a| a.noul)
    {
        Some(value) if value.is_finite() => Some(value),
        Some(_) => {
            return Err(LlmError::InvalidResponse(
                "decision response has non-finite `literal_idiom_or_missed_allusion`".to_string(),
            ));
        }
        None => None,
    };
    Ok(TranslationDecisionReport {
        has_omission: required_noul(resp, "has_omission")?,
        has_hallucination: required_noul(resp, "has_hallucination")?,
        gender_error: required_noul(resp, "gender_error")?,
        glossary_violation: required_noul(resp, "glossary_violation")?,
        style_score,
        voice_score,
        literal_idiom_or_missed_allusion,
        needs_patch: required_noul(resp, "needs_patch")?,
        input_tokens: resp.usage.total_input_tokens,
    })
}

pub(crate) fn parse_patch_judge(resp: &DecisionResponse) -> Result<(bool, f64), LlmError> {
    let p = required_noul(resp, "approve_patch")?;
    Ok((p >= 0.5, p))
}

pub fn build_decision_input(src_en: &str, tgt_ru: &str, glossary_hint: &str) -> String {
    let mut input = format!("EN:\n{src_en}\n\nRU:\n{tgt_ru}");
    if !glossary_hint.trim().is_empty() {
        input.push_str("\n\nGLOSSARY / STYLE CARD:\n");
        input.push_str(glossary_hint.trim());
    }
    input
}

pub fn build_patch_judge_input(
    src_en: &str,
    bad_ru: &str,
    fixed_ru: &str,
    reason: &str,
    context_hint: &str,
) -> String {
    let mut input =
        format!("EN:\n{src_en}\n\nBAD_RU:\n{bad_ru}\n\nFIXED_RU:\n{fixed_ru}\n\nREASON:\n{reason}");
    if !context_hint.trim().is_empty() {
        input.push_str("\n\nGLOSSARY / STYLE CARD:\n");
        input.push_str(context_hint.trim());
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multi_key::KeyPoolConfig;

    #[test]
    fn decision_and_patch_inputs_serialize_style_card_speech() {
        let style_card = "Character speech — Мари: говорит отрывисто, с героем на вы.";
        let decision = build_decision_input("Mary spoke.", "Мари сказала.", style_card);
        assert!(decision.contains("Мари: говорит отрывисто"));
        let patch = build_patch_judge_input(
            "Mary spoke.",
            "Мари сказал.",
            "Мари сказала.",
            "gender",
            style_card,
        );
        assert!(patch.contains("Мари: говорит отрывисто"));
    }

    #[test]
    fn tpm_bucket_throttles_when_over_50k() {
        let mgr = KeyManagerV106::new(
            1,
            KeyPoolConfig {
                min_interval: Duration::ZERO,
                max_tokens_per_minute: Some(50_000),
                ..Default::default()
            },
        );
        let t0 = std::time::Instant::now();
        match mgr.acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 30_000, t0) {
            AcquireOutcome::Ready { wait, .. } => assert_eq!(wait, Duration::ZERO),
            other => panic!("unexpected {other:?}"),
        }
        match mgr.acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 25_000, t0) {
            AcquireOutcome::Ready { wait, .. } => assert!(wait >= Duration::from_secs(59)),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_live_decision_response_shape() {
        let raw = r#"{
            "answers": {
                "gender_error": {"type": "noul", "noul": 0.972, "confidence": 0.972},
                "style_quality": {"type": "score", "score": 1.023, "confidence": 0.72}
            },
            "usage": {"total_input_tokens": 194, "total_output_tokens": 0}
        }"#;
        let parsed: DecisionResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.usage.total_output_tokens, 0);
        assert!(parsed.answers["gender_error"].noul.unwrap() > 0.97);
    }

    fn decision_report(probabilities: [f64; 5], style_score: f64) -> TranslationDecisionReport {
        TranslationDecisionReport {
            has_omission: probabilities[0],
            has_hallucination: probabilities[1],
            gender_error: probabilities[2],
            glossary_violation: probabilities[3],
            style_score,
            voice_score: Some(style_score),
            literal_idiom_or_missed_allusion: Some(0.0),
            needs_patch: probabilities[4],
            input_tokens: 0,
        }
    }

    fn complete_answers_json() -> DecisionResponse {
        serde_json::from_str(
            r#"{
                "answers": {
                    "has_omission": {"type": "noul", "noul": 0.1},
                    "has_hallucination": {"type": "noul", "noul": 0.1},
                    "gender_error": {"type": "noul", "noul": 0.1},
                    "glossary_violation": {"type": "noul", "noul": 0.1},
                    "style_quality": {"type": "score", "score": 2.9},
                    "needs_patch": {"type": "noul", "noul": 0.1}
                },
                "usage": {"total_input_tokens": 77, "total_output_tokens": 0}
            }"#,
        )
        .expect("fixture valid")
    }

    #[test]
    fn f31_has_issue_single_calibrated_aggregate_and_clamps() {
        let all_half = decision_report([0.50; 5], 3.0);
        assert!(
            !all_half.has_issue(0.55, 2.2),
            "5 axes x 0.50 must be false"
        );

        let one_axis = decision_report([0.56, 0.0, 0.0, 0.0, 0.0], 3.0);
        assert!(one_axis.has_issue(0.55, 2.2), "one axis 0.56 >= 0.55");

        let style_border = decision_report([0.0; 5], 2.2);
        assert!(
            !style_border.has_issue(0.55, 2.2),
            "style 2.2 is not below 2.2"
        );
        assert!(decision_report([0.0; 5], 2.19).has_issue(0.55, 2.2));

        // Clamp probabilities into [0, 1] and style into [0, 3].
        assert!(!decision_report([-0.5; 5], 3.0).has_issue(0.55, 2.2));
        assert!(decision_report([1.5, 0.0, 0.0, 0.0, 0.0], 3.0).has_issue(0.55, 2.2));
        assert!(!decision_report([0.0; 5], 4.0).has_issue(0.55, 2.2));
        assert!(decision_report([0.0; 5], -0.5).has_issue(0.55, 2.2));

        // Fail-closed on NaN anywhere.
        assert!(decision_report([f64::NAN, 0.0, 0.0, 0.0, 0.0], 3.0).has_issue(0.55, 2.2));
        assert!(decision_report([0.0; 5], f64::NAN).has_issue(0.55, 2.2));
        assert!(all_half.has_issue(f64::NAN, 2.2));
        assert!(all_half.has_issue(0.55, f64::NAN));

        // Live pilot calibration: heading with style=2.24, voice=1.76, low risk.
        let pilot_heading = TranslationDecisionReport {
            has_omission: 0.19,
            has_hallucination: 0.02,
            gender_error: 0.16,
            glossary_violation: 0.02,
            style_score: 2.24,
            voice_score: Some(1.76),
            literal_idiom_or_missed_allusion: Some(0.0),
            needs_patch: 0.09,
            input_tokens: 0,
        };
        assert!(!pilot_heading.has_issue(0.55, 2.2));
        let flat_voice = TranslationDecisionReport {
            voice_score: Some(1.40),
            ..pilot_heading
        };
        assert!(flat_voice.has_issue(0.55, 2.2));
        let missed_idiom = TranslationDecisionReport {
            literal_idiom_or_missed_allusion: Some(0.72),
            ..pilot_heading
        };
        assert!(missed_idiom.has_issue(0.55, 2.2));
    }

    #[test]
    fn t_b20_missing_voice_and_idiom_are_not_evaluated() {
        let parsed = parse_translation_decision(&complete_answers_json()).expect("complete ok");
        assert_eq!(parsed.voice_score, None);
        assert_eq!(parsed.literal_idiom_or_missed_allusion, None);
        assert!(!parsed.voice_evaluated());
        assert!(!parsed.idiom_evaluated());
        assert_eq!(
            parsed.missing_axes(),
            vec!["voice_score", "literal_idiom_or_missed_allusion"]
        );
        assert!((parsed.coverage() - 0.75).abs() < 1e-9);
        assert!(parsed.summary().contains("voice=n/a"), "{}", parsed.summary());
        assert!(parsed.summary().contains("idiom=n/a"), "{}", parsed.summary());
        // Missing voice is neither copied from style_score (2.9) nor 0.0.
        assert_ne!(parsed.voice_score, Some(2.9));
        assert_ne!(parsed.voice_score, Some(0.0));
        assert_ne!(parsed.literal_idiom_or_missed_allusion, Some(0.0));
        assert!(!parsed.has_issue(0.55, 2.2));
        assert!(!parsed.wants_helium_idiom_review(100, false));

        // A response with voice_score but no idiom axis reports 7/8 coverage.
        let mut with_voice = complete_answers_json();
        with_voice
            .answers
            .insert(
                "voice_score".to_string(),
                DecisionAnswer {
                    kind: "score".to_string(),
                    noul: None,
                    choice: None,
                    score: Some(1.5),
                    confidence: 0.8,
                    probabilities: HashMap::new(),
                },
            );
        let parsed = parse_translation_decision(&with_voice).expect("voice ok");
        assert_eq!(parsed.voice_score, Some(1.5));
        assert_eq!(parsed.literal_idiom_or_missed_allusion, None);
        assert_eq!(parsed.missing_axes(), vec!["literal_idiom_or_missed_allusion"]);
        assert!((parsed.coverage() - 0.875).abs() < 1e-9);
        assert!(parsed.wants_helium_idiom_review(100, false));
    }

    #[test]
    fn f30_empty_or_incomplete_decision_answers_fail_closed() {
        let empty: DecisionResponse = serde_json::from_str(r#"{"answers":{}}"#).unwrap();
        assert!(matches!(
            parse_translation_decision(&empty),
            Err(LlmError::InvalidResponse(_))
        ));
        assert!(matches!(
            parse_patch_judge(&empty),
            Err(LlmError::InvalidResponse(_))
        ));

        let mut partial = complete_answers_json();
        partial.answers.remove("needs_patch");
        assert!(parse_translation_decision(&partial).is_err());

        let mut missing_value = complete_answers_json();
        missing_value.answers.get_mut("gender_error").unwrap().noul = None;
        assert!(parse_translation_decision(&missing_value).is_err());

        let mut missing_style = complete_answers_json();
        missing_style
            .answers
            .get_mut("style_quality")
            .unwrap()
            .score = None;
        assert!(parse_translation_decision(&missing_style).is_err());

        let parsed = parse_translation_decision(&complete_answers_json()).expect("complete ok");
        assert_eq!(parsed.input_tokens, 77);
        assert!(!parsed.has_issue(0.55, 2.2));
    }

    #[test]
    fn f27_shared_manager_caps_three_keys_at_150k_tpm_and_second_client_sees_spend() {
        assert_eq!(
            crate::multi_key::gemini_free_tier_pool_config(3).max_tokens_per_minute,
            Some(50_000)
        );
        let cfg = KeyPoolConfig {
            min_interval: Duration::ZERO,
            ..crate::multi_key::gemini_free_tier_pool_config(3)
        };
        let manager = KeyManagerV106::new(3, cfg);
        let keys: Vec<KeySecret> = (0..3)
            .map(|idx| KeySecret::new(idx, format!("GEMINI_API_KEY_{}", idx + 1), "dummy"))
            .collect();
        let decision =
            GeminiDecisionClient::with_manager(keys, DEFAULT_DECISION_MODEL, None, manager.clone())
                .expect("decision client");
        let pool = crate::multi_key::MultiKeyProvider::new_shared(
            DEFAULT_DECISION_MODEL,
            Vec::<crate::MockProvider>::new(),
            manager.clone(),
        );
        let t0 = std::time::Instant::now();
        for _ in 0..9 {
            match decision
                .manager()
                .acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 16_000, t0)
            {
                AcquireOutcome::Ready { wait, .. } => assert_eq!(wait, Duration::ZERO),
                other => panic!("unexpected {other:?}"),
            }
        }
        let per_key: Vec<u64> = (0..3)
            .map(|idx| {
                decision
                    .manager()
                    .tokens_used_in_window(DEFAULT_DECISION_MODEL, idx, t0)
            })
            .collect();
        assert!(per_key.iter().all(|used| *used <= 50_000), "{per_key:?}");
        let total: u64 = per_key.iter().sum();
        assert!(total <= 150_000, "{total}");
        assert_eq!(total, 9 * 16_000);

        // The second client (shared pool) observes the first client's usage.
        match pool
            .manager()
            .acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 16_000, t0)
        {
            AcquireOutcome::Ready { wait, .. } => {
                assert!(wait >= Duration::from_secs(59), "{wait:?}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn f33_actual_usage_updates_window_and_oversized_request_is_rejected() {
        let manager = KeyManagerV106::new(
            1,
            KeyPoolConfig {
                min_interval: Duration::ZERO,
                max_tokens_per_minute: Some(50_000),
                ..Default::default()
            },
        );
        let t0 = std::time::Instant::now();
        match manager.acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 30_000, t0) {
            AcquireOutcome::Ready { wait, .. } => assert_eq!(wait, Duration::ZERO),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            manager.tokens_used_in_window(DEFAULT_DECISION_MODEL, 0, t0),
            30_000
        );
        manager.report_token_usage_at(DEFAULT_DECISION_MODEL, 0, 30_000, 60_000, t0);
        assert_eq!(
            manager.tokens_used_in_window(DEFAULT_DECISION_MODEL, 0, t0),
            60_000
        );
        match manager.acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 1_000, t0) {
            AcquireOutcome::Ready { wait, .. } => {
                assert!(wait >= Duration::from_secs(59), "{wait:?}");
            }
            other => panic!("unexpected {other:?}"),
        }
        match manager.acquire_with_tokens_at(DEFAULT_DECISION_MODEL, 60_000, t0) {
            AcquireOutcome::RequestExceedsTpmCap {
                estimated_tokens,
                cap,
            } => {
                assert_eq!(estimated_tokens, 60_000);
                assert_eq!(cap, 50_000);
            }
            other => panic!("unexpected {other:?}"),
        }
        // Pessimistic RU estimate is denser than ASCII.
        let ru = "я".repeat(1_000);
        let ascii = "a".repeat(1_000);
        assert!(
            crate::multi_key::estimate_request_tokens_pessimistic(&ru)
                > crate::multi_key::estimate_request_tokens_pessimistic(&ascii)
        );
    }

    struct LoopbackProxy {
        port: u16,
        requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl LoopbackProxy {
        fn start() -> Self {
            use std::io::{Read, Write};
            use std::net::TcpListener;
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::sync::{Arc, Mutex};

            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let requests_bg = requests.clone();
            let stop_bg = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            // Accepted sockets may inherit the polling listener's mode on Windows.
                            stream
                                .set_nonblocking(false)
                                .expect("blocking proxy request");
                            stream
                                .set_read_timeout(Some(Duration::from_secs(2)))
                                .expect("proxy read timeout");
                            let mut buf = Vec::new();
                            let mut chunk = [0u8; 4096];
                            let mut content_length = 0usize;
                            let mut headers_end: Option<usize> = None;
                            loop {
                                if let Some(pos) = headers_end {
                                    if buf.len() >= pos + 4 + content_length {
                                        break;
                                    }
                                } else if let Some(pos) =
                                    buf.windows(4).position(|w| w == b"\r\n\r\n")
                                {
                                    headers_end = Some(pos);
                                    let head = String::from_utf8_lossy(&buf[..pos]);
                                    for line in head.lines() {
                                        if let Some((name, value)) = line.split_once(':')
                                            && name.eq_ignore_ascii_case("content-length")
                                        {
                                            content_length = value.trim().parse().unwrap_or(0);
                                        }
                                    }
                                    if buf.len() >= pos + 4 + content_length {
                                        break;
                                    }
                                }
                                match stream.read(&mut chunk) {
                                    Ok(0) => panic!("truncated proxy request"),
                                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                                        continue;
                                    }
                                    Err(e) => panic!("proxy read failed: {e}"),
                                }
                            }
                            let request_line = String::from_utf8_lossy(&buf)
                                .lines()
                                .next()
                                .unwrap_or_default()
                                .to_string();
                            requests_bg.lock().unwrap().push(request_line.clone());
                            let body = if request_line.contains("/v1beta/decisions") {
                                r#"{"answers":{"has_omission":{"type":"noul","noul":0.1},"has_hallucination":{"type":"noul","noul":0.1},"gender_error":{"type":"noul","noul":0.1},"glossary_violation":{"type":"noul","noul":0.1},"style_quality":{"type":"score","score":2.9},"needs_patch":{"type":"noul","noul":0.1}},"usage":{"total_input_tokens":60000,"total_output_tokens":0}}"#
                            } else {
                                r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":2}}"#
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(response.as_bytes());
                            let _ = stream.flush();
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                requests,
                stop,
                handle: Some(handle),
            }
        }

        fn url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for LoopbackProxy {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    #[test]
    fn f36_proxy_waits_for_request_body() {
        use std::io::{Read, Write};
        let proxy = LoopbackProxy::start();
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .write_all(b"POST / HTTP/1.1\r\nContent-Length: 2\r\n\r\n{")
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(proxy.requests().is_empty());
        socket.write_all(b"}").unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(proxy.requests(), ["POST / HTTP/1.1"]);
    }

    #[tokio::test]
    async fn f36_explicit_gemini_proxy_routes_provider_and_decision_client() {
        use crate::provider::{CompletionRequest, RequestMetadata, ResponseFormat};
        use crate::{LlmProvider, OpenAiCompatibleConfig, OpenAiCompatibleProvider};

        let proxy = LoopbackProxy::start();
        let proxy_url = proxy.url();

        let cfg = OpenAiCompatibleConfig {
            base_url: "http://generativelanguage.googleapis.com/v1beta".to_string(),
            api_key_env: "GEMINI_API_KEY".to_string(),
            model: "gemini-2.5-flash".to_string(),
            timeout_seconds: 10,
            provider_max_attempts: 1,
            reasoning_mode: bookforge_core::ReasoningMode::Off,
            retry_after_policy: bookforge_core::RetryAfterPolicy::None,
            max_backoff_seconds: 1,
            max_idle_per_host: 1,
            json_mode: bookforge_core::JsonMode::PromptOnly,
        };
        let provider = OpenAiCompatibleProvider::new_with_cancel_and_proxy(
            cfg,
            tokio_util::sync::CancellationToken::new(),
            Some(&proxy_url),
        )
        .expect("provider builds")
        .with_bearer_credential(Some("dummy-key".to_string()));
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            provider.complete(CompletionRequest {
                system: "system".to_string(),
                user: "hello".to_string(),
                response_format: ResponseFormat::Text,
                temperature: 0.0,
                max_output_tokens: Some(16),
                metadata: RequestMetadata::default(),
            }),
        )
        .await
        .expect("provider request timed out")
        .expect("provider request through proxy succeeds");
        assert_eq!(response.content, "ok");

        let client = GeminiDecisionClient::new(
            vec![KeySecret::new(0, "GEMINI_API_KEY", "dummy-key")],
            DEFAULT_DECISION_MODEL,
            Some(&proxy_url),
        )
        .expect("decision client")
        .with_endpoint("http://generativelanguage.googleapis.com/v1beta/decisions");
        tokio::time::timeout(
            Duration::from_secs(10),
            client.decide("EN: hello", serde_json::json!({})),
        )
        .await
        .expect("decision request timed out")
        .expect("decision request through proxy succeeds");
        // F33: the provider-reported usage (60K) was written back into the
        // shared limiter window rather than keeping the small estimate.
        assert!(
            client.manager().tokens_used_in_window(
                DEFAULT_DECISION_MODEL,
                0,
                std::time::Instant::now()
            ) >= 60_000
        );

        // F33: an oversized decision request is rejected before any wire send.
        let oversized = "я".repeat(130_000);
        let error = client
            .decide(&oversized, serde_json::json!({}))
            .await
            .expect_err("oversized request must not be sent");
        assert!(matches!(error, LlmError::RequestTooLarge(_)), "{error:?}");

        let requests = proxy.requests();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(
            requests
                .iter()
                .any(|line| line.contains("generativelanguage.googleapis.com")
                    && line.contains(":generateContent")),
            "{requests:?}"
        );
        assert!(
            requests
                .iter()
                .any(|line| line.contains("/v1beta/decisions")),
            "{requests:?}"
        );
    }

    #[tokio::test]
    async fn decision_429_retry_after_waits_without_burning_wire_attempts() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = std::sync::Arc::clone(&hits);
        let server = tokio::spawn(async move {
            for idx in 0..2 {
                let (mut sock, _) = listener.accept().await.expect("accept");
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                hits_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let resp = if idx == 0 {
                    let body = r#"{"error":{"message":"Rate limit exceeded (limit: 50000 input tokens per minute)"}}"#;
                    format!(
                        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let body = r#"{"answers":{"has_omission":{"type":"noul","noul":0.1},"has_hallucination":{"type":"noul","noul":0.1},"gender_error":{"type":"noul","noul":0.1},"glossary_violation":{"type":"noul","noul":0.1},"style_quality":{"type":"score","score":2.9},"needs_patch":{"type":"noul","noul":0.1}},"usage":{"total_input_tokens":100,"total_output_tokens":0}}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let manager = KeyManagerV106::new(
            1,
            crate::multi_key::KeyPoolConfig {
                min_interval: Duration::ZERO,
                max_attempts_per_call: 2,
                max_tokens_per_minute: Some(50_000),
                ..Default::default()
            },
        );
        let client = GeminiDecisionClient::with_manager(
            vec![KeySecret::new(0, "GEMINI_API_KEY", "dummy-key")],
            DEFAULT_DECISION_MODEL,
            None,
            manager,
        )
        .expect("client")
        .with_endpoint(format!("http://127.0.0.1:{port}/v1beta/decisions"));

        let res = client
            .decide("EN: test", serde_json::json!({}))
            .await
            .expect("retries after 429 cooldown without exhausting wire attempts");
        assert_eq!(res.usage.total_input_tokens, 100);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
        server.await.expect("server");
    }
}
