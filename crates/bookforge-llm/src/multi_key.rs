//! Smart opt-in Gemini / API Multi-Key Rotator (`KeyManagerV106`) ported from
//! `d:\translator\new\app\core\rate_limits.py`.
//!
//! Designed for rotating across multiple free-tier Gemini API keys (or any
//! multi-key pool) when not using a paid single-key endpoint like Token Harbor:
//! - Auto-discovers `GEMINI_API_KEYS` (comma-separated) or `GEMINI_API_KEY`,
//!   `GEMINI_API_KEY_2`, `GEMINI_API_KEY_3`, ... without ever logging secrets.
//! - Per-`(model, key_idx)` rate-limit window, cooldown, and daily quota state.
//! - Single penalty per HTTP 429 / quota failure (no double-penalizing).
//! - Distinguishes transient RPM/TPM 429 from daily RPD/free-tier exhaustion.
//! - Includes a global `CircuitBreaker` (`Closed` → `Open` 300s → `HalfOpen`).
//! - Fails cleanly with `LlmError::QuotaExhausted` when every key in the pool
//!   is exhausted so callers exit with code 3 instead of writing `EN-FALLBACK`.

use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use crate::{CompletionRequest, CompletionResponse, LlmError, LlmProvider, ProviderCapabilities};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyErrorClass {
    Unauthorized,
    PaymentRequired,
    ModelNotFound,
    QuotaExhausted,
    RateLimited,
    RequestInvalid,
    TransientUpstream,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedError {
    pub class: KeyErrorClass,
    pub is_daily_quota: bool,
    pub is_retryable: bool,
    pub retry_after_secs: Option<f64>,
}

/// Non-secret metadata about a discovered API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredKeyMeta {
    pub index: usize,
    pub source_env: String,
    pub length: usize,
}

/// Secret-holding key entry whose `Debug` redacts the credential value.
#[derive(Clone)]
pub struct KeySecret {
    pub meta: DiscoveredKeyMeta,
    secret: String,
}

impl std::fmt::Debug for KeySecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeySecret")
            .field("index", &self.meta.index)
            .field("source_env", &self.meta.source_env)
            .field("length", &self.meta.length)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl KeySecret {
    pub fn new(index: usize, source_env: impl Into<String>, secret: impl Into<String>) -> Self {
        let s = secret.into().trim().to_string();
        Self {
            meta: DiscoveredKeyMeta {
                index,
                source_env: source_env.into(),
                length: s.len(),
            },
            secret: s,
        }
    }

    pub fn expose(&self) -> &str {
        &self.secret
    }
}

/// Auto-discovers Gemini API keys from environment variables without printing values.
/// Priority: `GEMINI_API_KEYS` (comma/semicolon-separated) + `GEMINI_API_KEY`,
/// `GEMINI_API_KEY_1..=30`, deduplicated while preserving discovery order.
pub fn discover_gemini_keys_from_env() -> Vec<KeySecret> {
    let mut raw: Vec<(String, String)> = Vec::new();
    if let Ok(list) = std::env::var("GEMINI_API_KEYS") {
        for (i, part) in list.split([',', ';']).enumerate() {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                raw.push((format!("GEMINI_API_KEYS[{i}]"), trimmed.to_string()));
            }
        }
    }
    if let Ok(single) = std::env::var("GEMINI_API_KEY") {
        let trimmed = single.trim();
        if !trimmed.is_empty() {
            raw.push(("GEMINI_API_KEY".to_string(), trimmed.to_string()));
        }
    }
    for n in 1..=30 {
        let name = format!("GEMINI_API_KEY_{n}");
        if let Ok(val) = std::env::var(&name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                raw.push((name, trimmed.to_string()));
            }
        }
    }
    dedupe_keys(raw)
}

fn dedupe_keys(raw: Vec<(String, String)>) -> Vec<KeySecret> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (env_name, secret) in raw {
        if seen.insert(secret.clone()) {
            let idx = out.len();
            out.push(KeySecret::new(idx, env_name, secret));
        }
    }
    out
}

/// Explicit day-window markers that distinguish a daily RPD quota ban from a
/// transient per-minute RPM/TPM 429. Without one of these, a 429 is treated as
/// a short `RateLimited` cooldown instead of a 6-hour ban (F28).
fn has_explicit_day_marker(low: &str) -> bool {
    [
        "per day",
        "per-day",
        "per_day",
        "perday",
        "daily",
        "rpd",
        "quota per day",
        "requests per day",
        "tokens per day",
    ]
    .iter()
    .any(|marker| low.contains(marker))
}

pub fn is_daily_quota_error(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    let quotaish = low.contains("quota")
        || low.contains("resource_exhausted")
        || low.contains("free_tier")
        || low.contains("exhaust")
        || low.contains("limit");
    quotaish && (has_explicit_day_marker(&low) || low.contains("daily limit"))
}

/// Pessimistic input-token estimate used before a response arrives (RU/JSON
/// text tokenizes denser than 4 chars/token). Reconciled with the provider's
/// reported usage afterwards (`F33`).
pub fn estimate_request_tokens_pessimistic(text: &str) -> u64 {
    let chars = text.chars().count() as u64;
    let ascii = text.chars().filter(char::is_ascii).count() as u64;
    let non_ascii = chars.saturating_sub(ascii);
    (ascii / 3 + non_ascii / 2 + 1).max(1)
}

pub fn is_transient_error(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    [
        "429",
        "rate limit",
        "resource exhausted",
        "tokens per minute",
        "tpm",
        "internal",
        "server error",
        "unavailable",
        "temporarily",
        "deadline",
        "timeout",
        "connection",
        "error sending request",
        "connection reset",
        "broken pipe",
        "503",
        "502",
        "504",
    ]
    .iter()
    .any(|needle| low.contains(needle))
}

fn is_per_minute_rate_limit(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    [
        "per minute",
        "per-minute",
        "per_minute",
        "tokens per minute",
        "requests per minute",
        "tpm",
        "rpm",
    ]
    .iter()
    .any(|needle| low.contains(needle))
}

