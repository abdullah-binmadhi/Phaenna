//! Modular Google Authentication Backends (Browser Popup CDP, Manual Netscape Cookie Import,
//! OAuth 2.0 PKCE, and Guest Mode), `auth.json` (`0600`) multi-account vault,
//! capability reporting, and InnerTube `SAPISIDHASH` signing — zero daily-browser SQLite scraping.

use crate::api::player::find_binary;
use crate::config::GoogleOAuthConfig;
use crate::db::AccountRow;
use crate::error::{AppError, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, USER_AGENT};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

pub const GOOGLE_YOUTUBE_SERVICE_LOGIN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2F";

pub const GOOGLE_OAUTH_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_ENDPOINT: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
pub const GOOGLE_YOUTUBE_OAUTH_SCOPE: &str =
    "openid email profile https://www.googleapis.com/auth/youtube";
pub const PHAENNA_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Returns current UNIX epoch timestamp in seconds.
pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Authentication mechanism that issued a Google session in Phaenna's vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    OAuthDevice,
    OAuthPkce,
    FirstParty,
    CookieImport,
}

impl AuthKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OAuthDevice => "oauth_device",
            Self::OAuthPkce => "oauth_pkce",
            Self::FirstParty => "first_party",
            Self::CookieImport => "cookie_import",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::OAuthDevice => "Google Device Code (Auto-Refresh)",
            Self::OAuthPkce => "Google OAuth2 PKCE (Auto-Refresh)",
            Self::FirstParty => "Browser Popup Session (Isolated Vault)",
            Self::CookieImport => "Imported Cookies (Isolated Vault)",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::OAuthDevice => "OAUTH-DEV",
            Self::OAuthPkce => "OAUTH-PKCE",
            Self::FirstParty => "POPUP",
            Self::CookieImport => "COOKIES",
        }
    }
}

/// Explicit capability matrix exposed by an authentication session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AuthCapabilities {
    /// Full `SAPISIDHASH` + cookie signing for InnerTube (Home, Subs, History, Watch Later, Comments).
    pub innertube_cookies: bool,
    /// Authenticated YouTube Music library, likes & playlist sync.
    pub ytmusic_auth: bool,
    /// Isolated Netscape `session_cookies.txt` for `yt-dlp` / `mpv` playback.
    pub ytdlp_cookies: bool,
    /// Google OAuth 2.0 Bearer token for YouTube Data API v3 endpoints.
    pub data_api_oauth: bool,
    /// Automatic background access-token refresh via `refresh_token`.
    pub auto_refresh: bool,
}

impl AuthCapabilities {
    /// Human-readable capability pills `(label, supported)` for UI display.
    pub fn summary_pills(self) -> Vec<(&'static str, bool)> {
        vec![
            ("InnerTube", self.innertube_cookies),
            ("YTMusic", self.ytmusic_auth),
            ("yt-dlp", self.ytdlp_cookies),
            ("Data API", self.data_api_oauth),
            ("OAuth Refresh", self.auto_refresh),
        ]
    }
}

/// A YouTube Brand Channel / Profile accessible under a signed-in Google login via `X-Goog-PageId`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct YoutubeProfile {
    pub page_id: String,
    pub name: String,
    #[serde(default)]
    pub handle: Option<String>,
}

/// Persistent Google + YouTube account credentials stored solely inside Phaenna's vault.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GoogleAccountSession {
    pub account_id: String,
    pub email: String,
    pub display_name: String,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub channel_handle: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub auth_kind: AuthKind,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub cookies: HashMap<String, String>,
    #[serde(default)]
    pub netscape_cookies: Option<String>,
    pub added_at: i64,
    pub last_refreshed: i64,
    #[serde(default)]
    pub profiles: Vec<YoutubeProfile>,
    #[serde(default)]
    pub active_profile_page_id: Option<String>,
    #[serde(default)]
    pub profiles_checked: bool,
}

impl GoogleAccountSession {
    /// Returns the currently selected YouTube Brand Profile, or `None` when using the personal channel.
    pub fn active_profile(&self) -> Option<&YoutubeProfile> {
        let id = self.active_profile_page_id.as_deref()?;
        self.profiles.iter().find(|p| p.page_id == id)
    }

    /// Cycle through the personal channel (`None`) and each discovered YouTube brand profile.
    pub fn cycle_profile(&mut self) -> Option<&YoutubeProfile> {
        if self.profiles.is_empty() {
            self.active_profile_page_id = None;
            return None;
        }
        let next_idx = match self.active_profile_page_id.as_deref() {
            None => Some(0),
            Some(cur) => match self.profiles.iter().position(|p| p.page_id == cur) {
                Some(idx) if idx + 1 < self.profiles.len() => Some(idx + 1),
                _ => None,
            },
        };
        self.active_profile_page_id = next_idx.map(|i| self.profiles[i].page_id.clone());
        self.active_profile()
    }

    /// Select a specific YouTube brand profile by `page_id`, or `None` for the personal channel.
    #[allow(dead_code)]
    pub fn select_profile(&mut self, page_id: Option<&str>) -> bool {
        match page_id {
            None => {
                let changed = self.active_profile_page_id.is_some();
                self.active_profile_page_id = None;
                changed
            }
            Some(pid) => {
                if self.profiles.iter().any(|p| p.page_id == pid) {
                    let changed = self.active_profile_page_id.as_deref() != Some(pid);
                    self.active_profile_page_id = Some(pid.to_string());
                    changed
                } else {
                    false
                }
            }
        }
    }

    /// Concise display label for the currently active channel (brand profile if selected, else personal).
    pub fn active_channel_label(&self) -> String {
        if let Some(profile) = self.active_profile() {
            if let Some(ref handle) = profile.handle {
                if !handle.is_empty() && profile.name != *handle {
                    return format!("{handle} · {}", profile.name);
                }
            }
            return profile.name.clone();
        }
        self.channel_handle
            .as_deref()
            .filter(|h| !h.is_empty())
            .map(|h| {
                if !self.display_name.is_empty() && self.display_name != *h {
                    format!("{h} · {}", self.display_name)
                } else {
                    h.to_string()
                }
            })
            .unwrap_or_else(|| self.display_name.clone())
    }
    /// True when an OAuth2 access token expires within 90 seconds (or is already expired).
    pub fn is_token_expiring(&self, now_unix: i64) -> bool {
        matches!(self.expires_at, Some(exp) if now_unix >= exp - 90)
    }

    /// Remaining validity window in seconds (None for persistent browser-popup cookie sessions).
    pub fn token_ttl_secs(&self, now_unix: i64) -> Option<i64> {
        self.expires_at.map(|exp| (exp - now_unix).max(0))
    }

    /// Extract the primary SAPISID cookie value needed for InnerTube `SAPISIDHASH` headers.
    pub fn sapisid(&self) -> Option<&str> {
        self.cookies
            .get("SAPISID")
            .or_else(|| self.cookies.get("__Secure-3PAPISID"))
            .or_else(|| self.cookies.get("__Secure-1PAPISID"))
            .map(String::as_str)
    }

    /// Build the full browser-parity InnerTube `Authorization` header
    /// (`SAPISIDHASH`, `SAPISID1PHASH`, `SAPISID3PHASH`) for `origin`.
    pub fn sapisid_authorization(&self, origin: &str, unix_ts: i64) -> Option<String> {
        let primary = self.sapisid()?;
        let mut parts = Vec::with_capacity(3);
        let h_main = compute_sapisidhash(primary, origin, unix_ts);
        parts.push(format!("SAPISIDHASH {h_main}"));
        if let Some(p1) = self.cookies.get("__Secure-1PAPISID") {
            let h1 = compute_sapisidhash(p1, origin, unix_ts);
            parts.push(format!("SAPISID1PHASH {h1}"));
        }
        if let Some(p3) = self.cookies.get("__Secure-3PAPISID") {
            let h3 = compute_sapisidhash(p3, origin, unix_ts);
            parts.push(format!("SAPISID3PHASH {h3}"));
        }
        Some(parts.join(" "))
    }

    /// Deterministic `Cookie:` header built from isolated session cookies.
    pub fn cookie_header(&self) -> Option<String> {
        if self.cookies.is_empty() {
            return None;
        }
        let mut pairs: Vec<(&String, &String)> = self.cookies.iter().collect();
        pairs.sort_by(|a, b| a.0.cmp(b.0));
        let joined = pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        Some(joined)
    }

    /// Format isolated session cookies into a Netscape cookie jar for `yt-dlp` / `mpv`.
    pub fn to_netscape_cookies(&self) -> Option<String> {
        if let Some(ref raw) = self.netscape_cookies {
            if !raw.trim().is_empty() {
                return Some(raw.clone());
            }
        }
        if self.cookies.is_empty() {
            return None;
        }
        let expiry = now_unix_secs() + 86_400 * 30;
        let mut keys: Vec<&String> = self.cookies.keys().collect();
        keys.sort();

        let mut out = String::from("# Netscape HTTP Cookie File\n");
        for k in keys {
            if let Some(v) = self.cookies.get(k) {
                for domain in [".youtube.com", ".google.com"] {
                    out.push_str(&format!(
                        "{domain}\tTRUE\t/\tTRUE\t{expiry}\t{k}\t{v}\n"
                    ));
                }
            }
        }
        Some(out)
    }

    pub fn to_account_row(&self, is_active: bool) -> AccountRow {
        AccountRow {
            account_id: self.account_id.clone(),
            email: self.email.clone(),
            display_name: self.display_name.clone(),
            channel_id: self.channel_id.clone(),
            channel_handle: self.channel_handle.clone(),
            avatar_url: self.avatar_url.clone(),
            auth_kind: self.auth_kind.as_str().to_string(),
            is_active,
            added_at: self.added_at,
            last_refreshed: self.last_refreshed,
        }
    }

    /// Expose the supported feature capabilities of this stored session.
    pub fn capabilities(&self) -> AuthCapabilities {
        let has_sapisid = self.sapisid().is_some() && !self.cookies.is_empty();
        let has_netscape = self.to_netscape_cookies().is_some();
        let has_token = self
            .access_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());
        let has_refresh = self
            .refresh_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());
        AuthCapabilities {
            innertube_cookies: has_sapisid,
            ytmusic_auth: has_sapisid,
            ytdlp_cookies: has_netscape,
            data_api_oauth: has_token,
            auto_refresh: has_refresh,
        }
    }
}

/// Atomic multi-account vault saved at `~/.config/phaenna/auth.json` with `0600` permissions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthVault {
    pub version: u32,
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<GoogleAccountSession>,
}

impl Default for AuthVault {
    fn default() -> Self {
        Self {
            version: 1,
            active_account_id: None,
            accounts: Vec::new(),
        }
    }
}

impl AuthVault {
    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str::<Self>(&raw)
            .map_err(|e| AppError::Auth(format!("Corrupt auth vault {}: {e}", path.display())))
    }

    pub fn load_or_default(path: &Path) -> Self {
        Self::load_from_path(path).unwrap_or_default()
    }

    /// Write vault atomically via temp file + chmod `0600` + rename so credentials never hit world-readable disk.
    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let payload = serde_json::to_string_pretty(self)
            .map_err(|e| AppError::Auth(format!("Failed to serialize auth vault: {e}")))?;

        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, payload.as_bytes())?;
        set_owner_only_perms(&tmp);
        std::fs::rename(&tmp, path)?;
        set_owner_only_perms(path);
        Ok(())
    }

    /// Sync Phaenna's isolated `session_cookies.txt` exclusively from the active vault session.
    pub fn sync_isolated_cookie_jar(&self, jar_path: &Path) -> Result<()> {
        if let Some(netscape) = self
            .active_account()
            .and_then(GoogleAccountSession::to_netscape_cookies)
        {
            if let Some(parent) = jar_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(jar_path, netscape.as_bytes())?;
            set_owner_only_perms(jar_path);
        } else if jar_path.exists() {
            let _ = std::fs::remove_file(jar_path);
        }
        Ok(())
    }

    pub fn active_account(&self) -> Option<&GoogleAccountSession> {
        let active_id = self.active_account_id.as_deref()?;
        self.accounts.iter().find(|a| a.account_id == active_id)
    }

    pub fn active_account_mut(&mut self) -> Option<&mut GoogleAccountSession> {
        let active_id = self.active_account_id.as_deref()?;
        self.accounts.iter_mut().find(|a| a.account_id == active_id)
    }

    pub fn is_authenticated(&self) -> bool {
        self.active_account().is_some()
    }

    pub fn upsert_session(&mut self, session: GoogleAccountSession) {
        let id = session.account_id.clone();
        if let Some(existing) = self.accounts.iter_mut().find(|a| a.account_id == id) {
            *existing = session;
        } else {
            self.accounts.push(session);
        }
        self.active_account_id = Some(id);
    }

    pub fn set_active(&mut self, account_id: &str) -> bool {
        if self.accounts.iter().any(|a| a.account_id == account_id) {
            self.active_account_id = Some(account_id.to_string());
            true
        } else {
            false
        }
    }

    /// Switch to Guest Mode (`active_account_id = None`) without deleting saved accounts.
    pub fn switch_to_guest(&mut self) {
        self.active_account_id = None;
    }

    pub fn remove_account(&mut self, account_id: &str) -> bool {
        let before = self.accounts.len();
        self.accounts.retain(|a| a.account_id != account_id);
        let removed = self.accounts.len() != before;
        if self.active_account_id.as_deref() == Some(account_id) {
            self.active_account_id = self.accounts.first().map(|a| a.account_id.clone());
        }
        removed
    }
}

fn set_owner_only_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Focused tabs inside the `[L]` Google Account Hub modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoginTab {
    #[default]
    Accounts,
    BrowserPopup,
    CookieImport,
    OAuthPkce,
}

impl LoginTab {
    pub const ALL: [Self; 4] = [
        Self::Accounts,
        Self::BrowserPopup,
        Self::CookieImport,
        Self::OAuthPkce,
    ];

    pub const fn shortcut(self) -> char {
        match self {
            Self::Accounts => '1',
            Self::BrowserPopup => '2',
            Self::CookieImport => '3',
            Self::OAuthPkce => '4',
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::BrowserPopup => "Browser Popup",
            Self::CookieImport => "Cookie Import",
            Self::OAuthPkce => "OAuth PKCE",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Accounts => "Accts",
            Self::BrowserPopup => "Popup",
            Self::CookieImport => "Cookies",
            Self::OAuthPkce => "OAuth",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Accounts => Self::BrowserPopup,
            Self::BrowserPopup => Self::CookieImport,
            Self::CookieImport => Self::OAuthPkce,
            Self::OAuthPkce => Self::Accounts,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Accounts => Self::OAuthPkce,
            Self::BrowserPopup => Self::Accounts,
            Self::CookieImport => Self::BrowserPopup,
            Self::OAuthPkce => Self::CookieImport,
        }
    }
}

/// Interactive state machine for the `[L]` Google Account Hub modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoginStep {
    #[default]
    Hub,
    AwaitingBrowserPopup,
    AwaitingOAuthPkce,
}

/// How a browser in the `[2] Browser Popup` dropdown signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserSignInEngine {
    /// Automatically pick the first installed auto-popup browser (Chromium CDP or Firefox/Gecko).
    AutoDetect,
    /// Chromium-based browser supporting isolated `--remote-debugging-port` CDP auto-capture.
    ChromiumCdp,
    /// Firefox/Gecko-based browser supporting isolated `--no-remote --profile` auto-capture.
    GeckoProfile,
    /// Native macOS `WKWebView` (Apple WebKit — same engine as Safari) isolated sign-in popup
    /// with automatic `WKHTTPCookieStore` capture (no Full Disk Access, no manual cookies).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NativeWebKit,
    /// Kitty `terminal-browser` split-pane CDP auto-capture.
    TerminalBrowserCdp,
    /// Browser without isolated popup capture (Ladybird, GNOME Web, Tor, etc.) — opens YouTube
    /// Sign-In in that browser and guides the user into Tab `[3] Cookie Import`.
    ExternalBrowserHelper,
    /// User-supplied binary name or executable path (for any new Chromium-based browser).
    CustomBinary,
}

impl BrowserSignInEngine {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::AutoDetect => "AUTO POPUP",
            Self::ChromiumCdp => "AUTO CDP",
            Self::GeckoProfile => "AUTO POPUP",
            Self::NativeWebKit => "AUTO POPUP",
            Self::TerminalBrowserCdp => "KITTY CDP",
            Self::ExternalBrowserHelper => "COOKIE FLOW",
            Self::CustomBinary => "CUSTOM CDP",
        }
    }
}

/// Entry in Phaenna's browser selector dropdown (major + indie + modern browsers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCatalogEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub family: &'static str,
    pub engine: BrowserSignInEngine,
    /// Optional `yt-dlp --cookies-from-browser <hint>` identifier for tailored Cookie Import tips.
    pub ytdlp_hint: Option<&'static str>,
    pub detected_path: Option<PathBuf>,
}

