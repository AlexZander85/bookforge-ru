//! Persistent local settings & API-key store for the `bookforge serve` UI.
//!
//! Secrets are written to `<store_dir>/ru_settings.json` with owner-only
//! permissions (`write_private_file`, mode `0600` on Unix). Raw key material is
//! **never** returned in HTTP responses — `GET /api/settings` returns only
//! masked status metadata (`set`, `len`, `last4`, `source`).

use super::*;

pub(super) const SETTINGS_FILENAME: &str = "ru_settings.json";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/settings", get(get_settings).post(update_settings))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct PersistedSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tokenharbor_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) gemini_api_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) gemini_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) default_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) default_model: Option<String>,
    #[serde(default)]
    pub(super) default_ru_full: bool,
    #[serde(default = "default_true")]
    pub(super) default_decision_judge: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize)]
struct MaskedKeyStatus {
    set: bool,
    len: usize,
    last4: Option<String>,
    source: &'static str,
}

#[derive(Debug, Serialize)]
struct GeminiPoolStatus {
    count: usize,
    file_count: usize,
    env_count: usize,
    last4s: Vec<String>,
}

#[derive(Debug, Serialize)]
struct SettingsResponse {
    storage_path: String,
    tokenharbor: MaskedKeyStatus,
    gemini_pool: GeminiPoolStatus,
    gemini_proxy: Option<String>,
    gemini_proxy_source: &'static str,
    default_provider: Option<String>,
    default_model: Option<String>,
    default_ru_full: bool,
    default_decision_judge: bool,
}

#[derive(Debug, Default, Deserialize)]
struct UpdateSettingsRequest {
    tokenharbor_api_key: Option<String>,
    #[serde(default)]
    clear_tokenharbor_key: bool,
    gemini_api_keys: Option<String>,
    #[serde(default)]
    clear_gemini_keys: bool,
    gemini_proxy: Option<String>,
    #[serde(default)]
    clear_gemini_proxy: bool,
    default_provider: Option<String>,
    default_model: Option<String>,
    default_ru_full: Option<bool>,
    default_decision_judge: Option<bool>,
}

pub(super) fn settings_path_for(store_path: &Path) -> PathBuf {
    store_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(SETTINGS_FILENAME)
}