pub fn parse_retry_after_seconds(msg: &str) -> Option<f64> {
    let low = msg.to_ascii_lowercase();
    for marker in [
        "retry-after",
        "retry_after",
        "retry after",
        "resets in",
        "reset_seconds",
        "retrydelay",
    ] {
        if let Some(pos) = low.find(marker) {
            let tail = &low[pos + marker.len()..];
            let digits: String = tail
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(secs) = digits.parse::<u64>()
                && secs > 0
            {
                return Some(secs as f64);
            }
        }
    }
    None
}

pub fn classify_key_error(msg: &str) -> ClassifiedError {
    let low = msg.to_ascii_lowercase();
    let retry_after_secs = parse_retry_after_seconds(msg);

    if low.contains("401")
        || low.contains("unauthorized")
        || low.contains("invalid api key")
        || low.contains("invalid authentication")
    {
        return ClassifiedError {
            class: KeyErrorClass::Unauthorized,
            is_daily_quota: false,
            is_retryable: false,
            retry_after_secs,
        };
    }
    if low.contains("402") || low.contains("payment required") || low.contains("billing") {
        return ClassifiedError {
            class: KeyErrorClass::PaymentRequired,
            is_daily_quota: true,
            is_retryable: false,
            retry_after_secs,
        };
    }
    if low.contains("404") || low.contains("model not found") {
        return ClassifiedError {
            class: KeyErrorClass::ModelNotFound,
            is_daily_quota: false,
            is_retryable: false,
            retry_after_secs,
        };
    }
    if is_daily_quota_error(msg) {
        return ClassifiedError {
            class: KeyErrorClass::QuotaExhausted,
            is_daily_quota: true,
            is_retryable: false,
            retry_after_secs,
        };
    }
    if low.contains("429") || low.contains("rate limit") || low.contains("resource exhausted") {
        return ClassifiedError {
            class: KeyErrorClass::RateLimited,
            is_daily_quota: false,
            is_retryable: true,
            retry_after_secs,
        };
    }
    if low.contains("400") || low.contains("invalid_request_error") || low.contains("bad request") {
        return ClassifiedError {
            class: KeyErrorClass::RequestInvalid,
            is_daily_quota: false,
            is_retryable: false,
            retry_after_secs,
        };
    }
    if is_transient_error(msg) {
        return ClassifiedError {
            class: KeyErrorClass::TransientUpstream,
            is_daily_quota: false,
            is_retryable: true,
            retry_after_secs,
        };
    }
    ClassifiedError {
        class: KeyErrorClass::Unknown,
        is_daily_quota: false,
        is_retryable: false,
        retry_after_secs,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Debug)]
struct CircuitBreaker {
    state: CircuitState,
    consecutive_429: u32,
    opened_at: Option<Instant>,
    open_duration: Duration,
    trip_threshold: u32,
}

impl CircuitBreaker {
    fn new(trip_threshold: u32, open_duration: Duration) -> Self {
        Self {
            state: CircuitState::Closed,
            consecutive_429: 0,
            opened_at: None,
            open_duration,
            trip_threshold,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        if self.state == CircuitState::Open {
            if self
                .opened_at
                .is_some_and(|t| now.duration_since(t) >= self.open_duration)
            {
                self.state = CircuitState::HalfOpen;
                self.consecutive_429 = 0;
                return true;
            }
            return false;
        }
        true
    }

    fn on_429(&mut self, now: Instant) {
        self.consecutive_429 += 1;
        if self.consecutive_429 >= self.trip_threshold && self.state != CircuitState::Open {
            self.state = CircuitState::Open;
            self.opened_at = Some(now);
        }
    }

    fn on_success(&mut self) {
        if self.state == CircuitState::HalfOpen {
            self.state = CircuitState::Closed;
        }
        self.consecutive_429 = 0;
    }
}

#[derive(Debug, Clone, Default)]
struct ModelKeyState {
    last_used: Option<Instant>,
    cooldown_until: Option<Instant>,
    daily_exhausted_until: Option<Instant>,
    invalid: bool,
    successes: u64,
    errors: u64,
    rate_limit_hits: u64,
    /// Sliding 60-second `(timestamp, tokens)` ledger for TPM-capped endpoints
    /// such as `gemini-decision-2` (50,000 TPM per free-tier key).
    token_window: VecDeque<(Instant, u64)>,
    /// Sliding 60-second request timestamps for explicit RPM caps.
    request_window: VecDeque<Instant>,
    /// Sliding 24-hour request timestamps for explicit RPD caps.
    day_window: VecDeque<Instant>,
}

/// Model-aware per-(model, key) limits for endpoints whose quotas differ from
/// the default 50K TPM free-tier Gemini pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelLimitProfile {
    /// Exact model ID this profile applies to (configured, never guessed).
    pub model: String,
    pub min_interval: Option<Duration>,
    pub max_requests_per_minute: Option<u32>,
    pub max_tokens_per_minute: Option<u64>,
    pub max_requests_per_day: Option<u32>,
}