/// Interactive state for the `[L]` Google Account Hub modal.
#[derive(Debug, Default)]
pub struct LoginUiState {
    pub tab: LoginTab,
    pub step: LoginStep,
    pub account_cursor: usize,
    pub status_banner: Option<String>,
    pub error_banner: Option<String>,
    pub busy: bool,
    pub popup_launcher: Option<String>,
    pub oauth_auth_url: Option<String>,
    pub browser_selected_idx: usize,
    pub browser_dropdown_open: bool,
    pub browser_dropdown_cursor: usize,
    pub custom_browser_input: String,
    pub custom_browser_focused: bool,
    pub cookie_path_input: String,
    pub cookie_input_focused: bool,
    pub cookie_browser_hint: Option<String>,
    pub guide_scroll: u16,
    pub cancel_tx: Option<watch::Sender<bool>>,
}

impl LoginUiState {
    /// Open modal on the most logical tab for the user's current state and environment.
    pub fn open_for_state(&mut self, is_authenticated: bool, has_popup_browser: bool) {
        self.reset_transient();
        self.step = LoginStep::Hub;
        self.error_banner = None;
        self.cookie_input_focused = false;
        self.browser_dropdown_open = false;
        self.custom_browser_focused = false;
        self.guide_scroll = 0;
        self.tab = if is_authenticated {
            LoginTab::Accounts
        } else if has_popup_browser {
            LoginTab::BrowserPopup
        } else {
            LoginTab::CookieImport
        };
    }

    /// Cancel any active sign-in watcher and clear transient UI flags.
    pub fn reset_transient(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(true);
        }
        self.busy = false;
        self.popup_launcher = None;
        self.oauth_auth_url = None;
        self.browser_dropdown_open = false;
        self.custom_browser_focused = false;
    }

    pub fn back_to_hub(&mut self) {
        self.reset_transient();
        self.step = LoginStep::Hub;
    }
}

/// Resolved Google OAuth2 client credentials (used for silent refresh of legacy OAuth sessions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret: String,
}

/// Resolve OAuth client credentials from `config.toml` or `PHAENNA_GOOGLE_CLIENT_*` env vars.
pub fn resolve_oauth_client(cfg: &GoogleOAuthConfig) -> Option<OAuthClient> {
    if let Some(id) = cfg
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(OAuthClient {
            client_id: id.to_string(),
            client_secret: cfg
                .client_secret
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
        });
    }

    if let Ok(env_id) = std::env::var("PHAENNA_GOOGLE_CLIENT_ID") {
        let trimmed = env_id.trim();
        if !trimmed.is_empty() {
            let env_secret = std::env::var("PHAENNA_GOOGLE_CLIENT_SECRET")
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            return Some(OAuthClient {
                client_id: trimmed.to_string(),
                client_secret: env_secret,
            });
        }
    }

    None
}

/// Compute `SAPISIDHASH <ts>_<sha1_hex>` header value used by authenticated InnerTube requests.
pub fn compute_sapisidhash(sapisid: &str, origin: &str, unix_ts: i64) -> String {
    let payload = format!("{unix_ts} {sapisid} {origin}");
    let digest = Sha1::digest(payload.as_bytes());
    let mut hex = String::with_capacity(40);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    format!("{unix_ts}_{hex}")
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push_str("%20"),
            other => {
                use std::fmt::Write;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

fn encode_form(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
struct OAuthTokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default = "default_token_ttl")]
    expires_in: i64,
}

fn default_token_ttl() -> i64 {
    3600
}

fn has_google_auth_cookies(jar: &HashMap<String, String>) -> bool {
    let has_sid = jar.contains_key("SID")
        || jar.contains_key("__Secure-3PSID")
        || jar.contains_key("__Secure-1PSID");
    let has_sapisid = jar.contains_key("SAPISID")
        || jar.contains_key("__Secure-3PAPISID")
        || jar.contains_key("__Secure-1PAPISID");
    has_sid && has_sapisid
}

/// Priority ranking for deduplicating same-named cookies across Google/YouTube domains.
/// YouTube InnerTube requests target `www.youtube.com`, so `.youtube.com` / `www.youtube.com`
/// cookies must never be overwritten by `.google.com` or `accounts.google.com` cookies.
fn cookie_domain_priority(domain: &str) -> u8 {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    if d == "youtube.com" || d == "www.youtube.com" {
        3
    } else if d.ends_with(".youtube.com") {
        2
    } else if d == "google.com" {
        1
    } else {
        0
    }
}

fn insert_cookie_with_priority(
    jar: &mut HashMap<String, String>,
    priorities: &mut HashMap<String, u8>,
    domain: &str,
    name: String,
    value: String,
) {
    let prio = cookie_domain_priority(domain);
    let should_insert = priorities
        .get(&name)
        .map_or(true, |&existing| prio >= existing);
    if should_insert {
        priorities.insert(name.clone(), prio);
        jar.insert(name, value);
    }
}

fn build_first_party_session(
    email: &str,
    cookies: HashMap<String, String>,
    netscape_cookies: Option<String>,
) -> GoogleAccountSession {
    let now = now_unix_secs();
    let display = email
        .split('@')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Google User")
        .to_string();
    GoogleAccountSession {
        account_id: format!("fp:{email}"),
        email: email.to_string(),
        display_name: display,
        channel_id: None,
        channel_handle: None,
        avatar_url: None,
        auth_kind: AuthKind::FirstParty,
        access_token: None,
        refresh_token: None,
        expires_at: None,
        cookies,
        netscape_cookies,
        added_at: now,
        last_refreshed: now,
        profiles: Vec::new(),
        active_profile_page_id: None,
        profiles_checked: false,
    }
}

#[derive(Debug, Deserialize)]
struct TbLsOutput {
    #[serde(default)]
    browsers: Vec<TbBrowserInstance>,
}

#[derive(Debug, Deserialize)]
struct TbBrowserInstance {
    #[serde(rename = "cdpPort")]
    cdp_port: Option<u16>,
    #[serde(default)]
    tabs: Vec<TbBrowserTab>,
}

#[derive(Debug, Deserialize)]
struct TbBrowserTab {
    #[serde(default)]
    url: String,
}

async fn discover_terminal_browser_instances() -> Vec<(u16, Vec<String>)> {
    let mut found: Vec<(u16, Vec<String>)> = Vec::new();
    let mut seen_ports: HashSet<u16> = HashSet::new();

    if let Ok(output) = tokio::process::Command::new("terminal-browser")
        .args(["ls", "--all", "--json"])
        .stdin(Stdio::null())
        .output()
        .await
    {
        let raw = String::from_utf8_lossy(&output.stdout);
        // terminal-browser may emit a Kitty APC graphics capability probe before the JSON object.
        if let Some(start) = raw.find('{') {
            if let Ok(parsed) = serde_json::from_str::<TbLsOutput>(&raw[start..]) {
                for b in parsed.browsers {
                    if let Some(port) = b.cdp_port {
                        if seen_ports.insert(port) {
                            let urls = b.tabs.into_iter().map(|t| t.url).collect();
                            found.push((port, urls));
                        }
                    }
                }
            }
        }
    }

    if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
        let dir = home.join(".local/state/pixel/instances");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Ok(text) = std::fs::read_to_string(entry.path()) {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                        if let Some(port) = val
                            .get("cdpPort")
                            .and_then(|v| v.as_u64())
                            .and_then(|p| u16::try_from(p).ok())
                        {
                            if seen_ports.insert(port) {
                                found.push((port, Vec::new()));
                            }
                        }
                    }
                }
            }
        }
    }

    found
}

/// Convert CDP `Storage.getCookies` entries into Phaenna's cookie map + isolated Netscape jar.
pub fn parse_cdp_cookies(
    cdp_cookies: &[serde_json::Value],
    default_expiry: i64,
) -> (HashMap<String, String>, String) {
    let mut jar: HashMap<String, String> = HashMap::new();
    let mut priorities: HashMap<String, u8> = HashMap::new();
    let mut lines = String::from("# Netscape HTTP Cookie File\n");

    for c in cdp_cookies {
        let domain = c.get("domain").and_then(|v| v.as_str()).unwrap_or("");
        if !is_youtube_or_google_domain(domain) {
            continue;
        }
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let value = c.get("value").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let path = c.get("path").and_then(|v| v.as_str()).unwrap_or("/");
        let secure = c.get("secure").and_then(|v| v.as_bool()).unwrap_or(true);
        let sub_flag = if domain.starts_with('.') {
            "TRUE"
        } else {
            "FALSE"
        };
        let sec_flag = if secure { "TRUE" } else { "FALSE" };
        let exp = c
            .get("expires")
            .and_then(|v| v.as_f64())
            .map(|e| e as i64)
            .filter(|&e| e > 0)
            .unwrap_or(default_expiry);

        insert_cookie_with_priority(
            &mut jar,
            &mut priorities,
            domain,
            name.to_string(),
            value.to_string(),
        );
        lines.push_str(&format!(
            "{domain}\t{sub_flag}\t{path}\t{sec_flag}\t{exp}\t{name}\t{value}\n"
        ));
    }

    (jar, lines)
}

