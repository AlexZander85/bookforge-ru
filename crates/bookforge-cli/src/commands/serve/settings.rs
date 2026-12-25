//! Persistent local settings & API-key store for the `bookforge serve` UI.
//!
//! Secrets are written to `<store_dir>/ru_settings.json` with owner-only
//! permissions (`write_private_file`, mode `0600` on Unix). Raw key material is
//! **never** returned in HTTP responses — `GET /api/settings` returns only
//! masked status metadata (`set`, `len`, `last4`, `source`).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub(super) const SETTINGS_FILENAME: &str = "ru_settings.json";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/settings", get(get_settings).post(update_settings))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            tokenharbor_api_key: None,
            gemini_api_keys: Vec::new(),
            gemini_proxy: None,
            default_provider: None,
            default_model: None,
            default_ru_full: false,
            default_decision_judge: default_true(),
        }
    }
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

pub(super) fn load_persisted_settings(store_path: &Path) -> Result<PersistedSettings> {
    let path = settings_path_for(store_path);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PersistedSettings::default());
        }
        Err(error) => return Err(error).context("reading saved settings file"),
    };
    serde_json::from_slice(&bytes).context("parsing saved settings file as JSON")
}

fn settings_lock_path(store_path: &Path) -> PathBuf {
    let mut name = settings_path_for(store_path).into_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

/// Kernel-backed advisory lock held across a settings read-modify-write so
/// concurrent `POST /api/settings` requests cannot lose each other's keys.
pub(super) fn lock_settings_for_write(
    store_path: &Path,
) -> Result<crate::control::ProcessFileLock> {
    let lock_path = settings_lock_path(store_path);
    if let Some(parent) = lock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_private_dir_all(parent).context("creating settings lock directory")?;
    }
    crate::control::ProcessFileLock::acquire(&lock_path, Duration::from_secs(10))
        .context("locking settings file")
}

pub(super) fn save_persisted_settings_locked(
    store_path: &Path,
    settings: &PersistedSettings,
) -> Result<()> {
    let path = settings_path_for(store_path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_private_dir_all(parent).context("creating private settings directory")?;
    }
    let bytes = serde_json::to_vec_pretty(settings)?;
    write_settings_atomically(&path, &bytes).context("writing private settings file")
}

#[cfg(test)]
fn save_persisted_settings(store_path: &Path, settings: &PersistedSettings) -> Result<()> {
    let _lock = lock_settings_for_write(store_path)?;
    save_persisted_settings_locked(store_path, settings)
}

static SETTINGS_STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_settings_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let (staged, mut file) = create_staged_settings_file(path)?;
    let write_result = (|| -> std::io::Result<()> {
        use std::io::Write as _;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&staged);
        return Err(error).context("writing temporary settings file");
    }
    let publish_result = publish_settings(&staged, path);
    if publish_result.is_err() {
        let _ = std::fs::remove_file(&staged);
    } else {
        sync_settings_parent(path);
    }
    publish_result
}

fn create_staged_settings_file(path: &Path) -> Result<(PathBuf, std::fs::File)> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SETTINGS_FILENAME);
    for _ in 0..64 {
        let seq = SETTINGS_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{name}.tmp-{}-{seq}", std::process::id()));
        match create_private_new_file(&candidate) {
            Ok(file) => {
                if let Err(error) = apply_owner_only_dacl(&candidate) {
                    drop(file);
                    let _ = std::fs::remove_file(&candidate);
                    return Err(error).context("securing temporary settings file");
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("creating temporary settings file"),
        }
    }
    Err(anyhow::anyhow!(
        "could not allocate a temporary settings file"
    ))
}

fn create_private_new_file(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
    }
}

#[cfg(unix)]
fn apply_owner_only_dacl(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(windows)]
fn apply_owner_only_dacl(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SetFileSecurityW,
    };

    let sddl: Vec<u16> = "D:P(A;;FA;;;OW)\0".encode_utf16().collect();
    let mut descriptor = std::ptr::null_mut();
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let applied = unsafe {
        SetFileSecurityW(
            wide.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        )
    };
    let result = if applied != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    };
    unsafe {
        LocalFree(descriptor as _);
    }
    result
}

#[cfg(not(any(unix, windows)))]
fn apply_owner_only_dacl(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn publish_settings(staged: &Path, path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let from: Vec<u16> = staged.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let replaced = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        return Err(std::io::Error::last_os_error()).context("replacing settings file");
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_settings(staged: &Path, path: &Path) -> Result<()> {
    std::fs::rename(staged, path).context("replacing settings file")
}

fn sync_settings_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Populate `state.keys` from persisted settings at startup / after save so
/// `/api/providers` and `resolve_dashboard_provider_key()` pick up saved keys
/// across server restarts.
pub(super) fn hydrate_state_keys(state: &AppState) {
    let saved = match load_persisted_settings(&state.store_path) {
        Ok(saved) => saved,
        Err(error) => {
            tracing::warn!(
                surface = "serve",
                "ignoring unreadable saved settings: {error:#}"
            );
            return;
        }
    };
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
) -> Result<()> {
    let saved = load_persisted_settings(store_path)
        .context("loading saved settings for child environment")?;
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
    Ok(())
}

/// Hide `user:pass@` credentials in a proxy URL before returning it to the UI.
fn mask_proxy_credentials(proxy: &str) -> String {
    let Some(scheme_end) = proxy.find("://") else {
        let authority_end = proxy.find('/').unwrap_or(proxy.len());
        return match proxy[..authority_end].rfind('@') {
            Some(at) => format!("***@{}", &proxy[at + 1..]),
            None => proxy.to_string(),
        };
    };
    let authority_start = scheme_end + 3;
    let rest = &proxy[authority_start..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}***@{}", &proxy[..authority_start], &rest[at + 1..]),
        None => proxy.to_string(),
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

fn build_response(store_path: &Path) -> Result<SettingsResponse> {
    let saved = load_persisted_settings(store_path)?;
    let path_str = SETTINGS_FILENAME.to_string();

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
        (Some(mask_proxy_credentials(p)), "file")
    } else if let Ok(env_p) = std::env::var("BOOKFORGE_GEMINI_PROXY")
        && !env_p.trim().is_empty()
    {
        (Some(mask_proxy_credentials(env_p.trim())), "env")
    } else {
        (None, "none")
    };

    Ok(SettingsResponse {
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
    })
}

async fn get_settings(State(state): State<AppState>) -> Response {
    let store_path = state.store_path.clone();
    match tokio::task::spawn_blocking(move || build_response(&store_path)).await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(error)) => settings_load_failed(&error),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("settings worker failed: {error}") })),
        )
            .into_response(),
    }
}