impl ModelLimitProfile {
    /// Gemini Helium profile (H7-03): 5 RPM / 250K TPM / 20 RPD per key. The
    /// model ID is supplied by the caller because Google AI Studio model IDs
    /// change between previews and must stay configurable.
    pub fn gemini_helium(model: impl Into<String>) -> Self {
        Self {
            model: model.into().trim().to_string(),
            min_interval: Some(Duration::from_secs(12)),
            max_requests_per_minute: Some(GEMINI_HELIUM_RPM_PER_KEY),
            max_tokens_per_minute: Some(GEMINI_HELIUM_TPM_PER_KEY),
            max_requests_per_day: Some(GEMINI_HELIUM_RPD_PER_KEY),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveKeyLimits {
    pub min_interval: Duration,
    pub max_requests_per_minute: Option<u32>,
    pub max_tokens_per_minute: Option<u64>,
    pub max_requests_per_day: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct KeyPoolConfig {
    /// Minimum spacing between consecutive requests on the same `(model, key_idx)`.
    pub min_interval: Duration,
    /// Cooldown after a transient 429 when the provider omits `Retry-After`.
    pub default_429_cooldown: Duration,
    /// How long a key stays sidelined after daily free-tier quota exhaustion.
    pub daily_quota_cooldown: Duration,
    /// Max number of rotation attempts across keys per single call.
    pub max_attempts_per_call: usize,
    /// Optional sliding 60-second tokens-per-minute cap per `(model, key_idx)`.
    pub max_tokens_per_minute: Option<u64>,
    /// Optional sliding 60-second requests-per-minute cap per `(model, key_idx)`.
    pub max_requests_per_minute: Option<u32>,
    /// Optional sliding 24-hour requests-per-day cap per `(model, key_idx)`.
    pub max_requests_per_day: Option<u32>,
    /// Model-specific overrides matched by exact model ID.
    pub model_profiles: Vec<ModelLimitProfile>,
    /// Global circuit breaker open duration.
    pub circuit_open_duration: Duration,
}

impl Default for KeyPoolConfig {
    fn default() -> Self {
        Self {
            min_interval: Duration::from_millis(1200),
            default_429_cooldown: Duration::from_secs(20),
            daily_quota_cooldown: Duration::from_secs(6 * 3600),
            max_attempts_per_call: 6,
            max_tokens_per_minute: None,
            max_requests_per_minute: None,
            max_requests_per_day: None,
            model_profiles: Vec::new(),
            circuit_open_duration: Duration::from_secs(300),
        }
    }
}

impl KeyPoolConfig {
    pub fn effective_limits(&self, model: &str) -> EffectiveKeyLimits {
        let profile = self
            .model_profiles
            .iter()
            .find(|profile| profile.model == model);
        EffectiveKeyLimits {
            min_interval: profile
                .and_then(|p| p.min_interval)
                .unwrap_or(self.min_interval),
            max_requests_per_minute: profile
                .and_then(|p| p.max_requests_per_minute)
                .or(self.max_requests_per_minute),
            max_tokens_per_minute: profile
                .and_then(|p| p.max_tokens_per_minute)
                .or(self.max_tokens_per_minute),
            max_requests_per_day: profile
                .and_then(|p| p.max_requests_per_day)
                .or(self.max_requests_per_day),
        }
    }
}

/// Official free-tier Gemini limit per key (`50K TPM`, `200 RPM`).
pub const GEMINI_FREE_TIER_TPM_PER_KEY: u64 = 50_000;
pub const GEMINI_HELIUM_RPM_PER_KEY: u32 = 5;
pub const GEMINI_HELIUM_TPM_PER_KEY: u64 = 250_000;
pub const GEMINI_HELIUM_RPD_PER_KEY: u32 = 20;
pub const GEMINI_HELIUM_MODEL_ENV: &str = "BOOKFORGE_GEMINI_HELIUM_MODEL";

/// Shared key-pool configuration for free-tier Gemini keys: 50K TPM sliding
/// window per key, 320 ms spacing (~200 RPM) and bounded rotation attempts.
pub fn gemini_free_tier_pool_config(total_keys: usize) -> KeyPoolConfig {
    KeyPoolConfig {
        min_interval: Duration::from_millis(320),
        max_tokens_per_minute: Some(GEMINI_FREE_TIER_TPM_PER_KEY),
        max_attempts_per_call: (total_keys * 2).max(3),
        ..Default::default()
    }
}

/// Resolve the configured Gemini Helium model ID from an explicit flag or
/// `BOOKFORGE_GEMINI_HELIUM_MODEL`. No unverified model ID is hardcoded.
pub fn resolve_gemini_helium_model(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var(GEMINI_HELIUM_MODEL_ENV)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

/// Key pool with a model-aware Gemini Helium profile layered over the regular
/// 50K TPM free-tier base. Other models in the same manager (for example
/// `gemini-decision-2`) keep the 50K TPM pool and are not blocked by Helium's
/// 20 RPD window.
pub fn gemini_helium_pool_config(total_keys: usize, model: impl Into<String>) -> KeyPoolConfig {
    let mut config = gemini_free_tier_pool_config(total_keys);
    let model = model.into().trim().to_string();
    if !model.is_empty() {
        config
            .model_profiles
            .push(ModelLimitProfile::gemini_helium(model));
    }
    config
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPoolSnapshot {
    pub key_index: usize,
    pub model: String,
    pub successes: u64,
    pub errors: u64,
    pub rate_limit_hits: u64,
    pub daily_exhausted: bool,
    pub invalid: bool,
    pub cooling_down: bool,
}

#[derive(Debug)]
pub enum AcquireOutcome {
    Ready {
        key_idx: usize,
        wait: Duration,
    },
    AllCoolingDown {
        shortest_wait: Duration,
    },
    AllExhausted {
        model: String,
        total_keys: usize,
    },
    CircuitOpen,
    /// A single request can never fit inside one key's per-minute token cap,
    /// so it is rejected before any wire send instead of looping forever.
    RequestExceedsTpmCap {
        estimated_tokens: u64,
        cap: u64,
    },
}

struct PoolInner {
    total_keys: usize,
    config: KeyPoolConfig,
    states: HashMap<(String, usize), ModelKeyState>,
    breakers: HashMap<String, CircuitBreaker>,
    cursor: usize,
}

/// Thread-safe per-`(model, key_idx)` rate limiter & key rotator (`KeyManagerV106`).
#[derive(Clone)]
pub struct KeyManagerV106 {
    inner: Arc<Mutex<PoolInner>>,
}

impl std::fmt::Debug for KeyManagerV106 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyManagerV106").finish_non_exhaustive()
    }
}

impl KeyManagerV106 {
    pub fn new(total_keys: usize, config: KeyPoolConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PoolInner {
                total_keys,
                config,
                states: HashMap::new(),
                breakers: HashMap::new(),
                cursor: 0,
            })),
        }
    }

    pub fn acquire(&self, model: &str) -> AcquireOutcome {
        self.acquire_with_tokens_at(model, 0, Instant::now())
    }

    pub fn acquire_with_tokens(&self, model: &str, estimated_tokens: u64) -> AcquireOutcome {
        self.acquire_with_tokens_at(model, estimated_tokens, Instant::now())
    }

    pub fn acquire_at(&self, model: &str, now: Instant) -> AcquireOutcome {
        self.acquire_with_tokens_at(model, 0, now)
    }

    pub fn acquire_with_tokens_at(
        &self,
        model: &str,
        estimated_tokens: u64,
        now: Instant,
    ) -> AcquireOutcome {
        let mut g = self.inner.lock().expect("key pool lock");
        if g.total_keys == 0 {
            return AcquireOutcome::AllExhausted {
                model: model.to_string(),
                total_keys: 0,
            };
        }
        let open_dur = g.config.circuit_open_duration;
        let breaker = g
            .breakers
            .entry(model.to_string())
            .or_insert_with(|| CircuitBreaker::new(3, open_dur));
        if !breaker.allow(now) {
            return AcquireOutcome::CircuitOpen;
        }

        let total = g.total_keys;
        let limits = g.config.effective_limits(model);
        let min_interval = limits.min_interval;
        let tpm_cap = limits.max_tokens_per_minute;
        let rpm_cap = limits.max_requests_per_minute;
        let rpd_cap = limits.max_requests_per_day;
        if let Some(cap) = tpm_cap
            && estimated_tokens > cap
        {
            return AcquireOutcome::RequestExceedsTpmCap {
                estimated_tokens,
                cap,
            };
        }
        let window_len = Duration::from_secs(60);
        let day_len = Duration::from_secs(24 * 3600);
        let start = g.cursor % total;

        let mut best_ready: Option<(usize, Duration, u64)> = None;
        let mut shortest_cooldown: Option<Duration> = None;
        let mut dead_keys = 0usize;

        for off in 0..total {
            let idx = (start + off) % total;
            let st = g.states.entry((model.to_string(), idx)).or_default();

            if st.daily_exhausted_until.is_some_and(|until| until <= now) {
                st.daily_exhausted_until = None;
            }
            if st.invalid || st.daily_exhausted_until.is_some_and(|until| until > now) {
                dead_keys += 1;
                continue;
            }
            while st
                .day_window
                .front()
                .is_some_and(|ts| now.saturating_duration_since(*ts) >= day_len)
            {
                st.day_window.pop_front();
            }
            if let Some(cap) = rpd_cap
                && st.day_window.len() >= cap as usize
            {
                let reset = st
                    .day_window
                    .front()
                    .map(|ts| *ts + day_len)
                    .unwrap_or(now + day_len);
                st.daily_exhausted_until = Some(
                    st.daily_exhausted_until
                        .map_or(reset, |until| until.max(reset)),
                );
                dead_keys += 1;
                continue;
            }
            if let Some(until) = st.cooldown_until {
                if until > now {
                    let rem = until.duration_since(now);
                    shortest_cooldown = Some(match shortest_cooldown {
                        Some(cur) => cur.min(rem),
                        None => rem,
                    });
                    continue;
                }
                st.cooldown_until = None;
            }
            while st
                .token_window
                .front()
                .is_some_and(|(ts, _)| now.duration_since(*ts) >= window_len)
            {
                st.token_window.pop_front();
            }
            while st
                .request_window
                .front()
                .is_some_and(|ts| now.saturating_duration_since(*ts) >= window_len)
            {
                st.request_window.pop_front();
            }
            let used_tokens: u64 = st.token_window.iter().map(|(_, t)| *t).sum();
            let mut wait = st
                .last_used
                .map(|last| min_interval.saturating_sub(now.duration_since(last)))
                .unwrap_or(Duration::ZERO);
            if let Some(cap) = tpm_cap
                && estimated_tokens > 0
                && used_tokens + estimated_tokens > cap
            {
                let tpm_wait = st
                    .token_window
                    .front()
                    .map(|(ts, _)| window_len.saturating_sub(now.saturating_duration_since(*ts)))
                    .unwrap_or(Duration::from_secs(5));
                wait = wait.max(tpm_wait);
            }
            if let Some(cap) = rpm_cap
                && st.request_window.len() >= cap as usize
            {
                let rpm_wait = st
                    .request_window
                    .front()
                    .map(|ts| window_len.saturating_sub(now.saturating_duration_since(*ts)))
                    .unwrap_or(window_len);
                wait = wait.max(rpm_wait);
            }
            let score = used_tokens + st.successes + st.errors;
            match best_ready {
                None => best_ready = Some((idx, wait, score)),
                Some((_, bw, bs)) if (wait, score) < (bw, bs) => {
                    best_ready = Some((idx, wait, score))
                }
                _ => {}
            }
        }

        if let Some((key_idx, wait, _)) = best_ready {
            if let Some(st) = g.states.get_mut(&(model.to_string(), key_idx)) {
                let ts = now + wait;
                st.last_used = Some(ts);
                if estimated_tokens > 0 && tpm_cap.is_some() {
                    st.token_window.push_back((ts, estimated_tokens));
                }
                if rpm_cap.is_some() {
                    st.request_window.push_back(ts);
                }
                if rpd_cap.is_some() {
                    st.day_window.push_back(ts);
                }
            }
            g.cursor = (key_idx + 1) % total;
            return AcquireOutcome::Ready { key_idx, wait };
        }
        if dead_keys >= total {
            return AcquireOutcome::AllExhausted {
                model: model.to_string(),
                total_keys: total,
            };
        }
        AcquireOutcome::AllCoolingDown {
            shortest_wait: shortest_cooldown.unwrap_or(g.config.default_429_cooldown),
        }
    }

    pub fn report_success(&self, model: &str, key_idx: usize) {
        let mut g = self.inner.lock().expect("key pool lock");
        if let Some(breaker) = g.breakers.get_mut(model) {
            breaker.on_success();
        }
        let st = g.states.entry((model.to_string(), key_idx)).or_default();
        st.successes += 1;
        st.cooldown_until = None;
    }

    /// Applies a **single** penalty for one failed request on `(model, key_idx)`.
    pub fn report_error(&self, model: &str, key_idx: usize, err_msg: &str) -> ClassifiedError {
        self.report_error_at(model, key_idx, err_msg, Instant::now())
    }

    pub fn report_error_at(
        &self,
        model: &str,
        key_idx: usize,
        err_msg: &str,
        now: Instant,
    ) -> ClassifiedError {
        let classified = classify_key_error(err_msg);
        let mut g = self.inner.lock().expect("key pool lock");
        let default_cd = g.config.default_429_cooldown;
        let daily_cd = g.config.daily_quota_cooldown;
        let open_dur = g.config.circuit_open_duration;

        // Transient per-minute TPM/RPM 429s with `retry-after` use per-key
        // cooldown instead of slamming the circuit breaker shut.
        if classified.class == KeyErrorClass::RateLimited
            && classified.retry_after_secs.is_none()
            && !is_per_minute_rate_limit(err_msg)
        {
            g.breakers
                .entry(model.to_string())
                .or_insert_with(|| CircuitBreaker::new(3, open_dur))
                .on_429(now);
        }

        let st = g.states.entry((model.to_string(), key_idx)).or_default();
        st.errors += 1;
        match classified.class {
            KeyErrorClass::Unauthorized | KeyErrorClass::PaymentRequired => {
                st.invalid = true;
            }
            KeyErrorClass::QuotaExhausted => {
                st.rate_limit_hits += 1;
                let secs = classified
                    .retry_after_secs
                    .map(|s| Duration::from_secs_f64(s.max(60.0)))
                    .unwrap_or(daily_cd);
                st.daily_exhausted_until = Some(now + secs);
            }
            KeyErrorClass::RateLimited => {
                st.rate_limit_hits += 1;
                let secs = classified
                    .retry_after_secs
                    .map(|s| Duration::from_secs_f64(s.clamp(1.0, 300.0)))
                    .unwrap_or(default_cd);
                st.cooldown_until = Some(now + secs);
            }
            KeyErrorClass::TransientUpstream => {
                let secs = classified
                    .retry_after_secs
                    .map(|s| Duration::from_secs_f64(s.clamp(1.0, 60.0)))
                    .unwrap_or(Duration::from_secs(3));
                st.cooldown_until = Some(now + secs);
            }
            _ => {}
        }
        classified
    }

    pub fn max_attempts_per_call(&self) -> usize {
        let g = self.inner.lock().expect("key pool lock");
        g.config.max_attempts_per_call.max(1)
    }

    /// Reconciles a previously reserved pessimistic estimate with the
    /// provider-reported actual input tokens for that same request (`F33`).
    pub fn report_token_usage(
        &self,
        model: &str,
        key_idx: usize,
        estimated_tokens: u64,
        actual_tokens: u64,
    ) {
        self.report_token_usage_at(
            model,
            key_idx,
            estimated_tokens,
            actual_tokens,
            Instant::now(),
        );
    }

    pub fn report_token_usage_at(
        &self,
        model: &str,
        key_idx: usize,
        estimated_tokens: u64,
        actual_tokens: u64,
        now: Instant,
    ) {
        if actual_tokens == 0 {
            return;
        }
        let mut g = self.inner.lock().expect("key pool lock");
        let Some(st) = g.states.get_mut(&(model.to_string(), key_idx)) else {
            return;
        };
        if let Some(entry) = st
            .token_window
            .iter_mut()
            .rev()
            .find(|(_, tokens)| *tokens == estimated_tokens)
        {
            entry.1 = actual_tokens;
        } else {
            st.token_window.push_back((now, actual_tokens));
        }
    }

    /// Tokens currently counted inside the sliding 60-second window for the
    /// given `(model, key_idx)` (prunes expired entries).
    pub fn tokens_used_in_window(&self, model: &str, key_idx: usize, now: Instant) -> u64 {
        let mut g = self.inner.lock().expect("key pool lock");
        let Some(st) = g.states.get_mut(&(model.to_string(), key_idx)) else {
            return 0;
        };
        while st
            .token_window
            .front()
            .is_some_and(|(ts, _)| now.duration_since(*ts) >= Duration::from_secs(60))
        {
            st.token_window.pop_front();
        }
        st.token_window.iter().map(|(_, tokens)| *tokens).sum()
    }

    pub fn snapshot(&self, model: &str) -> Vec<KeyPoolSnapshot> {
        let now = Instant::now();
        let g = self.inner.lock().expect("key pool lock");
        (0..g.total_keys)
            .map(|idx| {
                let st = g.states.get(&(model.to_string(), idx));
                KeyPoolSnapshot {
                    key_index: idx,
                    model: model.to_string(),
                    successes: st.map_or(0, |s| s.successes),
                    errors: st.map_or(0, |s| s.errors),
                    rate_limit_hits: st.map_or(0, |s| s.rate_limit_hits),
                    daily_exhausted: st
                        .and_then(|s| s.daily_exhausted_until)
                        .is_some_and(|u| u > now),
                    invalid: st.is_some_and(|s| s.invalid),
                    cooling_down: st.and_then(|s| s.cooldown_until).is_some_and(|u| u > now),
                }
            })
            .collect()
    }
}

/// Opt-in multi-key `LlmProvider` wrapper for free-tier Gemini key pools.
/// Never falls back to `EN-FALLBACK`; returns `LlmError::Provider` prefixed
/// with `QUOTA_EXHAUSTED:` when all keys hit daily quota or billing limits.
pub struct MultiKeyProvider<P> {
    model: String,
    providers: Arc<Vec<P>>,
    manager: KeyManagerV106,
    max_attempts: usize,
}

impl<P> Clone for MultiKeyProvider<P> {
    fn clone(&self) -> Self {
        Self {
            model: self.model.clone(),
            providers: Arc::clone(&self.providers),
            manager: self.manager.clone(),
            max_attempts: self.max_attempts,
        }
    }
}

impl<P: LlmProvider> MultiKeyProvider<P> {
    pub fn new(model: impl Into<String>, providers: Vec<P>, config: KeyPoolConfig) -> Self {
        let max_attempts = config.max_attempts_per_call.max(1);
        let manager = KeyManagerV106::new(providers.len(), config);
        Self {
            model: model.into(),
            providers: Arc::new(providers),
            manager,
            max_attempts,
        }
    }

