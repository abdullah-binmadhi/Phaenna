//! Always-on rotating diagnostic logs, automatic privacy redaction, panic capture,
//! and one-click GitHub Issue bug report export.

use crate::config::Config;
use crate::services::playback_recovery::{Exit, RenderProfile};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
pub const GITHUB_NEW_ISSUE_BASE: &str = "https://github.com/abdullah-binmadhi/Phaenna/issues/new";
const MAX_SUMMARY_CHARS: usize = 3_200;
const MAX_ENCODED_URL_LEN: usize = 7_500;

struct LogState {
    active_path: PathBuf,
    prev_path: PathBuf,
    debug_mode: bool,
    file: Option<File>,
}

static LOGGER: OnceLock<Mutex<LogState>> = OnceLock::new();
static PANIC_HOOK_INSTALLED: OnceLock<()> = OnceLock::new();
static LAST_PLAYBACK: OnceLock<Mutex<Option<LastPlaybackSnapshot>>> = OnceLock::new();

/// Privacy-safe structured telemetry for the most recent `mpv` playback attempt.
#[derive(Debug, Clone)]
pub struct LastPlaybackSnapshot {
    pub session_id: u64,
    pub launched_at: String,
    pub source_kind: String,
    pub mode: String,
    pub vo: String,
    pub gpu_api: String,
    pub hwdec: String,
    pub wayland_tier: String,
    pub gpu_backend_pref: String,
    pub key_flags: Vec<String>,
    pub redacted_mpv_args: Vec<String>,
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub lifetime_ms: Option<u64>,
    pub exit_reason: Option<String>,
    pub fallback_transitions: Vec<String>,
    pub request_id: u64,
    pub profile: RenderProfile,
    pub height: Option<u16>,
    pub signal: Option<i32>,
    pub cause: &'static str,
}

/// Sanitize a single `mpv` CLI argument for diagnostic capture (strips media titles, URLs,
/// local paths, cookies, proxies, and personal channel names while preserving technical flags).
pub fn sanitize_mpv_arg_for_diagnostics(arg: &str, is_target: bool) -> String {
    if is_target {
        if arg.contains("youtube.com") || arg.contains("youtu.be") {
            return "<youtube-watch-url>".to_string();
        }
        if arg.starts_with("http://") || arg.starts_with("https://") {
            return "<direct-stream-url>".to_string();
        }
        return "<local-media-path>".to_string();
    }
    if arg.starts_with("--force-media-title=") {
        return "--force-media-title=<redacted-title>".to_string();
    }
    if arg.starts_with("--http-proxy=") {
        return "--http-proxy=<redacted-proxy>".to_string();
    }
    if arg.starts_with("--audio-file=") {
        return "--audio-file=<redacted>".to_string();
    }
    if arg.starts_with("--user-agent=") || arg.starts_with("--http-header-fields=") {
        return "<redacted-headers>".to_string();
    }
    if arg.starts_with("--sub-file=") {
        return "--sub-file=<redacted-sub-path>".to_string();
    }
    if arg.starts_with("--input-ipc-server=") {
        return "--input-ipc-server=<ipc-socket>".to_string();
    }
    if arg.starts_with("--ytdl-raw-options-append=cookies=") {
        return "--ytdl-raw-options-append=cookies=<redacted>".to_string();
    }
    if arg.starts_with("--ytdl-raw-options-append=proxy=") {
        return "--ytdl-raw-options-append=proxy=<redacted-proxy>".to_string();
    }
    if let Some(opts_body) = arg.strip_prefix("--script-opts=") {
        let cleaned_parts: Vec<String> = opts_body
            .split(',')
            .map(|part| {
                if part.starts_with("phaenna_title=") {
                    "phaenna_title=<redacted>".to_string()
                } else if part.starts_with("phaenna_channel=") {
                    "phaenna_channel=<redacted>".to_string()
                } else {
                    scrub_sensitive_text(part)
                }
            })
            .collect();
        return format!("--script-opts={}", cleaned_parts.join(","));
    }
    scrub_sensitive_text(arg)
}

/// Extract high-signal video/window/sync flags from a full `mpv` argv list.
fn extract_key_mpv_flags(redacted_args: &[String]) -> Vec<String> {
    const PREFIXES: [&str; 10] = [
        "--force-window=",
        "--vo=",
        "--gpu-api=",
        "--hwdec=",
        "--target-colorspace-hint=",
        "--swapchain-depth=",
        "--wayland-content-type=",
        "--video-sync=",
        "--interpolation=",
        "--load-scripts=",
    ];
    redacted_args
        .iter()
        .filter(|a| PREFIXES.iter().any(|p| a.starts_with(p)))
        .cloned()
        .collect()
}

/// Extract the final `Exiting... (...)` line from `mpv` output if present.
pub fn extract_mpv_exit_reason(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .find_map(|line| {
            let idx = line.find("Exiting... (")?;
            Some(line[idx..].trim().to_string())
        })
}

/// Record a freshly launched `mpv` session's redacted arguments and playback profile.
/// Keep fallback history only for children of the same logical playback request.
#[allow(clippy::too_many_arguments)]
pub fn record_playback_launch(
    request_id: u64,
    session_id: u64,
    profile: RenderProfile,
    height: Option<u16>,
    source_kind: &str,
    mode: &str,
    vo: &str,
    gpu_api: &str,
    hwdec: &str,
    wayland_tier: &str,
    gpu_backend_pref: &str,
    raw_mpv_args: &[String],
) {
    let len = raw_mpv_args.len();
    let redacted_mpv_args: Vec<String> = raw_mpv_args
        .iter()
        .enumerate()
        .map(|(i, a)| sanitize_mpv_arg_for_diagnostics(a, i + 1 == len))
        .collect();
    let key_flags = extract_key_mpv_flags(&redacted_mpv_args);

    let lock = LAST_PLAYBACK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        let prev_transitions = guard
            .as_ref()
            .filter(|p| p.request_id == request_id)
            .map(|p| p.fallback_transitions.clone())
            .unwrap_or_default();
        *guard = Some(LastPlaybackSnapshot {
            session_id,
            launched_at: utc_timestamp_log(),
            source_kind: source_kind.to_string(),
            mode: mode.to_string(),
            vo: vo.to_string(),
            gpu_api: gpu_api.to_string(),
            hwdec: hwdec.to_string(),
            wayland_tier: wayland_tier.to_string(),
            gpu_backend_pref: gpu_backend_pref.to_string(),
            key_flags,
            redacted_mpv_args,
            exited: false,
            exit_code: None,
            lifetime_ms: None,
            exit_reason: None,
            fallback_transitions: prev_transitions,
            request_id,
            profile,
            height,
            signal: None,
            cause: "",
        });
    }
}

/// Preserve the failed child's effective settings and cause through subsequent launches.
pub fn record_playback_fallback(session_id: u64, transition: &str) {
    let lock = LAST_PLAYBACK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if let Some(ref mut snap) = *guard {
            if snap.session_id == session_id && snap.fallback_transitions.len() < 3 {
                let detail = if snap.exited {
                    format!(
                        "{:?} {}/{}/{} {} {}ms {} -> ",
                        snap.profile,
                        snap.vo,
                        snap.gpu_api,
                        snap.hwdec,
                        snap.status(),
                        snap.lifetime_ms.unwrap_or(0),
                        snap.cause
                    )
                } else {
                    String::new()
                };
                snap.fallback_transitions
                    .push(format!("{detail}{transition}"));
            }
        }
    }
}