async fn cdp_fetch_cookies_and_optionally_close(
    client: &reqwest::Client,
    cdp_port: u16,
    close_after_capture: bool,
    is_dedicated_instance: bool,
) -> Option<(HashMap<String, String>, String, Vec<String>)> {
    let version_url = format!("http://127.0.0.1:{cdp_port}/json/version");
    let browser_ws_url: Option<String> = match client
        .get(&version_url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    {
        Ok(resp) => resp
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v.get("webSocketDebuggerUrl").and_then(|u| u.as_str()).map(ToOwned::to_owned)),
        Err(_) => None,
    };

    let mut target_urls: Vec<String> = Vec::new();
    let mut auth_target_ids: Vec<String> = Vec::new();
    let mut fallback_page_ws_url: Option<String> = None;
    if let Ok(resp) = client
        .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
        .timeout(Duration::from_secs(2))
        .send()
        .await
    {
        if let Ok(targets) = resp.json::<Vec<serde_json::Value>>().await {
            for t in targets {
                if t.get("type").and_then(|v| v.as_str()) == Some("page") {
                    if let Some(u) = t.get("url").and_then(|v| v.as_str()) {
                        target_urls.push(u.to_string());
                        let is_auth_page =
                            u.contains("youtube.com") || u.contains("accounts.google.com");
                        if is_auth_page {
                            if let Some(tid) = t.get("id").and_then(|v| v.as_str()) {
                                auth_target_ids.push(tid.to_string());
                            }
                            if let Some(pws) =
                                t.get("webSocketDebuggerUrl").and_then(|v| v.as_str())
                            {
                                fallback_page_ws_url = Some(pws.to_string());
                            }
                        } else if fallback_page_ws_url.is_none() {
                            if let Some(pws) =
                                t.get("webSocketDebuggerUrl").and_then(|v| v.as_str())
                            {
                                fallback_page_ws_url = Some(pws.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let (ws_url, use_page_network_api) = if let Some(bws) = browser_ws_url {
        (bws, false)
    } else if let Some(pws) = fallback_page_ws_url {
        (pws, true)
    } else {
        return None;
    };

    let (ws, _) = tokio_tungstenite::connect_async(&ws_url).await.ok()?;
    let (mut ws_tx, mut ws_rx) = ws.split();
    let req_json = if use_page_network_api {
        r#"{"id":1,"method":"Network.getAllCookies","params":{}}"#
    } else {
        r#"{"id":1,"method":"Storage.getCookies","params":{}}"#
    };
    ws_tx.send(Message::Text(req_json.into())).await.ok()?;

    let cookies_arr = loop {
        let next = tokio::time::timeout(Duration::from_secs(2), ws_rx.next())
            .await
            .ok()??;
        let Ok(Message::Text(txt)) = next else {
            continue;
        };
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt) {
            if val.get("id").and_then(|v| v.as_u64()) == Some(1) {
                let arr = val
                    .pointer("/result/cookies")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                break arr;
            }
        }
    };

    let (jar, netscape) = parse_cdp_cookies(&cookies_arr, now_unix_secs() + 86_400 * 30);
    if close_after_capture && has_google_auth_cookies(&jar) && jar.contains_key("LOGIN_INFO") {
        if is_dedicated_instance {
            let _ = ws_tx
                .send(Message::Text(
                    r#"{"id":2,"method":"Browser.close","params":{}}"#.into(),
                ))
                .await;
        } else {
            for tid in auth_target_ids {
                let cmd = serde_json::json!({
                    "id": 3,
                    "method": "Target.closeTarget",
                    "params": { "targetId": tid }
                })
                .to_string();
                let _ = ws_tx.send(Message::Text(cmd.into())).await;
            }
        }
    }

    Some((jar, netscape, target_urls))
}

#[allow(dead_code)]
struct BrowserSpec {
    id: &'static str,
    name: &'static str,
    family: &'static str,
    engine: BrowserSignInEngine,
    ytdlp_hint: Option<&'static str>,
    bins: &'static [&'static str],
    flatpak_id: Option<&'static str>,
    mac_paths: &'static [&'static str],
    win_paths: &'static [&'static str],
}

const BROWSER_SPECS: &[BrowserSpec] = &[
    // --- Major Chromium-family (native Auto CDP) ---
    BrowserSpec {
        id: "chrome",
        name: "Google Chrome",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chrome"),
        bins: &["google-chrome", "google-chrome-stable", "google-chrome-beta"],
        flatpak_id: Some("com.google.Chrome"),
        mac_paths: &["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
        win_paths: &[
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ],
    },
    BrowserSpec {
        id: "chromium",
        name: "Chromium",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chromium"),
        bins: &["chromium", "chromium-browser"],
        flatpak_id: Some("org.chromium.Chromium"),
        mac_paths: &["/Applications/Chromium.app/Contents/MacOS/Chromium"],
        win_paths: &[r"C:\Program Files\Chromium\Application\chrome.exe"],
    },
    BrowserSpec {
        id: "brave",
        name: "Brave",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("brave"),
        bins: &["brave", "brave-browser", "brave-browser-stable"],
        flatpak_id: Some("com.brave.Browser"),
        mac_paths: &["/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"],
        win_paths: &[
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
            r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe",
        ],
    },
    BrowserSpec {
        id: "edge",
        name: "Microsoft Edge",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("edge"),
        bins: &["microsoft-edge", "microsoft-edge-stable", "microsoft-edge-beta"],
        flatpak_id: Some("com.microsoft.Edge"),
        mac_paths: &["/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"],
        win_paths: &[
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ],
    },
    BrowserSpec {
        id: "opera",
        name: "Opera",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("opera"),
        bins: &["opera", "opera-stable", "opera-beta"],
        flatpak_id: None,
        mac_paths: &["/Applications/Opera.app/Contents/MacOS/Opera"],
        win_paths: &[r"C:\Program Files\Opera\opera.exe"],
    },
    BrowserSpec {
        id: "opera_gx",
        name: "Opera GX",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("opera"),
        bins: &["opera-gx"],
        flatpak_id: None,
        mac_paths: &["/Applications/Opera GX.app/Contents/MacOS/Opera"],
        win_paths: &[r"C:\Program Files\Opera GX\opera.exe"],
    },
    BrowserSpec {
        id: "vivaldi",
        name: "Vivaldi",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("vivaldi"),
        bins: &["vivaldi", "vivaldi-stable", "vivaldi-snapshot"],
        flatpak_id: Some("com.vivaldi.Vivaldi"),
        mac_paths: &["/Applications/Vivaldi.app/Contents/MacOS/Vivaldi"],
        win_paths: &[r"C:\Program Files\Vivaldi\Application\vivaldi.exe"],
    },
    // --- Modern / Indie Chromium-family (native Auto CDP) ---
    BrowserSpec {
        id: "arc",
        name: "Arc",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chrome"),
        bins: &["arc", "arc-browser"],
        flatpak_id: None,
        mac_paths: &["/Applications/Arc.app/Contents/MacOS/Arc"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "dia",
        name: "Dia",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chrome"),
        bins: &["dia", "dia-browser"],
        flatpak_id: None,
        mac_paths: &["/Applications/Dia.app/Contents/MacOS/Dia"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "comet",
        name: "Comet",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chrome"),
        bins: &["comet", "comet-browser"],
        flatpak_id: None,
        mac_paths: &["/Applications/Comet.app/Contents/MacOS/Comet"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "helium",
        name: "Helium",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chromium"),
        bins: &["helium", "helium-browser"],
        flatpak_id: None,
        mac_paths: &["/Applications/Helium.app/Contents/MacOS/Helium"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "thorium",
        name: "Thorium",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chromium"),
        bins: &["thorium-browser", "thorium"],
        flatpak_id: None,
        mac_paths: &["/Applications/Thorium.app/Contents/MacOS/Thorium"],
        win_paths: &[r"C:\Program Files\Thorium\Application\thorium.exe"],
    },
    BrowserSpec {
        id: "ungoogled_chromium",
        name: "Ungoogled Chromium",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chromium"),
        bins: &["ungoogled-chromium"],
        flatpak_id: None,
        mac_paths: &["/Applications/Ungoogled Chromium.app/Contents/MacOS/Chromium"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "cromite",
        name: "Cromite",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chromium"),
        bins: &["cromite"],
        flatpak_id: None,
        mac_paths: &["/Applications/Cromite.app/Contents/MacOS/Cromite"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "yandex",
        name: "Yandex Browser",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("chrome"),
        bins: &["yandex-browser", "yandex-browser-stable"],
        flatpak_id: None,
        mac_paths: &["/Applications/Yandex.app/Contents/MacOS/Yandex"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "whale",
        name: "Naver Whale",
        family: "Chromium",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: Some("whale"),
        bins: &["naver-whale-stable", "whale"],
        flatpak_id: None,
        mac_paths: &["/Applications/Whale.app/Contents/MacOS/Whale"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "terminal_browser",
        name: "Terminal Browser (Kitty)",
        family: "Kitty CDP",
        engine: BrowserSignInEngine::TerminalBrowserCdp,
        ytdlp_hint: None,
        bins: &["terminal-browser"],
        flatpak_id: None,
        mac_paths: &[],
        win_paths: &[],
    },
    // --- Gecko-family Browsers (isolated `--no-remote --profile` Auto Popup) ---
    BrowserSpec {
        id: "firefox",
        name: "Firefox",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["firefox", "firefox-esr", "firefox-developer-edition", "firefox-nightly"],
        flatpak_id: Some("org.mozilla.firefox"),
        mac_paths: &["/Applications/Firefox.app/Contents/MacOS/firefox"],
        win_paths: &[
            r"C:\Program Files\Mozilla Firefox\firefox.exe",
            r"C:\Program Files (x86)\Mozilla Firefox\firefox.exe",
        ],
    },
    BrowserSpec {
        id: "zen",
        name: "Zen Browser",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["zen-browser", "zen", "zen-bin", "app.zen_browser.zen"],
        flatpak_id: Some("app.zen_browser.zen"),
        mac_paths: &[
            "/Applications/Zen Browser.app/Contents/MacOS/zen",
            "/Applications/Zen.app/Contents/MacOS/zen",
        ],
        win_paths: &[r"C:\Program Files\Zen Browser\zen.exe"],
    },
    BrowserSpec {
        id: "safari",
        name: "Safari",
        family: "WebKit",
        #[cfg(target_os = "macos")]
        engine: BrowserSignInEngine::NativeWebKit,
        #[cfg(not(target_os = "macos"))]
        engine: BrowserSignInEngine::ExternalBrowserHelper,
        ytdlp_hint: Some("safari"),
        bins: &[],
        flatpak_id: None,
        mac_paths: &[
            "/Applications/Safari.app/Contents/MacOS/Safari",
            "/System/Applications/Safari.app/Contents/MacOS/Safari",
        ],
        win_paths: &[],
    },
    BrowserSpec {
        id: "librewolf",
        name: "LibreWolf",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["librewolf"],
        flatpak_id: Some("io.gitlab.librewolf-community"),
        mac_paths: &["/Applications/LibreWolf.app/Contents/MacOS/librewolf"],
        win_paths: &[r"C:\Program Files\LibreWolf\librewolf.exe"],
    },
    BrowserSpec {
        id: "floorp",
        name: "Floorp",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["floorp"],
        flatpak_id: Some("one.ablaze.floorp"),
        mac_paths: &["/Applications/Floorp.app/Contents/MacOS/floorp"],
        win_paths: &[r"C:\Program Files\Ablaze Floorp\floorp.exe"],
    },
    BrowserSpec {
        id: "waterfox",
        name: "Waterfox",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["waterfox", "waterfox-g", "waterfox-current"],
        flatpak_id: None,
        mac_paths: &["/Applications/Waterfox.app/Contents/MacOS/waterfox"],
        win_paths: &[r"C:\Program Files\Waterfox\waterfox.exe"],
    },
    BrowserSpec {
        id: "mullvad",
        name: "Mullvad Browser",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["mullvad-browser"],
        flatpak_id: None,
        mac_paths: &["/Applications/Mullvad Browser.app/Contents/MacOS/firefox"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "tor",
        name: "Tor Browser",
        family: "Gecko",
        engine: BrowserSignInEngine::ExternalBrowserHelper,
        ytdlp_hint: Some("firefox"),
        bins: &["tor-browser", "torbrowser-launcher"],
        flatpak_id: None,
        mac_paths: &["/Applications/Tor Browser.app/Contents/MacOS/firefox"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "orion",
        name: "Orion",
        family: "WebKit",
        #[cfg(target_os = "macos")]
        engine: BrowserSignInEngine::NativeWebKit,
        #[cfg(not(target_os = "macos"))]
        engine: BrowserSignInEngine::ExternalBrowserHelper,
        ytdlp_hint: Some("safari"),
        bins: &[],
        flatpak_id: None,
        mac_paths: &["/Applications/Orion.app/Contents/MacOS/Orion"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "ladybird",
        name: "Ladybird",
        family: "LibWeb",
        engine: BrowserSignInEngine::ExternalBrowserHelper,
        ytdlp_hint: None,
        bins: &["Ladybird", "ladybird"],
        flatpak_id: None,
        mac_paths: &["/Applications/Ladybird.app/Contents/MacOS/Ladybird"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "epiphany",
        name: "GNOME Web (Epiphany)",
        family: "WebKit",
        engine: BrowserSignInEngine::ExternalBrowserHelper,
        ytdlp_hint: None,
        bins: &["epiphany"],
        flatpak_id: None,
        mac_paths: &[],
        win_paths: &[],
    },
    BrowserSpec {
        id: "qutebrowser",
        name: "Qutebrowser",
        family: "QtWebEngine",
        engine: BrowserSignInEngine::ChromiumCdp,
        ytdlp_hint: None,
        bins: &["qutebrowser"],
        flatpak_id: None,
        mac_paths: &["/Applications/qutebrowser.app/Contents/MacOS/qutebrowser"],
        win_paths: &[],
    },
    BrowserSpec {
        id: "midori",
        name: "Midori",
        family: "Gecko",
        engine: BrowserSignInEngine::GeckoProfile,
        ytdlp_hint: Some("firefox"),
        bins: &["midori"],
        flatpak_id: None,
        mac_paths: &[],
        win_paths: &[],
    },
];

/// Resolve a Flatpak exported binary wrapper inside the provided Flatpak `exports/bin` directories.
pub fn resolve_flatpak_export_path(app_id: &str, export_dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in export_dirs {
        let candidate = dir.join(app_id);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Extract the Flatpak application ID when `browser_path` points to a Flatpak `exports/bin/<id>` wrapper.
pub fn extract_flatpak_app_id(browser_path: &Path) -> Option<String> {
    let normalized = browser_path.to_string_lossy().replace('\\', "/");
    if normalized.contains("/flatpak/exports/bin/") {
        return browser_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_flatpak_export_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/var/lib/flatpak/exports/bin")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/share/flatpak/exports/bin"));
    }
    dirs
}

fn detect_spec_path(spec: &BrowserSpec) -> Option<PathBuf> {
    for bin in spec.bins {
        if let Some(p) = find_binary(bin) {
            return Some(p);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if spec.id == "chromium" {
            let snap_bin = PathBuf::from("/snap/bin/chromium");
            if snap_bin.is_file() {
                return Some(snap_bin);
            }
        }
        if let Some(app_id) = spec.flatpak_id {
            if let Some(p) = resolve_flatpak_export_path(app_id, &linux_flatpak_export_dirs()) {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in spec.mac_paths {
            let path = PathBuf::from(p);
            if path.is_file() {
                return Some(path);
            }
        }
        // Native macOS WKWebView is compiled directly into Phaenna, so Safari sign-in works
        // even if Safari.app lives behind a Cryptex/firmlink path.
        if spec.id == "safari" {
            return std::env::current_exe()
                .ok()
                .or_else(|| Some(PathBuf::from("/Applications/Safari.app/Contents/MacOS/Safari")));
        }
    }
    #[cfg(windows)]
    {
        for p in spec.win_paths {
            let path = PathBuf::from(p);
            if path.is_file() {
                return Some(path);
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let user_cands: &[&str] = match spec.id {
                "opera" => &[r"Programs\Opera\opera.exe"],
                "opera_gx" => &[r"Programs\Opera GX\opera.exe"],
                "vivaldi" => &[r"Vivaldi\Application\vivaldi.exe"],
                "brave" => &[r"BraveSoftware\Brave-Browser\Application\brave.exe"],
                "chrome" => &[r"Google\Chrome\Application\chrome.exe"],
                _ => &[],
            };
            for rel in user_cands {
                let p = local.join(rel);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (spec.mac_paths, spec.win_paths);
    }
    None
}

/// Build the full browser dropdown catalog:
/// `Auto-Detect` first, then all installed browsers on this host (CDP first),
/// then remaining known browsers, and `Custom Browser Path...` last.
pub fn build_browser_catalog() -> Vec<BrowserCatalogEntry> {
    let mut installed_cdp = Vec::new();
    let mut installed_other = Vec::new();
    let mut uninstalled = Vec::new();

    for spec in BROWSER_SPECS {
        let detected = detect_spec_path(spec);
        let entry = BrowserCatalogEntry {
            id: spec.id,
            name: spec.name,
            family: spec.family,
            engine: spec.engine,
            ytdlp_hint: spec.ytdlp_hint,
            detected_path: detected.clone(),
        };
        if detected.is_some() {
            if matches!(
                spec.engine,
                BrowserSignInEngine::ChromiumCdp
                    | BrowserSignInEngine::GeckoProfile
                    | BrowserSignInEngine::NativeWebKit
                    | BrowserSignInEngine::TerminalBrowserCdp
            ) {
                installed_cdp.push(entry);
            } else {
                installed_other.push(entry);
            }
        } else {
            uninstalled.push(entry);
        }
    }

    let auto_detected_path = installed_cdp
        .first()
        .and_then(|e| e.detected_path.clone());

    let mut out = Vec::with_capacity(BROWSER_SPECS.len() + 2);
    out.push(BrowserCatalogEntry {
        id: "auto",
        name: "Auto-Detect (Best Browser)",
        family: "Auto",
        engine: BrowserSignInEngine::AutoDetect,
        ytdlp_hint: None,
        detected_path: auto_detected_path,
    });
    out.extend(installed_cdp);
    out.extend(installed_other);
    out.extend(uninstalled);
    out.push(BrowserCatalogEntry {
        id: "custom",
        name: "Custom Browser Binary / Path...",
        family: "Any New Browser",
        engine: BrowserSignInEngine::CustomBinary,
        ytdlp_hint: None,
        detected_path: None,
    });
    out
}

static BROWSER_CATALOG_CACHE: OnceLock<Vec<BrowserCatalogEntry>> = OnceLock::new();

/// Process-wide cached browser dropdown catalog (safe to call every UI frame).
pub fn cached_browser_catalog() -> &'static [BrowserCatalogEntry] {
    BROWSER_CATALOG_CACHE.get_or_init(build_browser_catalog)
}

/// Optional ~600 MB Chromium cleanup recommendation, shown only when standalone Chromium is
/// installed via a recognized package manager AND at least one other automatic sign-in engine exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromiumCleanupAdvice {
    /// Exact OS/package-manager uninstall command verified against the host system.
    pub uninstall_command: String,
    /// Human-readable name of the alternative engine that will handle future sign-ins
    /// (e.g. "Safari WebKit", "Google Chrome", "Firefox", "Zen Browser", "Microsoft Edge").
    pub replacement_engine: String,
}

/// Full Chromium cleanup status for the Update / What's New modal (`[U]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromiumCleanupStatus {
    /// Standalone Chromium is installed AND another automatic sign-in engine is verified ready.
    CanRemove(ChromiumCleanupAdvice),
    /// Standalone Chromium is not installed (already removed or fresh Zero-Chromium install).
    AlreadyClean {
        active_engine: String,
        os_reference_command: Option<String>,
    },
    /// Standalone Chromium is installed and is currently the ONLY automatic popup browser.
    OnlyBrowserKeep,
}

impl ChromiumCleanupStatus {
    /// Copyable uninstall command for this status (`None` when Chromium is the user's sole browser).
    pub fn copyable_command(&self) -> Option<&str> {
        match self {
            Self::CanRemove(advice) => Some(advice.uninstall_command.as_str()),
            Self::AlreadyClean {
                os_reference_command,
                ..
            } => os_reference_command.as_deref(),
            Self::OnlyBrowserKeep => None,
        }
    }
}

fn find_non_chromium_replacement_engine(
    catalog: &[BrowserCatalogEntry],
    has_macos_webkit: bool,
) -> Option<String> {
    let pick_engine = |target: BrowserSignInEngine| -> Option<&'static str> {
        catalog.iter().find_map(|entry| {
            if entry.id != "chromium" && entry.engine == target && entry.detected_path.is_some() {
                Some(entry.name)
            } else {
                None
            }
        })
    };

    let replacement = pick_engine(BrowserSignInEngine::ChromiumCdp)
        .or_else(|| pick_engine(BrowserSignInEngine::GeckoProfile))
        .or_else(|| pick_engine(BrowserSignInEngine::NativeWebKit))
        .or_else(|| pick_engine(BrowserSignInEngine::TerminalBrowserCdp))
        .or_else(|| has_macos_webkit.then_some("Safari WebKit"))?;

    if replacement == "Safari" && has_macos_webkit {
        Some("Safari WebKit".to_string())
    } else {
        Some(replacement.to_string())
    }
}

/// Pure evaluator for safe Chromium cleanup eligibility (used by both runtime detection and unit tests).
#[cfg_attr(not(test), allow(dead_code))]
pub fn evaluate_chromium_cleanup_advice(
    catalog: &[BrowserCatalogEntry],
    has_macos_webkit: bool,
    verified_uninstall_command: Option<String>,
) -> Option<ChromiumCleanupAdvice> {
    let uninstall_command = verified_uninstall_command?;
    let replacement_engine = find_non_chromium_replacement_engine(catalog, has_macos_webkit)?;

    Some(ChromiumCleanupAdvice {
        uninstall_command,
        replacement_engine,
    })
}

/// Pure evaluator for all 3 Update Modal Chromium cleanup states (`CanRemove`, `AlreadyClean`, `OnlyBrowserKeep`).
pub fn evaluate_chromium_cleanup_status(
    catalog: &[BrowserCatalogEntry],
    has_macos_webkit: bool,
    has_chromium_installed: bool,
    verified_uninstall_command: Option<String>,
    os_reference_command: Option<String>,
) -> ChromiumCleanupStatus {
    let replacement = find_non_chromium_replacement_engine(catalog, has_macos_webkit);
    if has_chromium_installed {
        if let (Some(uninstall_command), Some(replacement_engine)) =
            (verified_uninstall_command, replacement)
        {
            return ChromiumCleanupStatus::CanRemove(ChromiumCleanupAdvice {
                uninstall_command,
                replacement_engine,
            });
        }
        return ChromiumCleanupStatus::OnlyBrowserKeep;
    }

    let active_engine = replacement.unwrap_or_else(|| "Cookie Import".to_string());
    ChromiumCleanupStatus::AlreadyClean {
        active_engine,
        os_reference_command,
    }
}

fn probe_command_success(program: &str, args: &[&str]) -> bool {
    let Some(bin) = find_binary(program) else {
        return false;
    };
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Returns true only when `dpkg-query -W -f='${Status}'` reports an actively installed package
/// (rejects `deinstall ok config-files` residual stubs).
pub fn dpkg_status_is_installed(status_stdout: &str) -> bool {
    status_stdout
        .trim()
        .eq_ignore_ascii_case("install ok installed")
}

#[cfg(target_os = "linux")]
fn probe_dpkg_installed(pkg: &str) -> bool {
    let Some(bin) = find_binary("dpkg-query") else {
        return false;
    };
    let Ok(out) = Command::new(bin)
        .args(["-W", "-f=${Status}", pkg])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    out.status.success() && dpkg_status_is_installed(&String::from_utf8_lossy(&out.stdout))
}

/// Choose the cleanest uninstall command for Debian/Ubuntu (handling Ubuntu's Snap transitional stub).
pub fn select_ubuntu_debian_chromium_command(
    has_snap_chromium: bool,
    has_dpkg_chromium: bool,
    has_dpkg_chromium_browser: bool,
) -> Option<String> {
    if has_snap_chromium && has_dpkg_chromium_browser {
        return Some("sudo snap remove chromium && sudo apt autoremove chromium-browser".to_string());
    }
    if has_snap_chromium {
        return Some("sudo snap remove chromium".to_string());
    }
    if has_dpkg_chromium {
        return Some("sudo apt autoremove chromium".to_string());
    }
    if has_dpkg_chromium_browser {
        return Some("sudo apt autoremove chromium-browser".to_string());
    }
    None
}

/// Extract an exact standalone `chromium` entry name from `nix profile list --json` or text output,
/// ignoring `ungoogled-chromium` and non-chromium packages.
pub fn parse_nix_profile_chromium_entry(output: &str) -> Option<String> {
    let is_standalone_chromium_name = |name: &str| -> bool {
        let lower = name.trim().to_ascii_lowercase();
        lower == "chromium"
            || (lower.starts_with("chromium-")
                && lower["chromium-".len()..].chars().all(|c| c.is_ascii_digit()))
    };

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(output) {
        if let Some(elements) = val.get("elements").and_then(|v| v.as_object()) {
            for (name, _) in elements {
                if is_standalone_chromium_name(name) {
                    return Some(name.clone());
                }
            }
        }
    }

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Name:") {
            let name = rest.trim();
            if is_standalone_chromium_name(name) {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// Host-OS default Chromium uninstall command shown as a reference when Chromium is already absent.
fn detect_os_chromium_uninstall_reference() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if find_binary("brew").is_some() {
            return Some("brew uninstall --cask chromium".to_string());
        }
        Some("rm -rf \"/Applications/Chromium.app\"".to_string())
    }

    #[cfg(target_os = "linux")]
    {
        if find_binary("pacman").is_some() {
            return Some("sudo pacman -Rs chromium".to_string());
        }
        if find_binary("apt").is_some() || find_binary("apt-get").is_some() {
            if find_binary("snap").is_some() {
                return Some("sudo snap remove chromium".to_string());
            }
            return Some("sudo apt autoremove chromium".to_string());
        }
        if find_binary("dnf").is_some() {
            return Some("sudo dnf remove chromium".to_string());
        }
        if find_binary("zypper").is_some() {
            return Some("sudo zypper remove --clean-deps chromium".to_string());
        }
        if find_binary("apk").is_some() {
            return Some("sudo apk del chromium".to_string());
        }
        if find_binary("nix").is_some() {
            return Some("nix profile remove chromium".to_string());
        }
        if find_binary("flatpak").is_some() {
            return Some("flatpak uninstall org.chromium.Chromium".to_string());
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

fn has_standalone_chromium_installed() -> bool {
    let has_bin = cached_browser_catalog()
        .iter()
        .any(|entry| entry.id == "chromium" && entry.detected_path.is_some());
    #[cfg(target_os = "macos")]
    {
        has_bin || Path::new("/Applications/Chromium.app").exists()
    }
    #[cfg(not(target_os = "macos"))]
    {
        has_bin
    }
}

fn detect_installed_chromium_uninstall_command() -> Option<String> {
    if !has_standalone_chromium_installed() {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        if probe_command_success("brew", &["list", "--cask", "chromium"]) {
            return Some("brew uninstall --cask chromium".to_string());
        }
        if Path::new("/Applications/Chromium.app").exists() {
            return Some("rm -rf \"/Applications/Chromium.app\"".to_string());
        }
        None
    }

    #[cfg(target_os = "linux")]
    {
        if probe_command_success("pacman", &["-Q", "chromium"]) {
            return Some("sudo pacman -Rs chromium".to_string());
        }
        if let Some(cmd) = select_ubuntu_debian_chromium_command(
            probe_command_success("snap", &["list", "chromium"]),
            probe_dpkg_installed("chromium"),
            probe_dpkg_installed("chromium-browser"),
        ) {
            return Some(cmd);
        }
        if probe_command_success("rpm", &["-q", "chromium"]) {
            if find_binary("dnf").is_some() {
                return Some("sudo dnf remove chromium".to_string());
            }
            if find_binary("zypper").is_some() {
                return Some("sudo zypper remove --clean-deps chromium".to_string());
            }
        }
        if probe_command_success("apk", &["info", "-e", "chromium"]) {
            return Some("sudo apk del chromium".to_string());
        }
        if let Some(nix_bin) = find_binary("nix") {
            let nix_entry = Command::new(&nix_bin)
                .args(["profile", "list", "--json"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| parse_nix_profile_chromium_entry(&String::from_utf8_lossy(&o.stdout)))
                .or_else(|| {
                    Command::new(&nix_bin)
                        .args(["profile", "list"])
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .and_then(|o| {
                            parse_nix_profile_chromium_entry(&String::from_utf8_lossy(&o.stdout))
                        })
                });
            if let Some(entry) = nix_entry {
                return Some(format!("nix profile remove {entry}"));
            }
        }
        if probe_command_success("flatpak", &["info", "org.chromium.Chromium"]) {
            return Some("flatpak uninstall org.chromium.Chromium".to_string());
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// Detect the full Chromium cleanup status for the Update / What's New modal.
pub fn detect_chromium_cleanup_status() -> ChromiumCleanupStatus {
    let has_chromium = has_standalone_chromium_installed();
    let uninstall_cmd = if has_chromium {
        detect_installed_chromium_uninstall_command()
    } else {
        None
    };
    let os_ref = if has_chromium {
        None
    } else {
        detect_os_chromium_uninstall_reference()
    };
    evaluate_chromium_cleanup_status(
        cached_browser_catalog(),
        cfg!(target_os = "macos"),
        has_chromium,
        uninstall_cmd,
        os_ref,
    )
}

/// Detect whether standalone Chromium can be safely removed without losing automatic Google Sign-In.
pub fn detect_safe_chromium_cleanup_advice() -> Option<ChromiumCleanupAdvice> {
    match detect_chromium_cleanup_status() {
        ChromiumCleanupStatus::CanRemove(advice) => Some(advice),
        _ => None,
    }
}

static CHROMIUM_CLEANUP_STATUS_CACHE: OnceLock<ChromiumCleanupStatus> = OnceLock::new();
static CHROMIUM_CLEANUP_WARM_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static CHROMIUM_CLEANUP_REDRAW_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Spawn a one-shot background thread to populate the Chromium cleanup cache off the UI thread.
pub fn warm_chromium_cleanup_advice_cache() {
    if CHROMIUM_CLEANUP_STATUS_CACHE.get().is_some() {
        return;
    }
    if !CHROMIUM_CLEANUP_WARM_STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let _ = std::thread::Builder::new()
            .name("phaenna-chromium-probe".to_string())
            .spawn(|| {
                let _ = CHROMIUM_CLEANUP_STATUS_CACHE.get_or_init(detect_chromium_cleanup_status);
                CHROMIUM_CLEANUP_REDRAW_PENDING.store(true, std::sync::atomic::Ordering::Release);
            });
    }
}

/// Returns `true` once after the background Chromium probe finishes so the TUI loop can redraw immediately.
pub fn take_chromium_cleanup_probe_just_finished() -> bool {
    CHROMIUM_CLEANUP_REDRAW_PENDING.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Non-blocking cache lookup for TUI render frames; kicks off background warm-up if uninitialized.
pub fn cached_chromium_cleanup_status() -> Option<&'static ChromiumCleanupStatus> {
    if let Some(cached) = CHROMIUM_CLEANUP_STATUS_CACHE.get() {
        return Some(cached);
    }
    warm_chromium_cleanup_advice_cache();
    None
}

/// Detect any installed browser usable for isolated automatic Google Sign-In popups
/// (Chromium-family CDP or Firefox/Gecko isolated profile).
pub fn detect_popup_browser() -> Option<(&'static str, PathBuf)> {
    if let Some((path, label)) = find_chromium_popup_browser() {
        return Some((label, path));
    }
    if let Some((path, label)) = find_gecko_popup_browser() {
        return Some((label, path));
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(exe) = std::env::current_exe() {
            return Some(("Safari WebKit", exe));
        }
        return Some((
            "Safari WebKit",
            PathBuf::from("/Applications/Safari.app/Contents/MacOS/Safari"),
        ));
    }
    #[cfg(not(target_os = "macos"))]
    None
}

fn find_chromium_popup_browser() -> Option<(PathBuf, &'static str)> {
    for entry in cached_browser_catalog() {
        if entry.engine == BrowserSignInEngine::ChromiumCdp {
            if let Some(ref p) = entry.detected_path {
                return Some((p.clone(), entry.name));
            }
        }
    }
    None
}

fn find_gecko_popup_browser() -> Option<(PathBuf, &'static str)> {
    for entry in cached_browser_catalog() {
        if entry.engine == BrowserSignInEngine::GeckoProfile {
            if let Some(ref p) = entry.detected_path {
                return Some((p.clone(), entry.name));
            }
        }
    }
    None
}

fn allocate_ephemeral_cdp_port() -> std::result::Result<u16, String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Failed to allocate local CDP port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed reading local CDP port: {e}"))?
        .port();
    Ok(port)
}

/// RAII cleanup guard ensuring an isolated popup browser process and temporary profile dir never leak.
struct PopupBrowserGuard {
    child: Option<Child>,
    profile_dir: PathBuf,
}

impl PopupBrowserGuard {
    fn shutdown(&mut self) {
        if let Some(ref mut ch) = self.child {
            match ch.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    #[cfg(unix)]
                    {
                        // Give `flatpak run` and Gecko popups a brief graceful SIGTERM window
                        // before falling back to SIGKILL so sandboxed children clean up cleanly.
                        let _ = Command::new("kill")
                            .args(["-TERM", &ch.id().to_string()])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                        for _ in 0..3 {
                            if matches!(ch.try_wait(), Ok(Some(_))) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                    if !matches!(ch.try_wait(), Ok(Some(_))) {
                        let _ = ch.kill();
                        let _ = ch.wait();
                    }
                }
            }
        }
        self.child = None;
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

impl Drop for PopupBrowserGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Build the Chromium `--app` popup launch argument vector (pure helper for unit tests).
pub fn build_chromium_popup_args(port: u16, profile_dir: &Path, url: &str) -> Vec<String> {
    vec![
        format!("--remote-debugging-port={port}"),
        format!("--user-data-dir={}", profile_dir.to_string_lossy()),
        format!("--app={url}"),
        "--window-size=500,720".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--new-window".to_string(),
    ]
}

/// Build isolated Qutebrowser (QtWebEngine/Chromium) CDP popup launch arguments.
pub fn build_qutebrowser_popup_args(port: u16, profile_dir: &Path, url: &str) -> Vec<String> {
    vec![
        "--basedir".to_string(),
        profile_dir.to_string_lossy().into_owned(),
        "--qt-arg".to_string(),
        "remote-debugging-port".to_string(),
        port.to_string(),
        url.to_string(),
    ]
}

fn session_ready_from_cdp(
    jar: &HashMap<String, String>,
    urls: &[String],
) -> bool {
    let still_on_accounts = urls
        .iter()
        .any(|u| u.contains("accounts.google.com") || u.contains("/signin"));
    let landed_on_youtube = urls.iter().any(|u| u.contains("youtube.com"));
    !still_on_accounts
        && (landed_on_youtube || jar.contains_key("LOGIN_INFO"))
        && has_google_auth_cookies(jar)
        && jar.contains_key("LOGIN_INFO")
}

fn build_popup_command(browser_path: &Path, profile_dir: &Path, args: &[String]) -> Command {
    if let Some(app_id) = extract_flatpak_app_id(browser_path) {
        if let Some(flatpak_bin) = find_binary("flatpak") {
            let mut cmd = Command::new(flatpak_bin);
            cmd.arg("run")
                .arg(format!("--filesystem={}", profile_dir.to_string_lossy()))
                .arg(app_id)
                .args(args);
            return cmd;
        }
    }
    let mut cmd = Command::new(browser_path);
    cmd.args(args);
    cmd
}

async fn run_chromium_popup_signin(
    client: &reqwest::Client,
    browser_path: &Path,
    browser_label: &str,
    mut cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String),
) -> std::result::Result<GoogleAccountSession, String> {
    let port = allocate_ephemeral_cdp_port()?;
    let profile_dir = std::env::temp_dir().join(format!(
        "phaenna-auth-popup-{}-{}",
        std::process::id(),
        port
    ));
    let _ = std::fs::remove_dir_all(&profile_dir);
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("Failed creating temporary browser profile: {e}"))?;

    let args = if browser_label.eq_ignore_ascii_case("Qutebrowser") {
        build_qutebrowser_popup_args(port, &profile_dir, GOOGLE_YOUTUBE_SERVICE_LOGIN_URL)
    } else {
        build_chromium_popup_args(port, &profile_dir, GOOGLE_YOUTUBE_SERVICE_LOGIN_URL)
    };
    let child = build_popup_command(browser_path, &profile_dir, &args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed launching {browser_label} popup: {e}"))?;

    let mut guard = PopupBrowserGuard {
        child: Some(child),
        profile_dir,
    };

    on_ready(format!("{browser_label} popup"));

    let deadline = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = &mut deadline => {
                guard.shutdown();
                return Err("Browser sign-in timed out after 5 minutes".to_string());
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    guard.shutdown();
                    return Err("Sign-in cancelled".to_string());
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(900)) => {}
        }

        if *cancel_rx.borrow() {
            guard.shutdown();
            return Err("Sign-in cancelled".to_string());
        }

        if let Some(ref mut ch) = guard.child {
            if let Ok(Some(_)) = ch.try_wait() {
                guard.shutdown();
                return Err(
                    "Browser sign-in window was closed before completing login.".to_string(),
                );
            }
        }

        let Some((jar, netscape, target_urls)) =
            cdp_fetch_cookies_and_optionally_close(client, port, false, true).await
        else {
            continue;
        };

        if session_ready_from_cdp(&jar, &target_urls) {
            // Brief settle pause so trailing YouTube cookies (SIDCC, __Secure-3PSIDTS) flush before closing.
            tokio::time::sleep(Duration::from_millis(500)).await;
            let (final_jar, final_netscape) =
                cdp_fetch_cookies_and_optionally_close(client, port, true, true)
                    .await
                    .filter(|(j, _, _)| has_google_auth_cookies(j) && j.contains_key("LOGIN_INFO"))
                    .map(|(j, n, _)| (j, n))
                    .unwrap_or((jar, netscape));
            tokio::time::sleep(Duration::from_millis(200)).await;
            guard.shutdown();

            let mut session = build_first_party_session(
                "google-account@youtube",
                final_jar,
                Some(final_netscape),
            );
            hydrate_innertube_identity(client, &mut session).await;
            return Ok(session);
        }
    }
}

async fn run_terminal_browser_popup_signin(
    client: &reqwest::Client,
    mut cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String),
) -> std::result::Result<GoogleAccountSession, String> {
    let pre_existing_ports: HashSet<u16> = discover_terminal_browser_instances()
        .await
        .into_iter()
        .map(|(p, _)| p)
        .collect();

    Command::new("terminal-browser")
        .args([
            "open",
            GOOGLE_YOUTUBE_SERVICE_LOGIN_URL,
            "--split",
            "right",
            "--size",
            "0.38",
            "--no-merge",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not launch terminal-browser ({e})"))?;

    on_ready("Kitty split (terminal-browser)".to_string());

    let deadline = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = &mut deadline => {
                return Err("Browser sign-in timed out after 5 minutes".to_string());
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    return Err("Sign-in cancelled".to_string());
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(1200)) => {}
        }

        if *cancel_rx.borrow() {
            return Err("Sign-in cancelled".to_string());
        }

        let mut ordered = discover_terminal_browser_instances().await;
        ordered.sort_by_key(|(port, _)| usize::from(pre_existing_ports.contains(port)));

        for (port, ls_urls) in ordered {
            let Some((jar, netscape, target_urls)) =
                cdp_fetch_cookies_and_optionally_close(client, port, false, false).await
            else {
                continue;
            };

            let all_urls: Vec<String> = if target_urls.is_empty() {
                ls_urls
            } else {
                target_urls
            };

            if session_ready_from_cdp(&jar, &all_urls) {
                let is_dedicated = !pre_existing_ports.contains(&port);
                tokio::time::sleep(Duration::from_millis(500)).await;
                let (final_jar, final_netscape) =
                    cdp_fetch_cookies_and_optionally_close(client, port, true, is_dedicated)
                        .await
                        .filter(|(j, _, _)| {
                            has_google_auth_cookies(j) && j.contains_key("LOGIN_INFO")
                        })
                        .map(|(j, n, _)| (j, n))
                        .unwrap_or((jar, netscape));

                let mut session = build_first_party_session(
                    "google-account@youtube",
                    final_jar,
                    Some(final_netscape),
                );
                hydrate_innertube_identity(client, &mut session).await;
                return Ok(session);
            }
        }
    }
}

/// Build isolated Firefox/Gecko launch arguments (`--no-remote --profile <temp_dir> --new-window <url>`).
pub fn build_gecko_popup_args(profile_dir: &Path, url: &str) -> Vec<String> {
    vec![
        "--no-remote".to_string(),
        "--profile".to_string(),
        profile_dir.to_string_lossy().into_owned(),
        "--new-window".to_string(),
        url.to_string(),
    ]
}

const GECKO_POPUP_USER_JS: &str = r#"// Phaenna isolated sign-in profile — skip first-run welcome / default-browser prompts
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("trailhead.firstrun.didSeeAboutWelcome", true);
"#;

/// Snapshot an isolated Gecko profile's `cookies.sqlite` (+ WAL/SHM) and extract YouTube/Google cookies.
pub async fn read_gecko_cookies_sqlite(
    profile_dir: &Path,
    default_expiry: i64,
) -> Option<(HashMap<String, String>, String)> {
    let src_db = profile_dir.join("cookies.sqlite");
    if !src_db.is_file() {
        return None;
    }

    let snap_dir = profile_dir.join(".phaenna-snap");
    let _ = std::fs::create_dir_all(&snap_dir);
    let snap_db = snap_dir.join("cookies.sqlite");
    if std::fs::copy(&src_db, &snap_db).is_err() {
        return None;
    }
    for suffix in ["-wal", "-shm"] {
        let src_side = profile_dir.join(format!("cookies.sqlite{suffix}"));
        let dst_side = snap_dir.join(format!("cookies.sqlite{suffix}"));
        if src_side.is_file() {
            let _ = std::fs::copy(&src_side, &dst_side);
        } else if dst_side.exists() {
            let _ = std::fs::remove_file(&dst_side);
        }
    }

    use sqlx::{Connection, Row};
    let opts = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&snap_db)
        .create_if_missing(false);
    let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.ok()?;
    let rows = sqlx::query(
        "SELECT host, path, isSecure, expiry, name, value FROM moz_cookies",
    )
    .fetch_all(&mut conn)
    .await
    .ok()?;
    let _ = conn.close().await;
    let _ = std::fs::remove_dir_all(&snap_dir);

    let mut jar: HashMap<String, String> = HashMap::new();
    let mut priorities: HashMap<String, u8> = HashMap::new();
    let mut lines = String::from("# Netscape HTTP Cookie File\n");
    for row in rows {
        let host: String = row.try_get(0).unwrap_or_default();
        if !is_youtube_or_google_domain(&host) {
            continue;
        }
        let path: String = row.try_get(1).unwrap_or_else(|_| "/".to_string());
        let is_secure: i64 = row.try_get(2).unwrap_or(1);
        let raw_exp: i64 = row.try_get(3).unwrap_or(0);
        let name: String = row.try_get(4).unwrap_or_default();
        let value: String = row.try_get(5).unwrap_or_default();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let exp = if raw_exp > 10_000_000_000 {
            raw_exp / 1000
        } else if raw_exp > 0 {
            raw_exp
        } else {
            default_expiry
        };
        let sub_flag = if host.starts_with('.') { "TRUE" } else { "FALSE" };
        let sec_flag = if is_secure != 0 { "TRUE" } else { "FALSE" };

        insert_cookie_with_priority(
            &mut jar,
            &mut priorities,
            &host,
            name.clone(),
            value.clone(),
        );
        lines.push_str(&format!(
            "{host}\t{sub_flag}\t{path}\t{sec_flag}\t{exp}\t{name}\t{value}\n"
        ));
    }

    Some((jar, lines))
}

async fn run_gecko_popup_signin(
    client: &reqwest::Client,
    browser_path: &Path,
    browser_label: &str,
    mut cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String),
) -> std::result::Result<GoogleAccountSession, String> {
    let nonce: u32 = rand::random();
    let profile_dir = std::env::temp_dir().join(format!(
        "phaenna-gecko-popup-{}-{nonce:x}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&profile_dir);
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("Failed creating temporary {browser_label} profile: {e}"))?;
    let _ = std::fs::write(profile_dir.join("user.js"), GECKO_POPUP_USER_JS);

    let args = build_gecko_popup_args(&profile_dir, GOOGLE_YOUTUBE_SERVICE_LOGIN_URL);
    let child = build_popup_command(browser_path, &profile_dir, &args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed launching {browser_label} popup: {e}"))?;

    let mut guard = PopupBrowserGuard {
        child: Some(child),
        profile_dir: profile_dir.clone(),
    };

    on_ready(format!("{browser_label} isolated popup"));

    let deadline = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = &mut deadline => {
                guard.shutdown();
                return Err("Browser sign-in timed out after 5 minutes".to_string());
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    guard.shutdown();
                    return Err("Sign-in cancelled".to_string());
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(1000)) => {}
        }

        if *cancel_rx.borrow() {
            guard.shutdown();
            return Err("Sign-in cancelled".to_string());
        }

        if let Some(ref mut ch) = guard.child {
            if let Ok(Some(_)) = ch.try_wait() {
                // Do one final cookie read in case the user closed the window right after YouTube loaded.
                if let Some((jar, netscape)) =
                    read_gecko_cookies_sqlite(&profile_dir, now_unix_secs() + 86_400 * 30).await
                {
                    if has_google_auth_cookies(&jar) && jar.contains_key("LOGIN_INFO") {
                        guard.shutdown();
                        let mut session = build_first_party_session(
                            "google-account@youtube",
                            jar,
                            Some(netscape),
                        );
                        hydrate_innertube_identity(client, &mut session).await;
                        return Ok(session);
                    }
                }
                guard.shutdown();
                return Err(format!(
                    "{browser_label} sign-in window was closed before completing login."
                ));
            }
        }

        let Some((jar, netscape)) =
            read_gecko_cookies_sqlite(&profile_dir, now_unix_secs() + 86_400 * 30).await
        else {
            continue;
        };

        if has_google_auth_cookies(&jar) && jar.contains_key("LOGIN_INFO") {
            // Brief settle pause so trailing YouTube cookies flush to WAL, then grab final snapshot.
            tokio::time::sleep(Duration::from_millis(900)).await;
            let (final_jar, final_netscape) =
                read_gecko_cookies_sqlite(&profile_dir, now_unix_secs() + 86_400 * 30)
                    .await
                    .filter(|(j, _)| has_google_auth_cookies(j))
                    .unwrap_or((jar, netscape));
            guard.shutdown();

            let mut session = build_first_party_session(
                "google-account@youtube",
                final_jar,
                Some(final_netscape),
            );
            hydrate_innertube_identity(client, &mut session).await;
            return Ok(session);
        }
    }
}

/// Entrypoint invoked by the hidden `--internal-webview-login` child process on macOS.
/// Runs Apple's native `WKWebView` sign-in popup on the child process's main thread and writes
/// captured YouTube/Google cookies as JSON to `output_path` (`0600`).
pub fn run_internal_macos_webview_login(output_path: &Path, window_title: &str) -> i32 {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        extern "C" {
            fn phaenna_macos_webview_login(
                login_url: *const std::ffi::c_char,
                output_json_path: *const std::ffi::c_char,
                window_title: *const std::ffi::c_char,
            ) -> std::ffi::c_int;
        }
        let Ok(url_c) = CString::new(GOOGLE_YOUTUBE_SERVICE_LOGIN_URL) else {
            return 3;
        };
        let Ok(out_c) = CString::new(output_path.to_string_lossy().as_ref()) else {
            return 3;
        };
        let title_c = CString::new(window_title).ok();
        unsafe {
            phaenna_macos_webview_login(
                url_c.as_ptr(),
                out_c.as_ptr(),
                title_c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            ) as i32
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (output_path, window_title);
        3
    }
}

/// Parse the JSON cookie array emitted by the native macOS `WKWebView` sign-in popup.
pub fn parse_webkit_cookie_json(
    raw_json: &str,
    default_expiry: i64,
) -> std::result::Result<(HashMap<String, String>, String), String> {
    let arr: Vec<serde_json::Value> = serde_json::from_str(raw_json)
        .map_err(|e| format!("Failed parsing captured WebKit cookies: {e}"))?;
    let (jar, netscape) = parse_cdp_cookies(&arr, default_expiry);
    if !has_google_auth_cookies(&jar) || !jar.contains_key("LOGIN_INFO") {
        return Err("Captured WebKit session is missing YouTube authentication cookies.".to_string());
    }
    Ok((jar, netscape))
}

async fn run_macos_webkit_popup_signin(
    client: &reqwest::Client,
    browser_label: &str,
    mut cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String),
) -> std::result::Result<GoogleAccountSession, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Failed locating Phaenna binary for WebKit sign-in: {e}"))?;
    let nonce: u32 = rand::random();
    let profile_dir = std::env::temp_dir().join(format!(
        "phaenna-webkit-auth-{}-{nonce:x}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&profile_dir);
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("Failed creating temporary WebKit auth directory: {e}"))?;
    let output_path = profile_dir.join("cookies.json");
    let title = format!("Phaenna — Sign in with Google ({browser_label} WebKit)");

    let child = Command::new(&exe)
        .args([
            "--internal-webview-login",
            &output_path.to_string_lossy(),
            "--internal-webview-title",
            &title,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed launching {browser_label} WebKit sign-in popup: {e}"))?;

    let mut guard = PopupBrowserGuard {
        child: Some(child),
        profile_dir,
    };

    on_ready(format!("{browser_label} WebKit popup"));

    let deadline = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = &mut deadline => {
                guard.shutdown();
                return Err("Browser sign-in timed out after 5 minutes".to_string());
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    guard.shutdown();
                    return Err("Sign-in cancelled".to_string());
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }

        if *cancel_rx.borrow() {
            guard.shutdown();
            return Err("Sign-in cancelled".to_string());
        }

        if let Some(ref mut ch) = guard.child {
            if let Ok(Some(status)) = ch.try_wait() {
                let code = status.code().unwrap_or(1);
                let webkit_hint = " Tip: If your Google account enforces a Hardware Passkey or Enterprise SSO, pick Chrome/Firefox/Brave in the browser dropdown or use Tab [3] Cookie Import.";
                let result = if code == 0 {
                    std::fs::read_to_string(&output_path)
                        .map_err(|e| format!("Could not read captured WebKit cookies: {e}.{webkit_hint}"))
                        .and_then(|raw| {
                            parse_webkit_cookie_json(&raw, now_unix_secs() + 86_400 * 30)
                                .map_err(|e| format!("{e}{webkit_hint}"))
                        })
                } else if code == 2 {
                    Err("Browser sign-in window was closed before completing login.".to_string())
                } else if code == 3 {
                    Err(format!("Browser sign-in timed out after 5 minutes.{webkit_hint}"))
                } else {
                    Err(format!(
                        "{browser_label} WebKit sign-in exited unexpectedly (code {code}).{webkit_hint}"
                    ))
                };
                guard.shutdown();

                let (jar, netscape) = result?;
                let mut session =
                    build_first_party_session("google-account@youtube", jar, Some(netscape));
                hydrate_innertube_identity(client, &mut session).await;
                return Ok(session);
            }
        }
    }
}

/// Launch an isolated Browser Popup using a user-selected browser catalog entry (or custom binary).
pub async fn run_browser_popup_google_signin_for(
    client: reqwest::Client,
    selected: BrowserCatalogEntry,
    custom_binary: Option<String>,
    cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String),
) -> std::result::Result<GoogleAccountSession, String> {
    match selected.engine {
        BrowserSignInEngine::AutoDetect => {
            run_browser_popup_google_signin(client, cancel_rx, on_ready).await
        }
        BrowserSignInEngine::ChromiumCdp => {
            let Some(path) = selected.detected_path else {
                return Err(format!(
                    "{} is not installed on this machine. Pick another installed browser in the dropdown or use [3] Cookie Import.",
                    selected.name
                ));
            };
            run_chromium_popup_signin(&client, &path, selected.name, cancel_rx, on_ready).await
        }
        BrowserSignInEngine::GeckoProfile => {
            let Some(path) = selected.detected_path else {
                return Err(format!(
                    "{} is not installed on this machine. Pick another installed browser in the dropdown or use [3] Cookie Import.",
                    selected.name
                ));
            };
            run_gecko_popup_signin(&client, &path, selected.name, cancel_rx, on_ready).await
        }
        BrowserSignInEngine::NativeWebKit => {
            run_macos_webkit_popup_signin(&client, selected.name, cancel_rx, on_ready).await
        }
        BrowserSignInEngine::TerminalBrowserCdp => {
            if find_binary("terminal-browser").is_none() {
                return Err(
                    "terminal-browser is not installed in PATH. Pick another browser or use [3] Cookie Import."
                        .to_string(),
                );
            }
            run_terminal_browser_popup_signin(&client, cancel_rx, on_ready).await
        }
        BrowserSignInEngine::CustomBinary => {
            let raw = custom_binary.unwrap_or_default();
            let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            if trimmed.is_empty() {
                return Err(
                    "Enter a browser binary name (e.g. `helium-browser`) or full executable path first."
                        .to_string(),
                );
            }
            let expanded = expand_tilde_path(trimmed);
            let resolved = if expanded.is_file() {
                expanded
            } else if let Some(found) = find_binary(trimmed) {
                found
            } else {
                return Err(format!(
                    "Browser binary not found: `{trimmed}`. Check the path or binary name in PATH."
                ));
            };
            run_chromium_popup_signin(&client, &resolved, trimmed, cancel_rx, on_ready).await
        }
        BrowserSignInEngine::ExternalBrowserHelper => Err(format!(
            "{} uses {} (not Chromium CDP). Use the Cookie Import flow on tab [3].",
            selected.name, selected.family
        )),
    }
}

/// Open YouTube Sign-In in a specific non-Chromium browser (Firefox, Zen, Safari, LibreWolf, etc.)
/// so the user can sign in and export `cookies.txt` into Tab `[3] Cookie Import`.
pub fn open_url_in_specific_browser(
    entry: &BrowserCatalogEntry,
    url: &str,
) -> std::result::Result<String, String> {
    if let Some(ref path) = entry.detected_path {
        #[cfg(target_os = "macos")]
        if entry.id == "safari" || entry.id == "orion" {
            let app_name = if entry.id == "safari" { "Safari" } else { "Orion" };
            if Command::new("open")
                .args(["-a", app_name, url])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(format!(
                    "Opened YouTube Sign-In in {}. Follow Steps 1–2 below to import your cookies.",
                    entry.name
                ));
            }
        }

        if Command::new(path)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return Ok(format!(
                "Opened YouTube Sign-In in {}. Follow Steps 1–2 below to import your cookies.",
                entry.name
            ));
        }
    }

    if open_url_in_default_browser(url) {
        return Ok(format!(
            "{} wasn't found directly, so YouTube opened in your default browser. Follow Steps 1–2 below.",
            entry.name
        ));
    }

    Err(format!(
        "Could not launch {}. Open youtube.com manually in {} and follow the Cookie Import steps.",
        entry.name, entry.name
    ))
}

/// Launch an isolated Browser Popup for official Google Sign-In and auto-capture YouTube cookies
/// (prefers Chromium CDP, then Firefox/Gecko isolated profile, then Kitty `terminal-browser`).
pub async fn run_browser_popup_google_signin(
    client: reqwest::Client,
    cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String),
) -> std::result::Result<GoogleAccountSession, String> {
    if let Some((path, label)) = find_chromium_popup_browser() {
        return run_chromium_popup_signin(&client, &path, label, cancel_rx, on_ready).await;
    }

    if let Some((path, label)) = find_gecko_popup_browser() {
        return run_gecko_popup_signin(&client, &path, label, cancel_rx, on_ready).await;
    }

    #[cfg(target_os = "macos")]
    {
        return run_macos_webkit_popup_signin(&client, "Safari", cancel_rx, on_ready).await;
    }

    #[cfg(not(target_os = "macos"))]
    {
        if find_binary("terminal-browser").is_some() {
            return run_terminal_browser_popup_signin(&client, cancel_rx, on_ready).await;
        }

        #[cfg(target_os = "linux")]
        let msg = "No supported popup browser found (Chrome, Chromium, Firefox, Zen, Brave, Edge). Switch to [3] Cookie Import or [4] OAuth PKCE.";
        #[cfg(target_os = "windows")]
        let msg = "No supported popup browser found (Edge, Chrome, Firefox, Brave). Switch to [3] Cookie Import or [4] OAuth PKCE.";
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let msg = "No supported popup browser found. Switch to [3] Cookie Import or [4] OAuth PKCE.";

        Err(msg.to_string())
    }
}

/// Expand a leading `~` or `~/` and strip surrounding quotes from a user-supplied file path.
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        if let Some(home) = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        {
            return home.join(rest);
        }
    } else if trimmed == "~" {
        if let Some(home) = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        {
            return home;
        }
    }
    PathBuf::from(trimmed)
}

fn is_youtube_or_google_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "youtube.com"
        || d.ends_with(".youtube.com")
        || d == "google.com"
        || d.ends_with(".google.com")
}

/// Parse a Netscape `cookies.txt` file into Phaenna's cookie map + normalized Netscape jar.
/// Tolerates `#HttpOnly_` prefixes, skips expired or unrelated-domain cookies, and validates
/// that the required Google/YouTube auth cookies (`SID` + `SAPISID`) are present.
pub fn parse_netscape_cookie_file(
    contents: &str,
    now_unix: i64,
) -> std::result::Result<(HashMap<String, String>, String), String> {
    let mut jar: HashMap<String, String> = HashMap::new();
    let mut priorities: HashMap<String, u8> = HashMap::new();
    let mut lines = String::from("# Netscape HTTP Cookie File\n");

    for raw_line in contents.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line = if let Some(stripped) = trimmed.strip_prefix("#HttpOnly_") {
            stripped
        } else if trimmed.starts_with('#') {
            continue;
        } else {
            trimmed
        };

        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 7 {
            continue;
        }

        let domain = parts[0].trim();
        if !is_youtube_or_google_domain(domain) {
            continue;
        }
        let sub_flag = parts[1].trim();
        let path = parts[2].trim();
        let sec_flag = parts[3].trim();
        let exp: i64 = parts[4].trim().parse().unwrap_or(0);
        let name = parts[5].trim();
        let value = parts[6].trim();

        if name.is_empty() || value.is_empty() {
            continue;
        }
        if exp > 0 && exp < now_unix {
            continue;
        }

        let effective_exp = if exp > 0 { exp } else { now_unix + 86_400 * 30 };
        let norm_sub = if sub_flag.eq_ignore_ascii_case("TRUE") || domain.starts_with('.') {
            "TRUE"
        } else {
            "FALSE"
        };
        let norm_sec = if sec_flag.eq_ignore_ascii_case("TRUE") {
            "TRUE"
        } else {
            "FALSE"
        };

        insert_cookie_with_priority(
            &mut jar,
            &mut priorities,
            domain,
            name.to_string(),
            value.to_string(),
        );
        lines.push_str(&format!(
            "{domain}\t{norm_sub}\t{path}\t{norm_sec}\t{effective_exp}\t{name}\t{value}\n"
        ));
    }

    if !has_google_auth_cookies(&jar) {
        return Err(
            "Missing required YouTube/Google auth cookies (SID/__Secure-3PSID and SAPISID/__Secure-3PAPISID). Make sure you exported cookies while signed in to youtube.com."
                .to_string(),
        );
    }

    Ok((jar, lines))
}

/// Import a Netscape `cookies.txt` file into an isolated Phaenna `GoogleAccountSession`
/// and hydrate the YouTube display name / handle / email via InnerTube `account_menu`.
pub async fn import_cookies_from_file(
    client: &reqwest::Client,
    raw_path: &str,
) -> std::result::Result<GoogleAccountSession, String> {
    let path = expand_tilde_path(raw_path);
    if path.as_os_str().is_empty() {
        return Err("Enter a path to a Netscape cookies.txt file first.".to_string());
    }
    if !path.is_file() {
        return Err(format!("Cookie file not found: {}", path.display()));
    }
    let contents = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
    let (jar, netscape) = parse_netscape_cookie_file(&contents, now_unix_secs())?;

    let mut session = build_first_party_session("google-account@youtube", jar, Some(netscape));
    session.auth_kind = AuthKind::CookieImport;
    session.account_id = "cookie:google-account@youtube".to_string();
    hydrate_innertube_identity(client, &mut session).await;
    Ok(session)
}

/// Generate a cryptographically random RFC 7636 PKCE `(code_verifier, code_challenge)` pair (S256).
pub fn generate_pkce_pair() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn generate_oauth_state() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Build the Google OAuth 2.0 PKCE authorization URL.
pub fn build_oauth_pkce_authorize_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    let query = encode_form(&[
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", GOOGLE_YOUTUBE_OAUTH_SCOPE),
        ("state", state),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("prompt", "consent"),
    ]);
    format!("{GOOGLE_OAUTH_AUTH_ENDPOINT}?{query}")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
                out.push(bytes[i]);
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse an HTTP loopback callback request line (`GET /callback?code=...&state=... HTTP/1.1`).
/// Returns `Ok(Some((code, state, error)))` for `/callback` requests, or `Ok(None)` for unrelated paths (e.g. `/favicon.ico`).
pub fn parse_oauth_callback_request(
    request_line: &str,
) -> std::result::Result<Option<(Option<String>, Option<String>, Option<String>)>, String> {
    let mut parts = request_line.split_whitespace();
    let _method = parts
        .next()
        .ok_or_else(|| "Malformed HTTP callback request".to_string())?;
    let target = parts
        .next()
        .ok_or_else(|| "Malformed HTTP callback target".to_string())?;

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };
    if path != "/callback" {
        return Ok(None);
    }

    let mut code = None;
    let mut state = None;
    let mut error = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let val = percent_decode(v);
            match k {
                "code" => code = Some(val),
                "state" => state = Some(val),
                "error" => error = Some(val),
                _ => {}
            }
        }
    }
    Ok(Some((code, state, error)))
}

/// Open a URL in the user's system default browser (Firefox, Safari, Chrome, etc.) — no Chromium required.
pub fn open_url_in_default_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = url;
        false
    }
}

#[derive(Debug, Deserialize)]
struct GoogleUserInfo {
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Run an OAuth 2.0 PKCE sign-in flow using the user's system default browser + local `127.0.0.1` loopback.
pub async fn run_oauth_pkce_signin(
    client: reqwest::Client,
    creds: OAuthClient,
    mut cancel_rx: watch::Receiver<bool>,
    on_ready: impl FnOnce(String, bool),
) -> std::result::Result<GoogleAccountSession, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("Failed binding local OAuth callback port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed reading local OAuth port: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let (code_verifier, code_challenge) = generate_pkce_pair();
    let expected_state = generate_oauth_state();
    let auth_url = build_oauth_pkce_authorize_url(
        &creds.client_id,
        &redirect_uri,
        &expected_state,
        &code_challenge,
    );

    let opened_browser = open_url_in_default_browser(&auth_url);
    on_ready(auth_url, opened_browser);

    let deadline = tokio::time::sleep(Duration::from_secs(300));
    tokio::pin!(deadline);

    let auth_code = loop {
        let (mut socket, _) = tokio::select! {
            _ = &mut deadline => {
                return Err("OAuth PKCE sign-in timed out after 5 minutes".to_string());
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    return Err("Sign-in cancelled".to_string());
                }
                continue;
            }
            res = listener.accept() => {
                res.map_err(|e| format!("OAuth callback accept error: {e}"))?
            }
        };

        let mut buf = [0u8; 4096];
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            continue;
        }
        let req_text = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_text.lines().next().unwrap_or("");
        let parsed = match parse_oauth_callback_request(first_line) {
            Ok(Some(res)) => res,
            Ok(None) => {
                let _ = socket
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            }
            Err(e) => {
                let _ = socket
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                    .await;
                return Err(e);
            }
        };

        let (code_opt, state_opt, err_opt) = parsed;
        if let Some(err_val) = err_opt {
            let safe_err = escape_html(&err_val);
            let body = format!(
                "<html><body style=\"font-family:sans-serif;background:#111;color:#eee;padding:2rem\"><h2>Phaenna Sign-In Failed</h2><p>Google returned: {safe_err}</p><p>You may close this tab.</p></body></html>"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            return Err(format!("Google OAuth denied: {err_val}"));
        }

        if state_opt.as_deref() != Some(expected_state.as_str()) {
            let _ = socket
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nState mismatch")
                .await;
            return Err("OAuth state mismatch — possible CSRF; please retry.".to_string());
        }

        let Some(code) = code_opt.filter(|c| !c.is_empty()) else {
            let _ = socket
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nMissing code")
                .await;
            return Err("OAuth callback missing authorization code.".to_string());
        };

        let body = "<html><body style=\"font-family:sans-serif;background:#111;color:#d1fae5;padding:2rem\"><h2>Phaenna OAuth Sign-In Complete</h2><p>Your session has been saved to Phaenna's isolated vault. You may close this browser tab.</p></body></html>";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(resp.as_bytes()).await;
        break code;
    };

    let mut params = vec![
        ("client_id", creds.client_id.as_str()),
        ("code", auth_code.as_str()),
        ("code_verifier", code_verifier.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("grant_type", "authorization_code"),
    ];
    if !creds.client_secret.is_empty() {
        params.push(("client_secret", creds.client_secret.as_str()));
    }

    let resp = client
        .post(GOOGLE_TOKEN_ENDPOINT)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(encode_form(&params))
        .send()
        .await
        .map_err(|e| format!("Token exchange network error: {e}"))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "OAuth token exchange failed (HTTP {}): {body}",
            status.as_u16()
        ));
    }

    let tok: OAuthTokenResponse = serde_json::from_str(&body)
        .map_err(|e| format!("Invalid OAuth token JSON: {e}"))?;

    let mut email = "oauth-user@google".to_string();
    let mut display_name = "Google OAuth User".to_string();
    let mut avatar_url = None;
    let mut sub_id = None;

    if let Ok(ui_resp) = client
        .get(GOOGLE_USERINFO_ENDPOINT)
        .header(AUTHORIZATION, format!("Bearer {}", tok.access_token))
        .timeout(Duration::from_secs(8))
        .send()
        .await
    {
        if ui_resp.status().is_success() {
            if let Ok(info) = ui_resp.json::<GoogleUserInfo>().await {
                if let Some(e) = info.email.filter(|s| !s.trim().is_empty()) {
                    email = e;
                }
                if let Some(n) = info.name.filter(|s| !s.trim().is_empty()) {
                    display_name = n;
                } else if let Some(prefix) = email.split('@').next().filter(|s| !s.is_empty()) {
                    display_name = prefix.to_string();
                }
                avatar_url = info.picture;
                sub_id = info.sub;
            }
        }
    }

    let now = now_unix_secs();
    let account_id = if email != "oauth-user@google" {
        format!("oauth:{email}")
    } else if let Some(sub) = sub_id {
        format!("oauth:{sub}")
    } else {
        format!("oauth:{now}")
    };

    Ok(GoogleAccountSession {
        account_id,
        email,
        display_name,
        channel_id: None,
        channel_handle: None,
        avatar_url,
        auth_kind: AuthKind::OAuthPkce,
        access_token: Some(tok.access_token),
        refresh_token: tok.refresh_token,
        expires_at: Some(now + tok.expires_in),
        cookies: HashMap::new(),
        netscape_cookies: None,
        added_at: now,
        last_refreshed: now,
        profiles: Vec::new(),
        active_profile_page_id: None,
        profiles_checked: false,
    })
}

/// Silently refresh an expiring OAuth2 access token if a legacy OAuth session is stored.
pub async fn refresh_session_token(
    client: &reqwest::Client,
    oauth: Option<&OAuthClient>,
    session: &mut GoogleAccountSession,
) -> Result<bool> {
    let Some(refresh_tok) = session.refresh_token.clone() else {
        return Ok(false);
    };
    let Some(creds) = oauth else {
        return Ok(false);
    };

    let mut params = vec![
        ("client_id", creds.client_id.as_str()),
        ("refresh_token", refresh_tok.as_str()),
        ("grant_type", "refresh_token"),
    ];
    if !creds.client_secret.is_empty() {
        params.push(("client_secret", creds.client_secret.as_str()));
    }

    let resp = client
        .post(GOOGLE_TOKEN_ENDPOINT)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(encode_form(&params))
        .send()
        .await?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AppError::Auth(format!(
            "Token refresh failed (HTTP {}): {body}",
            status.as_u16()
        )));
    }

    let tok: OAuthTokenResponse = serde_json::from_str(&body)
        .map_err(|e| AppError::Parse(format!("Invalid refresh token JSON: {e}")))?;

    let now = now_unix_secs();
    session.access_token = Some(tok.access_token);
    if let Some(new_rt) = tok.refresh_token {
        session.refresh_token = Some(new_rt);
    }
    session.expires_at = Some(now + tok.expires_in);
    session.last_refreshed = now;
    Ok(true)
}

fn extract_menu_text(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.get("simpleText").and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    if let Some(runs) = val.get("runs").and_then(|v| v.as_array()) {
        let joined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect();
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

/// Extract `(display_name, channel_handle, email)` from InnerTube `account_menu` JSON.
pub fn extract_account_menu_identity(
    root: &serde_json::Value,
) -> (Option<String>, Option<String>, Option<String>) {
    fn walk(
        node: &serde_json::Value,
        name: &mut Option<String>,
        handle: &mut Option<String>,
        email: &mut Option<String>,
    ) {
        match node {
            serde_json::Value::Object(map) => {
                if name.is_none() {
                    if let Some(v) = map.get("accountName").and_then(extract_menu_text) {
                        *name = Some(v);
                    }
                }
                if handle.is_none() {
                    if let Some(v) = map.get("channelHandle").and_then(extract_menu_text) {
                        *handle = Some(v);
                    }
                }
                if email.is_none() {
                    if let Some(v) = map
                        .get("email")
                        .and_then(extract_menu_text)
                        .filter(|s| s.contains('@'))
                    {
                        *email = Some(v);
                    }
                }
                for val in map.values() {
                    walk(val, name, handle, email);
                }
            }
            serde_json::Value::Array(arr) => {
                for item in arr {
                    walk(item, name, handle, email);
                }
            }
            serde_json::Value::String(s) => {
                if handle.is_none() && s.starts_with('@') && s.len() > 2 && !s.contains(' ') {
                    *handle = Some(s.clone());
                } else if email.is_none()
                    && s.contains('@')
                    && !s.starts_with('@')
                    && s.contains('.')
                    && !s.contains(' ')
                {
                    *email = Some(s.clone());
                }
            }
            _ => {}
        }
    }

    let mut name = None;
    let mut handle = None;
    let mut email = None;
    walk(root, &mut name, &mut handle, &mut email);
    (name, handle, email)
}

fn find_page_id_token(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Object(map) => {
            if let Some(pid) = map
                .get("pageIdToken")
                .and_then(|t| t.get("pageId"))
                .and_then(|p| p.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(pid.to_string());
            }
            for child in map.values() {
                if let Some(found) = find_page_id_token(child) {
                    return Some(found);
                }
            }
            None
        }
        serde_json::Value::Array(arr) => arr.iter().find_map(find_page_id_token),
        _ => None,
    }
}

/// Extract YouTube Brand Profiles from an `/account/accounts_list` response.
///
/// Returns `(saw_account_item, profiles)` where `saw_account_item` is `true` whenever YouTube
/// returned at least one `accountItem` node (proving the login cookies were valid). Brand channels
/// carry a `pageIdToken.pageId` and are collected; the personal channel has no page ID and is skipped.
fn extract_account_menu_profiles(root: &serde_json::Value) -> (bool, Vec<YoutubeProfile>) {
    fn text_of(v: &serde_json::Value) -> Option<String> {
        if let Some(s) = v.get("simpleText").and_then(|x| x.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        if let Some(runs) = v.get("runs").and_then(|x| x.as_array()) {
            let joined: String = runs
                .iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .collect();
            let trimmed = joined.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        None
    }

    fn walk(
        v: &serde_json::Value,
        saw_account_item: &mut bool,
        out: &mut Vec<YoutubeProfile>,
    ) {
        match v {
            serde_json::Value::Array(arr) => {
                for item in arr {
                    walk(item, saw_account_item, out);
                }
            }
            serde_json::Value::Object(map) => {
                if let Some(item) = map.get("accountItem").and_then(|x| x.as_object()) {
                    *saw_account_item = true;
                    let page_id = item
                        .get("serviceEndpoint")
                        .and_then(find_page_id_token);
                    if let Some(page_id) = page_id {
                        if !out.iter().any(|p| p.page_id == page_id) {
                            let name = item
                                .get("accountName")
                                .and_then(text_of)
                                .unwrap_or_else(|| page_id.clone());
                            let handle = item
                                .get("channelHandle")
                                .and_then(text_of)
                                .filter(|h| h.starts_with('@'));
                            out.push(YoutubeProfile {
                                page_id,
                                name,
                                handle,
                            });
                        }
                    }
                }
                for child in map.values() {
                    walk(child, saw_account_item, out);
                }
            }
            _ => {}
        }
    }

    let mut saw_account_item = false;
    let mut out = Vec::new();
    walk(root, &mut saw_account_item, &mut out);
    (saw_account_item, out)
}

/// Apply discovered brand profiles to a session only when YouTube returned a valid account list.
fn apply_discovered_profiles(
    session: &mut GoogleAccountSession,
    saw_account_item: bool,
    profiles: Vec<YoutubeProfile>,
) -> bool {
    if !saw_account_item {
        return false;
    }
    if session
        .active_profile_page_id
        .as_ref()
        .is_some_and(|id| !profiles.iter().any(|p| &p.page_id == id))
    {
        session.active_profile_page_id = None;
    }
    session.profiles = profiles;
    session.profiles_checked = true;
    true
}

/// Discover YouTube Brand Profiles for a cookie-authenticated Google login via `/account/accounts_list`.
/// Returns `true` when YouTube returned a valid authenticated channel list and updated `session`.
pub async fn discover_brand_profiles(
    client: &reqwest::Client,
    session: &mut GoogleAccountSession,
) -> bool {
    let Some(auth_hdr) = session.sapisid_authorization("https://www.youtube.com", now_unix_secs()) else {
        return false;
    };
    let Some(cookie_hdr) = session.cookie_header() else {
        return false;
    };
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20251015.01.00"
            }
        }
    });

    if let Ok(resp) = client
        .post("https://www.youtube.com/youtubei/v1/account/accounts_list?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .header(USER_AGENT, PHAENNA_USER_AGENT)
        .header(AUTHORIZATION, auth_hdr)
        .header(COOKIE, cookie_hdr)
        .header("Origin", "https://www.youtube.com")
        .header("X-Origin", "https://www.youtube.com")
        .header("X-Goog-AuthUser", "0")
        .header("X-YouTube-Client-Name", "1")
        .header("X-YouTube-Client-Version", "2.20251015.01.00")
        .json(&payload)
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                let (saw_account_item, profiles) = extract_account_menu_profiles(&val);
                return apply_discovered_profiles(session, saw_account_item, profiles);
            }
        }
    }
    false
}

async fn hydrate_innertube_identity(client: &reqwest::Client, session: &mut GoogleAccountSession) {
    let Some(auth_hdr) = session.sapisid_authorization("https://www.youtube.com", now_unix_secs()) else {
        return;
    };
    let Some(cookie_hdr) = session.cookie_header() else {
        return;
    };
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20251015.01.00"
            }
        }
    });

    discover_brand_profiles(client, session).await;

    if let Ok(resp) = client
        .post("https://www.youtube.com/youtubei/v1/account/account_menu")
        .header(USER_AGENT, PHAENNA_USER_AGENT)
        .header(AUTHORIZATION, auth_hdr)
        .header(COOKIE, cookie_hdr)
        .header("Origin", "https://www.youtube.com")
        .header("X-Origin", "https://www.youtube.com")
        .header("X-Goog-AuthUser", "0")
        .header("X-YouTube-Client-Name", "1")
        .header("X-YouTube-Client-Version", "2.20251015.01.00")
        .json(&payload)
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                let (name, handle, email) = extract_account_menu_identity(&val);
                if let Some(n) = name {
                    session.display_name = n;
                }
                if let Some(h) = handle {
                    session.channel_handle = Some(h.clone());
                    if session.display_name == "Google User"
                        || session.display_name == "google-account"
                    {
                        session.display_name = h.trim_start_matches('@').to_string();
                    }
                }
                if let Some(e) = email {
                    session.email = e.clone();
                    session.account_id = format!("yt:{e}");
                } else if let Some(ref h) = session.channel_handle {
                    session.account_id = format!("yt:{h}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_sapisidhash_determinism() {
        let h1 = compute_sapisidhash("test_sapisid", "https://www.youtube.com", 1_700_000_000);
        let h2 = compute_sapisidhash("test_sapisid", "https://www.youtube.com", 1_700_000_000);
        assert_eq!(h1, h2);
        assert!(h1.starts_with("1700000000_"));
        assert_eq!(h1.len(), "1700000000_".len() + 40);
    }

    #[test]
    fn test_auth_vault_save_load_0600_and_multi_account_rotation() {
        let dir = tempdir().unwrap();
        let vault_path = dir.path().join("auth.json");

        let mut vault = AuthVault::default();
        vault.upsert_session(GoogleAccountSession {
            account_id: "yt:one@gmail.com".into(),
            email: "one@gmail.com".into(),
            display_name: "Account One".into(),
            channel_id: Some("UC111".into()),
            channel_handle: Some("@one".into()),
            avatar_url: None,
            auth_kind: AuthKind::FirstParty,
            access_token: None,
            refresh_token: None,
            expires_at: None,
            cookies: HashMap::from([("SAPISID".into(), "s1".into())]),
            netscape_cookies: None,
            added_at: 100,
            last_refreshed: 100,
            profiles: Vec::new(),
            active_profile_page_id: None,
            profiles_checked: false,
        });
        vault.upsert_session(GoogleAccountSession {
            account_id: "yt:two@gmail.com".into(),
            email: "two@gmail.com".into(),
            display_name: "Account Two".into(),
            channel_id: Some("UC222".into()),
            channel_handle: Some("@two".into()),
            avatar_url: None,
            auth_kind: AuthKind::FirstParty,
            access_token: None,
            refresh_token: None,
            expires_at: None,
            cookies: HashMap::from([("SAPISID".into(), "s2".into())]),
            netscape_cookies: None,
            added_at: 200,
            last_refreshed: 200,
            profiles: Vec::new(),
            active_profile_page_id: None,
            profiles_checked: false,
        });

        vault.save_to_path(&vault_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&vault_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let mut loaded = AuthVault::load_from_path(&vault_path).unwrap();
        assert_eq!(loaded.accounts.len(), 2);
        assert_eq!(loaded.active_account().unwrap().account_id, "yt:two@gmail.com");

        assert!(loaded.set_active("yt:one@gmail.com"));
        assert_eq!(loaded.active_account().unwrap().email, "one@gmail.com");

        assert!(loaded.remove_account("yt:one@gmail.com"));
        assert_eq!(loaded.active_account().unwrap().account_id, "yt:two@gmail.com");
    }

    #[test]
    fn test_chromium_popup_args_and_cdp_session_readiness() {
        let dir = PathBuf::from("/tmp/phaenna-popup-test");
        let args = build_chromium_popup_args(49152, &dir, GOOGLE_YOUTUBE_SERVICE_LOGIN_URL);
        assert!(args.contains(&"--remote-debugging-port=49152".to_string()));
        assert!(args.contains(&"--user-data-dir=/tmp/phaenna-popup-test".to_string()));
        assert!(args.iter().any(|a| a.starts_with("--app=https://accounts.google.com/")));
        assert!(args.contains(&"--window-size=500,720".to_string()));

        let mut jar = HashMap::from([
            ("SAPISID".into(), "sapi".into()),
            ("SID".into(), "sid".into()),
            ("LOGIN_INFO".into(), "li".into()),
        ]);
        assert!(!session_ready_from_cdp(
            &jar,
            &["https://accounts.google.com/v3/signin".to_string()]
        ));
        assert!(!session_ready_from_cdp(
            &jar,
            &["https://www.youtube.com/signin?action_handle_signin=true".to_string()]
        ));
        assert!(session_ready_from_cdp(
            &jar,
            &["https://www.youtube.com/".to_string()]
        ));
        jar.remove("LOGIN_INFO");
        assert!(!session_ready_from_cdp(
            &jar,
            &["https://www.youtube.com/".to_string()]
        ));
    }

    #[test]
    fn test_cdp_cookie_extraction_and_account_menu_identity() {
        let cdp_cookies = vec![
            serde_json::json!({
                "name": "SAPISID",
                "value": "sapi_val",
                "domain": ".youtube.com",
                "path": "/",
                "secure": true,
                "expires": -1
            }),
            serde_json::json!({
                "name": "__Secure-3PSID",
                "value": "psid_val",
                "domain": ".google.com",
                "path": "/",
                "secure": true,
                "expires": 1_800_000_000.0
            }),
            serde_json::json!({
                "name": "UNRELATED",
                "value": "ignore_me",
                "domain": ".example.com",
                "path": "/"
            }),
        ];

        let (jar, netscape) = parse_cdp_cookies(&cdp_cookies, 1_900_000_000);
        assert_eq!(jar.get("SAPISID").map(String::as_str), Some("sapi_val"));
        assert!(!jar.contains_key("UNRELATED"));
        assert!(netscape.contains(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tsapi_val"));
        assert!(netscape.contains(".google.com\tTRUE\t/\tTRUE\t1800000000\t__Secure-3PSID\tpsid_val"));
        assert!(!netscape.contains("example.com"));

        let menu = serde_json::json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "simpleText": "Abdullah" },
                                    "channelHandle": { "simpleText": "@abdullah_yt" },
                                    "email": { "simpleText": "abdullah@gmail.com" }
                                }
                            }
                        }
                    }
                }
            }]
        });
        let (name, handle, email) = extract_account_menu_identity(&menu);
        assert_eq!(name.as_deref(), Some("Abdullah"));
        assert_eq!(handle.as_deref(), Some("@abdullah_yt"));
        assert_eq!(email.as_deref(), Some("abdullah@gmail.com"));
    }

    #[test]
    fn test_webkit_cookie_json_and_qutebrowser_popup_args() {
        let valid = r#"[
            {"name":"LOGIN_INFO","value":"login_ok","domain":".youtube.com","path":"/","secure":true,"expires":1900000000},
            {"name":"SAPISID","value":"sapi_webkit","domain":".youtube.com","path":"/","secure":true,"expires":0},
            {"name":"__Secure-3PSID","value":"psid_webkit","domain":".google.com","path":"/","secure":true,"expires":1850000000}
        ]"#;
        let (jar, netscape) = parse_webkit_cookie_json(valid, 1_950_000_000).unwrap();
        assert_eq!(jar.get("LOGIN_INFO").map(String::as_str), Some("login_ok"));
        assert_eq!(jar.get("SAPISID").map(String::as_str), Some("sapi_webkit"));
        assert!(netscape.contains("SAPISID\tsapi_webkit"));
        assert!(netscape.contains("__Secure-3PSID\tpsid_webkit"));

        // Missing LOGIN_INFO must be rejected cleanly.
        let incomplete = r#"[{"name":"SAPISID","value":"only_sapi","domain":".youtube.com","path":"/","secure":true,"expires":0}]"#;
        assert!(parse_webkit_cookie_json(incomplete, 1_950_000_000).is_err());

        let qargs = build_qutebrowser_popup_args(
            49155,
            Path::new("/tmp/phaenna-qb"),
            GOOGLE_YOUTUBE_SERVICE_LOGIN_URL,
        );
        assert_eq!(qargs[0], "--basedir");
        assert_eq!(qargs[1], "/tmp/phaenna-qb");
        assert_eq!(qargs[2], "--qt-arg");
        assert_eq!(qargs[3], "remote-debugging-port");
        assert_eq!(qargs[4], "49155");
        assert_eq!(qargs[5], GOOGLE_YOUTUBE_SERVICE_LOGIN_URL);
    }

    #[test]
    fn test_netscape_cookie_import_parsing_and_validation() {
        let now = 1_750_000_000;
        let sample = "\
# Netscape HTTP Cookie File
# Comment line
.youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tsapi_abc123
#HttpOnly_.google.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PSID\tpsid_xyz789
.youtube.com\tTRUE\t/\tTRUE\t1000000000\tEXPIRED_KEY\tstale_val
.notyoutube.com\tTRUE\t/\tTRUE\t1900000000\tSPOOF\tbad_val
.example.com\tTRUE\t/\tTRUE\t1900000000\tOTHER\tignore
";
        let (jar, netscape) = parse_netscape_cookie_file(sample, now).unwrap();
        assert_eq!(jar.get("SAPISID").map(String::as_str), Some("sapi_abc123"));
        assert_eq!(
            jar.get("__Secure-3PSID").map(String::as_str),
            Some("psid_xyz789")
        );
        assert!(!jar.contains_key("EXPIRED_KEY"));
        assert!(!jar.contains_key("SPOOF"));
        assert!(!jar.contains_key("OTHER"));
        assert!(netscape.contains(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tsapi_abc123"));
        assert!(netscape.contains(".google.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PSID\tpsid_xyz789"));

        // Missing SAPISID must fail with a helpful error
        let incomplete = ".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tonly_sid\n";
        assert!(parse_netscape_cookie_file(incomplete, now).is_err());
    }

    #[test]
    fn test_auth_capabilities_and_guest_mode_switch() {
        let cookie_session = GoogleAccountSession {
            account_id: "yt:user@gmail.com".into(),
            email: "user@gmail.com".into(),
            display_name: "User".into(),
            channel_id: None,
            channel_handle: Some("@user".into()),
            avatar_url: None,
            auth_kind: AuthKind::CookieImport,
            access_token: None,
            refresh_token: None,
            expires_at: None,
            cookies: HashMap::from([("SAPISID".into(), "s1".into())]),
            netscape_cookies: None,
            added_at: 1,
            last_refreshed: 1,
            profiles: Vec::new(),
            active_profile_page_id: None,
            profiles_checked: false,
        };
        let caps = cookie_session.capabilities();
        assert!(caps.innertube_cookies);
        assert!(caps.ytmusic_auth);
        assert!(caps.ytdlp_cookies);
        assert!(!caps.data_api_oauth);
        assert!(!caps.auto_refresh);

        let oauth_session = GoogleAccountSession {
            account_id: "oauth:user@gmail.com".into(),
            email: "user@gmail.com".into(),
            display_name: "OAuth User".into(),
            channel_id: None,
            channel_handle: None,
            avatar_url: None,
            auth_kind: AuthKind::OAuthPkce,
            access_token: Some("ya29.token".into()),
            refresh_token: Some("1//refresh".into()),
            expires_at: Some(9_999_999_999),
            cookies: HashMap::new(),
            netscape_cookies: None,
            added_at: 1,
            last_refreshed: 1,
            profiles: Vec::new(),
            active_profile_page_id: None,
            profiles_checked: false,
        };
        let ocaps = oauth_session.capabilities();
        assert!(!ocaps.innertube_cookies);
        assert!(!ocaps.ytmusic_auth);
        assert!(!ocaps.ytdlp_cookies);
        assert!(ocaps.data_api_oauth);
        assert!(ocaps.auto_refresh);

        let mut vault = AuthVault::default();
        vault.upsert_session(cookie_session);
        assert!(vault.is_authenticated());
        vault.switch_to_guest();
        assert!(!vault.is_authenticated());
        assert_eq!(vault.accounts.len(), 1);
    }

    #[test]
    fn test_pkce_pair_and_oauth_callback_parser() {
        let (verifier, challenge) = generate_pkce_pair();
        assert_eq!(verifier.len(), 43);
        assert_eq!(challenge.len(), 43);
        assert_ne!(verifier, challenge);

        let url = build_oauth_pkce_authorize_url(
            "cid.apps.googleusercontent.com",
            "http://127.0.0.1:45678/callback",
            "st123",
            &challenge,
        );
        assert!(url.starts_with(GOOGLE_OAUTH_AUTH_ENDPOINT));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=st123"));

        let ok = parse_oauth_callback_request(
            "GET /callback?state=st123&code=4%2F0AfJohX HTTP/1.1",
        )
        .unwrap()
        .unwrap();
        assert_eq!(ok.0.as_deref(), Some("4/0AfJohX"));
        assert_eq!(ok.1.as_deref(), Some("st123"));
        assert!(ok.2.is_none());

        assert!(parse_oauth_callback_request("GET /favicon.ico HTTP/1.1")
            .unwrap()
            .is_none());
    }

    #[test]
    fn test_login_ui_smart_default_tab() {
        let mut ui = LoginUiState::default();
        ui.open_for_state(true, true);
        assert_eq!(ui.tab, LoginTab::Accounts);

        ui.open_for_state(false, true);
        assert_eq!(ui.tab, LoginTab::BrowserPopup);

        ui.open_for_state(false, false);
        assert_eq!(ui.tab, LoginTab::CookieImport);
    }

    #[test]
    fn test_browser_catalog_contains_major_and_indie_browsers() {
        let catalog = build_browser_catalog();
        assert_eq!(catalog.first().unwrap().engine, BrowserSignInEngine::AutoDetect);
        assert_eq!(catalog.last().unwrap().engine, BrowserSignInEngine::CustomBinary);
        let ids: Vec<&str> = catalog.iter().map(|e| e.id).collect();
        for expected in [
            "chrome",
            "chromium",
            "safari",
            "edge",
            "firefox",
            "opera",
            "opera_gx",
            "brave",
            "vivaldi",
            "zen",
            "arc",
            "helium",
            "thorium",
            "dia",
            "comet",
            "librewolf",
            "floorp",
            "waterfox",
            "orion",
            "ladybird",
        ] {
            assert!(ids.contains(&expected), "Missing browser '{expected}' in catalog");
        }
        // Firefox & Zen must use automatic isolated Gecko profile popup
        let ff = catalog.iter().find(|e| e.id == "firefox").unwrap();
        let zen = catalog.iter().find(|e| e.id == "zen").unwrap();
        assert_eq!(ff.engine, BrowserSignInEngine::GeckoProfile);
        assert_eq!(zen.engine, BrowserSignInEngine::GeckoProfile);
    }

    #[tokio::test]
    async fn test_gecko_popup_args_and_sqlite_cookie_capture() {
        let dir = tempdir().unwrap();
        let args = build_gecko_popup_args(dir.path(), GOOGLE_YOUTUBE_SERVICE_LOGIN_URL);
        assert!(args.contains(&"--no-remote".to_string()));
        assert!(args.contains(&"--profile".to_string()));
        assert!(args.contains(&"--new-window".to_string()));
        assert!(args.iter().any(|a| a.starts_with("https://accounts.google.com/")));

        // Create a mock Firefox cookies.sqlite inside the temp profile
        use sqlx::Connection;
        let db_path = dir.path().join("cookies.sqlite");
        let opts = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
        sqlx::query(
            "CREATE TABLE moz_cookies (host TEXT, path TEXT, isSecure INTEGER, expiry INTEGER, name TEXT, value TEXT)",
        )
        .execute(&mut conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO moz_cookies VALUES ('.youtube.com', '/', 1, 1900000000, 'SAPISID', 'ff_sapi'), \
             ('.google.com', '/', 1, 1900000000, '__Secure-3PSID', 'ff_sid'), \
             ('.youtube.com', '/', 1, 1900000000, 'LOGIN_INFO', 'ff_login'), \
             ('.example.com', '/', 1, 1900000000, 'IGNORE', 'nope')",
        )
        .execute(&mut conn)
        .await
        .unwrap();
        conn.close().await.unwrap();

        let (jar, netscape) = read_gecko_cookies_sqlite(dir.path(), 1_950_000_000)
            .await
            .unwrap();
        assert_eq!(jar.get("SAPISID").map(String::as_str), Some("ff_sapi"));
        assert_eq!(jar.get("__Secure-3PSID").map(String::as_str), Some("ff_sid"));
        assert_eq!(jar.get("LOGIN_INFO").map(String::as_str), Some("ff_login"));
        assert!(!jar.contains_key("IGNORE"));
        assert!(netscape.contains(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tff_sapi"));
    }

    #[test]
    fn test_profile_extraction_cycling_and_edge_case_guards() {
        let accounts_list = serde_json::json!({
            "actions": [{
                "accountItem": {
                    "accountName": { "simpleText": "Primary" },
                    "isSelected": true,
                    "serviceEndpoint": {
                        "selectActiveIdentityEndpoint": {
                            "supportedTokens": [{ "accountStateToken": { "hasChannel": true } }]
                        }
                    }
                }
            }, {
                "accountItem": {
                    "accountName": { "simpleText": "Brand One" },
                    "channelHandle": { "simpleText": "@brandone" },
                    "serviceEndpoint": {
                        "selectActiveIdentityEndpoint": {
                            "supportedTokens": [
                                { "accountStateToken": { "hasChannel": true } },
                                { "pageIdToken": { "pageId": "PAGE_A" } }
                            ]
                        }
                    }
                }
            }, {
                "accountItem": {
                    "accountName": { "simpleText": "Brand Two" },
                    "serviceEndpoint": {
                        "selectActiveIdentityEndpoint": {
                            "supportedTokens": [{ "pageIdToken": { "pageId": "PAGE_B" } }]
                        }
                    }
                }
            }, {
                "accountItem": {
                    "accountName": { "simpleText": "Brand One Dup" },
                    "serviceEndpoint": {
                        "selectActiveIdentityEndpoint": {
                            "supportedTokens": [{ "pageIdToken": { "pageId": "PAGE_A" } }]
                        }
                    }
                }
            }]
        });

        let (saw, profiles) = extract_account_menu_profiles(&accounts_list);
        assert!(saw);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].page_id, "PAGE_A");
        assert_eq!(profiles[0].name, "Brand One");
        assert_eq!(profiles[0].handle.as_deref(), Some("@brandone"));
        assert_eq!(profiles[1].page_id, "PAGE_B");
        assert_eq!(profiles[1].name, "Brand Two");
        assert_eq!(profiles[1].handle, None);

        let mut sess = GoogleAccountSession {
            account_id: "yt:one@gmail.com".into(),
            email: "one@gmail.com".into(),
            display_name: "Primary".into(),
            channel_id: None,
            channel_handle: Some("@primary".into()),
            avatar_url: None,
            auth_kind: AuthKind::FirstParty,
            access_token: None,
            refresh_token: None,
            expires_at: None,
            cookies: HashMap::new(),
            netscape_cookies: None,
            added_at: 1,
            last_refreshed: 1,
            profiles: Vec::new(),
            active_profile_page_id: None,
            profiles_checked: false,
        };

        assert!(apply_discovered_profiles(&mut sess, saw, profiles));
        assert!(sess.profiles_checked);
        assert!(sess.active_profile().is_none());
        assert_eq!(sess.active_channel_label(), "@primary · Primary");

        assert_eq!(sess.cycle_profile().map(|p| p.page_id.as_str()), Some("PAGE_A"));
        assert_eq!(sess.active_channel_label(), "@brandone · Brand One");
        assert_eq!(sess.cycle_profile().map(|p| p.page_id.as_str()), Some("PAGE_B"));
        assert_eq!(sess.active_channel_label(), "Brand Two");
        assert!(sess.cycle_profile().is_none());

        // Direct selection
        assert!(sess.select_profile(Some("PAGE_B")));
        assert_eq!(sess.active_profile().map(|p| p.page_id.as_str()), Some("PAGE_B"));

        // Edge-case guard 1: unauthenticated / empty JSON (saw_account_item == false) must NOT wipe saved profiles
        let (saw_empty, empty_profiles) = extract_account_menu_profiles(&serde_json::json!({}));
        assert!(!saw_empty);
        assert!(!apply_discovered_profiles(&mut sess, saw_empty, empty_profiles));
        assert_eq!(sess.profiles.len(), 2);
        assert_eq!(sess.active_profile_page_id.as_deref(), Some("PAGE_B"));

        // Edge-case guard 2: valid personal-only response (saw_account_item == true, 0 brand profiles) clears deleted brand channels
        let personal_only = serde_json::json!({
            "actions": [{
                "accountItem": {
                    "accountName": { "simpleText": "Primary" },
                    "serviceEndpoint": {
                        "selectActiveIdentityEndpoint": {
                            "supportedTokens": [{ "accountStateToken": { "hasChannel": true } }]
                        }
                    }
                }
            }]
        });
        let (saw_personal, no_brands) = extract_account_menu_profiles(&personal_only);
        assert!(saw_personal);
        assert!(no_brands.is_empty());
        assert!(apply_discovered_profiles(&mut sess, saw_personal, no_brands));
        assert!(sess.profiles.is_empty());
        assert!(sess.active_profile_page_id.is_none());
    }

    #[test]
    fn test_cookie_domain_priority_prefers_youtube_over_google_for_all_parsers() {
        // Simulate WKWebView / Chromium / Gecko returning .youtube.com BEFORE .google.com
        let cdp_cookies = vec![
            serde_json::json!({
                "domain": ".youtube.com",
                "name": "SAPISID",
                "value": "yt_sapisid_good",
                "path": "/",
                "secure": true,
                "expires": 1_900_000_000.0
            }),
            serde_json::json!({
                "domain": ".youtube.com",
                "name": "SID",
                "value": "yt_sid_good",
                "path": "/",
                "secure": true,
                "expires": 1_900_000_000.0
            }),
            serde_json::json!({
                "domain": ".youtube.com",
                "name": "LOGIN_INFO",
                "value": "yt_login_info",
                "path": "/",
                "secure": true,
                "expires": 1_900_000_000.0
            }),
            serde_json::json!({
                "domain": ".google.com",
                "name": "SAPISID",
                "value": "google_sapisid_wrong",
                "path": "/",
                "secure": true,
                "expires": 1_900_000_000.0
            }),
            serde_json::json!({
                "domain": "accounts.google.com",
                "name": "SID",
                "value": "accounts_sid_wrong",
                "path": "/",
                "secure": true,
                "expires": 1_900_000_000.0
            }),
            serde_json::json!({
                "domain": "music.youtube.com",
                "name": "SAPISID",
                "value": "music_sapisid_lower_prio",
                "path": "/",
                "secure": true,
                "expires": 1_900_000_000.0
            }),
        ];

        let (jar, netscape) = parse_cdp_cookies(&cdp_cookies, 1_900_000_000);
        assert_eq!(jar.get("SAPISID").map(String::as_str), Some("yt_sapisid_good"));
        assert_eq!(jar.get("SID").map(String::as_str), Some("yt_sid_good"));
        // Netscape jar for yt-dlp still preserves all domains separately
        assert!(netscape.contains(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tyt_sapisid_good"));
        assert!(netscape.contains(".google.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tgoogle_sapisid_wrong"));

        // Same guarantee for manual Netscape Cookie Import
        let (imp_jar, _) = parse_netscape_cookie_file(&netscape, 1_700_000_000).unwrap();
        assert_eq!(imp_jar.get("SAPISID").map(String::as_str), Some("yt_sapisid_good"));
        assert_eq!(imp_jar.get("SID").map(String::as_str), Some("yt_sid_good"));

        // Browser-parity SAPISIDHASH + SAPISID1PHASH + SAPISID3PHASH header builder
        let mut sess = build_first_party_session("u@example.com", jar, Some(netscape));
        sess.cookies.insert("__Secure-1PAPISID".into(), "p1_val".into());
        sess.cookies.insert("__Secure-3PAPISID".into(), "p3_val".into());
        let auth_hdr = sess
            .sapisid_authorization("https://www.youtube.com", 1_700_000_000)
            .unwrap();
        assert!(auth_hdr.contains("SAPISIDHASH 1700000000_"));
        assert!(auth_hdr.contains("SAPISID1PHASH 1700000000_"));
        assert!(auth_hdr.contains("SAPISID3PHASH 1700000000_"));
    }

    fn mock_browser_entry(
        id: &'static str,
        name: &'static str,
        family: &'static str,
        engine: BrowserSignInEngine,
        installed: bool,
    ) -> BrowserCatalogEntry {
        BrowserCatalogEntry {
            id,
            name,
            family,
            engine,
            ytdlp_hint: None,
            detected_path: installed.then(|| PathBuf::from(format!("/usr/bin/{id}"))),
        }
    }

    #[test]
    fn test_chromium_cleanup_advice_hidden_when_chromium_is_only_browser() {
        let only_chromium = vec![
            mock_browser_entry(
                "chromium",
                "Chromium",
                "Chromium",
                BrowserSignInEngine::ChromiumCdp,
                true,
            ),
            mock_browser_entry(
                "firefox",
                "Firefox",
                "Gecko",
                BrowserSignInEngine::GeckoProfile,
                false,
            ),
            mock_browser_entry(
                "epiphany",
                "GNOME Web (Epiphany)",
                "WebKit",
                BrowserSignInEngine::ExternalBrowserHelper,
                true,
            ),
        ];

        // Even with a verified package-manager uninstall command, we must NOT suggest removing Chromium
        // if no other automatic sign-in engine (CDP / Gecko / macOS WebKit / Kitty CDP) exists.
        assert_eq!(
            evaluate_chromium_cleanup_advice(
                &only_chromium,
                false,
                Some("sudo pacman -Rs chromium".to_string()),
            ),
            None
        );

        // Also hidden when no verified package-manager uninstall command exists.
        let with_firefox = vec![
            mock_browser_entry(
                "chromium",
                "Chromium",
                "Chromium",
                BrowserSignInEngine::ChromiumCdp,
                true,
            ),
            mock_browser_entry(
                "firefox",
                "Firefox",
                "Gecko",
                BrowserSignInEngine::GeckoProfile,
                true,
            ),
        ];
        assert_eq!(evaluate_chromium_cleanup_advice(&with_firefox, false, None), None);
    }

    #[test]
    fn test_chromium_cleanup_advice_shown_when_alternative_engine_exists() {
        // Case 1: Linux with Chromium + Firefox
        let linux_firefox = vec![
            mock_browser_entry(
                "chromium",
                "Chromium",
                "Chromium",
                BrowserSignInEngine::ChromiumCdp,
                true,
            ),
            mock_browser_entry(
                "firefox",
                "Firefox",
                "Gecko",
                BrowserSignInEngine::GeckoProfile,
                true,
            ),
        ];
        let advice = evaluate_chromium_cleanup_advice(
            &linux_firefox,
            false,
            Some("sudo pacman -Rs chromium".to_string()),
        )
        .expect("Firefox should allow safe Chromium cleanup");
        assert_eq!(advice.replacement_engine, "Firefox");
        assert_eq!(advice.uninstall_command, "sudo pacman -Rs chromium");

        // Case 2: Linux with Chromium + Chrome + Firefox (prefers Chromium-family CDP engine first)
        let linux_chrome = vec![
            mock_browser_entry(
                "chrome",
                "Google Chrome",
                "Chromium",
                BrowserSignInEngine::ChromiumCdp,
                true,
            ),
            mock_browser_entry(
                "chromium",
                "Chromium",
                "Chromium",
                BrowserSignInEngine::ChromiumCdp,
                true,
            ),
            mock_browser_entry(
                "firefox",
                "Firefox",
                "Gecko",
                BrowserSignInEngine::GeckoProfile,
                true,
            ),
        ];
        let advice_chrome = evaluate_chromium_cleanup_advice(
            &linux_chrome,
            false,
            Some("sudo apt remove chromium".to_string()),
        )
        .expect("Google Chrome should allow safe Chromium cleanup");
        assert_eq!(advice_chrome.replacement_engine, "Google Chrome");
        assert_eq!(advice_chrome.uninstall_command, "sudo apt remove chromium");

        // Case 3: macOS with Chromium + Safari NativeWebKit
        let mac_webkit = vec![mock_browser_entry(
            "chromium",
            "Chromium",
            "Chromium",
            BrowserSignInEngine::ChromiumCdp,
            true,
        )];
        let advice_mac = evaluate_chromium_cleanup_advice(
            &mac_webkit,
            true,
            Some("brew uninstall --cask chromium".to_string()),
        )
        .expect("macOS built-in Safari WebKit should allow safe Chromium cleanup");
        assert_eq!(advice_mac.replacement_engine, "Safari WebKit");
        assert_eq!(advice_mac.uninstall_command, "brew uninstall --cask chromium");
    }

    #[test]
    fn test_flatpak_browser_export_resolution() {
        let base = std::env::temp_dir().join(format!(
            "phaenna-flatpak-test-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let export_bin = base.join("flatpak/exports/bin");
        std::fs::create_dir_all(&export_bin).unwrap();

        let ff_export = export_bin.join("org.mozilla.firefox");
        let chrome_export = export_bin.join("com.google.Chrome");
        std::fs::write(&ff_export, "#!/bin/sh\n").unwrap();
        std::fs::write(&chrome_export, "#!/bin/sh\n").unwrap();

        let dirs = vec![export_bin.clone()];
        assert_eq!(
            resolve_flatpak_export_path("org.mozilla.firefox", &dirs).as_deref(),
            Some(ff_export.as_path())
        );
        assert_eq!(
            resolve_flatpak_export_path("com.google.Chrome", &dirs).as_deref(),
            Some(chrome_export.as_path())
        );
        assert_eq!(
            resolve_flatpak_export_path("com.brave.Browser", &dirs),
            None
        );

        // Verify Flatpak app ID extraction for sandboxed `flatpak run --filesystem=...`
        assert_eq!(
            extract_flatpak_app_id(&ff_export).as_deref(),
            Some("org.mozilla.firefox")
        );
        assert_eq!(
            extract_flatpak_app_id(&chrome_export).as_deref(),
            Some("com.google.Chrome")
        );
        assert_eq!(extract_flatpak_app_id(Path::new("/usr/bin/firefox")), None);

        // Verify BROWSER_SPECS preserves Flatpak IDs & correct engine classification
        let ff_spec = BROWSER_SPECS.iter().find(|s| s.id == "firefox").unwrap();
        assert_eq!(ff_spec.flatpak_id, Some("org.mozilla.firefox"));
        assert_eq!(ff_spec.engine, BrowserSignInEngine::GeckoProfile);

        let chrome_spec = BROWSER_SPECS.iter().find(|s| s.id == "chrome").unwrap();
        assert_eq!(chrome_spec.flatpak_id, Some("com.google.Chrome"));
        assert_eq!(chrome_spec.engine, BrowserSignInEngine::ChromiumCdp);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_dpkg_status_requires_installed_not_deinstall_config_files() {
        assert!(dpkg_status_is_installed("install ok installed\n"));
        assert!(!dpkg_status_is_installed("deinstall ok config-files\n"));
        assert!(!dpkg_status_is_installed("unknown ok not-installed\n"));
        assert!(!dpkg_status_is_installed(""));
    }

    #[test]
    fn test_ubuntu_snap_plus_apt_stub_prefers_snap_remove() {
        assert_eq!(
            select_ubuntu_debian_chromium_command(true, false, true).as_deref(),
            Some("sudo snap remove chromium && sudo apt autoremove chromium-browser")
        );
        assert_eq!(
            select_ubuntu_debian_chromium_command(true, false, false).as_deref(),
            Some("sudo snap remove chromium")
        );
        assert_eq!(
            select_ubuntu_debian_chromium_command(false, true, false).as_deref(),
            Some("sudo apt autoremove chromium")
        );
        assert_eq!(
            select_ubuntu_debian_chromium_command(false, false, true).as_deref(),
            Some("sudo apt autoremove chromium-browser")
        );
        assert_eq!(select_ubuntu_debian_chromium_command(false, false, false), None);
    }

    #[test]
    fn test_nix_profile_chromium_parser_ignores_ungoogled_chromium() {
        let json_ungoogled = r#"{"elements":{"ungoogled-chromium":{"active":true}}}"#;
        assert_eq!(parse_nix_profile_chromium_entry(json_ungoogled), None);

        let json_exact = r#"{"elements":{"chromium-1":{"active":true},"mpv":{"active":true}}}"#;
        assert_eq!(
            parse_nix_profile_chromium_entry(json_exact).as_deref(),
            Some("chromium-1")
        );

        let text_out = "Name:               ungoogled-chromium\nName:               chromium\n";
        assert_eq!(
            parse_nix_profile_chromium_entry(text_out).as_deref(),
            Some("chromium")
        );
    }

    #[test]
    fn test_evaluate_chromium_cleanup_status_all_three_states() {
        let firefox_only = vec![mock_browser_entry(
            "firefox",
            "Firefox",
            "Gecko",
            BrowserSignInEngine::GeckoProfile,
            true,
        )];
        let clean = evaluate_chromium_cleanup_status(
            &firefox_only,
            false,
            false,
            None,
            Some("sudo pacman -Rs chromium".to_string()),
        );
        assert_eq!(
            clean,
            ChromiumCleanupStatus::AlreadyClean {
                active_engine: "Firefox".to_string(),
                os_reference_command: Some("sudo pacman -Rs chromium".to_string()),
            }
        );
        assert_eq!(clean.copyable_command(), Some("sudo pacman -Rs chromium"));

        let chromium_only = vec![mock_browser_entry(
            "chromium",
            "Chromium",
            "Chromium",
            BrowserSignInEngine::ChromiumCdp,
            true,
        )];
        let kept = evaluate_chromium_cleanup_status(
            &chromium_only,
            false,
            true,
            Some("sudo pacman -Rs chromium".to_string()),
            None,
        );
        assert_eq!(kept, ChromiumCleanupStatus::OnlyBrowserKeep);
        assert_eq!(kept.copyable_command(), None);

        let both = vec![
            mock_browser_entry(
                "chromium",
                "Chromium",
                "Chromium",
                BrowserSignInEngine::ChromiumCdp,
                true,
            ),
            mock_browser_entry(
                "firefox",
                "Firefox",
                "Gecko",
                BrowserSignInEngine::GeckoProfile,
                true,
            ),
        ];
        let removable = evaluate_chromium_cleanup_status(
            &both,
            false,
            true,
            Some("sudo pacman -Rs chromium".to_string()),
            None,
        );
        assert_eq!(
            removable,
            ChromiumCleanupStatus::CanRemove(ChromiumCleanupAdvice {
                uninstall_command: "sudo pacman -Rs chromium".to_string(),
                replacement_engine: "Firefox".to_string(),
            })
        );
        assert_eq!(removable.copyable_command(), Some("sudo pacman -Rs chromium"));
    }
}
