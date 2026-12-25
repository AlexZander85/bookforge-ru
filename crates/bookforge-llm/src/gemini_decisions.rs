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
use crate::multi_key::{AcquireOutcome, KeyManagerV106, KeyPoolConfig, KeySecret};

pub const DECISIONS_ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta/decisions";
pub const DEFAULT_DECISION_MODEL: &str = "gemini-decision-2";
pub const FREE_TIER_TPM_PER_KEY: u64 = 50_000;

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
    pub needs_patch: f64,
    pub input_tokens: u64,
}

impl TranslationDecisionReport {
    pub fn has_issue(&self, min_risk: f64, min_style: f64) -> bool {
        self.needs_patch >= min_risk
            || self.has_omission >= min_risk
            || self.has_hallucination >= min_risk
            || self.gender_error >= min_risk
            || self.glossary_violation >= min_risk
            || self.style_score < min_style
    }

    pub fn summary(&self) -> String {
        format!(
            "style={:.2}/3 omission={:.2} halluc={:.2} gender={:.2} glossary={:.2} needs_patch={:.2}",
            self.style_score,
            self.has_omission,
            self.has_hallucination,
            self.gender_error,
            self.glossary_violation,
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
}

impl GeminiDecisionClient {
    pub fn new(
        keys: Vec<KeySecret>,
        model: impl Into<String>,
        explicit_proxy: Option<&str>,
    ) -> Result<Self, LlmError> {
        let client = build_gemini_http_client(explicit_proxy, 30)?;
        let cfg = KeyPoolConfig {
            min_interval: Duration::from_millis(320), // 200 RPM per key
            max_tokens_per_minute: Some(FREE_TIER_TPM_PER_KEY),
            max_attempts_per_call: (keys.len() * 2).max(3),
            ..Default::default()
        };
        let max_attempts = cfg.max_attempts_per_call;
        let manager = KeyManagerV106::new(keys.len(), cfg);
        Ok(Self {
            client,
            keys,
            manager,
            model: model.into(),
            max_attempts,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    pub async fn decide(
        &self,
        input_text: &str,
        questions: Value,
    ) -> Result<DecisionResponse, LlmError> {
        // Rough conservative token estimate (UTF-8 chars / 3 + questions overhead)
        let est_tokens = (input_text.chars().count() as u64 / 3)
            .saturating_add(questions.to_string().chars().count() as u64 / 4)
            .max(120);

        let body = json!({
            "model": self.model,
            "input": [{ "type": "text", "text": input_text }],
            "questions": questions,
        });

        let mut last_err = String::new();
        for _ in 0..self.max_attempts {
            let (key_idx, wait) = match self.manager.acquire_with_tokens(&self.model, est_tokens) {
                AcquireOutcome::Ready { key_idx, wait } => (key_idx, wait),
                AcquireOutcome::AllCoolingDown { shortest_wait } => {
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
            };
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let resp = self
                .client
                .post(DECISIONS_ENDPOINT)
                .header("x-goog-api-key", self.keys[key_idx].expose())
                .json(&body)
                .send()
                .await;
            match resp {
                Ok(r) if r.status().is_success() => {
                    let parsed: DecisionResponse = r.json().await.map_err(LlmError::Http)?;
                    self.manager.report_success(&self.model, key_idx);
                    return Ok(parsed);
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    let text = r.text().await.unwrap_or_default();
                    let err_msg = format!("HTTP {status}: {text}");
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
                "instructions": "Rate the natural literary Russian translation quality.",
                "criteria": [
                    "Broken or mistranslated",
                    "Major error or heavy translationese",
                    "Minor flaw or slightly stiff phrasing",
                    "Natural publishable Russian"
                ]
            },
            "needs_patch": {
                "type": "noul",
                "instructions": "Does RU need a targeted editorial patch to fix a real error or awkward calque?"
            }
        });
        let resp = self.decide(&input, questions).await?;
        let noul = |k: &str| resp.answers.get(k).and_then(|a| a.noul).unwrap_or(0.0);
        let style_score = resp
            .answers
            .get("style_quality")
            .and_then(|a| a.score)
            .unwrap_or(3.0);
        Ok(TranslationDecisionReport {
            has_omission: noul("has_omission"),
            has_hallucination: noul("has_hallucination"),
            gender_error: noul("gender_error"),
            glossary_violation: noul("glossary_violation"),
            style_score,
            needs_patch: noul("needs_patch"),
            input_tokens: resp.usage.total_input_tokens,
        })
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
        let p = resp
            .answers
            .get("approve_patch")
            .and_then(|a| a.noul)
            .unwrap_or(0.0);
        Ok((p >= 0.5, p))
    }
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
}