/// Record exit code, lifetime, and `Exiting... (...)` reason when `mpv` terminates,
/// ignoring stale exits from superseded playback sessions.
pub fn record_playback_exit(session_id: u64, exit: &Exit) {
    let reason = extract_mpv_exit_reason(&exit.output).map(|s| scrub_sensitive_text(&s));
    let lock = LAST_PLAYBACK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if let Some(ref mut snap) = *guard {
            if snap.session_id == session_id {
                snap.exited = true;
                snap.exit_code = exit.code;
                snap.signal = exit.signal;
                snap.cause = exit.cause();
                snap.lifetime_ms = Some(exit.ms);
                if reason.is_some() {
                    snap.exit_reason = reason;
                }
            }
        }
    }
}

impl LastPlaybackSnapshot {
    fn status(&self) -> String {
        match (self.exit_code, self.signal) {
            (Some(code), _) => code.to_string(),
            (_, Some(signal)) => format!("signal {signal}"),
            _ => "unknown".into(),
        }
    }

    fn renderer(&self) -> String {
        let resolution = self.height.map(|h| format!(" {h}p")).unwrap_or_default();
        format!(
            "{:?}{resolution} {} {} {} {}",
            self.profile, self.vo, self.gpu_api, self.hwdec, self.cause
        )
    }
}

/// Snapshot the most recent playback telemetry (if any playback occurred this session).
pub fn snapshot_last_playback() -> Option<LastPlaybackSnapshot> {
    LAST_PLAYBACK
        .get()
        .and_then(|lock| lock.lock().ok())
        .and_then(|g| g.clone())
}

#[derive(Debug, Clone)]
pub struct BugReportExport {
    pub report_path: PathBuf,
    pub github_issue_url: String,
    pub copied_to_clipboard: bool,
}

/// Pure-stdlib UTC civil date-time breakdown (Howard Hinnant's algorithm).
fn utc_ymdhms(unix_secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (unix_secs / 86_400) as i64;
    let sod = (unix_secs % 86_400) as u32;
    let hour = sod / 3_600;
    let min = (sod % 3_600) / 60;
    let sec = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hour, min, sec)
}

fn utc_timestamp_log() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, m, d, h, min, s) = utc_ymdhms(secs);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}Z")
}

fn utc_timestamp_filename() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, m, d, h, min, s) = utc_ymdhms(secs);
    format!("{y:04}{m:02}{d:02}-{h:02}{min:02}{s:02}")
}

fn rotate_file_if_nonempty(active: &Path, prev: &Path) {
    if let Ok(meta) = fs::metadata(active) {
        if meta.len() > 0 {
            let _ = fs::remove_file(prev);
            if fs::rename(active, prev).is_err() {
                let _ = fs::copy(active, prev);
            }
        }
    }
}

fn open_fresh_log(path: &Path, debug_mode: bool) -> Option<File> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .ok()?;
    let header = format!(
        "[{}] [INFO] [SESSION] Phaenna v{} ({}) · {}/{} · debug={}\n",
        utc_timestamp_log(),
        crate::services::updater::short_version(),
        env!("PHAENNA_GIT_SHA"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        debug_mode
    );
    let _ = f.write_all(scrub_sensitive_text(&header).as_bytes());
    let _ = f.flush();
    Some(f)
}

/// Initialize the rotating session logger at `<cache_dir>/logs/phaenna.log`.
pub fn init_session_log(debug_mode: bool) -> Option<PathBuf> {
    let active = Config::app_log_path().ok()?;
    let prev = Config::prev_app_log_path().ok()?;
    init_session_log_at(&active, &prev, debug_mode)
}

fn init_session_log_at(active: &Path, prev: &Path, debug_mode: bool) -> Option<PathBuf> {
    if let Some(parent) = active.parent() {
        fs::create_dir_all(parent).ok()?;
    }
    rotate_file_if_nonempty(active, prev);
    let file = open_fresh_log(active, debug_mode);
    let state = LogState {
        active_path: active.to_path_buf(),
        prev_path: prev.to_path_buf(),
        debug_mode,
        file,
    };
    if let Some(lock) = LOGGER.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = state;
        }
    } else {
        let _ = LOGGER.set(Mutex::new(state));
    }
    Some(active.to_path_buf())
}

fn write_log_line(level: &str, tag: &str, msg: &str) {
    let Some(lock) = LOGGER.get() else {
        return;
    };
    let Ok(mut guard) = lock.lock() else {
        return;
    };
    if level == "DEBUG" && !guard.debug_mode {
        return;
    }
    let clean_msg = scrub_sensitive_text(msg).replace(['\r', '\n'], " ");
    let line = format!("[{}] [{level}] [{tag}] {clean_msg}\n", utc_timestamp_log());

    let need_rotate = guard
        .file
        .as_ref()
        .and_then(|f| f.metadata().ok())
        .map(|m| m.len().saturating_add(line.len() as u64) > MAX_LOG_BYTES)
        .unwrap_or(false);

    if need_rotate {
        guard.file = None;
        rotate_file_if_nonempty(&guard.active_path, &guard.prev_path);
        guard.file = open_fresh_log(&guard.active_path, guard.debug_mode);
    }

    if let Some(ref mut f) = guard.file {
        let _ = f.write_all(line.as_bytes());
        let _ = f.flush();
    }
}

pub fn log_info(tag: &str, msg: &str) {
    write_log_line("INFO", tag, msg);
}

pub fn log_warn(tag: &str, msg: &str) {
    write_log_line("WARN", tag, msg);
}

pub fn log_error(tag: &str, msg: &str) {
    write_log_line("ERROR", tag, msg);
}

pub fn log_debug(tag: &str, msg: &str) {
    write_log_line("DEBUG", tag, msg);
}

/// Install a chained panic hook that writes the crash location and payload to `phaenna.log`.
pub fn install_panic_hook() {
    PANIC_HOOK_INSTALLED.get_or_init(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown location".to_string());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            write_log_line("PANIC", "CRASH", &format!("{payload} at {loc}"));
            prev(info);
        }));
    });
}

fn home_dir_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let raw = std::env::var_os("HOME");
    raw.map(PathBuf::from).filter(|p| {
        let s = p.to_string_lossy();
        let trimmed = s.trim_end_matches(['/', '\\']);
        !trimmed.is_empty() && trimmed != "C:"
    })
}

fn scrub_home_dir(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(home) = home_dir_path() {
        let home_str = home.to_string_lossy();
        let trimmed = home_str.trim_end_matches(['/', '\\']);
        if trimmed.len() >= 2 {
            out = out.replace(trimmed, "~");
        }
    }
    out
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '=' | '~' | '%' | ':')
}

fn is_email_local_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-' | '%')
}

fn is_email_domain_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
}