fn settings_load_failed(error: &anyhow::Error) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("failed to load settings: {error}") })),
    )
        .into_response()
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
        let _lock = lock_settings_for_write(&store_path)?;
        let mut saved = load_persisted_settings(&store_path)?;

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

        save_persisted_settings_locked(&store_path, &saved)?;
        build_response(&store_path)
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
        let resp = build_response(&store_path).expect("build response");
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
        assert_eq!(resp.storage_path, SETTINGS_FILENAME);
        assert!(!json.contains(&dir.path().display().to_string()));
    }

    #[test]
    fn response_masks_proxy_credentials_and_hides_absolute_storage_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("jobs.db");
        let saved = PersistedSettings {
            gemini_proxy: Some("http://user:secret@host:8080".to_string()),
            ..PersistedSettings::default()
        };
        save_persisted_settings(&store_path, &saved).expect("save settings");
        let resp = build_response(&store_path).expect("build response");
        let json = serde_json::to_string(&resp).expect("serialize");
        assert!(!json.contains("secret"), "proxy password leaked: {json}");
        assert!(!json.contains("user:"), "proxy username leaked: {json}");
        assert_eq!(resp.gemini_proxy.as_deref(), Some("http://***@host:8080"));
        assert_eq!(resp.storage_path, SETTINGS_FILENAME);
        assert!(
            !json.contains(&dir.path().display().to_string()),
            "absolute storage path leaked: {json}"
        );
        assert_eq!(
            mask_proxy_credentials("socks5://alice:pw@proxy.local:1080/path"),
            "socks5://***@proxy.local:1080/path"
        );
        assert_eq!(
            mask_proxy_credentials("http://127.0.0.1:1080"),
            "http://127.0.0.1:1080"
        );
    }

    #[test]
    fn corrupt_saved_settings_return_error_instead_of_silent_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("jobs.db");
        let path = settings_path_for(&store_path);
        std::fs::write(&path, b"{ not valid json").expect("write corrupt settings");
        assert!(load_persisted_settings(&store_path).is_err());
        assert!(build_response(&store_path).is_err());
        let mut cmd = tokio::process::Command::new("bookforge");
        assert!(apply_saved_env_to_child(&mut cmd, &store_path, None, false, "gemini").is_err());
    }

    #[test]
    fn atomic_save_leaves_no_temp_file_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("jobs.db");
        let saved = PersistedSettings {
            gemini_api_keys: vec!["gkey-one".to_string(), "gkey-two".to_string()],
            ..PersistedSettings::default()
        };
        save_persisted_settings(&store_path, &saved).expect("save settings");
        let loaded = load_persisted_settings(&store_path).expect("load settings");
        assert_eq!(loaded.gemini_api_keys, vec!["gkey-one", "gkey-two"]);
        let leftover_temp: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(
            leftover_temp.is_empty(),
            "temp files left behind: {leftover_temp:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_settings_file_has_protected_owner_only_dacl() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
            SE_FILE_OBJECT,
        };
        use windows_sys::Win32::Security::{
            DACL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join("jobs.db");
        save_persisted_settings(&store_path, &PersistedSettings::default()).expect("save settings");
        let path = settings_path_for(&store_path);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let mut dacl = std::ptr::null_mut();
        let info: OBJECT_SECURITY_INFORMATION = DACL_SECURITY_INFORMATION;
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                info,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, 0, "GetNamedSecurityInfoW failed with {status}");
        let mut sddl_ptr = std::ptr::null_mut();
        let mut sddl_len = 0u32;
        let converted = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                1,
                info,
                &mut sddl_ptr,
                &mut sddl_len,
            )
        };
        assert_ne!(converted, 0, "SDDL conversion failed");
        let sddl = String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(sddl_ptr, sddl_len as usize)
        });
        unsafe {
            LocalFree(sddl_ptr as _);
            LocalFree(descriptor as _);
        }
        assert!(
            sddl.starts_with("D:P"),
            "DACL must be inheritance-protected: {sddl}"
        );
        assert!(
            sddl.contains(";OW)"),
            "DACL must grant the owner rights: {sddl}"
        );
        for broad in [";BU)", ";BA)", ";WD)", ";AU)"] {
            assert!(
                !sddl.contains(broad),
                "broad ACE {broad} unexpectedly present: {sddl}"
            );
        }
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
        apply_saved_env_to_child(&mut cmd, &store_path, None, false, "gemini")
            .expect("apply saved env");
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