pub(super) fn load_persisted_settings(store_path: &Path) -> PersistedSettings {
    let path = settings_path_for(store_path);
    let Ok(bytes) = std::fs::read(&path) else {
        return PersistedSettings::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_persisted_settings(store_path: &Path, settings: &PersistedSettings) -> Result<()> {
    let path = settings_path_for(store_path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_private_dir_all(parent)
            .with_context(|| format!("creating private settings dir {}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(settings)?;
    write_private_file(&path, &bytes)
        .with_context(|| format!("writing private settings file {}", path.display()))?;
    Ok(())
}

/// Populate `state.keys` from persisted settings at startup / after save so
/// `/api/providers` and `resolve_dashboard_provider_key()` pick up saved keys
/// across server restarts.
pub(super) fn hydrate_state_keys(state: &AppState) {
    let saved = load_persisted_settings(&state.store_path);
    let Ok(mut keys) = lock_keys(state) else {
        return;
    };
    if let Some(th) = saved
        .tokenharbor_api_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        keys.insert("tokenharbor".to_string(), th.to_string());
    }
    if let Some(first_gemini) = saved
        .gemini_api_keys
        .iter()
        .map(|s| s.trim())
        .find(|v| !v.is_empty())
    {
        keys.entry("gemini".to_string())
            .or_insert_with(|| first_gemini.to_string());
    }
}

/// Inject persisted credentials into a spawned child process environment.
/// Explicit per-request keys passed in `explicit_key_present` always win for
/// the primary provider key env var.
pub(super) fn apply_saved_env_to_child(
    command: &mut tokio::process::Command,
    store_path: &Path,
    primary_env: Option<&str>,
    explicit_key_present: bool,
    provider: &str,
) {
    let saved = load_persisted_settings(store_path);
    if let Some(th) = saved
        .tokenharbor_api_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let skip = explicit_key_present && primary_env == Some("TOKENHARBOR_API_KEY");
        if !skip {
            command.env("TOKENHARBOR_API_KEY", th);
        }
    }
    if !saved.gemini_api_keys.is_empty() {
        let joined = saved
            .gemini_api_keys
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(",");
        if !joined.is_empty() {
            command.env("GEMINI_API_KEYS", joined);
            let skip_single = explicit_key_present && primary_env == Some("GEMINI_API_KEY");
            if !skip_single
                && let Some(first) = saved.gemini_api_keys.first()
                && !first.trim().is_empty()
            {
                command.env("GEMINI_API_KEY", first.trim());
            }
        }
    }
    if let Some(proxy) = saved
        .gemini_proxy
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        command.env("BOOKFORGE_GEMINI_PROXY", proxy);
    }
    // Enable multi-key rotation automatically when multiple Gemini keys are saved.
    if provider == "gemini" && saved.gemini_api_keys.len() > 1 {
        command.arg("--gemini-key-pool");
    }
}

fn mask_last4(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 4 {
        return "••••".to_string();
    }
    chars[chars.len() - 4..].iter().collect()
}

fn parse_gemini_keys_input(raw: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for part in raw.split([',', '\n', '\r', ';']) {
        let key = part.trim();
        if !key.is_empty() && seen.insert(key.to_string()) {
            out.push(key.to_string());
        }
    }
    out
}

fn build_response(store_path: &Path) -> SettingsResponse {
    let saved = load_persisted_settings(store_path);
    let path_str = settings_path_for(store_path).display().to_string();

    let tokenharbor = if let Some(val) = saved
        .tokenharbor_api_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        MaskedKeyStatus {
            set: true,
            len: val.len(),
            last4: Some(mask_last4(val)),
            source: "file",
        }
    } else if let Ok(env_val) = std::env::var("TOKENHARBOR_API_KEY")
        && !env_val.trim().is_empty()
    {
        let v = env_val.trim();
        MaskedKeyStatus {
            set: true,
            len: v.len(),
            last4: Some(mask_last4(v)),
            source: "env",
        }
    } else {
        MaskedKeyStatus {
            set: false,
            len: 0,
            last4: None,
            source: "none",
        }
    };

    let env_gemini = bookforge_llm::discover_gemini_keys_from_env();
    let file_gemini: Vec<String> = saved
        .gemini_api_keys
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let last4s: Vec<String> = if !file_gemini.is_empty() {
        file_gemini.iter().map(|k| mask_last4(k)).collect()
    } else {
        env_gemini.iter().map(|k| mask_last4(k.expose())).collect()
    };
    let count = if !file_gemini.is_empty() {
        file_gemini.len()
    } else {
        env_gemini.len()
    };

    let (gemini_proxy, gemini_proxy_source) = if let Some(p) = saved
        .gemini_proxy
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        (Some(p.to_string()), "file")
    } else if let Ok(env_p) = std::env::var("BOOKFORGE_GEMINI_PROXY")
        && !env_p.trim().is_empty()
    {
        (Some(env_p.trim().to_string()), "env")
    } else {
        (None, "none")
    };

    SettingsResponse {
        storage_path: path_str,
        tokenharbor,
        gemini_pool: GeminiPoolStatus {
            count,
            file_count: file_gemini.len(),
            env_count: env_gemini.len(),
            last4s,
        },
        gemini_proxy,
        gemini_proxy_source,
        default_provider: saved.default_provider,
        default_model: saved.default_model,
        default_ru_full: saved.default_ru_full,
        default_decision_judge: saved.default_decision_judge,
    }
}

async fn get_settings(State(state): State<AppState>) -> Json<SettingsResponse> {
    let store_path = state.store_path.clone();
    let resp = tokio::task::spawn_blocking(move || build_response(&store_path))
        .await
        .unwrap_or_else(|_| build_response(&state.store_path));
    Json(resp)
}