fn redact_case_insensitive_header_lines(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    for header in [
        "authorization:",
        "proxy-authorization:",
        "cookie:",
        "set-cookie:",
    ] {
        if lower.starts_with(header) {
            let leading = &line[..line.len() - trimmed.len()];
            let label = &trimmed[..header.len()];
            return Some(format!("{leading}{label} <redacted>"));
        }
    }
    None
}

fn redact_cli_flags(line: &str) -> String {
    let mut out = line.to_string();
    for flag in [
        "--cookies-file=",
        "--cookies=",
        "--http-header-fields=",
        "cookies-file=",
        "http-header-fields=",
        "cookies=",
    ] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(flag) {
            let flag_start = search_from + rel;
            // Respect word boundary for short `cookies=` so `no-cookies=` is untouched.
            if flag == "cookies=" && flag_start > 0 {
                let prev = out[..flag_start].chars().next_back().unwrap_or(' ');
                if prev.is_ascii_alphanumeric() || prev == '-' || prev == '_' {
                    search_from = flag_start + flag.len();
                    continue;
                }
            }
            let start = flag_start + flag.len();
            let rest = &out[start..];
            let end_offset = if rest.starts_with('"') {
                rest[1..]
                    .find('"')
                    .map(|i| i + 2)
                    .unwrap_or(rest.len())
            } else if rest.starts_with('\'') {
                rest[1..]
                    .find('\'')
                    .map(|i| i + 2)
                    .unwrap_or(rest.len())
            } else {
                rest.find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')'))
                    .unwrap_or(rest.len())
            };
            let end = start + end_offset;
            out.replace_range(start..end, "<redacted>");
            search_from = start + "<redacted>".len();
        }
    }
    out
}

fn redact_inline_headers(line: &str) -> String {
    let mut out = line.to_string();
    for header in [
        "proxy-authorization:",
        "authorization:",
        "set-cookie:",
        "cookie:",
    ] {
        let mut search_from = 0;
        loop {
            let lower = out[search_from..].to_ascii_lowercase();
            let Some(rel) = lower.find(header) else {
                break;
            };
            let hdr_start = search_from + rel;
            // Require a boundary before the header name (start, whitespace, quote, or bracket).
            if hdr_start > 0 {
                let prev = out[..hdr_start].chars().next_back().unwrap_or(' ');
                if prev.is_ascii_alphanumeric() || prev == '_' {
                    search_from = hdr_start + header.len();
                    continue;
                }
            }
            let val_start = hdr_start + header.len();
            let rest = &out[val_start..];
            let trimmed_ws = rest.len() - rest.trim_start().len();
            let val_body = &rest[trimmed_ws..];
            if val_body.starts_with("<redacted>") {
                search_from = val_start + trimmed_ws + "<redacted>".len();
                continue;
            }
            let end_offset = val_body
                .find(|c: char| matches!(c, '"' | '\'' | '\r' | '\n'))
                .unwrap_or(val_body.len());
            let replace_start = val_start;
            let replace_end = val_start + trimmed_ws + end_offset;
            out.replace_range(replace_start..replace_end, " <redacted>");
            search_from = replace_start + " <redacted>".len();
        }
    }
    out
}

fn redact_ip_query_params(line: &str) -> String {
    let mut out = line.to_string();
    for needle in ["?ip=", "&ip=", "%3Fip%3D", "%26ip%3D"] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(needle) {
            let val_start = search_from + rel + needle.len();
            let rest = &out[val_start..];
            let val_len = rest
                .find(|c: char| matches!(c, '&' | '%' | ' ' | '"' | '\'' | ')' | ';' | ',' | '\r' | '\n'))
                .unwrap_or(rest.len());
            if val_len > 0 && &rest[..val_len] != "<redacted-ip>" {
                out.replace_range(val_start..val_start + val_len, "<redacted-ip>");
                search_from = val_start + "<redacted-ip>".len();
            } else {
                search_from = val_start + val_len;
            }
        }
    }
    out
}

fn redact_kv_secrets(line: &str) -> String {
    let mut out = line.to_string();
    for key in [
        "__Secure-3PSIDCC=",
        "__Secure-3PSID=",
        "__Secure-1PSIDCC=",
        "__Secure-1PSID=",
        "__Secure-3PAPISID=",
        "__Secure-1PAPISID=",
        "SAPISID=",
        "APISID=",
        "LOGIN_INFO=",
        "HSID=",
        "SSID=",
        "SID=",
        "access_token=",
        "refresh_token=",
        "client_secret=",
    ] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(key) {
            let key_start = search_from + rel;
            // Avoid matching inside a longer unrelated identifier (e.g. `PRESID=`)
            if key_start > 0 {
                let prev = out[..key_start].chars().next_back().unwrap_or(' ');
                if prev.is_ascii_alphanumeric() || prev == '_' {
                    search_from = key_start + key.len();
                    continue;
                }
            }
            let val_start = key_start + key.len();
            let rest = &out[val_start..];
            let val_len = rest
                .find(|c: char| !is_token_char(c) || c == ':' || c == ',')
                .unwrap_or(rest.len());
            if val_len > 0 && &rest[..val_len] != "<redacted>" {
                out.replace_range(val_start..val_start + val_len, "<redacted>");
                search_from = val_start + "<redacted>".len();
            } else {
                search_from = val_start + val_len;
            }
        }
    }
    out
}

fn redact_bearer_and_oauth(line: &str) -> String {
    let mut out = line.to_string();
    // Redact `Bearer <token>` (case-insensitive prefix)
    let mut search_from = 0;
    loop {
        let lower_slice = out[search_from..].to_ascii_lowercase();
        let Some(rel) = lower_slice.find("bearer ") else {
            break;
        };
        let tok_start = search_from + rel + "bearer ".len();
        let rest = &out[tok_start..];
        let tok_len = rest.find(|c: char| !is_token_char(c)).unwrap_or(rest.len());
        if tok_len > 0 && &rest[..tok_len] != "<redacted>" {
            out.replace_range(tok_start..tok_start + tok_len, "<redacted>");
            search_from = tok_start + "<redacted>".len();
        } else {
            search_from = tok_start + tok_len;
        }
    }

    // Redact Google OAuth access tokens (`ya29.<token>`)
    search_from = 0;
    while let Some(rel) = out[search_from..].find("ya29.") {
        let start = search_from + rel;
        let rest = &out[start..];
        let tok_len = rest.find(|c: char| !is_token_char(c)).unwrap_or(rest.len());
        out.replace_range(start..start + tok_len, "<redacted-oauth-token>");
        search_from = start + "<redacted-oauth-token>".len();
    }
    out
}

fn redact_url_credentials(line: &str) -> String {
    let mut out = line.to_string();
    let mut search_from = 0;
    while let Some(rel) = out[search_from..].find("://") {
        let auth_start = search_from + rel + 3;
        let rest = &out[auth_start..];
        let end_auth = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | ')'))
            .unwrap_or(rest.len());
        let authority = &rest[..end_auth];
        if let Some(at_pos) = authority.rfind('@') {
            if authority[..at_pos].contains(':') {
                out.replace_range(auth_start..auth_start + at_pos, "<redacted>");
                search_from = auth_start + "<redacted>".len() + 1;
                continue;
            }
        }
        search_from = auth_start + end_auth;
    }
    out
}