    /// Build a rotator over an already-created shared key manager so translate,
    /// review-job and `gemini-decision-2` spend one 50K TPM window per key (F27).
    pub fn new_shared(
        model: impl Into<String>,
        providers: Vec<P>,
        manager: KeyManagerV106,
    ) -> Self {
        let max_attempts = manager.max_attempts_per_call();
        Self {
            model: model.into(),
            providers: Arc::new(providers),
            manager,
            max_attempts,
        }
    }

    pub fn map_providers<F>(self, f: F) -> Self
    where
        P: Clone,
        F: FnMut(P) -> P,
    {
        let mapped = self.providers.iter().cloned().map(f).collect();
        Self {
            model: self.model,
            providers: Arc::new(mapped),
            manager: self.manager,
            max_attempts: self.max_attempts,
        }
    }

    pub fn manager(&self) -> &KeyManagerV106 {
        &self.manager
    }

    pub fn key_count(&self) -> usize {
        self.providers.len()
    }
}

fn is_quota_fallback_error(err: &LlmError) -> bool {
    crate::is_quota_exhausted_error(err)
        || classify_key_error(&err.to_string()).class == KeyErrorClass::QuotaExhausted
}

/// Wraps a review/patch provider (typically Gemini Helium) with the draft
/// provider: on `QUOTA_EXHAUSTED` or a daily 429 the first failure latches the
/// fallback so every remaining request goes straight to the draft provider
/// (H7-04).
pub struct QuotaFallbackProvider<P, F> {
    primary: P,
    fallback: F,
    fallback_used: Arc<AtomicBool>,
}

impl<P, F> QuotaFallbackProvider<P, F> {
    pub fn new(primary: P, fallback: F) -> Self {
        Self {
            primary,
            fallback,
            fallback_used: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn fallback_used(&self) -> bool {
        self.fallback_used.load(Ordering::SeqCst)
    }
}

impl<P: LlmProvider, F: LlmProvider> LlmProvider for QuotaFallbackProvider<P, F> {
    async fn complete(
        &self,
        request: CompletionRequest,
    ) -> std::result::Result<CompletionResponse, LlmError> {
        if self.fallback_used.load(Ordering::SeqCst) {
            return self.fallback.complete(request).await;
        }
        match self.primary.complete(request.clone()).await {
            Ok(response) => Ok(response),
            Err(err) if is_quota_fallback_error(&err) => {
                self.fallback_used.store(true, Ordering::SeqCst);
                tracing::warn!(
                    error = %err,
                    "review provider quota exhausted; falling back to draft provider for remaining requests"
                );
                self.fallback.complete(request).await
            }
            Err(err) => Err(err),
        }
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.primary.capabilities()
    }

    fn is_reasoning(&self) -> bool {
        self.primary.is_reasoning()
    }

    fn quota_fallback_used(&self) -> bool {
        self.fallback_used()
    }
}

impl<P: LlmProvider> LlmProvider for MultiKeyProvider<P> {
    async fn complete(
        &self,
        request: CompletionRequest,
    ) -> std::result::Result<CompletionResponse, LlmError> {
        let estimated_tokens = estimate_request_tokens_pessimistic(&request.system)
            .saturating_add(estimate_request_tokens_pessimistic(&request.user));
        let mut last_err = String::new();
        for _ in 0..self.max_attempts {
            let (key_idx, wait) = match self
                .manager
                .acquire_with_tokens(&self.model, estimated_tokens)
            {
                AcquireOutcome::Ready { key_idx, wait } => (key_idx, wait),
                AcquireOutcome::AllCoolingDown { shortest_wait } => {
                    let capped = shortest_wait.min(Duration::from_secs(60));
                    tokio::time::sleep(capped).await;
                    continue;
                }
                AcquireOutcome::AllExhausted { model, total_keys } => {
                    return Err(LlmError::Provider(format!(
                        "QUOTA_EXHAUSTED: all {total_keys} keys exhausted for model {model} (last: {last_err})"
                    )));
                }
                AcquireOutcome::CircuitOpen => {
                    return Err(LlmError::Provider(format!(
                        "QUOTA_EXHAUSTED: circuit breaker open for model {} (last: {last_err})",
                        self.model
                    )));
                }
                AcquireOutcome::RequestExceedsTpmCap {
                    estimated_tokens,
                    cap,
                } => {
                    return Err(LlmError::RequestTooLarge(format!(
                        "provider request estimate {estimated_tokens} tokens exceeds per-key TPM cap {cap}"
                    )));
                }
            };

            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            // F29: each rotation attempt makes strictly one wire send; inner
            // provider retries are disabled so the outer rotation owns retries.
            let mut inner_request = request.clone();
            inner_request.metadata.provider_max_attempts = Some(1);
            match self.providers[key_idx].complete(inner_request).await {
                Ok(resp) => {
                    self.manager.report_token_usage(
                        &self.model,
                        key_idx,
                        estimated_tokens,
                        resp.input_tokens.unwrap_or(0),
                    );
                    self.manager.report_success(&self.model, key_idx);
                    return Ok(resp);
                }
                Err(err) => {
                    let msg = err.to_string();
                    let cls = self.manager.report_error(&self.model, key_idx, &msg);
                    last_err = msg;
                    if !cls.is_retryable && !cls.is_daily_quota {
                        return Err(err);
                    }
                }
            }
        }
        Err(LlmError::Provider(format!(
            "QUOTA_EXHAUSTED: exhausted {max} rotation attempts for model {} (last: {last_err})",
            self.model,
            max = self.max_attempts
        )))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.providers
            .first()
            .map(LlmProvider::capabilities)
            .unwrap_or(ProviderCapabilities {
                supports_json_response_format: false,
                supports_usage_tokens: false,
            })
    }

    fn is_reasoning(&self) -> bool {
        self.providers
            .first()
            .is_some_and(LlmProvider::is_reasoning)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_daily_quota_vs_transient_429() {
        let q = classify_key_error("HTTP 429: free_tier quota exceeded per day retry after 120");
        assert_eq!(q.class, KeyErrorClass::QuotaExhausted);
        assert!(q.is_daily_quota);
        assert!(!q.is_retryable);
        assert_eq!(q.retry_after_secs, Some(120.0));

        let r = classify_key_error("HTTP 429 rate limit exceeded, retry-after: 15");
        assert_eq!(r.class, KeyErrorClass::RateLimited);
        assert!(!r.is_daily_quota);
        assert!(r.is_retryable);
        assert_eq!(r.retry_after_secs, Some(15.0));
    }

    #[test]
    fn rotator_skips_exhausted_key_and_reports_all_exhausted() {
        let mgr = KeyManagerV106::new(
            2,
            KeyPoolConfig {
                min_interval: Duration::ZERO,
                ..Default::default()
            },
        );
        let t0 = Instant::now();
        let k0 = match mgr.acquire_at("gemini-3.5-flash-lite", t0) {
            AcquireOutcome::Ready { key_idx, .. } => key_idx,
            other => panic!("expected Ready, got {other:?}"),
        };
        assert_eq!(k0, 0);
        mgr.report_error_at(
            "gemini-3.5-flash-lite",
            0,
            "429 free_tier quota exceeded per day",
            t0,
        );

        let k1 = match mgr.acquire_at("gemini-3.5-flash-lite", t0) {
            AcquireOutcome::Ready { key_idx, .. } => key_idx,
            other => panic!("expected Ready key 1, got {other:?}"),
        };
        assert_eq!(k1, 1);
        mgr.report_error_at(
            "gemini-3.5-flash-lite",
            1,
            "429 resource_exhausted per day",
            t0,
        );

        assert!(matches!(
            mgr.acquire_at("gemini-3.5-flash-lite", t0),
            AcquireOutcome::AllExhausted { total_keys: 2, .. }
        ));
    }

    #[test]
    fn key_secret_debug_redacts_value() {
        let ks = KeySecret::new(0, "GEMINI_API_KEY", "SUPER_SECRET_KEY_VALUE_123");
        let dbg = format!("{ks:?}");
        assert!(!dbg.contains("SUPER_SECRET"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn f28_per_minute_429_uses_retry_after_not_daily_ban() {
        let mgr = KeyManagerV106::new(
            1,
            KeyPoolConfig {
                min_interval: Duration::ZERO,
                ..Default::default()
            },
        );
        let model = "gemini-decision-2";
        let t0 = Instant::now();
        assert!(matches!(
            mgr.acquire_at(model, t0),
            AcquireOutcome::Ready { .. }
        ));
        let msg = "HTTP 429: retry-after: 12 {\"error\":{\"message\":\"Quota exceeded for quota metric 'Generate Content API requests per minute'\"}}";
        let cls = mgr.report_error_at(model, 0, msg, t0);
        assert_eq!(cls.class, KeyErrorClass::RateLimited);
        assert!(!cls.is_daily_quota);
        assert_eq!(cls.retry_after_secs, Some(12.0));
        let snap = mgr.snapshot(model);
        assert!(!snap[0].daily_exhausted);

        match mgr.acquire_at(model, t0 + Duration::from_secs(11)) {
            AcquireOutcome::AllCoolingDown { shortest_wait } => {
                assert!(
                    shortest_wait <= Duration::from_secs(1) && shortest_wait > Duration::ZERO,
                    "{shortest_wait:?}"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            mgr.acquire_at(model, t0 + Duration::from_secs(13)),
            AcquireOutcome::Ready { .. }
        ));
    }

    #[test]
    fn f28_retry_delay_json_and_per_day_daily_cooldown() {
        let mgr = KeyManagerV106::new(
            1,
            KeyPoolConfig {
                min_interval: Duration::ZERO,
                ..Default::default()
            },
        );
        let model = "gemini-decision-2";
        let t0 = Instant::now();
        assert!(matches!(
            mgr.acquire_at(model, t0),
            AcquireOutcome::Ready { .. }
        ));
        let retry_delay = "HTTP 429: {\"error\":{\"details\":[{\"retryDelay\":\"42s\"}]}}";
        let cls = mgr.report_error_at(model, 0, retry_delay, t0);
        assert_eq!(cls.class, KeyErrorClass::RateLimited);
        assert_eq!(cls.retry_after_secs, Some(42.0));

        assert!(matches!(
            mgr.acquire_at(model, t0 + Duration::from_secs(100)),
            AcquireOutcome::Ready { .. }
        ));
        let day_msg = "HTTP 429: {\"error\":{\"message\":\"Quota exceeded for quota metric 'requests per day'\"}}";
        let day = mgr.report_error_at(model, 0, day_msg, t0);
        assert_eq!(day.class, KeyErrorClass::QuotaExhausted);
        assert!(day.is_daily_quota);
        assert!(mgr.snapshot(model)[0].daily_exhausted);
        assert!(matches!(
            mgr.acquire_at(model, t0 + Duration::from_secs(600)),
            AcquireOutcome::AllExhausted { .. }
        ));
    }

    #[test]
    fn h7_03_helium_profile_enforces_rpm_tpm_rpd_without_blocking_decision() {
        let helium = "configured-helium-model";
        let base = gemini_free_tier_pool_config(1);
        let helium_limits = gemini_helium_pool_config(1, helium).effective_limits(helium);
        assert_eq!(helium_limits.max_tokens_per_minute, Some(250_000));
        assert_eq!(helium_limits.max_requests_per_minute, Some(5));
        assert_eq!(helium_limits.max_requests_per_day, Some(20));
        let decision_limits = base.effective_limits("gemini-decision-2");
        assert_eq!(decision_limits.max_tokens_per_minute, Some(50_000));
        assert_eq!(decision_limits.max_requests_per_day, None);

        // 5 RPM: the sixth reservation inside a minute waits for slot release.
        let rpm_mgr = KeyManagerV106::new(1, gemini_helium_pool_config(1, helium));
        let t0 = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..6 {
            match rpm_mgr.acquire_with_tokens_at(helium, 0, t0) {
                AcquireOutcome::Ready { wait, .. } => waits.push(wait),
                other => panic!("expected Ready, got {other:?}"),
            }
        }
        assert!(waits[0].is_zero(), "{waits:?}");
        assert!(waits[1] >= Duration::from_secs(12), "{waits:?}");
        assert!(waits[5] >= Duration::from_secs(60), "{waits:?}");

        // 250K TPM: a 300K pair cannot fit in one minute on the same key.
        let tpm_mgr = KeyManagerV106::new(1, gemini_helium_pool_config(1, helium));
        assert!(matches!(
            tpm_mgr.acquire_with_tokens_at(helium, 100_000, t0),
            AcquireOutcome::Ready { wait, .. } if wait.is_zero()
        ));
        match tpm_mgr.acquire_with_tokens_at(helium, 200_000, t0) {
            AcquireOutcome::Ready { wait, .. } => {
                assert!(wait >= Duration::from_secs(60), "{wait:?}");
            }
            other => panic!("expected Ready with TPM wait, got {other:?}"),
        }

        // 20 RPD: the 21st request exhausts the key for the day.
        let rpd_mgr = KeyManagerV106::new(1, gemini_helium_pool_config(1, helium));
        for _ in 0..20 {
            assert!(matches!(
                rpd_mgr.acquire_with_tokens_at(helium, 1_000, t0),
                AcquireOutcome::Ready { .. }
            ));
        }
        assert!(matches!(
            rpd_mgr.acquire_with_tokens_at(helium, 1_000, t0),
            AcquireOutcome::AllExhausted { .. }
        ));

        // Helium's exhausted 20 RPD window must not block decision-2 on the
        // same manager; decision-2 keeps the 50K TPM pool.
        assert!(matches!(
            rpd_mgr.acquire_with_tokens_at("gemini-decision-2", 30_000, t0),
            AcquireOutcome::Ready { wait, .. } if wait.is_zero()
        ));
        match rpd_mgr.acquire_with_tokens_at("gemini-decision-2", 30_000, t0) {
            AcquireOutcome::Ready { wait, .. } => {
                assert!(wait >= Duration::from_secs(60), "{wait:?}");
            }
            other => panic!("expected Ready TPM wait for decision-2, got {other:?}"),
        }
        assert_eq!(
            resolve_gemini_helium_model(Some(" configured ")),
            Some("configured".to_string())
        );
    }

    #[test]
    fn per_minute_429_does_not_open_circuit_and_breakers_are_per_model() {
        let mgr = KeyManagerV106::new(
            1,
            KeyPoolConfig {
                min_interval: Duration::ZERO,
                ..Default::default()
            },
        );
        let t0 = Instant::now();
        let tpm_msg = "HTTP 429: retry-after: 56 {\"error\":{\"message\":\"Rate limit exceeded for model gemini-decision-2 (limit: 50000 input tokens per minute on Free Tier)\"}}";
        for _ in 0..5 {
            let cls = mgr.report_error_at("gemini-decision-2", 0, tpm_msg, t0);
            assert_eq!(cls.class, KeyErrorClass::RateLimited);
        }
        assert!(matches!(
            mgr.acquire_at("gemini-decision-2", t0 + Duration::from_secs(10)),
            AcquireOutcome::AllCoolingDown { .. }
        ));
        assert!(matches!(
            mgr.acquire_at("gemini-decision-2", t0 + Duration::from_secs(57)),
            AcquireOutcome::Ready { .. }
        ));

        // Unmarked 429s still trip the circuit breaker, scoped to that model only.
        for _ in 0..3 {
            mgr.report_error_at(
                "gemini-decision-2",
                0,
                "HTTP 429",
                t0 + Duration::from_secs(60),
            );
        }
        assert!(matches!(
            mgr.acquire_at("gemini-decision-2", t0 + Duration::from_secs(90)),
            AcquireOutcome::CircuitOpen
        ));
        assert!(matches!(
            mgr.acquire_at("gemini-4-helium", t0 + Duration::from_secs(90)),
            AcquireOutcome::Ready { .. }
        ));

        let transport =
            classify_key_error("error sending request for url (https://example.invalid)");
        assert_eq!(transport.class, KeyErrorClass::TransientUpstream);
        assert!(transport.is_retryable);
    }

    #[test]
    fn f29_multi_key_provider_does_not_nest_provider_retries() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct RetryingProvider {
            wire_calls: Arc<AtomicUsize>,
            config_attempts: usize,
        }
        impl LlmProvider for RetryingProvider {
            async fn complete(
                &self,
                request: CompletionRequest,
            ) -> std::result::Result<CompletionResponse, LlmError> {
                let attempts = request
                    .metadata
                    .provider_max_attempts
                    .unwrap_or(self.config_attempts)
                    .max(1);
                for _ in 0..attempts {
                    self.wire_calls.fetch_add(1, Ordering::SeqCst);
                }
                Err(LlmError::Provider(
                    "HTTP 429 rate limit exceeded retry-after: 0".to_string(),
                ))
            }
            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    supports_json_response_format: true,
                    supports_usage_tokens: true,
                }
            }
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let wire_calls = Arc::new(AtomicUsize::new(0));
            let providers = vec![
                RetryingProvider {
                    wire_calls: wire_calls.clone(),
                    config_attempts: 4,
                },
                RetryingProvider {
                    wire_calls: wire_calls.clone(),
                    config_attempts: 4,
                },
            ];
            let pool = MultiKeyProvider::new(
                "gemini-3.5-flash-lite",
                providers,
                KeyPoolConfig {
                    min_interval: Duration::ZERO,
                    default_429_cooldown: Duration::from_millis(1),
                    max_attempts_per_call: 3,
                    ..Default::default()
                },
            );
            let request = CompletionRequest {
                system: "system".to_string(),
                user: "hello".to_string(),
                response_format: crate::ResponseFormat::Text,
                temperature: 0.2,
                max_output_tokens: Some(64),
                metadata: crate::RequestMetadata::default(),
            };
            let result = pool.complete(request).await;
            assert!(result.is_err());
            let calls = wire_calls.load(Ordering::SeqCst);
            assert!(
                calls <= 3,
                "inner attempts nested: {calls} wire calls for max_attempts=3"
            );
        });
    }
}