async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateSettingsRequest>,
) -> Response {
    if is_cross_site_browser_request(&headers) {
        return forbidden("cross-site settings update rejected");
    }
    let store_path = state.store_path.clone();
    let save_res = tokio::task::spawn_blocking(move || -> Result<SettingsResponse> {
        let mut saved = load_persisted_settings(&store_path);

        if req.clear_tokenharbor_key {
            saved.tokenharbor_api_key = None;
        } else if let Some(val) = req.tokenharbor_api_key {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                saved.tokenharbor_api_key = Some(trimmed.to_string());
            }
        }

        if req.clear_gemini_keys {
            saved.gemini_api_keys.clear();
        } else if let Some(raw) = req.gemini_api_keys {
            let parsed = parse_gemini_keys_input(&raw);
            if !parsed.is_empty() {
                saved.gemini_api_keys = parsed;
            }
        }

        if req.clear_gemini_proxy {
            saved.gemini_proxy = None;
        } else if let Some(p) = req.gemini_proxy {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                saved.gemini_proxy = Some(trimmed.to_string());
            }
        }

        if let Some(p) = req.default_provider {
            let trimmed = p.trim();
            saved.default_provider = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(m) = req.default_model {
            let trimmed = m.trim();
            saved.default_model = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(v) = req.default_ru_full {
            saved.default_ru_full = v;
        }
        if let Some(v) = req.default_decision_judge {
            saved.default_decision_judge = v;
        }

        save_persisted_settings(&store_path, &saved)?;
        Ok(build_response(&store_path))
    })
    .await;

    match save_res {
        Ok(Ok(resp)) => {
            if let Ok(mut keys) = lock_keys(&state) {
                if resp.tokenharbor.source != "file" {
                    keys.remove("tokenharbor");
                }
                if resp.gemini_pool.file_count == 0 {
                    keys.remove("gemini");
                }
            }
            hydrate_state_keys(&state);
            Json(resp).into_response()
        }
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("failed to save settings: {err}") })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("settings worker failed: {err}") })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_settings_roundtrip_and_never_leak_raw_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("jobs.db");
        let raw_th = "th-super-secret-value-9876";
        let saved = PersistedSettings {
            tokenharbor_api_key: Some(raw_th.to_string()),
            gemini_api_keys: vec![
                "AIzaTestKeyOne1111".to_string(),
                "AIzaTestKeyTwo2222".to_string(),
            ],
            gemini_proxy: Some("http://127.0.0.1:9999".to_string()),
            default_provider: Some("tokenharbor".to_string()),
            default_model: Some("deepseek-v4.1-flash-1214".to_string()),
            default_ru_full: true,
            default_decision_judge: true,
        };
        save_persisted_settings(&store_path, &saved).expect("save settings");
        let resp = build_response(&store_path);
        let json = serde_json::to_string(&resp).expect("serialize");
        assert!(!json.contains(raw_th), "raw Token Harbor key leaked!");
        assert!(
            !json.contains("AIzaTestKeyOne1111"),
            "raw Gemini key leaked!"
        );
        assert!(resp.tokenharbor.set);
        assert_eq!(resp.tokenharbor.last4.as_deref(), Some("9876"));
        assert_eq!(resp.tokenharbor.source, "file");
        assert_eq!(resp.gemini_pool.file_count, 2);
        assert_eq!(resp.gemini_pool.last4s, vec!["1111", "2222"]);
    }

    #[test]
    fn apply_saved_env_to_child_injects_saved_keys_and_multi_key_flag() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("jobs.db");
        let saved = PersistedSettings {
            tokenharbor_api_key: Some("th-child-key-4321".to_string()),
            gemini_api_keys: vec!["gkey-aaa".to_string(), "gkey-bbb".to_string()],
            gemini_proxy: Some("http://127.0.0.1:1080".to_string()),
            ..PersistedSettings::default()
        };
        save_persisted_settings(&store_path, &saved).expect("save");
        let mut cmd = tokio::process::Command::new("bookforge");
        apply_saved_env_to_child(&mut cmd, &store_path, None, false, "gemini");
        let std_cmd = cmd.as_std();
        let envs: HashMap<String, String> = std_cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            envs.get("TOKENHARBOR_API_KEY").map(String::as_str),
            Some("th-child-key-4321")
        );
        assert_eq!(
            envs.get("GEMINI_API_KEYS").map(String::as_str),
            Some("gkey-aaa,gkey-bbb")
        );
        assert_eq!(
            envs.get("BOOKFORGE_GEMINI_PROXY").map(String::as_str),
            Some("http://127.0.0.1:1080")
        );
        let args: Vec<String> = std_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--gemini-key-pool".to_string()));
    }
}