fn redact_emails(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if is_email_local_char(chars[i]) {
            let start = i;
            while i < chars.len() && is_email_local_char(chars[i]) {
                i += 1;
            }
            if i < chars.len() && chars[i] == '@' && i > start {
                let dom_start = i + 1;
                let mut j = dom_start;
                while j < chars.len() && is_email_domain_char(chars[j]) {
                    j += 1;
                }
                let domain: String = chars[dom_start..j].iter().collect();
                if domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
                    && domain.split('.').last().map(|tld| tld.len() >= 2).unwrap_or(false)
                {
                    out.push_str("<redacted-email>");
                    i = j;
                    continue;
                }
            }
            for ch in &chars[start..i] {
                out.push(*ch);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn redact_media_titles_and_params(line: &str) -> String {
    let mut out = line.to_string();
    // 1. Redact media titles & channel names in mpv flags / script-opts (including multi-word titles)
    for key in ["force-media-title=", "phaenna_title=", "phaenna_channel="] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(key) {
            let val_start = search_from + rel + key.len();
            let rest = &out[val_start..];
            let next_cli_flag = rest.find(" --");
            let delim = if key == "force-media-title=" {
                rest.find(['\r', '\n'])
            } else {
                rest.find(|c: char| matches!(c, ',' | '"' | '\'' | '\r' | '\n'))
            };
            let end_offset = match (next_cli_flag, delim) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => rest.len(),
            };
            let placeholder = if key == "force-media-title=" {
                "<redacted-title>"
            } else {
                "<redacted>"
            };
            if end_offset > 0 && &rest[..end_offset] != placeholder {
                out.replace_range(val_start..val_start + end_offset, placeholder);
                search_from = val_start + placeholder.len();
            } else {
                search_from = val_start + end_offset;
            }
        }
    }

    // 2. Redact sensitive YouTube / CDN query parameters (PO tokens, signatures, API keys)
    for prefix in ["?", "&", "%3F", "%26"] {
        for param in ["pot=", "sig=", "lsig=", "visitor_data=", "key=", "token=", "s="] {
            let needle = format!("{prefix}{param}");
            let mut search_from = 0;
            while let Some(rel) = out[search_from..].find(&needle) {
                let val_start = search_from + rel + needle.len();
                let rest = &out[val_start..];
                let val_len = rest
                    .find(|c: char| {
                        matches!(
                            c,
                            '&' | '%' | ' ' | '"' | '\'' | ')' | ';' | ',' | '\r' | '\n'
                        )
                    })
                    .unwrap_or(rest.len());
                if val_len > 0 && &rest[..val_len] != "<redacted>" {
                    out.replace_range(val_start..val_start + val_len, "<redacted>");
                    search_from = val_start + "<redacted>".len();
                } else {
                    search_from = val_start + val_len;
                }
            }
        }
    }

    // 3. Redact Hyprland instance signature if leaked into logs
    if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        let trimmed = sig.trim();
        if trimmed.len() >= 8 {
            out = out.replace(trimmed, "<redacted-hypr-sig>");
        }
    }
    out
}

/// Redact non-loopback IPv4 literals while preserving loopback (`127.0.0.1`, `0.0.0.0`)
/// and semantic/date versions (which only have 3 components or a leading `v`).
fn redact_non_loopback_ips(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'.'
                    || bytes[i - 1] == b'_');
            if prev_ok {
                let start = i;
                let mut pos = i;
                let mut octets = [0u16; 4];
                let mut count = 0usize;
                let mut valid = true;
                while count < 4 {
                    let num_start = pos;
                    let mut val: u16 = 0;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        val = val.saturating_mul(10).saturating_add((bytes[pos] - b'0') as u16);
                        pos += 1;
                    }
                    let digits = pos - num_start;
                    if digits == 0 || digits > 3 || val > 255 {
                        valid = false;
                        break;
                    }
                    octets[count] = val;
                    count += 1;
                    if count < 4 {
                        if pos < bytes.len() && bytes[pos] == b'.' {
                            pos += 1;
                        } else {
                            valid = false;
                            break;
                        }
                    }
                }
                let next_ok = pos == bytes.len()
                    || !(bytes[pos].is_ascii_alphanumeric()
                        || bytes[pos] == b'.'
                        || bytes[pos] == b'_');
                if valid && count == 4 && next_ok {
                    let candidate = &line[start..pos];
                    let is_loopback_or_zero = candidate == "127.0.0.1" || candidate == "0.0.0.0";
                    if is_loopback_or_zero {
                        out.push_str(candidate);
                    } else {
                        out.push_str("<redacted-ip>");
                    }
                    i = pos;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Automatically strip cookies, OAuth/PO tokens, auth headers, proxy credentials,
/// emails, non-loopback IPs, media titles, Hyprland signatures, sensitive CLI flags,
/// and the user's home directory path from any text.
pub fn scrub_sensitive_text(input: &str) -> String {
    let home_scrubbed = scrub_home_dir(input);
    let mut lines = Vec::new();
    for line in home_scrubbed.lines() {
        if let Some(redacted) = redact_case_insensitive_header_lines(line) {
            lines.push(redacted);
            continue;
        }
        let step1 = redact_cli_flags(line);
        let step2 = redact_inline_headers(&step1);
        let step3 = redact_bearer_and_oauth(&step2);
        let step4 = redact_kv_secrets(&step3);
        let step5 = redact_url_credentials(&step4);
        let step6 = redact_ip_query_params(&step5);
        let step7 = redact_media_titles_and_params(&step6);
        let step8 = redact_non_loopback_ips(&step7);
        let step9 = redact_emails(&step8);
        lines.push(step9);
    }
    let mut joined = lines.join("\n");
    if input.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn read_tail_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes);
    if start > 0 {
        let _ = file.seek(SeekFrom::Start(start));
    }
    let mut buf = Vec::with_capacity((len - start).min(max_bytes) as usize);
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    // If we sought into the middle of a line, drop the partial leading line.
    if start > 0 {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            buf.drain(..=pos);
        }
    }
    Some(buf)
}

/// Read up to the first `max_lines` lines from a log file (bounded to 128 KB).
pub fn read_log_head(path: &Path, max_lines: usize) -> Vec<String> {
    use std::io::Read;
    if max_lines == 0 {
        return Vec::new();
    }
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    if file.take(128 * 1024).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    text.lines().take(max_lines).map(|s| s.to_string()).collect()
}

/// Normalize leading mpv (`[   1.602]`) or UTC (`[2026-12-26 18:21:46Z]`) timestamp prefixes
/// so consecutive duplicate error lines can be collapsed cleanly into `<line> (xN)`.
fn strip_leading_log_timestamp(line: &str) -> &str {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some(close) = rest.find(']') {
            let inside = rest[..close].trim();
            let looks_like_mpv_secs = !inside.is_empty()
                && inside
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == ' ');
            let looks_like_utc = inside.ends_with('Z') && inside.contains('-') && inside.contains(':');
            if looks_like_mpv_secs || looks_like_utc {
                return rest[close + 1..].trim_start();
            }
        }
    }
    trimmed
}

/// Collapse consecutive duplicate log messages (ignoring leading timestamps) into `<line> (xN)`.
pub fn dedupe_consecutive_log_lines(lines: &[String]) -> Vec<String> {
    let mut out: Vec<(String, String, usize)> = Vec::new();
    for line in lines {
        let key = strip_leading_log_timestamp(line).to_string();
        if let Some(last) = out.last_mut() {
            if last.1 == key {
                last.2 += 1;
                continue;
            }
        }
        out.push((line.clone(), key, 1));
    }
    out.into_iter()
        .map(|(first, _, count)| {
            if count > 1 {
                format!("{first} (x{count})")
            } else {
                first
            }
        })
        .collect()
}

/// Read up to the last `max_lines` lines from a log file using bounded tail I/O
/// (returns empty Vec if missing).
pub fn read_log_tail(path: &Path, max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let Some(bytes) = read_tail_bytes(path, 256 * 1024) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(max_lines);
    all[start..].iter().map(|s| (*s).to_string()).collect()
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + input.len() / 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0').to_ascii_uppercase());
            out.push(char::from_digit((b & 0x0F) as u32, 16).unwrap_or('0').to_ascii_uppercase());
        }
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(20)).collect();
    out.push_str("\n... (truncated)");
    out
}

fn build_github_issue_url(summary: &str) -> String {
    let mut body = truncate_chars(summary, MAX_SUMMARY_CHARS);
    loop {
        let encoded = percent_encode_query(&body);
        let url = format!("{GITHUB_NEW_ISSUE_BASE}?labels=bug&body={encoded}");
        if url.len() <= MAX_ENCODED_URL_LEN || body.len() <= 200 {
            return url;
        }
        let next_cap = body.chars().count().saturating_mul(3) / 4;
        body = truncate_chars(&body, next_cap.max(180));
    }
}

fn build_bug_report_from_paths(
    app_log: &Path,
    prev_log: &Path,
    mpv_log: &Path,
    out_dir: &Path,
    doctor_report: &str,
    runtime_summary: Option<&str>,
) -> anyhow::Result<(PathBuf, String, String)> {
    use std::fmt::Write as _;
    let mut report = String::new();
    let _ = writeln!(report, "=== Phaenna Bug Report ===");
    let _ = writeln!(report, "Generated : {}", utc_timestamp_log());
    let _ = writeln!(
        report,
        "Version   : Phaenna v{} ({})",
        crate::services::updater::short_version(),
        env!("PHAENNA_GIT_SHA")
    );
    let _ = writeln!(
        report,
        "Platform  : {}/{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let term = std::env::var("TERM").unwrap_or_else(|_| "unknown".to_string());
    let term_prog = std::env::var("TERM_PROGRAM").unwrap_or_else(|_| "none".to_string());
    let _ = writeln!(report, "Terminal  : TERM={term} · TERM_PROGRAM={term_prog}");
    let _ = writeln!(
        report,
        "Privacy   : Cookies, OAuth tokens, auth headers, emails, proxy passwords, and home paths are automatically stripped."
    );
    let _ = writeln!(report);
    let _ = writeln!(report, "=== System Doctor ===");
    let _ = write!(report, "{doctor_report}");
    if !doctor_report.ends_with('\n') {
        let _ = writeln!(report);
    }
    if let Some(rt) = runtime_summary {
        if !rt.trim().is_empty() {
            let _ = writeln!(report);
            let _ = writeln!(report, "=== Active Playback Settings ===");
            let _ = writeln!(report, "{rt}");
        }
    }

    let last_playback = snapshot_last_playback();
    if let Some(ref snap) = last_playback {
        let _ = writeln!(report);
        let _ = writeln!(report, "=== Last Playback Snapshot ===");
        let _ = writeln!(report, "Launched     : {}", snap.launched_at);
        let _ = writeln!(
            report,
            "Source       : {} · Mode={} · VO={} · GPU-API={} · HWDEC={}",
            snap.source_kind, snap.mode, snap.vo, snap.gpu_api, snap.hwdec
        );
        let _ = writeln!(
            report,
            "Wayland/GPU  : Tier={} · ConfigPref={}",
            snap.wayland_tier, snap.gpu_backend_pref
        );
        if snap.exited {
            let life = snap
                .lifetime_ms
                .map(|ms| format!("{:.2}s", ms as f64 / 1000.0))
                .unwrap_or_else(|| "unknown".to_string());
            let code = snap.status();
            let reason = snap.exit_reason.as_deref().unwrap_or("none");
            let _ = writeln!(
                report,
                "Exit Status  : code={code} · lifetime={life} · reason={reason}"
            );
        } else {
            let _ = writeln!(report, "Exit Status  : still running or no exit recorded yet");
        }
        let _ = writeln!(report, "Renderer     : {}", snap.renderer());
        if !snap.fallback_transitions.is_empty() {
            let _ = writeln!(
                report,
                "Fallbacks    : {}",
                snap.fallback_transitions.join(", ")
            );
        }
        if !snap.key_flags.is_empty() {
            let _ = writeln!(report, "Key Flags    : {}", snap.key_flags.join(" "));
        }
        let _ = writeln!(
            report,
            "Redacted Cmd : mpv {}",
            snap.redacted_mpv_args.join(" ")
        );
    }

    let app_tail = read_log_tail(app_log, 250);
    let _ = writeln!(report);
    let _ = writeln!(
        report,
        "=== Recent App Log (phaenna.log, last {} lines) ===",
        app_tail.len()
    );
    if app_tail.is_empty() {
        let _ = writeln!(report, "(no phaenna.log entries yet)");
    } else {
        for l in &app_tail {
            let _ = writeln!(report, "{l}");
        }
    }

    let mpv_head = read_log_head(mpv_log, 60);
    let mpv_tail = read_log_tail(mpv_log, 200);
    let _ = writeln!(report);
    if !mpv_head.is_empty() && mpv_tail.len() >= 200 {
        let _ = writeln!(
            report,
            "=== Player Startup Log (mpv-last.log, first {} lines) ===",
            mpv_head.len()
        );
        for l in &mpv_head {
            let _ = writeln!(report, "{l}");
        }
        let _ = writeln!(report);
    }
    let _ = writeln!(
        report,
        "=== Recent Player Log (mpv-last.log, last {} lines) ===",
        mpv_tail.len()
    );
    if mpv_tail.is_empty() {
        let _ = writeln!(report, "(no mpv-last.log entries yet)");
    } else {
        for l in &mpv_tail {
            let _ = writeln!(report, "{l}");
        }
    }

    let prev_tail_bytes = read_tail_bytes(prev_log, 128 * 1024).unwrap_or_default();
    let prev_tail_text = String::from_utf8_lossy(&prev_tail_bytes);
    if prev_tail_text.contains("[PANIC]") || prev_tail_text.contains("exited (code") {
        let prev_tail = read_log_tail(prev_log, 60);
        let _ = writeln!(report);
        let _ = writeln!(
            report,
            "=== Previous Session Crash Log (phaenna-prev.log, last {} lines) ===",
            prev_tail.len()
        );
        for l in &prev_tail {
            let _ = writeln!(report, "{l}");
        }
    }

    let scrubbed_report = scrub_sensitive_text(&report);
    fs::create_dir_all(out_dir)?;
    let filename = format!("phaenna-bug-report-{}.txt", utc_timestamp_filename());
    let report_path = out_dir.join(filename);
    fs::write(&report_path, scrubbed_report.as_bytes())?;

    let display_path = scrub_home_dir(&report_path.display().to_string());

    // Build compact issue body prioritizing WARN/ERROR/PANIC + playback lifecycle events,
    // collapsing consecutive duplicates so repetitive errors never crowd out root cause.
    let raw_highlight: Vec<String> = app_tail
        .iter()
        .filter(|l| {
            l.contains("[ERROR]")
                || l.contains("[WARN]")
                || l.contains("[PANIC]")
                || l.contains("[PLAY]")
                || l.contains("[MPV]")
                || l.contains("error while loading shared libraries")
                || l.contains("ERROR:")
                || l.contains("Failed")
        })
        .chain(mpv_tail.iter().filter(|l| {
            l.contains("[e][")
                || l.contains("[f][")
                || l.contains("[ERROR]")
                || l.contains("[WARN]")
                || l.contains("ERROR:")
                || l.contains("Failed")
                || l.contains("Exiting... (")
                || l.contains("CM Surface already exists")
                || l.contains("VK_ERROR_SURFACE_LOST_KHR")
                || l.contains("error while loading shared libraries")
        }))
        .cloned()
        .collect();
    let mut highlight = dedupe_consecutive_log_lines(&raw_highlight);
    if highlight.is_empty() {
        highlight = app_tail.iter().rev().take(20).rev().cloned().collect();
    }
    if highlight.len() > 25 {
        let start = highlight.len() - 25;
        highlight = highlight[start..].to_vec();
    }

    let mut summary_head = String::new();
    let _ = writeln!(summary_head, "### What happened?");
    let _ = writeln!(summary_head, "(Describe what you saw here)");
    let _ = writeln!(summary_head);
    let _ = writeln!(summary_head, "### Environment");
    let _ = writeln!(summary_head, "```text");
    let _ = write!(summary_head, "{}", doctor_report.trim());
    let _ = writeln!(summary_head, "\n```");
    if let Some(rt) = runtime_summary {
        if !rt.trim().is_empty() {
            let _ = writeln!(summary_head, "\n**Playback:** {}", rt.trim());
        }
    }
    if let Some(ref snap) = last_playback {
        let _ = writeln!(summary_head);
        let _ = writeln!(summary_head, "### Last Playback Attempt");
        let _ = writeln!(summary_head, "```text");
        if snap.exited {
            let life = snap
                .lifetime_ms
                .map(|ms| format!("{:.2}s", ms as f64 / 1000.0))
                .unwrap_or_else(|| "unknown".to_string());
            let code = snap.status();
            let reason = snap.exit_reason.as_deref().unwrap_or("none");
            let _ = writeln!(
                summary_head,
                "Status   : Exited (code={code}, lifetime={life}, reason={reason})"
            );
        } else {
            let _ = writeln!(summary_head, "Status   : Active / Running");
        }
        let _ = writeln!(summary_head, "Renderer : {}", snap.renderer());
        let fb = if snap.fallback_transitions.is_empty() {
            "none".to_string()
        } else {
            snap.fallback_transitions.join(", ")
        };
        let _ = writeln!(
            summary_head,
            "Source   : {} · Tier={} · GPU-Pref={} · Fallbacks={}",
            snap.source_kind, snap.wayland_tier, snap.gpu_backend_pref, fb
        );
        if !snap.key_flags.is_empty() {
            let _ = writeln!(summary_head, "Key Flags: {}", snap.key_flags.join(" "));
        }
        let _ = writeln!(summary_head, "```");
    }
    let _ = writeln!(summary_head);
    let _ = writeln!(summary_head, "### Recent Timeline & Errors");
    let _ = writeln!(summary_head, "```text");

    let summary_foot = format!(
        "```\n\n> Full privacy-scrubbed log saved to `{display_path}` — please drag and drop that file here. (Cookies, OAuth/PO tokens, emails, proxy passwords, IPs, media titles, and your home path were automatically removed.)\n"
    );

    let scrubbed_head = scrub_sensitive_text(&summary_head);
    let scrubbed_foot = scrub_sensitive_text(&summary_foot);
    let budget = MAX_SUMMARY_CHARS
        .saturating_sub(scrubbed_head.chars().count())
        .saturating_sub(scrubbed_foot.chars().count())
        .saturating_sub(4);

    let mut highlight_block = String::new();
    if highlight.is_empty() {
        highlight_block.push_str("(none recorded yet)\n");
    } else {
        let mut clipped_lines: Vec<String> = highlight
            .iter()
            .map(|l| {
                let s = scrub_sensitive_text(l);
                if s.chars().count() > 180 {
                    let mut c: String = s.chars().take(177).collect();
                    c.push_str("...");
                    c
                } else {
                    s
                }
            })
            .collect();
        // Keep the newest lines that fit cleanly within the reserved budget
        let mut kept: Vec<String> = Vec::new();
        let mut used = 0usize;
        for line in clipped_lines.drain(..).rev() {
            let cost = line.chars().count() + 1;
            if used + cost > budget {
                break;
            }
            used += cost;
            kept.push(line);
        }
        kept.reverse();
        if kept.is_empty() {
            highlight_block.push_str("(see attached full log)\n");
        } else {
            for line in kept {
                highlight_block.push_str(&line);
                highlight_block.push('\n');
            }
        }
    }

    let scrubbed_summary = format!("{scrubbed_head}{highlight_block}{scrubbed_foot}");
    let issue_url = build_github_issue_url(&scrubbed_summary);
    Ok((report_path, scrubbed_summary, issue_url))
}

/// Visible user-facing folder for exported bug reports (`~/Phaenna/Bug Reports`).
pub fn bug_reports_dir() -> PathBuf {
    home_dir_path()
        .map(|h| h.join("Phaenna").join("Bug Reports"))
        .unwrap_or_else(|| {
            Config::logs_dir()
                .map(|l| l.join("Bug Reports"))
                .unwrap_or_else(|_| PathBuf::from("Bug Reports"))
        })
}

/// Remove older `phaenna-bug-report-*.txt` files, keeping only the `keep` newest.
fn prune_old_bug_reports(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<(String, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            if !path.is_file() {
                return None;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("phaenna-bug-report-") && name.ends_with(".txt") {
                Some((name, path))
            } else {
                None
            }
        })
        .collect();
    reports.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in reports.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

/// Open the Bug Reports folder in the OS file manager (selecting the file on macOS/Windows).
pub fn open_bug_report_in_file_manager(report_path: &Path) -> bool {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-R")
            .arg(report_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(format!("/select,{}", report_path.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "linux")]
    {
        let folder = report_path.parent().unwrap_or(report_path);
        Command::new("xdg-open")
            .arg(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = report_path;
        false
    }
}

/// Export a privacy-scrubbed bug report bundle to `~/Phaenna/Bug Reports/phaenna-bug-report-*.txt`,
/// prune old reports to the latest 10, copy the compact summary to the clipboard, and build the
/// pre-filled GitHub Issue URL.
pub fn export_bug_report(runtime_summary: Option<&str>) -> anyhow::Result<BugReportExport> {
    let app_log = Config::app_log_path()?;
    let prev_log = Config::prev_app_log_path()?;
    let mpv_log = Config::mpv_last_log_path()?;
    let out_dir = bug_reports_dir();
    let doctor_report = crate::app::doctor::collect_doctor_report();

    let (report_path, clipboard_summary, github_issue_url) = build_bug_report_from_paths(
        &app_log,
        &prev_log,
        &mpv_log,
        &out_dir,
        &doctor_report,
        runtime_summary,
    )?;
    prune_old_bug_reports(&out_dir, 10);
    let copied_to_clipboard = crate::services::platform::write_clipboard_text(&clipboard_summary);

    log_info(
        "REPORT",
        &format!(
            "Exported bug report to {} (clipboard={})",
            report_path.display(),
            copied_to_clipboard
        ),
    );

    Ok(BugReportExport {
        report_path,
        github_issue_url,
        copied_to_clipboard,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scrub_sensitive_text_redacts_secrets_and_paths() {
        let raw = "\
Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc.def
Cookie: SID=secret_sid_123; SAPISID=xyz987/abc; __Secure-3PSID=tok_3p
token=ya29.a0AfH6SMC_real_looking_oauth_token
user email is alice.smith+test@example.com
proxy=socks5://alice:s3cr3tPass@127.0.0.1:1080/
yt-dlp --cookies-file=/tmp/my_cookies.txt --http-header-fields='Authorization: Bearer xyz'
ytdl-raw-options-append=cookies=/tmp/c.txt no-cookies=yes
[ffmpeg] Cookie: VISITOR=abc123; PREF=f1
https://rr1.googlevideo.com/videoplayback?expire=1&ip=203.0.113.42&id=1
";
        let scrubbed = scrub_sensitive_text(raw);
        assert!(!scrubbed.contains("eyJhbGciOi"));
        assert!(!scrubbed.contains("secret_sid_123"));
        assert!(!scrubbed.contains("xyz987"));
        assert!(!scrubbed.contains("tok_3p"));
        assert!(!scrubbed.contains("ya29."));
        assert!(!scrubbed.contains("alice.smith+test@example.com"));
        assert!(!scrubbed.contains("s3cr3tPass"));
        assert!(!scrubbed.contains("/tmp/my_cookies.txt"));
        assert!(!scrubbed.contains("/tmp/c.txt"));
        assert!(!scrubbed.contains("VISITOR=abc123"));
        assert!(!scrubbed.contains("203.0.113.42"));
        assert!(scrubbed.contains("Authorization: <redacted>"));
        assert!(scrubbed.contains("Cookie: <redacted>"));
        assert!(scrubbed.contains("<redacted-oauth-token>"));
        assert!(scrubbed.contains("<redacted-email>"));
        assert!(scrubbed.contains("socks5://<redacted>@127.0.0.1:1080/"));
        assert!(scrubbed.contains("--cookies-file=<redacted>"));
        assert!(scrubbed.contains("cookies=<redacted>"));
        assert!(scrubbed.contains("no-cookies=yes"));
        assert!(scrubbed.contains("[ffmpeg] Cookie: <redacted>"));
        assert!(scrubbed.contains("&ip=<redacted-ip>&id=1"));

        // Verify `$HOME` substitution never corrupts unrelated slashes
        if let Some(home) = home_dir_path() {
            let sample = format!("opened {}/videos/demo.mp4", home.display());
            let out = scrub_sensitive_text(&sample);
            assert!(out.contains("~/videos/demo.mp4"));
        }
    }

    #[test]
    fn test_log_rotation_and_export_bundle() {
        let dir = tempfile::tempdir().expect("tempdir");
        let app_log = dir.path().join("phaenna.log");
        let prev_log = dir.path().join("phaenna-prev.log");
        let mpv_log = dir.path().join("mpv-last.log");

        // First session writes a panic line
        fs::write(&app_log, "[2026-01-01 00:00:00Z] [PANIC] [CRASH] boom at src/main.rs:1:1\n")
            .unwrap();
        // Rotate by re-initializing
        init_session_log_at(&app_log, &prev_log, false).expect("init log");
        assert!(prev_log.exists());
        assert!(fs::read_to_string(&prev_log).unwrap().contains("[PANIC]"));

        // Seed mpv log with a secret email and error
        fs::write(
            &mpv_log,
            "[ytdl_hook] ERROR: failed for user@secret.org\n[cplayer] exiting\n",
        )
        .unwrap();

        let (report_path, summary, url) = build_bug_report_from_paths(
            &app_log,
            &prev_log,
            &mpv_log,
            dir.path(),
            "Phaenna v2.8.6 (abc123)\n  mpv      : READY\n",
            Some("Mode: Swift · Quality: Auto · Proxy: OFF"),
        )
        .expect("export bundle");

        let report_body = fs::read_to_string(&report_path).unwrap();
        assert!(report_body.contains("=== Phaenna Bug Report ==="));
        assert!(report_body.contains("=== Previous Session Crash Log"));
        assert!(report_body.contains("Mode: Swift"));
        assert!(!report_body.contains("user@secret.org"));
        assert!(report_body.contains("<redacted-email>"));
        assert!(!summary.contains("user@secret.org"));
        assert!(url.starts_with(GITHUB_NEW_ISSUE_BASE));
        assert!(url.len() <= MAX_ENCODED_URL_LEN);

        // Tail helper handles missing files gracefully
        assert!(read_log_tail(&dir.path().join("does-not-exist.log"), 10).is_empty());
        assert_eq!(read_log_tail(&mpv_log, 1).len(), 1);

        // Long error lines must never chop off the closing markdown fence or footer
        let mut long_log = String::new();
        for i in 0..25 {
            long_log.push_str(&format!("[ERROR] [MPV] line {i} {}\n", "x".repeat(300)));
        }
        fs::write(&mpv_log, &long_log).unwrap();
        let (_, long_summary, long_url) = build_bug_report_from_paths(
            &app_log,
            &prev_log,
            &mpv_log,
            dir.path(),
            "Phaenna v2.8.6 (abc123)\n  mpv      : READY\n",
            Some("Mode: Swift · Proxy: OFF"),
        )
        .expect("long export bundle");
        assert!(long_summary.contains("```\n\n> Full privacy-scrubbed log saved to"));
        assert!(long_summary.ends_with("automatically removed.)\n"));
        assert!(long_url.len() <= MAX_ENCODED_URL_LEN);
    }

    #[test]
    fn test_utc_timestamp_formatting() {
        assert_eq!(utc_ymdhms(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(utc_ymdhms(1_700_000_000), (2023, 11, 14, 22, 13, 20));
    }

    #[test]
    fn test_prune_old_bug_reports_keeps_latest_n() {
        let dir = tempfile::tempdir().expect("tempdir");
        for i in 1..=12 {
            let name = format!("phaenna-bug-report-20261222-{i:06}.txt");
            fs::write(dir.path().join(name), "report").unwrap();
        }
        // Non-matching file should be left untouched
        let keep_other = dir.path().join("notes.txt");
        fs::write(&keep_other, "keep").unwrap();

        prune_old_bug_reports(dir.path(), 10);

        assert!(!dir.path().join("phaenna-bug-report-20261222-000001.txt").exists());
        assert!(!dir.path().join("phaenna-bug-report-20261222-000002.txt").exists());
        assert!(dir.path().join("phaenna-bug-report-20261222-000003.txt").exists());
        assert!(dir.path().join("phaenna-bug-report-20261222-000012.txt").exists());
        assert!(keep_other.exists());
    }

    #[test]
    fn test_scrub_v2_redacts_titles_po_tokens_and_ips_while_preserving_versions() {
        let raw = "\
mpv v0.42.0 yt-dlp 2026.12.12 kernel 6.12.5
mpv --force-media-title=My Private Family Video 2026 --vo=gpu-next
--script-opts=phaenna_title=Secret Multi Word Title,phaenna_channel=Private Channel Name,phaenna_perf=BAL
https://rr1.googlevideo.com/videoplayback?expire=1&pot=PO_SECRET_999&sig=SIG_ABC&ip=198.51.100.77
local bridge http://127.0.0.1:8080 connected from peer 203.0.113.9
";
        let scrubbed = scrub_sensitive_text(raw);
        assert!(scrubbed.contains("mpv v0.42.0"));
        assert!(scrubbed.contains("2026.12.12"));
        assert!(scrubbed.contains("6.12.5"));
        assert!(scrubbed.contains("127.0.0.1:8080"));
        assert!(scrubbed.contains("--vo=gpu-next"));
        assert!(!scrubbed.contains("My Private Family Video 2026"));
        assert!(!scrubbed.contains("Secret Multi Word Title"));
        assert!(!scrubbed.contains("Multi"));
        assert!(!scrubbed.contains("Private Channel Name"));
        assert!(!scrubbed.contains("Channel Name"));
        assert!(!scrubbed.contains("PO_SECRET_999"));
        assert!(!scrubbed.contains("SIG_ABC"));
        assert!(!scrubbed.contains("198.51.100.77"));
        assert!(!scrubbed.contains("203.0.113.9"));
        assert!(scrubbed.contains("force-media-title=<redacted-title> --vo=gpu-next"));
        assert!(scrubbed.contains("phaenna_title=<redacted>"));
        assert!(scrubbed.contains("phaenna_channel=<redacted>"));
        assert!(scrubbed.contains("phaenna_perf=BAL"));
        assert!(scrubbed.contains("pot=<redacted>"));
        assert!(scrubbed.contains("sig=<redacted>"));
    }

    #[test]
    fn test_dedupe_consecutive_log_lines_and_playback_snapshot() {
        let lines = vec![
            "[   1.602][e][vo/gpu-next/libplacebo] Failed acquiring swapchain image: VK_ERROR_SURFACE_LOST_KHR".to_string(),
            "[   1.602][e][vo/gpu-next/libplacebo] Failed acquiring swapchain image: VK_ERROR_SURFACE_LOST_KHR".to_string(),
            "[   1.603][e][vo/gpu-next/libplacebo] Failed acquiring swapchain image: VK_ERROR_SURFACE_LOST_KHR".to_string(),
            "[   1.636][e][vo/gpu-next/libplacebo] Failed acquiring swapchain image: VK_ERROR_SURFACE_LOST_KHR".to_string(),
            "[   1.636][e][ffmpeg] NULL: Failed to parse temporal unit.".to_string(),
        ];
        let deduped = dedupe_consecutive_log_lines(&lines);
        assert_eq!(deduped.len(), 2);
        assert!(deduped[0].ends_with("(x4)"));
        assert!(deduped[1].contains("Failed to parse temporal unit"));

        let args = vec![
            "--force-window=yes".to_string(),
            "--vo=gpu-next".to_string(),
            "--gpu-api=vulkan".to_string(),
            "--target-colorspace-hint=no".to_string(),
            "--force-media-title=Private Video".to_string(),
            "--script-opts=phaenna_title=My Secret Video,phaenna_channel=Private Creator,phaenna_perf=BAL".to_string(),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string(),
        ];
        record_playback_launch(
            42,
            42,
            RenderProfile::Normal,
            None,
            "YouTube VOD (ytdl_hook)",
            "Balanced",
            "gpu-next",
            "vulkan",
            "auto-safe",
            "SafeColorSurface",
            "Auto",
            &args,
        );
        record_playback_fallback(42, "Standard->SafeColorSurface");
        // Retried launch immediately after fallback preserves transition history
        record_playback_launch(
            42,
            43,
            RenderProfile::Normal,
            None,
            "YouTube VOD (ytdl_hook)",
            "Balanced",
            "gpu-next",
            "vulkan",
            "auto-safe",
            "SafeColorSurface",
            "Auto",
            &args,
        );
        // Stale exit from an older session must NOT clobber session 43
        record_playback_exit(
            42,
            &Exit {
                code: Some(1),
                signal: None,
                ms: 500,
                output: "Exiting... (Fatal error)\n".into(),
            },
        );
        let mid_snap = snapshot_last_playback().expect("snapshot recorded");
        assert!(!mid_snap.exited);

        record_playback_exit(
            43,
            &Exit {
                code: Some(0),
                signal: None,
                ms: 1_640,
                output: "line\nExiting... (Quit)\n".into(),
            },
        );
        let snap = snapshot_last_playback().expect("snapshot recorded");
        assert!(snap.exited);
        assert_eq!(snap.exit_code, Some(0));
        assert_eq!(snap.lifetime_ms, Some(1_640));
        assert_eq!(snap.exit_reason.as_deref(), Some("Exiting... (Quit)"));
        assert_eq!(snap.fallback_transitions, vec!["Standard->SafeColorSurface"]);
        assert!(snap
            .redacted_mpv_args
            .iter()
            .any(|a| a == "--force-media-title=<redacted-title>"));
        assert!(snap
            .redacted_mpv_args
            .iter()
            .any(|a| a == "--script-opts=phaenna_title=<redacted>,phaenna_channel=<redacted>,phaenna_perf=BAL"));
        assert!(snap
            .redacted_mpv_args
            .iter()
            .any(|a| a == "<youtube-watch-url>"));
        assert!(!snap
            .redacted_mpv_args
            .iter()
            .any(|a| a.contains("Private Video")
                || a.contains("My Secret Video")
                || a.contains("Private Creator")
                || a.contains("dQw4w9WgXcQ")));

        // Fresh user-initiated launch clears previous fallback history
        record_playback_launch(
            44,
            44,
            RenderProfile::Normal,
            None,
            "YouTube VOD (ytdl_hook)",
            "Balanced",
            "gpu-next",
            "vulkan",
            "auto-safe",
            "Standard",
            "Auto",
            &args,
        );
        let fresh = snapshot_last_playback().expect("fresh snapshot");
        assert!(fresh.fallback_transitions.is_empty());
    }
}
