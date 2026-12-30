//! Cross-platform binary detector & non-blocking `mpv` video player launcher.

use crate::api::ytdlp::SelectedStreamPair;
use crate::config::{
    AudioChannelMode, AudioEqPreset, Config, ContentProfile, DebandTier, DubPreference,
    GlslStageMode, GpuBackendPreference, GpuScalerMode, LiveStreamMode, ManualMasteringConfig,
    MotionMode, NetworkMode, PerformanceMode, PictureGrade, PicturePreset, Player, VideoShaderMode,
    EQ_BAND_FREQS_HZ,
};
use crate::error::{AppError, Result};
use crate::services::playback_recovery::RenderProfile;
use crate::services::shaders::{
    mpv_mastering_flags_with_manual, prepare_video_shaders_with_mastering, VideoMasteringProfile,
};
use crate::services::substyler::SubtitleStyleConfig;
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use tokio::process::{Child, Command};

type OwnedPlayerList = Mutex<Vec<(u32, Option<String>)>>;
static OWNED_PLAYER_PROCS: OnceLock<OwnedPlayerList> = OnceLock::new();

fn owned_player_procs() -> &'static OwnedPlayerList {
    OWNED_PLAYER_PROCS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Register a Phaenna-managed player process (e.g. headless YouTube Music / Karaoke `mpv`)
/// so closing Phaenna via quit, Ctrl+C, SIGHUP, or SIGTERM never leaves audio orphaned.
pub fn register_owned_player_process(pid: u32, sock_path: Option<String>) {
    if pid == 0 {
        return;
    }
    if let Ok(mut list) = owned_player_procs().lock() {
        list.retain(|(existing, _)| *existing != pid);
        list.push((pid, sock_path));
    }
}

/// Unregister a tracked player process once it has exited normally.
pub fn unregister_owned_player_process(pid: u32) {
    if pid == 0 {
        return;
    }
    if let Ok(mut list) = owned_player_procs().lock() {
        list.retain(|(existing, _)| *existing != pid);
    }
}

/// Gracefully quit (via mpv IPC) and terminate any still-running Phaenna-owned Music/Karaoke players.
pub fn terminate_owned_player_processes() {
    let entries: Vec<(u32, Option<String>)> = match owned_player_procs().lock() {
        Ok(mut list) => std::mem::take(&mut *list),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    };
    if entries.is_empty() {
        return;
    }

    let mut sent_ipc = false;
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        for (_, sock_opt) in &entries {
            if let Some(sock) = sock_opt {
                if let Ok(mut stream) = UnixStream::connect(sock) {
                    let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(40)));
                    if stream.write_all(b"{\"command\":[\"quit\"]}\n").is_ok() {
                        sent_ipc = true;
                    }
                }
            }
        }
    }

    if sent_ipc {
        std::thread::sleep(std::time::Duration::from_millis(60));
    }

    for (pid, sock_opt) in entries {
        #[cfg(unix)]
        {
            // Negative PID targets the whole process group (mpv is spawned
            // as a group leader), reaping yt-dlp/deno children too. Fall
            // back to the bare PID for players not leading a group.
            let group_killed = std::process::Command::new("kill")
                .args(["-TERM", "--", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !group_killed {
                let _ = std::process::Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            if let Some(sock) = sock_opt {
                let _ = std::fs::remove_file(sock);
            }
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = sock_opt;
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (pid, sock_opt);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DependencyStatus {
    pub has_mpv: bool,
    pub has_mpv_vo_kitty: bool,
    pub has_mpv_vo_tct: bool,
    pub popup_browser: Option<&'static str>,
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            return meta.permissions().mode() & 0o111 != 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Cross-platform executable candidate discovery (`PATH` + standard Homebrew / App bundle / WinGet paths).
/// Preserves precedence order while deduplicating identical canonical paths (e.g. `/usr/bin/mpv` vs `/bin/mpv`).
pub fn find_binary_candidates(name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen_canonical = Vec::new();
    let mut push_if_exec = |cand: PathBuf| {
        if !is_executable(&cand) {
            return;
        }
        let canon = std::fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
        if !seen_canonical.contains(&canon) {
            seen_canonical.push(canon);
            out.push(cand);
        }
    };

    if let Some(path_os) = env::var_os("PATH") {
        for dir in env::split_paths(&path_os) {
            #[cfg(windows)]
            for ext in ["exe", "cmd", "bat"] {
                push_if_exec(dir.join(format!("{}.{}", name, ext)));
            }
            #[cfg(not(windows))]
            {
                push_if_exec(dir.join(name));
            }
        }
    }

    // Standard fallback locations (useful when launched from GUI / minimal PATH)
    let mut extras = vec![
        PathBuf::from("/opt/homebrew/bin").join(name),
        PathBuf::from("/usr/local/bin").join(name),
    ];
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        extras.push(home.join(".local/bin").join(name));
        extras.push(home.join(".cargo/bin").join(name));
        extras.push(home.join(".deno/bin").join(name));
    }

    #[cfg(target_os = "macos")]
    {
        if name == "mpv" {
            extras.push(PathBuf::from("/Applications/mpv.app/Contents/MacOS/mpv"));
        }
    }

    #[cfg(windows)]
    {
        if name == "mpv" {
            if let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
                extras.push(local.join(r"Microsoft\WinGet\Links\mpv.exe"));
            }
            extras.push(PathBuf::from(r"C:\Program Files\mpv\mpv.exe"));
        } else if name == "deno" {
            if let Some(profile) = env::var_os("USERPROFILE").map(PathBuf::from) {
                extras.push(profile.join(r".deno\bin\deno.exe"));
            }
        }
    }

    for extra in extras {
        push_if_exec(extra);
    }
    out
}

/// Cross-platform executable discovery (`PATH` + standard Homebrew / App bundle / WinGet paths).
pub fn find_binary(name: &str) -> Option<PathBuf> {
    find_binary_candidates(name).into_iter().next()
}

static MPV_BIN_CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Resolve the preferred healthy `mpv` executable (cached process-wide).
/// When multiple `mpv` binaries exist in `PATH` or standard fallback locations,
/// probes them with `--version` and picks the first runnable one; if all fail,
/// falls back to the first candidate so the real linker/runtime error still surfaces.
pub fn find_mpv_binary() -> Option<PathBuf> {
    MPV_BIN_CACHE
        .get_or_init(|| {
            let candidates = find_binary_candidates("mpv");
            if candidates.len() <= 1 {
                return candidates.into_iter().next();
            }
            for cand in &candidates {
                let ok = std::process::Command::new(cand)
                    .arg("--version")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if ok {
                    return Some(cand.clone());
                }
            }
            candidates.into_iter().next()
        })
        .clone()
}

fn probe_mpv_terminal_vos(mpv_bin: &Path) -> (bool, bool) {
    let out = std::process::Command::new(mpv_bin)
        .arg("--vo=help")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = out else {
        return (false, false);
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut has_kitty = false;
    let mut has_tct = false;
    for line in text.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        if first == "kitty" {
            has_kitty = true;
        } else if first == "tct" {
            has_tct = true;
        }
    }
    (has_kitty, has_tct)
}

pub fn detect_dependencies() -> DependencyStatus {
    let mpv_bin = find_mpv_binary();
    let has_mpv = mpv_bin.is_some();
    let (has_mpv_vo_kitty, has_mpv_vo_tct) = mpv_bin
        .as_deref()
        .map(probe_mpv_terminal_vos)
        .unwrap_or((false, false));
    let popup_browser = crate::services::auth::detect_popup_browser().map(|(label, _)| label);

    DependencyStatus {
        has_mpv,
        has_mpv_vo_kitty,
        has_mpv_vo_tct,
        popup_browser,
    }
}

static DEPS_CACHE: OnceLock<DependencyStatus> = OnceLock::new();

/// Process-wide cached dependency status (avoids repeated `stat` calls inside 60fps UI frames).
pub fn cached_dependencies() -> &'static DependencyStatus {
    DEPS_CACHE.get_or_init(detect_dependencies)
}

/// Returns whether standalone `mpv` is installed on the host.
#[allow(dead_code)]
pub fn is_player_installed(_player: Player) -> bool {
    cached_dependencies().has_mpv
}

/// Video output mode when rendering playback inside Phaenna's resizable Terminal Video Box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalBoxVo {
    #[default]
    Off,
    /// Crisp or Retro-Mid RGB24 frames via `mpv --vo=kitty` piped over stdout (isolated Kitty ID).
    /// When `use_shm` is true (Linux/macOS local sessions), uses POSIX shared memory (`t=s`)
    /// with pane-matched resolution for crisp 30fps playback.
    Kitty {
        width: u32,
        height: u32,
        fps: u8,
        use_shm: bool,
    },
    /// Universal truecolor half-block (`▄`) frames via `mpv --vo=tct` piped over stdout.
    Tct { cols: u16, rows: u16, fps: u8 },
    /// True 100% GPU borderless `mpv --vo=gpu-next` window pinned to Phaenna's Split Screen viewport.
    GpuOverlay,
}

impl TerminalBoxVo {
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub const fn is_piped_terminal(self) -> bool {
        matches!(self, Self::Kitty { .. } | Self::Tct { .. })
    }

    pub const fn is_kitty(self) -> bool {
        matches!(self, Self::Kitty { .. })
    }

    pub const fn is_gpu_overlay(self) -> bool {
        matches!(self, Self::GpuOverlay)
    }
}

#[derive(Debug, Clone)]
pub struct PlayOptions {
    pub video_id: String,
    pub title: String,
    /// Either a local file path (for offline vault playback) or None (uses YouTube watch URL).
    pub local_file: Option<PathBuf>,
    pub quality_format: String,
    pub cookies_path: Option<PathBuf>,
    /// Whether `yt-dlp` should send `--mark-watched`. Disabled when a YouTube brand profile is active
    /// so watch history doesn't leak onto the personal channel (Phaenna's `WatchtimeTracker` already
    /// syncs watch history & progress to the brand channel with `X-Goog-PageId`).
    pub mark_watched: bool,
    /// Optional embedded in-terminal video box VO (`Off` = normal external GPU `mpv` window).
    pub terminal_box: TerminalBoxVo,
    pub start_pos: Option<f64>,
    pub ipc_socket: Option<String>,
    pub subtitles_enabled: bool,
    pub sub_lang: Option<String>,
    pub sub_url: Option<String>,
    pub sub_style: SubtitleStyleConfig,
    pub shader_mode: VideoShaderMode,
    pub mastering_profile: VideoMasteringProfile,
    pub performance_mode: PerformanceMode,
    pub manual_mastering: ManualMasteringConfig,
    pub motion_mode: MotionMode,
    pub dub_preference: DubPreference,
    pub dub_lang: String,
    pub audio_multistreams: bool,
    pub audio_loudnorm: bool,
    pub audio_filter_chain: Option<String>,
    pub is_live: bool,
    pub live_mode: LiveStreamMode,
    pub live_from_start: bool,
    pub live_auto_catchup: bool,
    pub network_mode: NetworkMode,
    pub force_ipv4: bool,
    pub audio_headless: bool,
    pub music_replaygain: bool,
    pub auto_fullscreen: bool,
    pub auto_pip: bool,
    pub loading_art_dir: Option<String>,
    pub loading_variant_idx: usize,
    pub loading_channel: String,
    pub loading_quality: String,
    pub picture: PictureGrade,
    pub picture_preset: PicturePreset,
    pub audio_eq_preset: AudioEqPreset,
    pub content_profile: Option<ContentProfile>,
    pub is_sprout: bool,
    pub direct_stream: Option<SelectedStreamPair>,
    /// HTTP/HTTPS proxy URL passed directly to `mpv --http-proxy=...` (either a direct HTTP proxy
    /// or Phaenna's in-process local HTTP->SOCKS5 bridge `http://127.0.0.1:<port>`).
    pub http_proxy: Option<String>,
    /// Upstream proxy URL passed to `mpv`'s `ytdl_hook` (`--ytdl-raw-options-append=proxy=...`).
    pub ytdl_proxy: Option<String>,
    /// Optional `no_proxy` bypass list exported to `mpv` alongside `HTTP_PROXY`/`HTTPS_PROXY`.
    pub no_proxy: Option<String>,
    /// Optional path for `mpv --log-file=...` capture (used by Phaenna's diagnostic logs).
    pub log_file: Option<PathBuf>,
    /// When true and `log_file` is set, raises `mpv --msg-level` to `all=v`.
    pub debug_logging: bool,
    /// When true, passes `--load-scripts=no` to `mpv` so external user scripts (e.g. `mpv-mpris`)
    /// do not register a duplicate MPRIS player alongside Phaenna. Phaenna's own `--script=...`
    /// flags still load normally.
    pub suppress_external_mpv_scripts: bool,
    /// Graduated Wayland compatibility fallback tier for compositors (e.g. Hyprland + `mpv 0.42`
    /// + Vulkan) where pre-playback window mapping or `wp_color_management_v1` triggers surface loss.
    pub wayland_compat_tier: WaylandCompatTier,
    /// Persistent user GPU API / Wayland safety preference from `Config`.
    pub gpu_backend: GpuBackendPreference,
    /// Explicitly pass `--target-colorspace-hint=no` (used proactively on Hyprland and on
    /// Wayland compatibility fallback tiers to avoid `wp_color_management_v1` crashes).
    pub disable_colorspace_hint: bool,
}

/// Graduated auto-recovery tiers for Wayland surface / color-management disconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum WaylandCompatTier {
    #[default]
    Standard,
    /// Switches to `--force-window=yes` + `--target-colorspace-hint=no` while preserving Vulkan + `gpu-next`.
    SafeColorSurface,
    /// Switches to `--force-window=yes` + `--target-colorspace-hint=no` + `--gpu-api=opengl`.
    OpenGlFallback,
}

impl WaylandCompatTier {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::SafeColorSurface => "SafeColorSurface",
            Self::OpenGlFallback => "OpenGlFallback",
        }
    }

    pub const fn next_fallback(self) -> Option<Self> {
        match self {
            Self::Standard => Some(Self::SafeColorSurface),
            Self::SafeColorSurface => Some(Self::OpenGlFallback),
            Self::OpenGlFallback => None,
        }
    }

    /// Compute the next automatic Wayland recovery tier respecting the user's explicit GPU backend.
    pub const fn next_fallback_for(self, pref: GpuBackendPreference) -> Option<Self> {
        match pref {
            GpuBackendPreference::SafeWayland => None,
            GpuBackendPreference::OpenGl | GpuBackendPreference::Vulkan => match self {
                Self::Standard => Some(Self::SafeColorSurface),
                Self::SafeColorSurface | Self::OpenGlFallback => None,
            },
            GpuBackendPreference::Auto => self.next_fallback(),
        }
    }
}

/// Returns true when the error text contains an unmistakable Wayland protocol disconnect error
/// (never a benign window-close teardown).
pub fn is_hard_wayland_protocol_error(stderr_text: &str) -> bool {
    stderr_text.contains("CM Surface already exists")
        || (stderr_text.contains("wp_color_management_surface")
            && stderr_text.contains("already exists"))
        || (stderr_text.contains("wl_display") && stderr_text.contains("protocol error"))
}

/// Detect whether the current Linux session is running under Hyprland.
pub fn is_hyprland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            return true;
        }
        std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .is_some_and(|d| d.to_ascii_lowercase().contains("hyprland"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Detect Wayland `wp_color_management_v1` duplicate-surface disconnects and early Vulkan
/// swapchain surface loss (`mpv 0.42` + Vulkan on Hyprland/Wayland compositors).
///
/// When `elapsed_ms` is `Some(ms)` and `< 12_000`, `VK_ERROR_SURFACE_LOST_KHR` is treated as a
/// startup compositor crash even if `mpv` prints `Exiting... (Quit)` or `Exiting... (End of file)`
/// when the Wayland surface is destroyed.
pub fn is_wayland_color_surface_crash_with_elapsed(
    stderr_text: &str,
    elapsed_ms: Option<u64>,
) -> bool {
    if is_hard_wayland_protocol_error(stderr_text) {
        return true;
    }

    if !stderr_text.contains("VK_ERROR_SURFACE_LOST_KHR") {
        return false;
    }

    // Early startup/init surface loss (< 12s): Hyprland surface teardown causes mpv's Wayland
    // backend to close the window and print `Exiting... (Quit)` / `(End of file)`.
    if elapsed_ms.is_some_and(|ms| ms < 12_000) {
        return true;
    }

    // Long-running playback or unknown duration: ignore benign Vulkan teardown during clean quit/EOF.
    !(stderr_text.contains("Exiting... (Quit)")
        || stderr_text.contains("Exiting... (End of file)"))
}

/// Convenience wrapper for crash classification when process lifetime is unavailable.
pub fn is_wayland_color_surface_crash(stderr_text: &str) -> bool {
    is_wayland_color_surface_crash_with_elapsed(stderr_text, None)
}

/// Detect whether `mpv-mpris` (`mpris.so` / `mpris.lua`) is installed in standard Linux `mpv`
/// script directories so Phaenna can avoid duplicate OS media player entries when its own MPRIS
/// service is enabled.
#[cfg(target_os = "linux")]
pub fn detect_mpv_mpris_script() -> bool {
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from("/etc/mpv/scripts"),
        PathBuf::from("/usr/lib/mpv"),
        PathBuf::from("/usr/local/lib/mpv"),
    ];
    if let Ok(mpv_home) = std::env::var("MPV_HOME") {
        let trimmed = mpv_home.trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed).join("scripts"));
        }
    }
    let xdg_config = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(xdg) = xdg_config {
        dirs.push(PathBuf::from(xdg).join("mpv").join("scripts"));
    } else if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            dirs.push(
                PathBuf::from(trimmed)
                    .join(".config")
                    .join("mpv")
                    .join("scripts"),
            );
        }
    }
    dirs.into_iter().any(|dir| {
        dir.join("mpris.so").exists() || dir.join("mpris.lua").exists()
    })
}

#[cfg(not(target_os = "linux"))]
pub fn detect_mpv_mpris_script() -> bool {
    false
}

/// Resolve a crisp UI sans-serif font with uniform full-height Latin digits (`0-9`) so
/// `libass` never picks an Arabic/RTL/CJK fallback font for ASCII numerals when `sans-serif`
/// has a non-Latin `<prefer>` rule in fontconfig.
pub fn resolve_hud_font_family() -> &'static str {
    static HUD_FONT: OnceLock<String> = OnceLock::new();
    HUD_FONT
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            {
                "Helvetica Neue".to_string()
            }
            #[cfg(target_os = "windows")]
            {
                "Segoe UI".to_string()
            }
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            {
                for candidate in [
                    "Noto Sans",
                    "Inter",
                    "Adwaita Sans",
                    "Liberation Sans",
                    "DejaVu Sans",
                    "Ubuntu",
                    "Cantarell",
                ] {
                    if let Ok(out) = std::process::Command::new("fc-match")
                        .args(["--format=%{family}", &format!("{candidate}:lang=und")])
                        .output()
                    {
                        if out.status.success() {
                            let matched = String::from_utf8_lossy(&out.stdout).trim().to_string();
                            if matched.eq_ignore_ascii_case(candidate) {
                                return candidate.to_string();
                            }
                        }
                    }
                }
                "Noto Sans".to_string()
            }
        })
        .as_str()
}

/// Resolve a crisp serif font (for Death Note, Baroque Requiem, and editorial watercolor plates).
pub fn resolve_serif_font_family() -> &'static str {
    static SERIF_FONT: OnceLock<String> = OnceLock::new();
    SERIF_FONT
        .get_or_init(|| {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                "Georgia".to_string()
            }
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            {
                for candidate in [
                    "Noto Serif",
                    "Liberation Serif",
                    "DejaVu Serif",
                    "Georgia",
                ] {
                    if let Ok(out) = std::process::Command::new("fc-match")
                        .args(["--format=%{family}", &format!("{candidate}:lang=und")])
                        .output()
                    {
                        if out.status.success() {
                            let matched = String::from_utf8_lossy(&out.stdout).trim().to_string();
                            if matched.eq_ignore_ascii_case(candidate) {
                                return candidate.to_string();
                            }
                        }
                    }
                }
                "Noto Serif".to_string()
            }
        })
        .as_str()
}

/// Resolve a crisp monospace font (for Serial Experiments Lain NAVI/Wired & Detective L telemetry).
pub fn resolve_mono_font_family() -> &'static str {
    static MONO_FONT: OnceLock<String> = OnceLock::new();
    MONO_FONT
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            {
                "Menlo".to_string()
            }
            #[cfg(target_os = "windows")]
            {
                "Consolas".to_string()
            }
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            {
                for candidate in [
                    "JetBrains Mono",
                    "Noto Sans Mono",
                    "Liberation Mono",
                    "DejaVu Sans Mono",
                ] {
                    if let Ok(out) = std::process::Command::new("fc-match")
                        .args(["--format=%{family}", &format!("{candidate}:lang=und")])
                        .output()
                    {
                        if out.status.success() {
                            let matched = String::from_utf8_lossy(&out.stdout).trim().to_string();
                            if matched.eq_ignore_ascii_case(candidate) {
                                return candidate.to_string();
                            }
                        }
                    }
                }
                "Noto Sans Mono".to_string()
            }
        })
        .as_str()
}

/// Concise preset labels shared between initial `--script-opts` and live IPC `SyncHudPresets`.
pub struct HudPresetLabels {
    pub pic_preset: String,
    pub audio_preset: String,
    pub shader_preset: String,
    pub perf_badge: String,
    pub mode_lbl: String,
    pub profile_lbl: String,
    pub scaler_lbl: String,
    pub deband_lbl: String,
    pub ui_mode: String,
    pub sub_lbl: String,
    pub decode_lbl: String,
}

#[allow(clippy::too_many_arguments)]
pub fn build_hud_preset_labels(
    picture_preset: PicturePreset,
    audio_eq_preset: AudioEqPreset,
    audio_loudnorm: bool,
    shader_mode: VideoShaderMode,
    performance_mode: PerformanceMode,
    content_profile: Option<ContentProfile>,
    eff_master: ManualMasteringConfig,
    is_sprout: bool,
    subtitles_enabled: bool,
    sub_lang: Option<&str>,
) -> HudPresetLabels {
    let eff_perf_mode = if is_sprout && performance_mode == PerformanceMode::Manual {
        PerformanceMode::Balanced
    } else {
        performance_mode
    };
    let ui_mode = if is_sprout { "sprout" } else { "savage" }.to_string();
    let sub_lbl = if !subtitles_enabled {
        "Off".to_string()
    } else {
        let code = sub_lang.unwrap_or("en").trim();
        if code.is_empty() {
            "On".to_string()
        } else {
            crate::api::subtitles::subtitle_language_name(code).to_string()
        }
    };
    let pic_preset = if is_sprout {
        "Standard".to_string()
    } else {
        picture_preset.label().to_string()
    };
    let audio_preset = if audio_loudnorm {
        format!("{} · Night Audio", audio_eq_preset.label())
    } else {
        audio_eq_preset.label().to_string()
    };
    let shader_preset = if eff_perf_mode == PerformanceMode::Swift {
        "Swift (Off)".to_string()
    } else if is_sprout {
        if eff_perf_mode == PerformanceMode::Efficient
            || shader_mode == VideoShaderMode::Off
            || eff_master.glsl_stage == GlslStageMode::Off
        {
            "Battery Saver (Off)".to_string()
        } else if eff_perf_mode == PerformanceMode::Quality {
            "Sharp 4K Enhancement".to_string()
        } else {
            "Balanced Enhancement".to_string()
        }
    } else if shader_mode == VideoShaderMode::Off
        || eff_master.glsl_stage == GlslStageMode::Off
    {
        "Off (Original)".to_string()
    } else {
        match shader_mode {
            VideoShaderMode::Reference4K => "Reference 4K",
            VideoShaderMode::NeuralCinema => "Neural 4K",
            VideoShaderMode::Anime4K => "Anime Sharp",
            VideoShaderMode::Balanced => "Balanced Clean",
            VideoShaderMode::Off => "Off (Original)",
        }
        .to_string()
    };
    let mode_lbl = match eff_perf_mode {
        PerformanceMode::Swift => "Swift",
        PerformanceMode::Efficient => "Eco",
        PerformanceMode::Balanced => "Balanced",
        PerformanceMode::Quality => "Quality",
        PerformanceMode::Manual => "Custom",
    }
    .to_string();
    let profile_lbl = if is_sprout {
        String::new()
    } else {
        content_profile
            .map(|p| p.label().to_string())
            .unwrap_or_default()
    };
    let scaler_lbl = match eff_master.gpu_scaler {
        GpuScalerMode::Spline36 => "Spline36",
        GpuScalerMode::EwaLanczos => "EWA Lanczos",
        GpuScalerMode::EwaLanczosSharp => "EWA Sharp",
    }
    .to_string();
    let deband_lbl = match eff_master.deband {
        DebandTier::Off => "OFF",
        DebandTier::OnePassCool => "1-Pass",
        DebandTier::ThreePassStudio => "Studio",
    }
    .to_string();
    let decode_lbl = eff_master.hwdec.label().to_string();
    HudPresetLabels {
        pic_preset,
        audio_preset,
        shader_preset,
        perf_badge: eff_perf_mode.short_badge().to_string(),
        mode_lbl,
        profile_lbl,
        scaler_lbl,
        deband_lbl,
        ui_mode,
        sub_lbl,
        decode_lbl,
    }
}

const LOUDNORM_NODE: &str = "dynaudnorm=f=50:g=7:p=0.9";
pub const LOUDNORM_FILTER: &str = "lavfi=[dynaudnorm=f=50:g=7:p=0.9]";

/// Compose one non-destructive FFmpeg/mpv `af` filter chain combining Preamp, Highpass,
/// 10-band parametric EQ, Night Loudnorm (`dynaudnorm`), and Spatial/Channel DSP.
pub fn build_mpv_audio_filter_chain(
    bands_db: [i8; 10],
    preamp_db: i8,
    eq_bypass: bool,
    channel_mode: AudioChannelMode,
    voice_highpass: bool,
    loudnorm: bool,
) -> Option<String> {
    let mut nodes: Vec<String> = Vec::new();
    let preamp = preamp_db.clamp(-6, 6);
    if !eq_bypass && preamp != 0 {
        nodes.push(format!("volume={preamp}dB"));
    }
    if voice_highpass {
        nodes.push("highpass=f=80".to_string());
    }
    if !eq_bypass {
        for (freq, gain) in EQ_BAND_FREQS_HZ.into_iter().zip(bands_db) {
            let g = gain.clamp(-12, 12);
            if g != 0 {
                nodes.push(format!("equalizer=f={freq}:t=q:w=1.4:g={g}"));
            }
        }
    }
    if loudnorm {
        nodes.push(LOUDNORM_NODE.to_string());
    }
    match channel_mode {
        AudioChannelMode::Stereo => {}
        AudioChannelMode::Mono => nodes.push("pan=mono|c0=0.5*c0+0.5*c1".to_string()),
        AudioChannelMode::Crossfeed => nodes.push("crossfeed=strength=0.45:range=0.5".to_string()),
        AudioChannelMode::WideStage => nodes.push("extrastereo=m=1.45".to_string()),
    }
    if nodes.is_empty() {
        None
    } else {
        Some(format!("lavfi=[{}]", nodes.join(",")))
    }
}

/// Compute effective Music preamp gain (dB) after automatic peak-boost compensation.
pub fn effective_music_preamp_db(cfg: &crate::config::MusicSettingsConfig) -> i8 {
    if cfg.eq_bypass {
        return cfg.preamp_db.clamp(-12, 6);
    }
    let bands = cfg.active_eq_bands();
    let max_boost = bands.iter().copied().filter(|&b| b > 0).max().unwrap_or(0);
    (cfg.preamp_db as i32 - max_boost as i32).clamp(-18, 6) as i8
}

/// Build an audiophile 64-bit float (`dblp`) FFmpeg `af` chain for YouTube Music playback:
/// compensates peak EQ boosts accurately without dulling clean Flat tracks, optionally runs
/// DynamicSoft leveling / spatial crossfeed, and finishes with an ultra-transparent high-ceiling
/// lookahead true-peak limiter (`limit=0.985`, `asc=true`, `latency=true`).
pub fn build_music_audio_filter_chain(cfg: &crate::config::MusicSettingsConfig) -> Option<String> {
    build_music_or_karaoke_filter_chain(cfg, None, false, false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KaraokeVocalMode {
    #[default]
    Original,
    ReducedGuide,
    InstrumentalCut,
}

impl KaraokeVocalMode {
    pub fn next(self) -> Self {
        match self {
            Self::Original => Self::ReducedGuide,
            Self::ReducedGuide => Self::InstrumentalCut,
            Self::InstrumentalCut => Self::Original,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::ReducedGuide => "Half Guide",
            Self::InstrumentalCut => "Vocal Cut",
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Original => 0,
            Self::ReducedGuide => 1,
            Self::InstrumentalCut => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ReducedGuide,
            2 => Self::InstrumentalCut,
            _ => Self::Original,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KaraokeAudioDsp {
    pub vocal_mode: KaraokeVocalMode,
    pub pitch_semitones: i8,
    pub speed_pct: u16,
}

impl Default for KaraokeAudioDsp {
    fn default() -> Self {
        Self {
            vocal_mode: KaraokeVocalMode::Original,
            pitch_semitones: 0,
            speed_pct: 100,
        }
    }
}

static FFMPEG_KARAOKE_FILTER_CAPS: OnceLock<(bool, bool)> = OnceLock::new();

pub fn detect_ffmpeg_karaoke_filters() -> (bool, bool) {
    *FFMPEG_KARAOKE_FILTER_CAPS.get_or_init(|| {
        let Some(ffmpeg_bin) = find_binary("ffmpeg") else {
            return (false, false);
        };
        let Ok(out) = std::process::Command::new(ffmpeg_bin)
            .args(["-hide_banner", "-filters"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            return (false, false);
        };
        let txt = String::from_utf8_lossy(&out.stdout);
        (txt.contains(" rubberband "), txt.contains(" stereotools "))
    })
}

/// Build an isolated Karaoke FFmpeg `lavfi` chain on top of the active Music EQ profile:
/// supports center-channel vocal attenuation (`stereotools`) and formant-preserving key/tempo shifts (`rubberband`).
pub fn build_karaoke_audio_filter_chain(
    cfg: &crate::config::MusicSettingsConfig,
    dsp: &KaraokeAudioDsp,
) -> Option<String> {
    let (has_rb, has_st) = detect_ffmpeg_karaoke_filters();
    build_music_or_karaoke_filter_chain(cfg, Some(dsp), has_rb, has_st)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn build_karaoke_audio_filter_chain_with_caps(
    cfg: &crate::config::MusicSettingsConfig,
    dsp: &KaraokeAudioDsp,
    has_rubberband: bool,
    has_stereotools: bool,
) -> Option<String> {
    build_music_or_karaoke_filter_chain(cfg, Some(dsp), has_rubberband, has_stereotools)
}

fn build_music_or_karaoke_filter_chain(
    cfg: &crate::config::MusicSettingsConfig,
    karaoke: Option<&KaraokeAudioDsp>,
    has_rubberband: bool,
    has_stereotools: bool,
) -> Option<String> {
    let mut nodes: Vec<String> = Vec::new();
    let bands = if cfg.eq_bypass {
        [0; 10]
    } else {
        cfg.active_eq_bands()
    };
    let max_boost = bands.iter().copied().filter(|&b| b > 0).max().unwrap_or(0);
    let safe_preamp = (cfg.preamp_db as i32 - max_boost as i32).clamp(-18, 6);

    let want_vocal = karaoke.is_some_and(|k| k.vocal_mode != KaraokeVocalMode::Original && has_stereotools);
    let want_pitch = karaoke.is_some_and(|k| k.pitch_semitones != 0 && has_rubberband);
    let want_tempo = karaoke.is_some_and(|k| k.speed_pct != 100);

    let has_dsp = safe_preamp != 0
        || bands.iter().any(|&g| g != 0)
        || cfg.normalization == crate::config::MusicNormMode::DynamicSoft
        || cfg.channel_mode != AudioChannelMode::Stereo
        || cfg.anti_clip_limiter
        || want_vocal
        || want_pitch
        || want_tempo;
    if !has_dsp {
        return None;
    }

    // Keep all DSP arithmetic in 64-bit double float to prevent integer quantization haze.
    nodes.push("aformat=sample_fmts=dblp".to_string());

    if let Some(k) = karaoke {
        if has_stereotools {
            match k.vocal_mode {
                KaraokeVocalMode::Original => {}
                KaraokeVocalMode::ReducedGuide => {
                    nodes.push("stereotools=mlev=0.35:slev=1.15".to_string());
                }
                KaraokeVocalMode::InstrumentalCut => {
                    nodes.push("stereotools=mlev=0.06:slev=1.35".to_string());
                }
            }
        }
        let pitch_st = k.pitch_semitones.clamp(-12, 12);
        let tempo = (k.speed_pct.clamp(50, 150) as f64) / 100.0;
        if (pitch_st != 0 || k.speed_pct != 100) && has_rubberband {
            let pitch_factor = 2.0_f64.powf(pitch_st as f64 / 12.0);
            nodes.push(format!(
                "rubberband=pitch={pitch_factor:.6}:tempo={tempo:.4}:formant=preserved"
            ));
        } else if k.speed_pct != 100 {
            nodes.push(format!("atempo={tempo:.4}"));
        }
    }

    if safe_preamp != 0 {
        nodes.push(format!("volume={safe_preamp}dB"));
    }
    for (freq, gain) in EQ_BAND_FREQS_HZ.into_iter().zip(bands) {
        let g = gain.clamp(-12, 12);
        if g != 0 {
            nodes.push(format!("equalizer=f={freq}:t=q:w=1.4:g={g}"));
        }
    }
    if cfg.normalization == crate::config::MusicNormMode::DynamicSoft {
        nodes.push("dynaudnorm=f=200:g=21:p=0.92:m=8".to_string());
    }
    match cfg.channel_mode {
        AudioChannelMode::Stereo => {}
        AudioChannelMode::Mono => nodes.push("pan=mono|c0=0.5*c0+0.5*c1".to_string()),
        AudioChannelMode::Crossfeed => nodes.push("crossfeed=strength=0.45:range=0.5".to_string()),
        AudioChannelMode::WideStage => nodes.push("extrastereo=m=1.35".to_string()),
    }
    if cfg.anti_clip_limiter {
        // High-ceiling (-0.13 dBFS) latency-compensated lookahead true-peak limiter with ASC:
        // leaves crisp transients untouched while blocking inter-sample >0 dBFS clipping crackle.
        nodes.push(
            "alimiter=limit=0.985:attack=0.5:release=40:asc=true:asc_level=0.7:latency=true:level=false"
                .to_string(),
        );
    }
    Some(format!("lavfi=[{}]", nodes.join(",")))
}

const YOUTUBE_INPUT_CONF: &str = r#"# Phaenna YouTube-Parity Player Keybindings (works windowed & fullscreen)
k cycle pause
SPACE cycle pause
j seek -10
l seek 10
LEFT seek -5
RIGHT seek 5
- add volume -5
= add volume 5
+ add volume 5
m cycle mute
f script-binding phaenna-toggle-fullscreen
F script-binding phaenna-toggle-fullscreen
ESC set fullscreen no
c cycle sub-visibility
< add speed -0.25
> add speed 0.25
. frame-step
, frame-back-step
[ add chapter -1
] add chapter 1
0 seek 0 absolute-percent
1 seek 10 absolute-percent
2 seek 20 absolute-percent
3 seek 30 absolute-percent
4 seek 40 absolute-percent
5 seek 50 absolute-percent
6 seek 60 absolute-percent
7 seek 70 absolute-percent
8 seek 80 absolute-percent
9 seek 90 absolute-percent
HOME seek 0 absolute
END seek 99 absolute-percent
d cycle aid
p script-binding phaenna-toggle-pip
P script-binding phaenna-cycle-pip-corner
i script-binding phaenna-toggle-hud
I script-binding phaenna-pin-hud
g script-binding phaenna-cycle-governor
C script-binding phaenna-toggle-chat
Alt+c script-binding phaenna-cycle-chat-style
Alt+r script-binding phaenna-refresh-comments
Alt+p script-binding phaenna-toggle-chat-replay
Alt+l script-binding phaenna-toggle-chat-side
Alt+s script-binding phaenna-toggle-chat-sort
Alt+t script-binding phaenna-translate-chat-comment
UP script-binding phaenna-chat-scroll-up
DOWN script-binding phaenna-chat-scroll-down
WHEEL_UP script-binding phaenna-chat-scroll-up
WHEEL_DOWN script-binding phaenna-chat-scroll-down
PGUP script-binding phaenna-chat-scroll-up
PGDWN script-binding phaenna-chat-scroll-down
Alt+UP script-binding phaenna-chat-scroll-up
Alt+DOWN script-binding phaenna-chat-scroll-down
MBTN_LEFT script-binding phaenna-chat-left-click
MBTN_LEFT_DBL script-binding phaenna-chat-left-dbl
; script-binding phaenna-chat-compose
\ script-binding phaenna-chat-compose
' script-binding phaenna-chat-toggle-replies
F1 script-binding stats/display-stats-toggle
L script-binding phaenna-snap-live-edge

# Arabic layout equivalents (Standard & macOS Arabic so player shortcuts work without switching layout)
ب script-binding phaenna-toggle-fullscreen
ن cycle pause
ت seek -10
م seek 10
ة cycle mute
ؤ cycle sub-visibility
ذ cycle sub-visibility
ي cycle aid
ح script-binding phaenna-toggle-pip
ه script-binding phaenna-toggle-hud
ل script-binding phaenna-cycle-governor
ض quit
٠ seek 0 absolute-percent
١ seek 10 absolute-percent
٢ seek 20 absolute-percent
٣ seek 30 absolute-percent
٤ seek 40 absolute-percent
٥ seek 50 absolute-percent
٦ seek 60 absolute-percent
٧ seek 70 absolute-percent
٨ seek 80 absolute-percent
٩ seek 90 absolute-percent
"#;

const PHAENNA_LIVE_LUA: &str = r#"-- Phaenna Live Edge Controller: automatic drift catch-up (with DVR rewind guard) & Shift+L snap
local catchup_on = (mp.get_opt("phaenna_live_catchup") or "1") == "1"
local trigger_lag = tonumber(mp.get_opt("phaenna_live_trigger") or "12.0") or 12.0
local target_lag = tonumber(mp.get_opt("phaenna_live_target") or "4.5") or 4.5
local catchup_spd = tonumber(mp.get_opt("phaenna_live_speed") or "1.04") or 1.04
local catching_up = false

local function max_seekable_end()
    local st = mp.get_property_native("demuxer-cache-state")
    if not st or not st["seekable-ranges"] then return nil end
    local best = nil
    for _, r in ipairs(st["seekable-ranges"]) do
        if r["end"] and (best == nil or r["end"] > best) then
            best = r["end"]
        end
    end
    return best
end

local function jump_to_live_edge()
    local max_end = max_seekable_end()
    if max_end then
        local dest = math.max(0.0, max_end - target_lag)
        mp.commandv("seek", dest, "absolute")
        mp.set_property_number("speed", 1.0)
        catching_up = false
        mp.osd_message(string.format("LIVE EDGE (-%.1fs)", target_lag), 2.0)
    else
        mp.osd_message("LIVE EDGE (buffering manifest...)", 1.5)
    end
end

mp.add_forced_key_binding("L", "phaenna-snap-live-edge", jump_to_live_edge)

mp.add_periodic_timer(1.5, function()
    if not catchup_on then return end
    if mp.get_property_bool("pause", false) then return end
    local pos = mp.get_property_number("time-pos", nil)
    local max_end = max_seekable_end()
    if not pos or not max_end then return end
    local lag = max_end - pos
    -- Respect intentional DVR rewinding (>30s behind): never rush user back against their will.
    if lag > 30.0 then
        if catching_up then
            mp.set_property_number("speed", 1.0)
            catching_up = false
        end
        return
    end
    if lag >= trigger_lag then
        if not catching_up then
            catching_up = true
            mp.set_property_number("speed", catchup_spd)
        end
    elseif catching_up and lag <= target_lag then
        catching_up = false
        mp.set_property_number("speed", 1.0)
    end
end)
"#;

const PHAENNA_LOADER_LUA: &str = r##"-- Phaenna Unified Player Overlay Engine:
--   1. Fine-Art Gallery Plate Loading Card & Living-Atmosphere Buffering Overlay
--   2. Floating Borderless Picture-in-Picture Controller ([p] toggle, [P] cycle corner/size)
--   3. Multi-Color Curated Bento Info HUD ([i] 6s toggle, [I] 1Hz pin, [F1] raw stats)
local ov = mp.create_osd_overlay("ass-events")
ov.res_x = 1280
ov.res_y = 720

local hud_ov = mp.create_osd_overlay("ass-events")
hud_ov.res_x = 1280
hud_ov.res_y = 720

local title = mp.get_opt("phaenna_title") or "Preparing Stream"
local channel = mp.get_opt("phaenna_channel") or ""
local qual = mp.get_opt("phaenna_quality") or "HD"
local meta = mp.get_opt("phaenna_meta") or "PHAENNA STUDIO"
local card_dir = mp.get_opt("phaenna_card_dir") or ""
local card_count = math.max(1, tonumber(mp.get_opt("phaenna_card_count") or "19") or 19)
local card_idx = (tonumber(mp.get_opt("phaenna_card_idx") or "0") or 0) % card_count
local pip_active = (mp.get_opt("phaenna_auto_pip") or "0") == "1"

local function esc_ass(s)
    if not s then return "" end
    return tostring(s):gsub("[{}]", ""):gsub("[\r\n]+", " ")
end

local hud_font = esc_ass(mp.get_opt("phaenna_hud_font") or "Noto Sans")
local hud_fn = "\\fn" .. hud_font

title = esc_ass(title)
channel = esc_ass(channel)
qual = esc_ass(qual)
meta = esc_ass(meta)

-- =============================================================================
-- 1. 19-Screen Bespoke Anime Exhibition Loader & Buffering Engine
--    Every plate has its own full-screen spatial composition, variable BGRA
--    dimensions & frame silhouette, anime-authentic font family (Sans/Serif/Mono),
--    bespoke background lore geometry, custom progress bar, and animated motifs.
--    Keybind legend intentionally omitted for pure uninterrupted cinema craft.
--    All state & dispatchers live inside `L` to stay well below Lua's 200-local cap.
-- =============================================================================
local L = {
    overlay_id = 61,
    phase = 0.0,
    anim_t = 0.0,
    cache_pct = nil,
    cache_speed = 0,
    cache_dur = 0,
    is_loading = true,
    is_initial_boot = true,
    timer = nil,
    overlay_shown = false,
    shown_card = -1,
    shown_x = -1,
    shown_y = -1,
    shown_w = -1,
    shown_h = -1,
    fonts = {
        sans  = "\\fn" .. esc_ass(mp.get_opt("phaenna_hud_font") or "Noto Sans"),
        serif = "\\fn" .. esc_ass(mp.get_opt("phaenna_serif_font") or "Noto Serif"),
        mono  = "\\fn" .. esc_ass(mp.get_opt("phaenna_mono_font") or "JetBrains Mono"),
    },
    themes = {
        -- 1 (idx 0): Juuzou Suzuya (Black Hair Sumi Ink) · Tokyo Ghoul:re
        {
            tag = "XIII // SUMI STITCH", kicker = "TOKYO GHOUL :RE",
            boot_hdr = "NOW LOADING...", buf_hdr = "STITCHING STREAM...",
            col = "&H481DE1&", col2 = "&HF4F0EE&", bg = "&H0C0A0D&", sub = "&H92829A&",
            font = "sans", layout = "left_art", bg_style = "slash_xiii", bar_style = "stitch_thread", mote_style = "crimson_x",
            pw = 480, ph = 540, ax = 64, ay = 90,
        },
        -- 2 (idx 1): Illumi Zoldyck (Falling Upside-Down) · Hunter x Hunter
        {
            tag = "ZOLDYCK // TEAL ABYSS", kicker = "HUNTER X HUNTER",
            boot_hdr = "DESCENDING...", buf_hdr = "BUFFERING STREAM...",
            col = "&HBFD42D&", col2 = "&HF1FBCC&", bg = "&H100E08&", sub = "&H8CA6A2&",
            font = "sans", layout = "right_art", bg_style = "vertical_abyss", bar_style = "jade_current", mote_style = "falling_abyss",
            pw = 480, ph = 560, ax = 736, ay = 80,
        },
        -- 3 (idx 2): Juuzou Suzuya (Painterly Impasto) · Tokyo Ghoul:re
        {
            tag = "CRIMSON IMPASTO", kicker = "ISHIDA PALETTE  ·  III",
            boot_hdr = "NOW LOADING...", buf_hdr = "BUFFERING STREAM...",
            col = "&H8571FB&", col2 = "&HE1D5CB&", bg = "&H0E0B10&", sub = "&H9E8A98&",
            font = "serif", layout = "right_art", bg_style = "watercolor_cloud", bar_style = "brush_wash", mote_style = "petal_drift",
            pw = 500, ph = 560, ax = 720, ay = 80,
        },
        -- 4 (idx 3): Illumi Zoldyck (Black Turtleneck Ink) · Hunter x Hunter
        {
            tag = "PORCELAIN INK", kicker = "EDITION IV  ·  MONOCHROME",
            boot_hdr = "NOW LOADING...", buf_hdr = "BUFFERING STREAM...",
            col = "&HE1D5CB&", col2 = "&HB8A394&", bg = "&H0F0C0B&", sub = "&H8C8A88&",
            font = "serif", layout = "left_art", bg_style = "swiss_monograph", bar_style = "swiss_rule", mote_style = "still_veil",
            pw = 470, ph = 550, ax = 72, ay = 85,
        },
        -- 5 (idx 4): Ken Kaneki (Monochrome Hatching) · Tokyo Ghoul
        {
            tag = "1000 - 7 // INK SPLATTER", kicker = "TOKYO GHOUL ARCHIVE",
            boot_hdr = "NOW LOADING...", buf_hdr = "RECOVERING STREAM...",
            col = "&HF2F0F0&", col2 = "&H481DE1&", bg = "&H0C0A0A&", sub = "&H8E8C8E&",
            font = "sans", layout = "left_art", bg_style = "manga_1000_7", bar_style = "manga_ink", mote_style = "ash_higanbana",
            pw = 490, ph = 530, ax = 62, ay = 95,
        },
        -- 6 (idx 5): Nagi Seishiro (Glowing Eyes) · Blue Lock
        {
            tag = "EGOIST // PHOSPHOR GAZE", kicker = "BLUE LOCK  ·  FLOW STATE",
            boot_hdr = "AWAKENING STREAM...", buf_hdr = "SYNCING FLOW...",
            col = "&HFAA560&", col2 = "&HFFF9F0&", bg = "&H120B08&", sub = "&H948C82&",
            font = "sans", layout = "left_art", bg_style = "bluelock_grid", bar_style = "ego_blocks", mote_style = "ego_sparks",
            pw = 490, ph = 510, ax = 62, ay = 105,
        },
        -- 7 (idx 6): Feitan Portor (Straitjacket Corridor) · Hunter x Hunter
        {
            tag = "REEL 07 // SEPIA CORRIDOR", kicker = "PHANTOM TROUPE  ·  NO. 02",
            boot_hdr = "LOADING REEL...", buf_hdr = "BUFFERING REEL...",
            col = "&H8FC2D6&", col2 = "&H608B9E&", bg = "&H090D0F&", sub = "&H8A98A0&",
            font = "mono", layout = "left_art", bg_style = "corridor_shafts", bar_style = "film_sprockets", mote_style = "corridor_dust",
            pw = 610, ph = 430, ax = 48, ay = 145,
        },
        -- 8 (idx 7): Hisoka Morow (Moonlit Tower) · Hunter x Hunter
        {
            tag = "ARCANA IV // THE MAGICIAN", kicker = "MOONLIT TOWER  ·  NO. 04",
            boot_hdr = "DEALING STREAM...", buf_hdr = "BUFFERING STREAM...",
            col = "&HFAA560&", col2 = "&HF979E8&", bg = "&H150C08&", sub = "&H9E9088&",
            font = "serif", layout = "right_art", bg_style = "arcana_diamond", bar_style = "bungee_ribbon", mote_style = "arcana_diamonds",
            pw = 600, ph = 400, ax = 632, ay = 160,
        },
        -- 9 (idx 8): Illumi Zoldyck (Silver Needles) · Hunter x Hunter
        {
            tag = "MANIPULATION // NEEDLE ARRAY", kicker = "NEN SPECIMEN  ·  IX",
            boot_hdr = "CALIBRATING...", buf_hdr = "BUFFERING STREAM...",
            col = "&HFCB4A5&", col2 = "&HF0E8E2&", bg = "&H110B0A&", sub = "&H988E8C&",
            font = "mono", layout = "left_art", bg_style = "needle_web", bar_style = "needle_rail", mote_style = "needle_pings",
            pw = 480, ph = 550, ax = 66, ay = 85,
        },
        -- 10 (idx 9): Chrollo Lucilfer (Obsidian Throne) · Hunter x Hunter
        {
            tag = "GILDED REQUIEM", kicker = "BANDIT'S SECRET  ·  YORKNEW",
            boot_hdr = "PREPARING REQUIEM...", buf_hdr = "BUFFERING REQUIEM...",
            col = "&H0B9EF5&", col2 = "&H9EE0FD&", bg = "&H070C10&", sub = "&H8698A8&",
            font = "serif", layout = "center_top", bg_style = "cathedral_requiem", bar_style = "gilded_filigree", mote_style = "cathedral_embers",
            pw = 660, ph = 390, ax = 310, ay = 42,
        },
        -- 11 (idx 10): Feitan Portor (Crimson Grimoire) · Hunter x Hunter
        {
            tag = "PAIN PACKER // RISING SUN", kicker = "CRIMSON GRIMOIRE  ·  XI",
            boot_hdr = "IGNITING STREAM...", buf_hdr = "BUFFERING STREAM...",
            col = "&H4444EF&", col2 = "&H0B9EF5&", bg = "&H090911&", sub = "&H8E8298&",
            font = "serif", layout = "right_art", bg_style = "rising_sun", bar_style = "ember_furnace", mote_style = "furnace_embers",
            pw = 480, ph = 550, ax = 736, ay = 85,
        },
        -- 12 (idx 11): Feitan Portor (Noir Charcoal Sketch) · Hunter x Hunter
        {
            tag = "METEOR CITY // PHANTOM NOIR", kicker = "SPIDER NO. 02  ·  XII",
            boot_hdr = "NOW LOADING...", buf_hdr = "BUFFERING STREAM...",
            col = "&HB8A394&", col2 = "&HF9F5F1&", bg = "&H0F0D0C&", sub = "&H928E8C&",
            font = "sans", layout = "left_art", bg_style = "alley_slats", bar_style = "charcoal_slash", mote_style = "slanted_ash",
            pw = 480, ph = 540, ax = 64, ay = 90,
        },
        -- 13 (idx 12): Juuzou Suzuya (Young Jump Watercolor) · Tokyo Ghoul:re
        {
            tag = "SCARLET WASH", kicker = "EXHIBITION PLATE  ·  XIII",
            boot_hdr = "NOW LOADING...", buf_hdr = "BUFFERING STREAM...",
            col = "&H5E3FF4&", col2 = "&HC9A9B8&", bg = "&H0D0A10&", sub = "&H9C889A&",
            font = "serif", layout = "left_art", bg_style = "watercolor_cloud", bar_style = "brush_wash", mote_style = "petal_drift",
            pw = 500, ph = 560, ax = 62, ay = 80,
        },
        -- 14 (idx 13): Ken Kaneki / Haise (Obsidian Threads) · Tokyo Ghoul
        {
            tag = "OBSIDIAN THREADS", kicker = "VOID STUDY  ·  XIV",
            boot_hdr = "NOW LOADING...", buf_hdr = "BUFFERING STREAM...",
            col = "&HFCFAF8&", col2 = "&HB8A394&", bg = "&H070505&", sub = "&H8E8C8C&",
            font = "sans", layout = "center_top", bg_style = "void_threads", bar_style = "spider_thread", mote_style = "thread_shimmer",
            pw = 680, ph = 400, ax = 300, ay = 38,
        },
        -- 15 (idx 14): Misa Amane & Rem (Gothic Arch & Scythe) · Death Note
        {
            tag = "SECOND KIRA // SHINIGAMI", kicker = "DEATH NOTE  ·  RULE IV",
            boot_hdr = "NOW LOADING...", buf_hdr = "BUFFERING STREAM...",
            col = "&H83B4D4&", col2 = "&H3C12BE&", bg = "&H0B090A&", sub = "&H8E9AA6&",
            font = "serif", layout = "left_art", bg_style = "gothic_cathedral", bar_style = "gothic_quill", mote_style = "candle_ash",
            pw = 490, ph = 580, ax = 66, ay = 70,
        },
        -- 16 (idx 15): L Lawliet (Indigo Watercolor Detective) · Death Note
        {
            tag = "CASE FILE // KIRA INVESTIGATION", kicker = "DETECTIVE L  ·  XVI",
            boot_hdr = "ANALYZING STREAM...", buf_hdr = "RECALCULATING...",
            col = "&HB8967C&", col2 = "&HFCFAF8&", bg = "&H0F0A08&", sub = "&H9C8C7E&",
            font = "serif", layout = "right_art", bg_style = "l_monitor", bar_style = "l_probability", mote_style = "l_mist",
            pw = 480, ph = 560, ax = 736, ay = 80,
        },
        -- 17 (idx 16): Lain Iwakura (Fisheye Wired Rig) · Serial Experiments Lain
        {
            tag = "LAYER 01 // WEIRD", kicker = "PRESENT DAY  ·  PRESENT TIME",
            boot_hdr = "CONNECTING TO THE WIRED...", buf_hdr = "SYNCING WIRED LAYER...",
            col = "&H60A8E8&", col2 = "&HCCE6F5&", bg = "&H070A0D&", sub = "&H8298B0&",
            font = "mono", layout = "left_art", bg_style = "navi_powerlines", bar_style = "navi_blocks", mote_style = "crt_scanbeam",
            pw = 580, ph = 450, ax = 50, ay = 135,
        },
        -- 18 (idx 17): Lain Iwakura (Ethereal Pastel Gouache) · Serial Experiments Lain
        {
            tag = "CLOSE THE WORLD", kicker = "OPEN THE NEXT  ·  XVIII",
            boot_hdr = "NOW LOADING...", buf_hdr = "DRIFTING STREAM...",
            col = "&H98A9C9&", col2 = "&HD8E4ED&", bg = "&H0E1012&", sub = "&H969CA4&",
            font = "serif", layout = "right_art", bg_style = "lain_dream", bar_style = "sunlight_filament", mote_style = "sunlit_dust",
            pw = 480, ph = 560, ax = 736, ay = 80,
        },
        -- 19 (idx 18): Lain Iwakura (Cyber CRT Chromatic Shadow) · Serial Experiments Lain
        {
            tag = "PROTOCOL 07 // LAYER: WIRED", kicker = "WIRED GHOST  ·  XIX",
            boot_hdr = "LINKING WIRED...", buf_hdr = "RESYNCING SIGNAL...",
            col = "&HEED322&", col2 = "&H5E3FF4&", bg = "&H100706&", sub = "&H9C927E&",
            font = "mono", layout = "left_art", bg_style = "wired_protocol", bar_style = "wired_signal", mote_style = "vhs_glitch",
            pw = 500, ph = 500, ax = 62, ay = 110, chromatic = true,
        },
    },
    motes = {
        { x = 76,   y = 610, spd = 16, sway = 9,  sz = 2.4, ph = 0.2 },
        { x = 158,  y = 145, spd = 12, sway = 7,  sz = 2.0, ph = 1.7 },
        { x = 320,  y = 540, spd = 15, sway = 8,  sz = 2.1, ph = 2.4 },
        { x = 516,  y = 480, spd = 18, sway = 11, sz = 2.6, ph = 2.9 },
        { x = 588,  y = 210, spd = 13, sway = 8,  sz = 1.9, ph = 4.1 },
        { x = 714,  y = 120, spd = 14, sway = 10, sz = 2.2, ph = 0.9 },
        { x = 860,  y = 620, spd = 17, sway = 12, sz = 2.5, ph = 3.4 },
        { x = 1015, y = 160, spd = 11, sway = 8,  sz = 2.1, ph = 5.0 },
        { x = 1138, y = 310, spd = 19, sway = 10, sz = 2.7, ph = 2.2 },
        { x = 1208, y = 520, spd = 15, sway = 9,  sz = 2.3, ph = 4.6 },
    },
}

function L.utf8_char_offsets(str)
    local offs = {}
    local i = 1
    local n = #str
    while i <= n do
        local b = string.byte(str, i)
        if b < 0x80 or b >= 0xC0 then
            offs[#offs + 1] = i
        end
        i = i + 1
    end
    return offs
end

function L.utf8_truncate(str, max_chars)
    local offs = L.utf8_char_offsets(str)
    if #offs <= max_chars then return str end
    local keep = math.max(1, max_chars - 3)
    local end_byte = (offs[keep + 1] or (#str + 1)) - 1
    return string.sub(str, 1, end_byte) .. "..."
end

function L.utf8_wrap_two_lines(str, max_chars)
    local offs = L.utf8_char_offsets(str)
    if #offs <= max_chars then return str, "" end
    local cut_c = max_chars
    local min_c = math.max(10, max_chars - 12)
    for c = max_chars, min_c, -1 do
        if string.byte(str, offs[c]) == 32 then
            cut_c = c
            break
        end
    end
    local cut_byte = (offs[cut_c + 1] or (#str + 1)) - 1
    local l1 = string.sub(str, 1, cut_byte):gsub("%s+$", "")
    local l2 = string.sub(str, cut_byte + 1):gsub("^%s+", "")
    l2 = L.utf8_truncate(l2, max_chars)
    return l1, l2
end

function L.fmt_speed(bps)
    if not bps or bps <= 0 then return "" end
    if bps >= 1048576 then
        return string.format("%.1f MB/s", bps / 1048576.0)
    elseif bps >= 1024 then
        return string.format("%d KB/s", math.floor(bps / 1024.0))
    end
    return string.format("%d B/s", math.floor(bps))
end

function L.file_exists(p)
    if not p or p == "" then return false end
    local f = io.open(p, "rb")
    if f then f:close(); return true end
    return false
end

function L.portrait_path_for(idx)
    if card_dir == "" then return nil end
    local p = string.format("%s/plate_%d.bgra", card_dir, idx % card_count)
    if L.file_exists(p) then return p end
    return nil
end

function L.advance_unique_card()
    -- Step by 3 (coprime to 19) so mid-stream stalls rotate across distinct worlds.
    local stride = (card_count > 3 and (card_count % 3 ~= 0)) and 3 or 1
    for step = 1, card_count do
        local candidate = (card_idx + step * stride) % card_count
        if L.portrait_path_for(candidate) then
            card_idx = candidate
            return
        end
    end
    card_idx = (card_idx + 1) % card_count
end

function L.clear_bitmap_overlay()
    if L.overlay_shown then
        mp.command_native({ name = "overlay-remove", id = L.overlay_id })
        L.overlay_shown = false
        L.shown_card = -1
        L.shown_x = -1
        L.shown_y = -1
        L.shown_w = -1
        L.shown_h = -1
    end
end

function L.ass_alpha_hex(opacity)
    local clamped = math.max(0.0, math.min(1.0, opacity))
    local a = math.floor((1.0 - clamped) * 255.0 + 0.5)
    return string.format("&H%02X&", a)
end

function L.diamond_path(cx, cy, r)
    return string.format(
        "m %d %d l %d %d l %d %d l %d %d",
        cx, cy - r, cx + r, cy, cx, cy + r, cx - r, cy
    )
end

function L.cross_x_path(cx, cy, r, t)
    local a = math.max(1, r)
    local b = math.max(1, t)
    return string.format(
        "m %d %d l %d %d l %d %d l %d %d m %d %d l %d %d l %d %d l %d %d",
        cx - a, cy - a + b, cx - a + b, cy - a, cx + a, cy + a - b, cx + a - b, cy + a,
        cx + a - b, cy - a, cx + a, cy - a + b, cx - a + b, cy + a, cx - a, cy + a - b
    )
end

-- =============================================================================
-- Bespoke Full-Screen Background Worlds (pure ASS vector geometry, zero emojis)
-- =============================================================================
function L.draw_background(push, th, osd_w, osd_h, px, py, ps)
    local st = th.bg_style
    local breath = 0.13 + 0.04 * math.sin(L.anim_t * 1.35)
    local aura_a = L.ass_alpha_hex(breath)

    -- Base harmonized obsidian canvas
    push(string.format(
        "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H03&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
        th.bg, osd_w, osd_w, osd_h, osd_h
    ))

    -- Soft ambient stage glow localized behind each plate's unique coordinates
    push(string.format(
        "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a%s\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
        math.max(16, ps(38)), th.col, aura_a,
        px(th.ax + 24), py(th.ay + 24),
        px(th.ax + th.pw - 24), py(th.ay + 24),
        px(th.ax + th.pw - 24), py(th.ay + th.ph - 24),
        px(th.ax + 24), py(th.ay + th.ph - 24)
    ))

    if st == "slash_xiii" then
        -- Juuzou Sumi: dramatic diagonal ink-slash beam + oversized faint XIII watermark
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H181418&\\1a&H38&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
            px(340), px(590), px(250), py(720), px(0), py(720)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HB4&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
            th.col, px(590), px(593), px(253), py(720), px(250), py(720)
        ))
        push(string.format(
            "{\\an9\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\fsp8\\1c%s\\1a&HE4&}XIII",
            px(1230), py(70), L.fonts.sans, math.max(48, ps(168)), th.col
        ))
        -- Razor crop marks in opposite corners
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H40&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(24), py(24), px(64), py(24), px(64), py(26), px(24), py(26)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H40&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(1216), py(694), px(1256), py(694), px(1256), py(696), px(1216), py(696)
        ))

    elseif st == "vertical_abyss" then
        -- Illumi Falling: slender vertical teal plumb filaments descending from top edge
        for _, vx in ipairs({ 696, 738, 976, 1214, 1244 }) do
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HC2&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
                th.col, px(vx), px(vx) + 1, px(vx) + 1, py(720), px(vx), py(720)
            ))
        end
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H86&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(54), py(190), px(56), py(190), px(56), py(510), px(54), py(510)
        ))

    elseif st == "watercolor_cloud" then
        -- Juuzou Impasto / Young Jump: floating blurred pastel/scarlet pigment washes
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE6&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            math.max(24, ps(54)), th.col, px(90), py(70), px(480), py(120), px(420), py(420), px(60), py(360)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE8&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            math.max(24, ps(54)), th.col2, px(760), py(320), px(1200), py(280), px(1220), py(660), px(810), py(620)
        ))
        if th.layout == "left_art" then
            -- Vertical editorial hairline & subtle Roman XIII stamp
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HB8&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
                th.col, px(584), py(140), px(585), py(140), px(585), py(580), px(584), py(580)
            ))
        end

    elseif st == "swiss_monograph" then
        -- Illumi Turtleneck: pure Swiss exhibition margin + single architectural silver divider
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HD4&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(34), py(34), px(1246), py(34), px(1246), py(686), px(34), py(686)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H9E&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(574), py(96), px(575), py(96), px(575), py(624), px(574), py(624)
        ))

    elseif st == "manga_1000_7" then
        -- Kaneki Hatching: stark manga panel gutters + haunting 1000 - 7 watermark
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&HFFFFFF&\\1a&HC8&\\p1}m 0 %d l %d %d l %d %d l 0 %d{\\p0}",
            py(54), osd_w, py(54), osd_w, py(55), py(55)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&HFFFFFF&\\1a&HC8&\\p1}m 0 %d l %d %d l %d %d l 0 %d{\\p0}",
            py(666), osd_w, py(666), osd_w, py(667), py(667)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&HFFFFFF&\\1a&HD2&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            px(572), py(54), px(573), py(54), px(573), py(666), px(572), py(666)
        ))
        push(string.format(
            "{\\an9\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c&HFFFFFF&\\1a&HEE&}1000 - 7",
            px(1236), py(68), L.fonts.sans, math.max(40, ps(126))
        ))

    elseif st == "bluelock_grid" then
        -- Nagi Blue Lock: diagonal stadium floodlight shaft + subtle hexagonal arena lines
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE2&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
            math.max(18, ps(36)), th.col, px(920), px(1240), px(820), py(720), px(540), py(720)
        ))
        -- Subtle geometric Blue Lock hex ring on far-right arena
        local hcx, hcy, hr = px(1080), py(210), ps(150)
        local hpts = {}
        for k = 0, 5 do
            local ang = k * math.pi / 3.0 + math.pi / 6.0
            hpts[#hpts + 1] = string.format("%s %d %d", k == 0 and "m" or "l",
                math.floor(hcx + math.cos(ang) * hr), math.floor(hcy + math.sin(ang) * hr))
        end
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HD2&\\p1}%s{\\p0}",
            th.col, table.concat(hpts, " ")
        ))
        local hr2 = ps(104)
        local hpts2 = {}
        for k = 0, 5 do
            local ang = k * math.pi / 3.0 + math.pi / 6.0
            hpts2[#hpts2 + 1] = string.format("%s %d %d", k == 0 and "m" or "l",
                math.floor(hcx + math.cos(ang) * hr2), math.floor(hcy + math.sin(ang) * hr2))
        end
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HDE&\\p1}%s{\\p0}",
            th.col2, table.concat(hpts2, " ")
        ))

    elseif st == "corridor_shafts" then
        -- Feitan Corridor: slanted antique-ochre hallway light shafts
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE6&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
            math.max(14, ps(30)), th.col, px(840), px(980), px(740), py(720), px(620), py(720)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HEC&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
            math.max(14, ps(30)), th.col, px(1080), px(1170), px(960), py(720), px(880), py(720)
        ))

    elseif st == "arcana_diamond" then
        -- Hisoka Tower: giant translucent playing-card Diamond watermark + dual cerulean/magenta mist
        local dcx, dcy, drx, dry = px(310), py(360), ps(170), ps(235)
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1c%s\\1a&HF0&\\3c%s\\3a&HD6&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col2, th.col,
            dcx, dcy - dry, dcx + drx, dcy, dcx, dcy + dry, dcx - drx, dcy
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE6&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            math.max(20, ps(46)), th.col2, px(40), py(420), px(420), py(420), px(420), py(690), px(40), py(690)
        ))

    elseif st == "needle_web" then
        -- Illumi Needles: crisp hairline Nen manipulation array lines + pinned coordinate nodes
        local nodes = { { 616, 128 }, { 1196, 152 }, { 1168, 578 }, { 642, 608 } }
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HD8&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(nodes[1][1]), py(nodes[1][2]), px(nodes[2][1]), py(nodes[2][2]),
            px(nodes[3][1]), py(nodes[3][2]), px(nodes[4][1]), py(nodes[4][2])
        ))
        for i = 1, #nodes do
            local n = nodes[i]
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H60&\\p1}%s{\\p0}",
                th.col2, L.diamond_path(px(n[1]), py(n[2]), math.max(2, ps(4)))
            ))
        end

    elseif st == "cathedral_requiem" then
        -- Chrollo Throne: symmetrical gothic cathedral arch ribs flanking the centered oil painting
        for _, side in ipairs({ 0, 1 }) do
            local x0 = side == 0 and px(44) or px(1024)
            local x1 = side == 0 and px(256) or px(1236)
            local xm = math.floor((x0 + x1) / 2)
            push(string.format(
                "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HCC&\\p1}m %d %d l %d %d b %d %d %d %d %d %d b %d %d %d %d %d %d l %d %d{\\p0}",
                th.col,
                x0, py(660), x0, py(210),
                x0, py(120), xm - ps(28), py(76), xm, py(58),
                xm + ps(28), py(76), x1, py(120), x1, py(210),
                x1, py(660)
            ))
        end
        -- Subtle outer cathedral rule
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HDA&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(28), py(28), px(1252), py(28), px(1252), py(692), px(28), py(692)
        ))

    elseif st == "rising_sun" then
        -- Feitan Crimson Grimoire: smoldering Solar Eclipse / Rising Sun ring behind left HUD
        local scx, scy, sr = px(310), py(320), ps(168)
        local cpts = {}
        for k = 0, 31 do
            local ang = k * (math.pi * 2.0 / 32.0)
            cpts[#cpts + 1] = string.format("%s %d %d", k == 0 and "m" or "l",
                math.floor(scx + math.cos(ang) * sr), math.floor(scy + math.sin(ang) * sr))
        end
        push(string.format(
            "{\\an7\\pos(0,0)\\bord%d\\shad0\\blur%d\\1a&HFF&\\3c%s\\3a&HB6&\\p1}%s{\\p0}",
            math.max(2, ps(4)), math.max(8, ps(16)), th.col2, table.concat(cpts, " ")
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HB8&\\p1}%s{\\p0}",
            th.col, table.concat(cpts, " ")
        ))

    elseif st == "alley_slats" then
        -- Feitan Noir: bold diagonal charcoal shadow slats echoing Meteor City fence lines
        for i = 0, 5 do
            local sx = 540 + i * 135
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H1B1918&\\1a&H48&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
                px(sx), px(sx + 48), px(sx - 180), py(720), px(sx - 228), py(720)
            ))
        end

    elseif st == "void_threads" then
        -- Kaneki Obsidian Threads: sweeping white parabolic threads continuing across full 1280x720 void!
        local arcs = {
            { 60,  310, 60  },
            { 140, 415, 140 },
            { 225, 515, 225 },
            { 315, 610, 315 },
        }
        for i = 1, #arcs do
            local a = arcs[i]
            push(string.format(
                "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c&HFFFFFF&\\3a&HBA&\\p1}m 0 %d b %d %d %d %d %d %d{\\p0}",
                py(a[1]), px(420), py(a[2]), px(860), py(a[2]), osd_w, py(a[3])
            ))
        end
        for _, vx in ipairs({ 64, 118, 186, 248, 1032, 1094, 1162, 1216 }) do
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&HFFFFFF&\\1a&HC8&\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
                px(vx), px(vx) + 1, px(vx) + 1, osd_h, px(vx), osd_h
            ))
        end

    elseif st == "gothic_cathedral" then
        -- Misa & Rem (Death Note): Gothic pointed spire tracery + bottom flickering candlelight wash
        local c_pulse = 0.14 + 0.04 * math.sin(L.anim_t * 3.1)
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c&H6EB4E8&\\1a%s\\p1}m 0 %d l %d %d l %d %d l 0 %d{\\p0}",
            math.max(24, ps(54)), L.ass_alpha_hex(c_pulse),
            py(625), osd_w, py(625), osd_w, osd_h, osd_h
        ))
        -- Subtle gothic lancet arch tracery ghosting on the right cathedral wall
        local gx0, gx1 = px(720), px(1200)
        local gxm = math.floor((gx0 + gx1) / 2)
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HD8&\\p1}m %d %d l %d %d b %d %d %d %d %d %d b %d %d %d %d %d %d l %d %d{\\p0}",
            th.col,
            gx0, py(690), gx0, py(260),
            gx0, py(140), gxm - ps(55), py(70), gxm, py(44),
            gxm + ps(55), py(70), gx1, py(140), gx1, py(260),
            gx1, py(690)
        ))
        -- Slender minimalist gothic cross finial above right spire
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HA4&\\p1}m %d %d l %d %d l %d %d l %d %d m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col,
            gxm - 1, py(18), gxm + 1, py(18), gxm + 1, py(46), gxm - 1, py(46),
            gxm - ps(10), py(27), gxm + ps(10), py(27), gxm + ps(10), py(29), gxm - ps(10), py(29)
        ))

    elseif st == "l_monitor" then
        -- L Lawliet (Death Note): iconic giant translucent Death Note serif 'L' on the dark monitor!
        push(string.format(
            "{\\an5\\pos(%d,%d)%s\\bord0\\shad0\\blur%d\\fs%d\\1c&HFFFFFF&\\1a&HE4&}L",
            px(345), py(355), L.fonts.serif, math.max(2, ps(4)), math.max(90, ps(330))
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HD4&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(54), py(56), px(660), py(56), px(660), py(57), px(54), py(57)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HD4&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(54), py(664), px(660), py(664), px(660), py(665), px(54), py(665)
        ))

    elseif st == "navi_powerlines" then
        -- Lain Fisheye (1998 NAVI): sagging suburban powerline wires stretching across canvas
        local wires = { { 78, 118, 92 }, { 96, 140, 112 }, { 606, 646, 616 }, { 624, 668, 636 } }
        for i = 1, #wires do
            local w = wires[i]
            push(string.format(
                "{\\an7\\pos(0,0)\\bord1\\shad0\\1a&HFF&\\3c%s\\3a&HCE&\\p1}m 0 %d b %d %d %d %d %d %d{\\p0}",
                th.col, py(w[1]), px(420), py(w[2]), px(860), py(w[2]), osd_w, py(w[3])
            ))
        end
        -- Subtle top-right Copland OS / NAVI layer coordinate stamp
        push(string.format(
            "{\\an9\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\1c%s\\1a&H86&}COPLAND OS // NAVI-01",
            px(1236), py(28), L.fonts.mono, math.max(9, ps(12)), th.col
        ))

    elseif st == "lain_dream" then
        -- Lain Pastel: sunlit warm-ivory dream mist + delicate custom-drawn X hairpin vector
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE6&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            math.max(26, ps(56)), th.col2, px(120), py(80), px(640), py(80), px(640), py(440), px(120), py(440)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H84&\\p1}%s{\\p0}",
            th.col, L.cross_x_path(px(624), py(196), ps(16), math.max(1, ps(2)))
        ))

    elseif st == "wired_protocol" then
        -- Lain Protocol 7: subtle VHS scanline rails + cyan/crimson top/bottom packet rule
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HB4&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(44), py(42), px(1236), py(42), px(1236), py(43), px(44), py(43)
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H94&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col2, px(44), py(676), px(1236), py(676), px(1236), py(677), px(44), py(677)
        ))
        -- Custom crimson X-hairpin emblem in upper-right Wired header margin
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&H34&\\p1}%s{\\p0}",
            th.col2, L.cross_x_path(px(1214), py(76), ps(14), math.max(2, ps(3)))
        ))
    end
end

-- =============================================================================
-- Bespoke Story-Accurate Animated Motes
-- =============================================================================
function L.draw_motes(push, th, osd_w, px, py, ps)
    local st = th.mote_style
    if st == "still_veil" then
        -- Illumi Monograph: eerily calm slow breathing light veil
        local op = 0.04 + 0.025 * math.sin(L.anim_t * 0.8)
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a%s\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
            math.max(16, ps(34)), th.col, L.ass_alpha_hex(op),
            px(566), px(584), px(584), py(720), px(566), py(720)
        ))
        return
    elseif st == "crt_scanbeam" then
        -- Lain NAVI: slow CRT horizontal refresh scan beam + subtle static specks
        local beam_y = py(40 + ((L.anim_t * 58) % 640))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a&HE8&\\p1}m 0 %d l %d %d l %d %d l 0 %d{\\p0}",
            math.max(4, ps(8)), th.col, beam_y, osd_w, beam_y, osd_w, beam_y + ps(14), beam_y + ps(14)
        ))
    elseif st == "vhs_glitch" then
        -- Lain Protocol 7: subtle flickering horizontal VHS tracking hairlines
        local gy1 = py(90 + math.floor((L.anim_t * 97) % 520))
        local gy2 = py(140 + math.floor((L.anim_t * 151) % 480))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HC4&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col, px(580), gy1, px(1240), gy1, px(1240), gy1 + 1, px(580), gy1 + 1
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a&HBA&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            th.col2, px(640), gy2, px(1120), gy2, px(1120), gy2 + 1, px(640), gy2 + 1
        ))
    elseif st == "thread_shimmer" then
        -- Kaneki Threads: gentle shimmering pulse along flanking vertical threads
        local op = 0.14 + 0.10 * math.sin(L.anim_t * 2.2)
        for _, vx in ipairs({ 118, 1162 }) do
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\blur1\\1c&HFFFFFF&\\1a%s\\p1}m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
                L.ass_alpha_hex(op), px(vx), px(vx) + 1, px(vx) + 1, py(720), px(vx), py(720)
            ))
        end
        return
    end

    local downward = (st == "falling_abyss" or st == "petal_drift" or st == "slanted_ash")
    for i = 1, #L.motes do
        local m = L.motes[i]
        local spd = (st == "ego_sparks" or st == "furnace_embers") and (m.spd * 1.45) or m.spd
        local travel = downward and ((m.y + L.anim_t * spd) % 640) or ((m.y - L.anim_t * spd) % 640)
        local my_virt = 40 + travel
        local mx_virt = m.x + math.sin(L.anim_t * 0.85 + m.ph) * m.sway
        if st == "slanted_ash" then
            mx_virt = (m.x - travel * 0.25) % 1240
        end
        local edge_fade = math.min((my_virt - 40) / 85.0, (680 - my_virt) / 85.0)
        local twinkle = 0.22 + 0.24 * (0.5 + 0.5 * math.sin(L.anim_t * 2.1 + m.ph * 1.7))
        local m_op = math.max(0.0, math.min(1.0, edge_fade)) * twinkle
        if m_op > 0.03 then
            local mr = math.max(1, ps(m.sz))
            local mcol = (i % 3 == 0 and th.col2) or th.col
            if st == "crimson_x" and i % 2 == 0 then
                push(string.format(
                    "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\1a%s\\p1}%s{\\p0}",
                    th.col, L.ass_alpha_hex(m_op * 1.15),
                    L.cross_x_path(px(mx_virt), py(my_virt), math.max(2, ps(4)), 1)
                ))
            elseif st == "arcana_diamonds" then
                push(string.format(
                    "{\\an7\\pos(0,0)\\bord0\\shad0\\blur1\\1c%s\\1a%s\\p1}%s{\\p0}",
                    mcol, L.ass_alpha_hex(m_op * 1.1),
                    L.diamond_path(px(mx_virt), py(my_virt), math.max(2, ps(m.sz * 1.6)))
                ))
            else
                push(string.format(
                    "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c%s\\1a%s\\p1}%s{\\p0}",
                    math.max(1, ps(2)), mcol, L.ass_alpha_hex(m_op),
                    L.diamond_path(px(mx_virt), py(my_virt), mr)
                ))
            end
        end
    end
end

-- =============================================================================
-- Bespoke Character Progress Bar Engine (18 tailored gauges)
-- =============================================================================
function L.draw_bar(push, th, bar_x, bar_y, bar_w, is_det, pct, fn, ps)
    local st = th.bar_style
    local eased = 0.5 - 0.5 * math.cos(L.phase * math.pi * 2.0)
    local frac = is_det and math.max(0.03, math.min(1.0, pct / 100.0)) or eased

    if st == "stitch_thread" then
        -- Juuzou Sumi: taut crimson surgical thread + marching X cross-stitches
        local cy = bar_y + ps(10)
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H382E34&\\p1}m 0 0 l %d 0 l %d 2 l 0 2{\\p0}",
            bar_x, cy, bar_w, bar_w
        ))
        local fill_w = is_det and math.floor(bar_w * frac) or math.floor(bar_w * 0.34)
        local start_x = is_det and bar_x or (bar_x + math.floor(eased * (bar_w - fill_w)))
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d 2 l 0 2{\\p0}",
            start_x, cy, th.col, fill_w, fill_w
        ))
        local step = math.max(14, ps(22))
        for sx = start_x + ps(8), start_x + fill_w - ps(6), step do
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\p1}%s{\\p0}",
                th.col, L.cross_x_path(sx, cy + 1, math.max(3, ps(5)), 1)
            ))
        end

    elseif st == "spider_thread" or st == "swiss_rule" or st == "sunlight_filament" then
        -- Ultra-minimalist hairline thread / architectural silver rule / dissolving sunlight
        local cy = bar_y + ps(10)
        local track_h = math.max(1, ps(2))
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\1a&HC4&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            bar_x, cy, th.col, bar_w, bar_w, track_h, track_h
        ))
        local head_x = bar_x + math.floor(bar_w * frac)
        if is_det then
            local fw = math.max(4, head_x - bar_x)
            push(string.format(
                "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
                bar_x, cy, th.col, fw, fw, track_h, track_h
            ))
        else
            local seg_w = math.floor(bar_w * 0.24)
            local sx = bar_x + math.floor(eased * (bar_w - seg_w))
            head_x = sx + seg_w
            push(string.format(
                "{\\an7\\pos(%d,%d)\\bord0\\shad0\\blur%d\\1c%s\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
                sx, cy, math.max(1, ps(2)), th.col, seg_w, seg_w, track_h, track_h
            ))
        end
        if st == "swiss_rule" then
            -- Precision vertical vernier tick cursor
            push(string.format(
                "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&HFFFFFF&\\p1}m 0 0 l 2 0 l 2 %d l 0 %d{\\p0}",
                head_x, cy - ps(6), ps(14), ps(14)
            ))
        else
            -- Luminous gliding filament bead
            push(string.format(
                "{\\an7\\pos(0,0)\\bord0\\shad0\\blur%d\\1c&HFFFFFF&\\p1}%s{\\p0}",
                math.max(2, ps(4)), L.diamond_path(head_x, cy + 1, math.max(3, ps(5)))
            ))
        end

    elseif st == "needle_rail" then
        -- Illumi Needles: silver needle shaft + metallic pearl head bead
        local cy = bar_y + ps(10)
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\1a&HB8&\\p1}m 0 0 l %d 0 l %d 1 l 0 1{\\p0}",
            bar_x, cy, th.col, bar_w, bar_w
        ))
        local head_x = bar_x + math.floor(bar_w * (is_det and frac or (0.12 + eased * 0.78)))
        local fw = math.max(4, head_x - bar_x)
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d 2 l 0 2{\\p0}",
            bar_x, cy, th.col2, fw, fw
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord1\\shad0\\1c%s\\3c%s\\p1}%s{\\p0}",
            th.col2, th.col, L.diamond_path(head_x, cy + 1, math.max(4, ps(7)))
        ))

    elseif st == "navi_blocks" or st == "film_sprockets" or st == "ego_blocks" or st == "charcoal_slash" then
        -- Segmented block meters (1998 NAVI CRT, 35mm film frames, Blue Lock / Noir slanted blocks)
        local n = (st == "navi_blocks") and 18 or 16
        local gap = math.max(3, ps(5))
        local bh = (st == "navi_blocks") and ps(18) or ps(16)
        local bw = math.max(6, math.floor((bar_w - gap * (n - 1)) / n))
        local slant = (st == "ego_blocks" or st == "charcoal_slash") and ps(6) or 0
        local lit_end = is_det and math.max(1, math.floor(n * frac + 0.5)) or math.max(1, math.floor(eased * (n - 4)) + 4)
        local lit_start = is_det and 1 or math.max(1, lit_end - 4)

        for k = 1, n do
            local bx = bar_x + (k - 1) * (bw + gap)
            local is_lit = (k >= lit_start and k <= lit_end)
            local is_head = (k == lit_end)
            local col = is_head and (th.col2 or th.col) or (is_lit and th.col or "&H262220&")
            local op = is_lit and "&H00&" or "&H78&"
            local path = string.format(
                "m %d 0 l %d 0 l %d %d l 0 %d",
                slant, bw + slant, bw, bh, bh
            )
            push(string.format(
                "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\1a%s\\p1}%s{\\p0}",
                bx, bar_y + ps(2), col, op, path
            ))
            if is_head and (st == "ego_blocks" or st == "navi_blocks") then
                push(string.format(
                    "{\\an7\\pos(%d,%d)\\bord0\\shad0\\blur%d\\1c%s\\1a&H50&\\p1}%s{\\p0}",
                    bx, bar_y + ps(2), math.max(2, ps(5)), th.col2, path
                ))
            end
        end

    elseif st == "gilded_filigree" or st == "gothic_quill" then
        -- Chrollo Baroque Requiem & Misa/Rem Death Note: symmetrical finial-flanked ceremonial bar
        local cy = bar_y + ps(10)
        local h = math.max(4, ps(6))
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord1\\shad0\\1c&H161210&\\3c%s\\3a&H64&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            bar_x + ps(12), cy - math.floor(h / 2), th.col, bar_w - ps(24), bar_w - ps(24), h, h
        ))
        -- Left & right gothic diamond finials
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\p1}%s{\\p0}",
            th.col, L.diamond_path(bar_x + ps(4), cy, math.max(3, ps(5)))
        ))
        push(string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c%s\\p1}%s{\\p0}",
            th.col, L.diamond_path(bar_x + bar_w - ps(4), cy, math.max(3, ps(5)))
        ))
        local inner_w = bar_w - ps(28)
        local fw = is_det and math.max(8, math.floor(inner_w * frac)) or math.max(20, math.floor(inner_w * 0.28))
        local fx = is_det and (bar_x + ps(14)) or (bar_x + ps(14) + math.floor(eased * (inner_w - fw)))
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            fx, cy - math.floor(h / 2) + 1, th.col, fw, fw, math.max(2, h - 2), math.max(2, h - 2)
        ))
        local tip_w = math.min(fw, math.max(3, ps(8)))
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\blur%d\\1c&HFFF8E8&\\1a&H34&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            fx + fw - tip_w, cy - math.floor(h / 2), math.max(2, ps(5)), tip_w, tip_w, h, h
        ))

    else
        -- Continuous studio gauges: brush_wash, manga_ink, jade_current, bungee_ribbon,
        -- ember_furnace, l_probability, wired_signal
        local h = (st == "brush_wash" or st == "l_probability") and ps(8) or ps(14)
        local y0 = bar_y + ps(10) - math.floor(h / 2)
        local track_bord = (st == "brush_wash") and 0 or 1
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord%d\\shad0\\1c&H161414&\\3c%s\\3a&H7A&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            bar_x, y0, track_bord, th.col, bar_w, bar_w, h, h
        ))
        local pad = track_bord == 1 and 2 or 0
        local tw = bar_w - pad * 2
        local th_h = math.max(3, h - pad * 2)
        local fw = is_det and math.max(10, math.floor(tw * frac)) or math.max(24, math.floor(tw * 0.30))
        local fx = is_det and (bar_x + pad) or (bar_x + pad + math.floor(eased * (tw - fw)))
        local blur_fill = (st == "brush_wash") and math.max(1, ps(2)) or 0
        local main_col = (st == "l_probability") and th.col2 or th.col
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\blur%d\\1c%s\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            fx, y0 + pad, blur_fill, main_col, fw, fw, th_h, th_h
        ))
        -- Bespoke tip treatment per character
        local tip_col = (st == "bungee_ribbon" or st == "ember_furnace" or st == "wired_signal" or st == "manga_ink")
            and th.col2 or "&HFFFFFF&"
        local tip_w = math.max(4, ps(12))
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\blur%d\\1c%s\\1a&H28&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            fx + math.max(0, fw - tip_w), y0 + pad, math.max(2, ps(5)), tip_col, tip_w, tip_w, th_h, th_h
        ))
        if st == "wired_signal" then
            -- Sharp crimson glitch ticks along the cyan oscilloscope track
            for _, tf in ipairs({ 0.22, 0.51, 0.78 }) do
                local tx = bar_x + math.floor(bar_w * tf)
                push(string.format(
                    "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l 2 0 l 2 %d l 0 %d{\\p0}",
                    tx, y0 - ps(3), th.col2, h + ps(6), h + ps(6)
                ))
            end
        elseif st == "manga_ink" then
            for _, tf in ipairs({ 0.25, 0.50, 0.75 }) do
                local tx = bar_x + math.floor(bar_w * tf)
                push(string.format(
                    "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H0A0A0C&\\p1}m 0 0 l 2 0 l 2 %d l 0 %d{\\p0}",
                    tx, y0, h, h
                ))
            end
        end
    end
end

function L.render_loader()
    if not L.is_loading then
        L.clear_bitmap_overlay()
        ov:remove()
        return
    end

    local osd_w = mp.get_property_number("osd-width", 0) or 0
    local osd_h = mp.get_property_number("osd-height", 0) or 0
    if osd_w <= 0 or osd_h <= 0 then return end

    ov.res_x = osd_w
    ov.res_y = osd_h

    local sc = math.min(osd_w / 1280.0, osd_h / 720.0)
    local dw = math.floor(1280 * sc)
    local dh = math.floor(720 * sc)
    local ox = math.floor((osd_w - dw) / 2)
    local oy = math.floor((osd_h - dh) / 2)
    local function px(x) return math.floor(ox + x * sc) end
    local function py(y) return math.floor(oy + y * sc) end
    local function ps(v) return math.max(1, math.floor(v * sc)) end

    local th = L.themes[(card_idx % #L.themes) + 1]
    local fn = L.fonts[th.font] or L.fonts.sans

    -- Show or reposition bespoke variable-dimension premultiplied-alpha plate via GPU overlay-add
    local p_path = L.portrait_path_for(card_idx)
    local art_x = px(th.ax)
    local art_y = py(th.ay)
    local art_w = math.max(32, ps(th.pw))
    local art_h = math.max(32, ps(th.ph))
    if p_path then
        if (not L.overlay_shown) or L.shown_card ~= card_idx or L.shown_x ~= art_x or L.shown_y ~= art_y or L.shown_w ~= art_w or L.shown_h ~= art_h then
            mp.command_native({
                name = "overlay-add",
                id = L.overlay_id,
                x = art_x,
                y = art_y,
                file = p_path,
                offset = 0,
                fmt = "bgra",
                w = th.pw,
                h = th.ph,
                stride = th.pw * 4,
                dw = art_w,
                dh = art_h,
            })
            L.overlay_shown = true
            L.shown_card = card_idx
            L.shown_x = art_x
            L.shown_y = art_y
            L.shown_w = art_w
            L.shown_h = art_h
        end
    else
        L.clear_bitmap_overlay()
    end

    L.phase = (L.phase + 0.026) % 1.0
    L.anim_t = L.anim_t + 0.06

    local lines = {}
    local function push(s) lines[#lines + 1] = s end

    -- 1. Bespoke Full-Screen Background World + Story-Accurate Animated Motes
    L.draw_background(push, th, osd_w, osd_h, px, py, ps)
    L.draw_motes(push, th, osd_w, px, py, ps)

    -- 2. Prepare In-World Headline, Telemetry & Clean Typography (ZERO keybinds!)
    local is_det = (L.cache_pct and L.cache_pct > 0 and L.cache_pct < 100)
    local pct_int = is_det and math.floor(L.cache_pct) or 0
    local headline = L.is_initial_boot and th.boot_hdr or th.buf_hdr
    local spd_txt = L.fmt_speed(L.cache_speed)
    local dur_txt = (L.cache_dur and L.cache_dur > 0.1) and string.format("%.1fs cached", L.cache_dur) or ""

    local parts = {}
    if th.bar_style == "l_probability" then
        parts[#parts + 1] = is_det and string.format("PROBABILITY: %d%%", pct_int) or "ANALYZING STREAM"
    elseif th.bar_style == "navi_blocks" or th.bar_style == "wired_signal" then
        parts[#parts + 1] = is_det and string.format("[%d%%]", pct_int) or "[SYNCING]"
    else
        parts[#parts + 1] = is_det and string.format("Buffering %d%%", pct_int) or (L.is_initial_boot and "Connecting HD Stream" or "Re-buffering Stream")
    end
    if spd_txt ~= "" then parts[#parts + 1] = spd_txt end
    if dur_txt ~= "" then parts[#parts + 1] = dur_txt end
    local telemetry = table.concat(parts, "   /   ")
    if th.bar_style == "l_probability" or th.bar_style == "navi_blocks" then
        local blink = (math.floor(L.anim_t * 2.2) % 2 == 0) and "_" or " "
        telemetry = "> " .. telemetry .. blink
    end

    local sub_info = L.utf8_truncate(((channel ~= "") and (channel .. "  ·  ") or "") .. qual .. "  ·  " .. meta, 54)

    -- 3. Layout-Aware Typography & Bespoke Progress Bar
    if th.layout == "center_top" then
        -- Imperial Centered Altar (Chrollo) & Void Threads (Kaneki)
        local cx = px(640)
        local base_y = py(454)
        local bar_w = ps(560)
        local bar_x = cx - math.floor(bar_w / 2)

        -- Kicker + Exhibition Tag
        push(string.format(
            "{\\an8\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\fsp3\\1c%s}%s   {\\1c%s}%s",
            cx, base_y, fn, math.max(10, ps(14)), th.col, th.tag, th.sub, th.kicker
        ))
        -- Soft glow + crisp centered headline
        local hfs = math.max(18, ps(38))
        push(string.format(
            "{\\an8\\pos(%d,%d)%s\\bord0\\shad0\\blur%d\\fs%d\\b1\\fsp3\\1c%s\\1a&HB8&}%s",
            cx, base_y + ps(26), fn, math.max(2, ps(6)), hfs, th.col, headline
        ))
        push(string.format(
            "{\\an8\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\fsp3\\1c&HFAF6F2&}%s",
            cx, base_y + ps(26), fn, hfs, headline
        ))
        -- Clean single-line centered video title + channel/quality
        local single_title = L.utf8_truncate(title, 56)
        push(string.format(
            "{\\an8\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\1c&HE6DFD8&}%s",
            cx, base_y + ps(78), fn, math.max(11, ps(20)), single_title
        ))
        push(string.format(
            "{\\an8\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\1c%s}%s",
            cx, base_y + ps(108), fn, math.max(10, ps(14)), th.col, sub_info
        ))
        -- Bespoke centered progress gauge
        L.draw_bar(push, th, bar_x, base_y + ps(140), bar_w, is_det, L.cache_pct or 0, fn, ps)
        -- Quiet centered telemetry
        push(string.format(
            "{\\an8\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\1c%s}%s",
            cx, base_y + ps(174), L.fonts.mono, math.max(9, ps(13)), th.sub, telemetry
        ))
    else
        -- Side-by-Side Editorial (Left Stage OR Mirrored Right Stage), vertically centered!
        local hud_x, hud_virt_w
        if th.layout == "right_art" then
            hud_x = px(78)
            hud_virt_w = math.max(460, th.ax - 122)
        else
            local start_virt = th.ax + th.pw + 46
            hud_x = px(start_virt)
            hud_virt_w = math.max(460, 1214 - start_virt)
        end
        local hud_w = ps(hud_virt_w)
        local title_cols = (th.font == "mono" or hud_virt_w <= 540) and 30 or 38
        local tl1, tl2 = L.utf8_wrap_two_lines(title, title_cols)

        local top_y = py(214)

        -- Kicker + Bespoke Accent Rule + Exhibition Tag (zero generic pill cloning!)
        push(string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            hud_x, top_y + ps(6), th.col, ps(24), ps(24), math.max(2, ps(2)), math.max(2, ps(2))
        ))
        push(string.format(
            "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\fsp2\\1c%s}%s   {\\b0\\1c%s}%s",
            hud_x + ps(34), top_y, L.fonts.mono, math.max(9, ps(13)), th.col, th.tag, th.sub, th.kicker
        ))

        -- Headline (with authentic ASS RGB chromatic split on Lain Protocol 7!)
        local hfs = math.max(18, ps(th.font == "mono" and 34 or 44))
        local head_y = top_y + ps(36)
        if th.chromatic then
            local off = math.max(2, ps(3))
            push(string.format(
                "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c%s\\1a&H48&}%s",
                hud_x - off, head_y, fn, hfs, th.col2, headline
            ))
            push(string.format(
                "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c%s\\1a&H48&}%s",
                hud_x + off, head_y, fn, hfs, th.col, headline
            ))
            push(string.format(
                "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c&HFFFFFF&}%s",
                hud_x, head_y, fn, hfs, headline
            ))
        else
            push(string.format(
                "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\blur%d\\fs%d\\b1\\1c%s\\1a&HBC&}%s",
                hud_x, head_y, fn, math.max(2, ps(6)), hfs, th.col, headline
            ))
            push(string.format(
                "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c&HFAF6F2&}%s",
                hud_x, head_y, fn, hfs, headline
            ))
        end

        -- Channel · Quality · Profile Subtitle
        push(string.format(
            "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c%s}%s",
            hud_x, top_y + ps(98), fn, math.max(10, ps(16)), th.col, sub_info
        ))

        -- Wrapped 2-Line Video Title (UTF-8 & font-width aware)
        local tfs = math.max(12, ps(23))
        push(string.format(
            "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\b1\\1c&HF2ECE6&}%s",
            hud_x, top_y + ps(136), fn, tfs, tl1
        ))
        if tl2 ~= "" then
            push(string.format(
                "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\1c&HDAD3CC&}%s",
                hud_x, top_y + ps(168), fn, tfs, tl2
            ))
        end

        -- Bespoke Character Progress Bar
        local bar_y = top_y + ps(224)
        L.draw_bar(push, th, hud_x, bar_y, hud_w, is_det, L.cache_pct or 0, fn, ps)

        -- Clean Quiet Telemetry Whisper (zero keybinds below!)
        local tele_fn = (th.bar_style == "l_probability" or th.bar_style == "navi_blocks" or th.bar_style == "wired_signal")
            and L.fonts.mono or fn
        push(string.format(
            "{\\an7\\pos(%d,%d)%s\\bord0\\shad0\\fs%d\\1c%s}%s",
            hud_x, bar_y + ps(34), tele_fn, math.max(10, ps(14)), th.sub, telemetry
        ))
    end

    ov.data = table.concat(lines, "\n")
    ov:update()
end

function L.start_anim()
    if not L.timer then
        L.timer = mp.add_periodic_timer(0.06, L.render_loader)
    end
    L.render_loader()
end

function L.stop_anim()
    L.is_loading = false
    L.is_initial_boot = false
    if L.timer then
        L.timer:kill()
        L.timer = nil
    end
    L.clear_bitmap_overlay()
    ov:remove()
end

mp.register_event("playback-restart", function()
    local pfc = mp.get_property_bool("paused-for-cache", false)
    if not pfc then L.stop_anim() end
end)

mp.observe_property("paused-for-cache", "bool", function(_, val)
    if val then
        if not L.is_loading then
            L.is_initial_boot = false
            L.advance_unique_card()
            L.is_loading = true
            L.phase = 0.0
            L.start_anim()
        end
    else
        local t = mp.get_property_number("time-pos", 0)
        if t and t > 0.02 then L.stop_anim() end
    end
end)

mp.observe_property("time-pos", "number", function(_, val)
    if val and val > 0.04 and not mp.get_property_bool("paused-for-cache", false) then
        L.stop_anim()
    end
end)

mp.observe_property("osd-dimensions", "native", function()
    if L.is_loading then L.render_loader() end
end)

mp.observe_property("cache-buffering-state", "number", function(_, val) L.cache_pct = val end)
mp.observe_property("cache-speed", "number", function(_, val) L.cache_speed = val or 0 end)
mp.observe_property("demuxer-cache-duration", "number", function(_, val) L.cache_dur = val or 0 end)

-- =============================================================================
-- 2. Picture-in-Picture (PiP) & Fullscreen Controller ([p] / [P] / [f])
-- =============================================================================
local pip_idx = 1
local pip_presets = {
    { label = "Bottom-Right 30%", scale = 0.30, geom = "30%x30%-24-24" },
    { label = "Top-Right 30%",    scale = 0.30, geom = "30%x30%-24+24" },
    { label = "Bottom-Left 30%",  scale = 0.30, geom = "30%x30%+24-24" },
    { label = "Top-Left 30%",     scale = 0.30, geom = "30%x30%+24+24" },
    { label = "Compact 22%",      scale = 0.22, geom = "22%x22%-20-20" },
    { label = "Theater 38%",      scale = 0.38, geom = "38%x38%-28-28" },
}

local function apply_pip_preset()
    local pr = pip_presets[pip_idx]
    mp.set_property_bool("fullscreen", false)
    mp.set_property_bool("ontop", true)
    mp.set_property_bool("border", false)
    mp.set_property_bool("keepaspect-window", true)
    mp.set_property_number("window-scale", pr.scale)
    mp.set_property("geometry", pr.geom)
    mp.osd_message("◈ PiP Floating: " .. pr.label .. " ([P] corner, [p] exit)", 2.2)
end

local function exit_pip_window_props()
    pip_active = false
    mp.set_property_bool("ontop", false)
    mp.set_property_bool("border", true)
    mp.set_property_number("window-scale", 1.0)
    mp.set_property("geometry", "50%:50%")
end

local function toggle_pip()
    pip_active = not pip_active
    if pip_active then
        apply_pip_preset()
    else
        exit_pip_window_props()
        mp.osd_message("◈ PiP Floating: OFF (Standard Window)", 2.0)
    end
    mp.commandv("script-message", "phaenna-ipc-toggle-pip", pip_active and "1" or "0", tostring(pip_idx - 1))
end

local function cycle_pip_corner()
    if not pip_active then
        pip_active = true
    else
        pip_idx = (pip_idx % #pip_presets) + 1
    end
    apply_pip_preset()
    mp.commandv("script-message", "phaenna-ipc-cycle-pip", tostring(pip_idx - 1))
end

local function toggle_fullscreen()
    local next_fs = not mp.get_property_bool("fullscreen", false)
    if pip_active then
        next_fs = true
        exit_pip_window_props()
    end
    mp.set_property_bool("fullscreen", next_fs)
    mp.commandv("script-message", "phaenna-ipc-toggle-fullscreen", next_fs and "1" or "0")
end

mp.register_script_message("phaenna-pip-sync", function(active_s, idx_s)
    local next_active = (active_s == "1" or active_s == "true")
    local idx_num = tonumber(idx_s)
    if idx_num ~= nil then
        pip_idx = (math.floor(idx_num) % #pip_presets) + 1
    end
    pip_active = next_active
    if hud_visible then render_info_hud() end
end)

mp.add_forced_key_binding("p", "phaenna-toggle-pip", toggle_pip)
mp.add_forced_key_binding("P", "phaenna-cycle-pip-corner", cycle_pip_corner)
mp.add_forced_key_binding("f", "phaenna-toggle-fullscreen", toggle_fullscreen)
mp.add_forced_key_binding("F", "phaenna-toggle-fullscreen-upper", toggle_fullscreen)

-- =============================================================================
-- 3 & 4. Dynamic Thermal/BPP/Cadence Governor + Multi-Color Bento HUD
-- =============================================================================
local gov_mode = mp.get_opt("phaenna_gov") or "auto"
local perf_mode = mp.get_opt("phaenna_perf") or "BAL"
local base_grain = tonumber(mp.get_opt("phaenna_grain") or "0.008") or 0.008
local has_shader_opts = (mp.get_opt("phaenna_shader_opts") or "1") == "1"
local motion_mode = mp.get_opt("phaenna_motion") or "cadence"
local user_deband_enabled = (mp.get_opt("phaenna_deband") or "1") == "1"
local user_hdr_peak_enabled = (mp.get_opt("phaenna_hdr_peak") or "0") == "1"
local hud_pic_preset = mp.get_opt("phaenna_pic_preset") or "Neutral"
local hud_audio_preset = mp.get_opt("phaenna_audio_preset") or "Flat"
local hud_shader_preset = mp.get_opt("phaenna_shader_preset") or "Guided 4:4:4"
local hud_scaler_lbl = mp.get_opt("phaenna_scaler") or "Spline36"
local hud_deband_lbl = mp.get_opt("phaenna_deband_lbl") or "1-Pass"
local hud_mode_lbl = mp.get_opt("phaenna_mode_lbl") or "Balanced"
local hud_profile_lbl = mp.get_opt("phaenna_profile_lbl") or ""
local hud_ui_mode = mp.get_opt("phaenna_ui_mode") or "savage"
local hud_sub_lbl = mp.get_opt("phaenna_sub_lbl") or "Off"
local hud_decode_lbl = mp.get_opt("phaenna_decode_lbl") or "Auto Optimal"
local host_ram_gb = tonumber(mp.get_opt("phaenna_ram_gb") or "8") or 8
local hud_pic_bypass = false
local device_lbl = esc_ass(mp.get_opt("phaenna_device") or "Host Auto")

local host_on_battery = false
local host_batt_pct = nil
local host_therm_tier = 0
local host_temp_c = nil
local host_mpv_cpu_pct = nil
local host_mpv_rss_mb = nil
local host_heatpipe_w = nil
local user_eq_sharp = tonumber(mp.get_opt("phaenna_eq_sharp") or "0") or 0.0
local user_eq_sharp_int = tonumber(mp.get_opt("phaenna_eq_sharp_int") or "0") or 0
local suspended_artcnn_path = nil
local suspended_ssim_path = nil

local gov_tier = 0
local last_step_up_time = 0
local live_bpp = 0.0
local smooth_bpp = nil
local live_scale_ratio = 1.0
local live_deb_amt = 0.25
local live_grain_amt = base_grain
local live_cadence_on = false
local live_gov_reason = "COOL"
local last_deb_bucket = nil

local prev_shader_opts = nil
local prev_deband = nil
local prev_interp = nil
local prev_sync = nil
local prev_peak = nil

local function set_prop_diff(cache_val, prop, new_val, is_bool)
    if cache_val == new_val then return cache_val end
    if is_bool then
        mp.set_property_bool(prop, new_val)
    else
        mp.set_property(prop, tostring(new_val))
    end
    return new_val
end

local function governor_tier_badge()
    if gov_mode == "off" then return "MANUAL" end
    if gov_tier == 3 then return "POWER SAVER" end
    if gov_tier == 2 then return "COOLING DOWN" end
    if gov_tier == 1 then return "COOLING" end
    return "OPTIMAL"
end

-- Evaluate cadence lock using stable container-fps (never noisy estimated-vf-fps)
-- so video-sync never flips mid-playback and resets the A/V clock.
local function sync_motion_cadence()
    if mp.get_opt("phaenna_recovery") == "1" then return end
    if gov_mode == "off" or perf_mode == "ECO" then return end
    local minimized = mp.get_property_bool("window-minimized", false)
    if motion_mode == "off" then
        live_cadence_on = false
        prev_sync = set_prop_diff(prev_sync, "video-sync", "audio", false)
        prev_interp = set_prop_diff(prev_interp, "interpolation", false, true)
    elseif motion_mode == "cadence" then
        local c_fps = mp.get_property_number("container-fps", 0) or 0
        if c_fps <= 0 then c_fps = mp.get_property_number("estimated-vf-fps", 0) or 0 end
        local disp_fps = mp.get_property_number("display-fps", 0) or 0
        local valid_disp = (disp_fps >= 23 and disp_fps <= 240)
        local ratio = (valid_disp and c_fps > 0) and (disp_fps / c_fps) or 1.0
        local nearest = math.max(1.0, math.floor(ratio + 0.5))
        local is_integer_cadence = (math.abs(ratio - nearest) / nearest) <= 0.018
        local active_lock = (not pip_active) and (not minimized) and (gov_tier == 0) and valid_disp
        local want_interp = (not is_integer_cadence) and active_lock
        live_cadence_on = want_interp
        local sync_mode = active_lock and "display-resample" or "audio"
        prev_sync = set_prop_diff(prev_sync, "video-sync", sync_mode, false)
        prev_interp = set_prop_diff(prev_interp, "interpolation", want_interp, true)
    elseif motion_mode == "smooth120" then
        local c_fps = mp.get_property_number("container-fps", 0) or 0
        if c_fps <= 0 then c_fps = mp.get_property_number("estimated-vf-fps", 0) or 0 end
        local disp_fps = mp.get_property_number("display-fps", 0) or 0
        local valid_disp = (disp_fps >= 23 and disp_fps <= 240)
        local ratio = (valid_disp and c_fps > 0) and (disp_fps / c_fps) or 1.0
        local nearest = math.max(1.0, math.floor(ratio + 0.5))
        local is_exact_match = (math.abs(ratio - nearest) / nearest) <= 0.004
        local want_lock = (not pip_active) and (not minimized) and (gov_tier < 2) and valid_disp
        local want_interp = want_lock and (not is_exact_match)
        live_cadence_on = want_interp
        prev_sync = set_prop_diff(prev_sync, "video-sync", want_lock and "display-resample" or "audio", false)
        prev_interp = set_prop_diff(prev_interp, "interpolation", want_interp, true)
    end
end

local function governor_tick()
    if mp.get_opt("phaenna_recovery") == "1" then return end
    local vw = mp.get_property_number("width", 0) or 0
    local vh = mp.get_property_number("height", 0) or 0
    local fps = mp.get_property_number("container-fps", 0) or 0
    if fps <= 0 then fps = mp.get_property_number("estimated-vf-fps", 0) or 0 end
    local vbit = mp.get_property_number("video-bitrate", 0) or 0
    local osd_w = mp.get_property_number("osd-width", 0) or 0
    local sig_peak = mp.get_property_number("video-params/sig-peak", 1.0) or 1.0
    local pixfmt = tostring(mp.get_property("video-params/pixelformat", "") or ""):lower()

    if vw > 0 and vh > 0 and fps > 0 and vbit > 0 then
        local inst_bpp = vbit / (vw * vh * fps)
        -- Slow EMA prevents VBR bitrate spikes from thrashing shader uniforms
        if smooth_bpp == nil then
            smooth_bpp = inst_bpp
        else
            smooth_bpp = smooth_bpp * 0.78 + inst_bpp * 0.22
        end
        live_bpp = smooth_bpp
    else
        live_bpp = smooth_bpp or 0.085
    end
    live_scale_ratio = (vw > 0 and osd_w > 0) and (osd_w / vw) or 1.0

    if gov_mode == "off" then
        live_gov_reason = "Static"
        return
    end

    local minimized = mp.get_property_bool("window-minimized", false)
    local prev_tier = gov_tier

    local want_tier = 0
    live_gov_reason = "Optimal"
    if minimized or pip_active then
        want_tier = 3
        live_gov_reason = minimized and "Minimized" or "PiP Saver"
    elseif gov_mode == "max" then
        want_tier = 0
        live_gov_reason = "Max Lock"
    else
        -- Never trigger a tier bounce from transient frame drops (which caused a
        -- drop -> recompile -> recover -> drop feedback loop). Respond only to
        -- real host thermal/battery pressure or minimized/PiP state.
        if host_therm_tier >= 2 then
            want_tier = math.max(want_tier, 2)
            live_gov_reason = "Thermal Guard"
        elseif host_therm_tier == 1 or gov_mode == "cool" or host_on_battery then
            want_tier = math.max(want_tier, 1)
            live_gov_reason = host_on_battery and "Battery Opt" or "Cool Guard"
        end
    end

    local now_t = mp.get_time()
    if want_tier > gov_tier then
        gov_tier = want_tier
        last_step_up_time = now_t
    elseif want_tier < gov_tier then
        if want_tier < 2 and gov_tier == 2 and (now_t - last_step_up_time) < 20.0 then
            -- 20-second cooldown prevents thermal oscillation & pipeline rebuilds
        else
            gov_tier = want_tier
        end
    end

    local is_hdr = sig_peak > 1.05
    local is_10bit = (pixfmt:find("10") ~= nil) or (pixfmt:find("p010") ~= nil) or (pixfmt:find("16") ~= nil)

    local deb = 0.0
    local det = 0.0
    local cas = 0.22
    local grn = 0.0

    if minimized then
        deb = 0.0; det = 0.0; cas = 0.0; grn = 0.0
    elseif perf_mode == "ECO" or pip_active then
        deb = 0.0; det = 0.0; cas = pip_active and 0.12 or 0.14; grn = 0.0
    else
        -- Hysteresis around BPP thresholds prevents oscillating deblock_amt on VBR streams
        local b = last_deb_bucket
        if b == nil then
            if live_bpp >= 0.14 then b = 0
            elseif live_bpp >= 0.09 then b = 1
            elseif live_bpp >= 0.06 then b = 2
            else b = 3 end
        else
            if b == 0 and live_bpp < 0.125 then b = 1
            elseif b == 1 and live_bpp >= 0.155 then b = 0
            elseif b == 1 and live_bpp < 0.078 then b = 2
            elseif b == 2 and live_bpp >= 0.102 then b = 1
            elseif b == 2 and live_bpp < 0.050 then b = 3
            elseif b == 3 and live_bpp >= 0.070 then b = 2
            end
        end
        last_deb_bucket = b
        deb = (b == 0 and 0.00) or (b == 1 and 0.22) or (b == 2 and 0.36) or 0.56
        if gov_tier >= 2 then deb = deb * 0.5 end

        if perf_mode == "MAX" then
            det = (gov_tier == 0) and 0.12 or ((gov_tier == 1) and 0.07 or 0.0)
            cas = (live_scale_ratio > 1.25) and 0.30 or ((live_scale_ratio > 1.02) and 0.24 or 0.16)
        else
            det = (gov_tier == 0) and 0.08 or 0.0
            cas = (live_scale_ratio > 1.25) and 0.24 or 0.18
        end
        if gov_tier >= 2 then cas = 0.14 end

        if gov_tier < 2 then
            grn = base_grain
            if (not is_10bit) and live_bpp < 0.075 and grn > 0 then
                grn = math.min(0.016, grn + 0.002)
            end
        end
    end

    live_deb_amt = deb
    live_grain_amt = grn

    if has_shader_opts then
        local eq_s = (minimized or hud_pic_bypass) and 0.0 or user_eq_sharp
        local opts_str = string.format(
            "deblock_amt=%.2f,cas_amt=%.2f,detail_lift=%.2f,grain_amt=%.3f,eq_sharp=%.2f",
            deb, cas, det, grn, eq_s
        )
        prev_shader_opts = set_prop_diff(prev_shader_opts, "glsl-shader-opts", opts_str, false)
    end

    -- Respect user's explicit deband & hdr-compute-peak choices and NEVER toggle
    -- pipeline-recompiling properties on VBR bitrate fluctuations mid-playback.
    if perf_mode ~= "ECO" then
        -- 4K >=50fps (>=380 MP/s) on battery or COOLING tier has only a 16.67ms frame budget;
        -- shedding 4-pass SSimDownscaler + deband keeps 0 dropped frames while staying active
        -- on 4K 24/30fps, 1440p, 1080p, and plugged-in AC.
        local mpix_s_gov = (vw > 0 and vh > 0 and fps > 0) and ((vw * vh * fps) / 1e6) or 0
        local high_rate_4k60_cool = (mpix_s_gov >= 380.0) and (gov_tier >= 1 or host_on_battery)

        local want_deband = user_deband_enabled
            and (not minimized)
            and (not pip_active)
            and (gov_tier < 2)
            and (not high_rate_4k60_cool)
        local deband_s = want_deband and "yes" or "no"
        prev_deband = set_prop_diff(prev_deband, "deband", deband_s, false)

        local want_peak = (user_hdr_peak_enabled and is_hdr and gov_tier == 0) and "yes" or "no"
        prev_peak = set_prop_diff(prev_peak, "hdr-compute-peak", want_peak, false)

        if gov_tier ~= prev_tier then
            sync_motion_cadence()
        end

        -- Zero-throttle neural guard: dynamically suspend ArtCNN when thermally pressured,
        -- minimized, or in PiP, then restore cleanly after cooldown.
        -- Guard against re-injecting shaders onto an explicitly cleared (Off) pipeline.
        local cur_shaders_now = mp.get_property_native("glsl-shaders")
        local shaders_empty = (type(cur_shaders_now) ~= "table") or (#cur_shaders_now == 0)
        if shaders_empty then
            suspended_artcnn_path = nil
            suspended_ssim_path = nil
        else
            local suspend_neural = minimized or pip_active or (gov_tier >= 2)
            if suspend_neural and suspended_artcnn_path == nil then
                for _, sp in ipairs(cur_shaders_now) do
                    if type(sp) == "string" and sp:lower():find("artcnn") then
                        suspended_artcnn_path = sp
                        mp.commandv("change-list", "glsl-shaders", "remove", sp)
                        break
                    end
                end
            elseif (not suspend_neural) and suspended_artcnn_path ~= nil then
                local already_present = false
                for _, sp in ipairs(cur_shaders_now) do
                    if sp == suspended_artcnn_path then
                        already_present = true
                        break
                    end
                end
                if not already_present then
                    mp.commandv("change-list", "glsl-shaders", "append", suspended_artcnn_path)
                end
                suspended_artcnn_path = nil
            end

            -- Zero-drop 4K60 / battery guard for 4-pass SSimDownscaler:
            -- drops back to lightweight 1-pass hermite when 4K >=50fps on battery/COOLING or gov_tier >= 2.
            local suspend_ssim = minimized or pip_active or (gov_tier >= 2) or high_rate_4k60_cool
            if suspend_ssim and suspended_ssim_path == nil then
                for _, sp in ipairs(cur_shaders_now) do
                    if type(sp) == "string" and sp:lower():find("ssim") then
                        suspended_ssim_path = sp
                        mp.commandv("change-list", "glsl-shaders", "remove", sp)
                        mp.set_property("dscale", "hermite")
                        break
                    end
                end
            elseif (not suspend_ssim) and suspended_ssim_path ~= nil then
                local already_present = false
                for _, sp in ipairs(cur_shaders_now) do
                    if sp == suspended_ssim_path then
                        already_present = true
                        break
                    end
                end
                if not already_present then
                    mp.set_property("dscale", "mitchell")
                    mp.set_property("linear-downscaling", "no")
                    mp.commandv("change-list", "glsl-shaders", "append", suspended_ssim_path)
                end
                suspended_ssim_path = nil
            end
        end
    end
end

local function cycle_governor_mode()
    if gov_mode == "auto" then
        gov_mode = "cool"
    elseif gov_mode == "cool" then
        gov_mode = "max"
    elseif gov_mode == "max" then
        gov_mode = "off"
    else
        gov_mode = "auto"
    end
    governor_tick()
    sync_motion_cadence()
    mp.osd_message("◈ Auto-Tune: " .. string.upper(gov_mode) .. " (" .. live_gov_reason .. ")", 2.2)
end

mp.add_forced_key_binding("g", "phaenna-cycle-governor", cycle_governor_mode)
mp.register_script_message("phaenna-set-governor", function(mode)
    if mode and mode ~= "" then
        gov_mode = mode
        governor_tick()
        sync_motion_cadence()
    end
end)
mp.register_script_message("phaenna-set-motion", function(mode)
    if mode and mode ~= "" then
        motion_mode = mode
        prev_sync = nil
        prev_interp = nil
        sync_motion_cadence()
    end
end)
local reduce_btn_refresh = nil
mp.register_script_message("phaenna-set-perf", function(p)
    if p and p ~= "" then
        perf_mode = p
        prev_shader_opts = nil
        prev_deband = nil
        governor_tick()
        sync_motion_cadence()
        if reduce_btn_refresh then reduce_btn_refresh() end
    end
end)
mp.register_script_message("phaenna-shaders-reset", function()
    suspended_artcnn_path = nil
    suspended_ssim_path = nil
    prev_shader_opts = nil
    prev_deband = nil
    governor_tick()
end)
mp.register_script_message("phaenna-set-deband", function(enabled_s)
    user_deband_enabled = (enabled_s == "1" or enabled_s == "true" or enabled_s == "yes")
    prev_deband = nil
    governor_tick()
end)
mp.register_script_message("phaenna-set-hdr-peak", function(enabled_s)
    user_hdr_peak_enabled = (enabled_s == "1" or enabled_s == "true" or enabled_s == "yes")
    prev_peak = nil
    governor_tick()
end)
mp.register_script_message("phaenna-set-eq-sharp", function(val_f, val_i)
    user_eq_sharp = tonumber(val_f or "0") or 0.0
    user_eq_sharp_int = tonumber(val_i or "0") or 0
    prev_shader_opts = nil
    governor_tick()
    if hud_visible then render_info_hud() end
end)
mp.register_script_message("phaenna-host-thermal", function(batt_s, pct_s, tier_s, temp_s, cpu_s, rss_s, watts_s)
    host_on_battery = (batt_s == "1" or batt_s == "true")
    host_batt_pct = tonumber(pct_s or "")
    host_therm_tier = tonumber(tier_s or "0") or 0
    host_temp_c = tonumber(temp_s or "")
    local c_val = tonumber(cpu_s or "")
    if c_val ~= nil then host_mpv_cpu_pct = c_val end
    local r_val = tonumber(rss_s or "")
    if r_val ~= nil then host_mpv_rss_mb = r_val end
    local w_val = tonumber(watts_s or "")
    if w_val ~= nil then host_heatpipe_w = w_val end
    governor_tick()
end)

mp.add_periodic_timer(2.0, governor_tick)
mp.observe_property("display-fps", "number", function()
    sync_motion_cadence()
end)
mp.register_event("file-loaded", function()
    smooth_bpp = nil
    last_deb_bucket = nil
    governor_tick()
    sync_motion_cadence()
end)

-- =============================================================================
-- Multi-Color Curated Bento Video Info HUD ([i] 6s / [I] Pinned 2Hz)
-- Active Presets + Dynamic Resource & Thermal Budget Bar Charts
-- =============================================================================
local hud_visible = false
local hud_pinned = false
local hud_tick_timer = nil
local hud_hide_timer = nil

local function fmt_clock(s)
    if not s or s < 0 then return "--:--" end
    local tot = math.floor(s)
    local h = math.floor(tot / 3600)
    local m = math.floor((tot % 3600) / 60)
    local sec = tot % 60
    if h > 0 then
        return string.format("%d:%02d:%02d", h, m, sec)
    end
    return string.format("%02d:%02d", m, sec)
end

local function clamp_pct(v)
    if v < 0 then return 0 end
    if v > 100 then return 100 end
    return math.floor(v + 0.5)
end

local function meter_color(pct)
    if pct >= 79 then return "&H5E3FF4&" end
    if pct >= 56 then return "&H24BFFB&" end
    return "&H99D334&"
end

local function fit_text(s, max_chars)
    local str = tostring(s or "")
    if max_chars <= 3 or #str <= max_chars then return str end
    return string.sub(str, 1, max_chars - 3) .. "..."
end

local function clip_tag(x0, y0, x1, y1)
    return string.format("\\clip(%d,%d,%d,%d)", math.floor(x0), math.floor(y0), math.floor(x1), math.floor(y1))
end

local function format_decode_status(hwdec_cur, sw_queue_on, recipe_lbl)
    local hw = tostring(hwdec_cur or ""):lower()
    if hw ~= "" and hw ~= "no" then
        if hw:find("videotoolbox") then return "GPU · VideoToolbox", "&H99D334&", "GPU" end
        if hw:find("vaapi") then return "GPU · VA-API", "&H99D334&", "GPU" end
        if hw:find("nvdec") or hw:find("cuda") then return "GPU · NVDEC", "&H99D334&", "GPU" end
        if hw:find("d3d11") then return "GPU · D3D11", "&H99D334&", "GPU" end
        if hw:find("vulkan") then return "GPU · Vulkan", "&H99D334&", "GPU" end
        return "Hardware (GPU)", "&H99D334&", "GPU"
    end
    if sw_queue_on then
        return "Smooth CPU Queue", "&HF8BD38&", "CPU Queue"
    end
    local rec = tostring(recipe_lbl or ""):lower()
    if rec:find("exact cpu") then
        return "Exact CPU (Ref)", "&H24BFFB&", "Exact CPU"
    end
    return "CPU Fallback", "&H24BFFB&", "CPU"
end

local function draw_meter(parts, x, y, label_w, bar_w, bar_h, pct, col, label, readout, clip_right)
    local p = clamp_pct(pct)
    local fill_w = math.floor((bar_w * p) / 100)
    if p > 0 and fill_w < 5 then fill_w = 5 end
    local t1 = math.floor(bar_w * 0.25)
    local t2 = math.floor(bar_w * 0.50)
    local t3 = math.floor(bar_w * 0.75)
    local bx = x + label_w
    -- Crisp high-contrast label clipped strictly before the track bar
    table.insert(parts, string.format(
        "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&HFAF4F0&}%s",
        x, y - 2, hud_fn, clip_tag(x, y - 6, bx - 6, y + bar_h + 10), label
    ))
    -- Track background
    table.insert(parts, string.format(
        "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H2B2420&\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
        bx, y + 1, bar_w, bar_w, bar_h, bar_h
    ))
    -- Dynamic fill
    if fill_w > 0 then
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d %d l 0 %d{\\p0}",
            bx, y + 1, col, fill_w, fill_w, bar_h, bar_h
        ))
    end
    -- Subtle 25% / 50% / 75% reference ticks
    table.insert(parts, string.format(
        "{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H100C09&\\1a&H60&\\p1}" ..
        "m %d 0 l %d 0 l %d %d l %d %d " ..
        "m %d 0 l %d 0 l %d %d l %d %d " ..
        "m %d 0 l %d 0 l %d %d l %d %d{\\p0}",
        bx, y + 1,
        t1, t1 + 1, t1 + 1, bar_h, t1, bar_h,
        t2, t2 + 1, t2 + 1, bar_h, t2, bar_h,
        t3, t3 + 1, t3 + 1, bar_h, t3, bar_h
    ))
    -- Fixed-column bold percentage + plain-English status label clipped inside column boundary
    local pct_x = bx + bar_w + 12
    local ro_x = pct_x + 54
    table.insert(parts, string.format(
        "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs17\\b1\\1c%s}%d%%",
        pct_x, y - 3, hud_fn, clip_tag(pct_x, y - 6, ro_x - 4, y + bar_h + 10), col, p
    ))
    if ro_x < clip_right - 12 then
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b0\\1c&HEDE7E2&}%s",
            ro_x, y - 2, hud_fn, clip_tag(ro_x, y - 6, clip_right, y + bar_h + 10), readout
        ))
    end
end

local function measure_vo_passes()
    local vp = mp.get_property_native("vo-passes")
    if not vp then return nil, nil, nil end
    local fresh = vp["fresh"]
    if type(fresh) ~= "table" then return nil, nil, nil end
    local total_ns = 0
    local shader_ns = 0
    local piceq_ns = 0
    for _, pass in ipairs(fresh) do
        local ns = (type(pass) == "table") and (pass["avg"] or pass["last"] or 0) or 0
        if ns > 0 then
            total_ns = total_ns + ns
            local d = tostring(pass["desc"] or ""):lower()
            if d:find("phaenna") or d:find("artcnn") or d:find("ssim") or d:find("anime4k") or d:find("user") or d:find("hook") then
                shader_ns = shader_ns + ns
            elseif d:find("sharpen") or d:find("color") or d:find("tone") or d:find("dither") then
                piceq_ns = piceq_ns + ns
            end
        end
    end
    if total_ns <= 0 then return nil, nil, nil end
    return total_ns / 1e6, shader_ns / 1e6, piceq_ns / 1e6
end

local function measure_picture_eq(mpix_s)
    local bri = math.floor((mp.get_property_number("brightness", 0) or 0) + 0.5)
    local con = math.floor((mp.get_property_number("contrast", 0) or 0) + 0.5)
    local sat = math.floor((mp.get_property_number("saturation", 0) or 0) + 0.5)
    local gam = math.floor((mp.get_property_number("gamma", 0) or 0) + 0.5)
    local hue = math.floor((mp.get_property_number("hue", 0) or 0) + 0.5)
    local shp_f = mp.get_property_number("sharpen", 0) or 0
    local native_shp = math.floor(shp_f * 50.0 + (shp_f >= 0 and 0.5 or -0.5))
    local fused_shp = (native_shp == 0 and user_eq_sharp_int ~= 0)
    local shp = (native_shp ~= 0) and native_shp or user_eq_sharp_int

    local deltas = {}
    if bri ~= 0 then table.insert(deltas, string.format("B%+d", bri)) end
    if con ~= 0 then table.insert(deltas, string.format("C%+d", con)) end
    if sat ~= 0 then table.insert(deltas, string.format("S%+d", sat)) end
    if gam ~= 0 then table.insert(deltas, string.format("G%+d", gam)) end
    if hue ~= 0 then table.insert(deltas, string.format("H%+d", hue)) end
    if shp ~= 0 then table.insert(deltas, string.format("Sh%+d", shp)) end

    local active_color = (bri ~= 0 or con ~= 0 or sat ~= 0 or gam ~= 0 or hue ~= 0)
    local active_native_sharpen = (native_shp ~= 0)
    local cost_pct = 0
    local detail = "Pass-through"
    if hud_pic_bypass then
        cost_pct = 0
        detail = "Bypassed"
    elseif not active_color and shp == 0 then
        cost_pct = 0
        detail = "Neutral (0%)"
    else
        local res_scale = math.max(0.55, math.min(2.2, mpix_s / 124.0))
        if active_color then cost_pct = cost_pct + 2.5 * math.min(1.5, res_scale) end
        if active_native_sharpen then
            -- Separate mpv unsharp-mask pass (only when fused GLSL shader is inactive)
            cost_pct = cost_pct + (5.5 + math.min(4.0, math.abs(native_shp) * 0.15)) * res_scale
        elseif fused_shp then
            -- Folded into 5-tap fused RCAS pass: virtually zero extra GPU pass cost
            cost_pct = cost_pct + 1.0
        end
        detail = table.concat(deltas, " ")
    end
    return clamp_pct(cost_pct), detail, active_native_sharpen
end

local function hide_info_hud()
    hud_visible = false
    hud_pinned = false
    if hud_tick_timer then hud_tick_timer:kill(); hud_tick_timer = nil end
    if hud_hide_timer then hud_hide_timer:kill(); hud_hide_timer = nil end
    hud_ov:remove()
end

local function render_info_hud()
    if not hud_visible then
        hud_ov:remove()
        return
    end
    local mtitle = esc_ass(mp.get_property("media-title", title))
    if #mtitle > 66 then mtitle = string.sub(mtitle, 1, 63) .. "..." end

    local pos = mp.get_property_number("time-pos", 0) or 0
    local dur = mp.get_property_number("duration", 0) or 0
    local pct = mp.get_property_number("percent-pos", 0) or 0
    local spd = mp.get_property_number("speed", 1.0) or 1.0
    local vw = mp.get_property_number("width", 0) or 0
    local vh = mp.get_property_number("height", 0) or 0
    local fps = mp.get_property_number("estimated-vf-fps", 0) or 0
    if fps <= 0 then fps = mp.get_property_number("container-fps", 30) or 30 end
    local disp_fps = mp.get_property_number("display-fps", 60) or 60
    local vcodec = esc_ass(mp.get_property("video-codec", "—")):upper()
    local vbit = mp.get_property_number("video-bitrate", 0) or 0
    local hwdec = esc_ass(mp.get_property("hwdec-current", ""))
    local hw_on = (hwdec ~= "" and hwdec ~= "no")
    local sw_queue_on = mp.get_property_bool("vd-queue-enable", false)
    local drops = (mp.get_property_number("decoder-frame-drop-count", 0) or 0) + (mp.get_property_number("frame-drop-count", 0) or 0)
    local cm = esc_ass(mp.get_property("video-params/colormatrix", "auto"))

    local sr = mp.get_property_number("audio-params/samplerate", 0) or 0
    local ch_n = mp.get_property_number("audio-params/channel-count", 2) or 2
    local vol = mp.get_property_number("volume", 100) or 100
    local muted = mp.get_property_bool("mute", false)
    local glsl_list = mp.get_property_native("glsl-shaders")
    local glsl_count = 0
    if type(glsl_list) == "table" then
        for _, sp in ipairs(glsl_list) do
            local low = type(sp) == "string" and sp:lower() or ""
            -- Do not count <=1080p gated upscalers as active passes on 1440p/4K streams.
            if not (vh > 1080 and low:find("_1080p")) then
                glsl_count = glsl_count + 1
            end
        end
    end
    local deband_on = mp.get_property_bool("deband", false)
    local scaler_live = esc_ass(mp.get_property("scale", hud_scaler_lbl))
    local interp_on = mp.get_property_bool("interpolation", false)

    local c_dur = mp.get_property_number("demuxer-cache-duration", 0) or 0
    local c_spd = mp.get_property_number("cache-speed", 0) or 0
    local c_bytes = 0
    local cst = mp.get_property_native("demuxer-cache-state")
    if cst and cst["total-bytes"] then c_bytes = cst["total-bytes"] end
    local max_buf_bytes = mp.get_property_number("demuxer-max-bytes", 167772160) or 167772160
    if max_buf_bytes <= 0 then max_buf_bytes = 167772160 end

    local chap = esc_ass(mp.get_property("chapter-metadata/by-key/title", ""))
    if #chap > 28 then chap = string.sub(chap, 1, 25) .. "..." end

    local is_sprout = (hud_ui_mode == "sprout")
    local q_tag = (vh >= 2160 and "4K UHD") or (vh >= 1440 and "1440p QHD") or (vh >= 1080 and "1080p FHD") or (vh >= 720 and "720p HD") or "Stream"
    local win_badge = pip_active and "PIP FLOAT" or (mp.get_property_bool("fullscreen", false) and "FULLSCREEN" or "WINDOWED")
    local pin_badge = hud_pinned and "PINNED" or "AUTO-HIDE"
    local gov_badge = governor_tier_badge()
    local hw_lbl, hw_col, cpu_decode_tag = format_decode_status(hwdec, sw_queue_on, hud_decode_lbl)
    local drop_col = (drops > 0) and "&H24BFFB&" or "&H99D334&"
    if drops >= 15 then drop_col = "&H5E3FF4&" end
    local vol_str = muted and "Muted" or string.format("%d%%", math.floor(vol))

    -- Plain-English video codec, bitrate, fps & color range
    local clean_codec = vcodec:gsub("^GOOGLE ", ""):gsub("^FFMPEG ", ""):gsub("^LIBDAV1D", "AV1"):gsub("^AOM%-AV1", "AV1"):gsub("^H264$", "H.264"):gsub("^HEVC$", "H.265")
    if #clean_codec > 12 then clean_codec = string.sub(clean_codec, 1, 12) end
    local vbit_s = (vbit > 0) and string.format("%.1f Mbps", vbit / 1000000.0) or "Adaptive"
    local fps_near_int = math.abs(fps - math.floor(fps + 0.5)) < 0.08
    local fps_str = fps_near_int and string.format("%d fps", math.floor(fps + 0.5)) or string.format("%.2f fps", fps)
    local sig_peak = mp.get_property_number("video-params/sig-peak", 1.0) or 1.0
    local color_range_lbl = (sig_peak > 1.05 or cm:lower():find("2020")) and "HDR" or "SDR"
    local drops_lbl = (drops == 0) and "Smooth (0 drops)" or ((drops == 1) and "1 drop" or string.format("%d drops", drops))

    -- Plain-English Auto-Tune & Power labels
    local autotune_detail
    if gov_mode == "off" then
        autotune_detail = "Manual (Off)"
    elseif gov_mode == "cool" then
        autotune_detail = "Cool Mode"
    elseif gov_mode == "max" then
        autotune_detail = "Max Quality Lock"
    else
        autotune_detail = "Active · " .. (live_cadence_on and "Smooth Sync" or "Native Rate")
    end
    local gov_col = (gov_tier == 0) and "&H99D334&" or ((gov_tier == 1) and "&H24BFFB&" or "&HF8BD38&")
    local host_pwr_lbl = (host_on_battery and ("Battery" .. (host_batt_pct and (" " .. host_batt_pct .. "%") or "")) or "Plugged In")
        .. (host_temp_c and string.format(" · %.0f°C", host_temp_c) or "")
        .. (host_heatpipe_w and string.format(" · %.1fW", host_heatpipe_w) or "")
    local ch_lbl = (ch_n <= 1 and "Mono") or (ch_n == 2 and "Stereo") or (string.format("%dch", ch_n))

    -- Live subtitle status for Sprout mode (falls back to configured label)
    local live_sub_lbl = esc_ass(hud_sub_lbl)
    local sub_vis = mp.get_property_bool("sub-visibility", false)
    local sub_track_lang = mp.get_property("current-tracks/sub/lang", "")
    local sub_track_title = mp.get_property("current-tracks/sub/title", "")
    if sub_vis and (sub_track_title ~= "" or sub_track_lang ~= "") then
        live_sub_lbl = esc_ass((sub_track_title ~= "" and sub_track_title) or sub_track_lang)
        if #live_sub_lbl > 24 then live_sub_lbl = string.sub(live_sub_lbl, 1, 21) .. "..." end
    elseif not sub_vis and mp.get_property_number("sid", 0) == 0 then
        if live_sub_lbl == "" then live_sub_lbl = "Off" end
    end

    -- Dynamic Resource & Thermal Budget calculations
    local mpix_s = (vw > 0 and vh > 0 and fps > 0) and ((vw * vh * fps) / 1e6) or 62.2
    local piceq_pct, _, piceq_sharp = measure_picture_eq(mpix_s)
    if is_sprout then
        piceq_pct = 0
        piceq_sharp = false
    end

    -- 1. CPU / Decode budget (real /proc or ps CPU% when available, else throughput model)
    local codec_w = 1.0
    if vcodec:find("AV1") or vcodec:find("AV01") then codec_w = 1.45
    elseif vcodec:find("VP9") then codec_w = 1.15
    elseif vcodec:find("HEVC") or vcodec:find("H265") then codec_w = 1.10
    elseif vcodec:find("H264") or vcodec:find("AVC") then codec_w = 0.78 end
    local cpu_pct
    if host_mpv_cpu_pct ~= nil then
        cpu_pct = clamp_pct(host_mpv_cpu_pct)
    else
        local raw_cpu = hw_on and (6.0 + (mpix_s / 500.0) * 14.0) or (10.0 + (mpix_s / 500.0) * 68.0 * codec_w)
        cpu_pct = clamp_pct(raw_cpu)
    end
    local cpu_word = (cpu_pct >= 79 and "Heavy") or (cpu_pct >= 56 and "Busy") or (cpu_pct >= 25 and "Normal") or "Light"
    local cpu_readout = string.format("%s (%s)", cpu_word, cpu_decode_tag)

    -- 2. GPU / Graphics budget (real vo-passes GPU ms vs frame deadline, or analytical fallback)
    local total_ms, shader_ms, _ = measure_vo_passes()
    local frame_budget_ms = 1000.0 / math.max(fps, 24.0)
    local gpu_pct
    if total_ms ~= nil and total_ms > 0.05 then
        local gpu_work_ms = (shader_ms and shader_ms > 0.05) and total_ms or total_ms
        gpu_pct = clamp_pct((gpu_work_ms / frame_budget_ms) * 100.0)
    else
        local res_f = math.max(0.55, math.min(2.3, mpix_s / 124.0))
        local est = 10.0
        if glsl_count >= 3 then est = est + 34.0 * res_f
        elseif glsl_count == 2 then est = est + 18.0 * res_f
        elseif glsl_count == 1 then est = est + 7.0 * res_f end
        if deband_on then est = est + 8.0 * res_f end
        if interp_on then est = est + 12.0 * res_f end
        if scaler_live:find("ewa") then est = est + 10.0 * res_f end
        if piceq_sharp then est = est + 6.0 * res_f end
        gpu_pct = clamp_pct(est)
    end
    local gpu_word = (gpu_pct >= 79 and "Heavy") or (gpu_pct >= 56 and "Busy") or (gpu_pct >= 25 and "Normal") or "Light"
    local gpu_readout
    if is_sprout then
        if glsl_count == 0 then
            gpu_readout = "Off (Battery Saver)"
        else
            gpu_readout = string.format("%s (Auto)", gpu_word)
        end
    else
        if glsl_count == 0 then
            gpu_readout = "Off (Original)"
        elseif glsl_count == 1 then
            gpu_readout = string.format("%s (1 shader)", gpu_word)
        else
            gpu_readout = string.format("%s (%d shaders)", gpu_word, glsl_count)
        end
    end

    -- 3. Left-bottom meter: Savage = Picture EQ, Sprout = Smoothness (frame pacing)
    local piceq_readout
    if hud_pic_bypass then
        piceq_readout = "Bypassed"
    elseif piceq_pct == 0 then
        piceq_readout = "Neutral (Off)"
    else
        piceq_readout = esc_ass(hud_pic_preset)
    end
    local smooth_pct = clamp_pct(100 - math.min(60, drops * 2))
    local smooth_col = (smooth_pct >= 90 and "&H99D334&") or ((smooth_pct >= 72 and "&H24BFFB&") or "&H5E3FF4&")
    local smooth_readout = (drops == 0) and "Smooth (0 drops)" or ((drops <= 5) and string.format("Good (%d drops)", drops) or string.format("Drops (%d)", drops))

    -- 4. Thermal Budget (combines hwmon hotspot °C + Apple Silicon Heatpipe Power W when present)
    local therm_pct, therm_readout
    local temp_pct = host_temp_c and clamp_pct(((host_temp_c - 30.0) / 65.0) * 100.0) or nil
    local watt_pct = host_heatpipe_w and clamp_pct((host_heatpipe_w / 14.0) * 100.0) or nil
    if watt_pct ~= nil then
        therm_pct = math.max(temp_pct or 0, watt_pct)
        local t_word = (host_heatpipe_w >= 10.5 or (host_temp_c and host_temp_c >= 80.0)) and "Hot"
            or ((host_heatpipe_w >= 6.5 or (host_temp_c and host_temp_c >= 65.0)) and "Warm" or "Cool")
        therm_readout = string.format("%s · %.1fW", t_word, host_heatpipe_w)
    elseif temp_pct ~= nil then
        therm_pct = temp_pct
        local t_word = (host_temp_c >= 82.0) and "Hot" or ((host_temp_c >= 68.0) and "Warm" or "Cool")
        therm_readout = string.format("%s · %.0f°C", t_word, host_temp_c)
    else
        local tier_base = (host_therm_tier == 3 and 92) or (host_therm_tier == 2 and 76) or (host_therm_tier == 1 and 52) or math.floor(cpu_pct * 0.45 + gpu_pct * 0.45)
        therm_pct = clamp_pct(tier_base)
        local t_word = (therm_pct >= 79 and "Hot") or (therm_pct >= 56 and "Warm") or "Cool"
        therm_readout = string.format("%s · %s", t_word, host_on_battery and "Battery" or "Plugged In")
    end

    -- 5. Memory usage (scaled against realistic device RAM budget, not forward cache cap!)
    local c_mib = c_bytes / 1048576.0
    local ram_budget_mb = math.max(1024, math.min(4096, math.floor(host_ram_gb * 256)))
    local mem_used_mb = (host_mpv_rss_mb ~= nil and host_mpv_rss_mb > 0) and host_mpv_rss_mb or math.floor(c_mib + 180)
    local mem_pct = clamp_pct((mem_used_mb / ram_budget_mb) * 100.0)
    local mem_word = (mem_pct >= 79 and "High") or (mem_pct >= 56 and "Moderate") or "Light"
    local ram_readout = string.format("%s (%d MB)", mem_word, mem_used_mb)

    -- 6. Overall System Load
    local total_pct
    if is_sprout then
        total_pct = clamp_pct(cpu_pct * 0.40 + gpu_pct * 0.40 + therm_pct * 0.20)
    else
        total_pct = clamp_pct(cpu_pct * 0.36 + gpu_pct * 0.36 + piceq_pct * 0.12 + therm_pct * 0.16)
    end
    local total_lbl = (total_pct >= 79 and "Heavy") or (total_pct >= 56 and "Busy") or (total_pct >= 32 and "Normal") or "Smooth"

    local buf_health = (c_dur >= 12.0) and "Smooth" or ((c_dur >= 3.0) and "Fair" or "Buffering")
    local buf_col = (c_dur >= 12.0) and "&H99D334&" or ((c_dur >= 3.0) and "&H24BFFB&" or "&H5E3FF4&")
    local chap_line = (chap ~= "") and chap or "Continuous Playback"

    -- Aspect-ratio locked 1:1 virtual coordinate space so libass fonts never inflate in tiled/portrait windows
    local osd_w = mp.get_property_number("osd-width", 1280) or 1280
    local osd_h = mp.get_property_number("osd-height", 720) or 720
    if osd_w <= 0 or osd_h <= 0 then osd_w, osd_h = 1280, 720 end
    local aspect = math.max(0.55, math.min(2.40, osd_w / osd_h))
    local compact = (aspect < 1.35)

    local res_x, res_y, card_w, card_h, card_x, card_y, pad
    if compact then
        card_h = 650
        res_x = 800
        res_y = math.floor(res_x / aspect + 0.5)
        if res_y < card_h + 44 then
            local k = (card_h + 44) / res_y
            res_x = math.floor(res_x * k + 0.5)
            res_y = card_h + 44
        end
        card_w = math.min(res_x - 32, 768)
        card_x = math.floor((res_x - card_w) / 2)
        card_y = 20
        pad = 22
    else
        res_y = 720
        res_x = math.max(972, math.min(1728, math.floor(res_y * aspect + 0.5)))
        card_w = math.min(res_x - 48, 1200)
        card_h = 508
        card_x = math.floor((res_x - card_w) / 2)
        card_y = 20
        pad = 24
    end
    hud_ov.res_x = res_x
    hud_ov.res_y = res_y

    local ix = card_x + pad
    local iw = card_w - pad * 2
    local ir = ix + iw
    local prog_w = math.max(8, math.floor(iw * math.min(1.0, math.max(0.0, pct / 100.0))))

    -- Clean, plain-English preset & pipeline rows (distinct for Sprout vs Savage)
    local mode_badge = (is_sprout and "SPROUT · " or "SAVAGE · ") .. string.upper(esc_ass(hud_mode_lbl))
    local mode_preset_line
    if is_sprout then
        if hud_mode_lbl == "Eco" then
            mode_preset_line = "Eco (Cool & Battery)"
        elseif hud_mode_lbl == "Quality" then
            mode_preset_line = "Quality (Sharpest)"
        else
            mode_preset_line = "Balanced (Everyday)"
        end
    else
        if hud_profile_lbl ~= nil and hud_profile_lbl ~= "" then
            mode_preset_line = string.format("%s · %s", esc_ass(hud_mode_lbl), esc_ass(hud_profile_lbl))
        elseif hud_mode_lbl == "Quality" then
            mode_preset_line = "Quality · Sharp Upscaling"
        elseif hud_mode_lbl == "Eco" then
            mode_preset_line = "Eco · Battery Saver"
        else
            mode_preset_line = string.format("%s · Everyday", esc_ass(hud_mode_lbl))
        end
    end
    local shader_preset_line
    if is_sprout then
        shader_preset_line = esc_ass(hud_shader_preset)
    elseif glsl_count == 0 then
        shader_preset_line = "Off (Original Video)"
    else
        shader_preset_line = string.format("%s (%d active)", esc_ass(hud_shader_preset), glsl_count)
    end
    local pic_preset_line = esc_ass(hud_pic_preset)
    if hud_pic_bypass then
        pic_preset_line = pic_preset_line .. " (Bypassed)"
    elseif piceq_pct == 0 and hud_pic_preset == "Neutral" then
        pic_preset_line = "Neutral (Off)"
    end
    local audio_preset_line = is_sprout
        and string.format("%s · %s", esc_ass(hud_audio_preset), vol_str)
        or string.format("%s · %s · %s", esc_ass(hud_audio_preset), ch_lbl, vol_str)
    local pipeline_row_lbl, pipeline_row_val
    if is_sprout then
        pipeline_row_lbl = "Interface"
        pipeline_row_val = "Sprout (Simple Mode)"
    else
        pipeline_row_lbl = "Pipeline "
        if glsl_count == 0 and not deband_on then
            pipeline_row_val = "Original Video"
        else
            local deb_s = deband_on and "Anti-Banding ON" or "Clean"
            local sh_s = (glsl_count == 1) and "1 Shader" or string.format("%d Shaders", glsl_count)
            pipeline_row_val = string.format("%s · %s", deb_s, sh_s)
        end
    end

    local parts = {}
    local cx0, cy0, cx1, cy1 = card_x, card_y, card_x + card_w, card_y + card_h
    -- Glass Bento Card
    table.insert(parts, string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H100C09&\\1a&H16&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}", cx0, cy0, cx1, cy0, cx1, cy1, cx0, cy1))
    table.insert(parts, string.format("{\\an7\\pos(0,0)\\bord2\\1a&HFF&\\3c&HF8BD38&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}", cx0, cy0, cx1, cy0, cx1, cy1, cx0, cy1))

    -- Header & Playback Progress (clipped inside card inner bounds)
    local hdr_clip = clip_tag(ix, cy0, ir, cy1)
    if compact then
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&HF8BD38&}◈ PHAENNA INFO HUD  " ..
            "{\\1c&H24BFFB&}[%s] {\\1c&H99D334&}[%s] {\\1c&HF8BD38&}[%s] {\\1c%s}[%s]",
            ix, cy0 + 14, hud_fn, hdr_clip, q_tag, win_badge, mode_badge, gov_col, gov_badge
        ))
    else
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs16\\b1\\1c&HF8BD38&}◈ PHAENNA INFO HUD   " ..
            "{\\1c&H24BFFB&}[%s]  {\\1c&H99D334&}[%s]  {\\1c&HF8BD38&}[%s]  {\\1c&HFA8BA7&}[%s]  {\\1c%s}[%s]",
            ix, cy0 + 14, hud_fn, hdr_clip, q_tag, win_badge, mode_badge, pin_badge, gov_col, gov_badge
        ))
    end
    local title_max = compact and 52 or 76
    table.insert(parts, string.format(
        "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs%d\\b1\\1c&HFAF4F0&}%s",
        ix, cy0 + 40, hud_fn, hdr_clip, compact and 19 or 21, fit_text(mtitle, title_max)
    ))
    table.insert(parts, string.format(
        "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\1c&HC8B8A4&}%s / %s (%d%%)  ·  Speed %.2fx  ·  Chapter: {\\1c&HFAF4F0&}%s",
        ix, cy0 + 68, hud_fn, hdr_clip, fmt_clock(pos), fmt_clock(dur), math.floor(pct), spd, fit_text(chap_line, compact and 24 or 38)
    ))
    table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H2B2420&\\p1}m 0 0 l %d 0 l %d 6 l 0 6{\\p0}", ix, cy0 + 92, iw, iw))
    table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&HF8BD38&\\p1}m 0 0 l %d 0 l %d 6 l 0 6{\\p0}", ix, cy0 + 92, prog_w, prog_w))

    local function add_kv(x, y, x_right, lbl, val_col, val_txt, max_c)
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\1c&HC8B8A4&}%s: {\\1c%s}%s",
            x, y, hud_fn, clip_tag(x, y - 4, x_right, y + 22), lbl, val_col, fit_text(val_txt, max_c)
        ))
    end

    if compact then
        -- Compact / Tiled Layout: Row 1 = 2 clean columns (Video & Stream | System & Health)
        local gap = 20
        local col_w = math.floor((iw - gap) / 2)
        local lx, lr = ix, ix + col_w
        local rx, rr = ix + col_w + gap, ir
        local y1 = cy0 + 112

        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&HF8BD38&}▶ VIDEO & STREAM", lx, y1, hud_fn, clip_tag(lx, y1 - 4, lr, y1 + 22)))
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\1c&HC8B8A4&}Quality  : {\\1c&HFAF4F0&\\b1}%s{\\b0\\1c&HC8B8A4&} · %dx%d", lx, y1 + 22, hud_fn, clip_tag(lx, y1 + 18, lr, y1 + 44), q_tag, vw, vh))
        add_kv(lx, y1 + 44, lr, "Format   ", "&H24BFFB&", string.format("%s · %s", clean_codec, vbit_s), 26)
        add_kv(lx, y1 + 66, lr, "Motion   ", "&H99D334&", string.format("%s (%.0fHz)", fps_str, disp_fps), 26)
        add_kv(lx, y1 + 88, lr, "Playback ", drop_col, string.format("%s · %s", drops_lbl, color_range_lbl), 26)

        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&H24BFFB&}◆ SYSTEM & HEALTH", rx, y1, hud_fn, clip_tag(rx, y1 - 4, rr, y1 + 22)))
        add_kv(rx, y1 + 22, rr, "Decoding ", hw_col, hw_lbl, 34)
        add_kv(rx, y1 + 44, rr, "Auto-Tune", gov_col, autotune_detail, 34)
        add_kv(rx, y1 + 66, rr, "Power    ", "&HF8BD38&", host_pwr_lbl, 36)
        add_kv(rx, y1 + 88, rr, pipeline_row_lbl, "&HFAF4F0&", pipeline_row_val, 36)

        -- Divider 1
        local div1_y = y1 + 116
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H362E28&\\p1}m 0 0 l %d 0 l %d 1 l 0 1{\\p0}", ix, div1_y, iw, iw))

        -- Row 2 = Active Presets (2x2 clean grid)
        local y2 = div1_y + 10
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&HFA8BA7&}◈ ACTIVE PRESETS", lx, y2, hud_fn, hdr_clip))
        add_kv(lx, y2 + 22, lr, "Mode     ", "&HFAF4F0&", mode_preset_line, 34)
        if is_sprout then
            add_kv(lx, y2 + 44, lr, "Visuals  ", "&HF8BD38&", shader_preset_line, 34)
            add_kv(rx, y2 + 22, rr, "Subtitles", "&H99D334&", live_sub_lbl, 34)
            add_kv(rx, y2 + 44, rr, "Sound    ", "&H24BFFB&", audio_preset_line, 36)
        else
            add_kv(lx, y2 + 44, lr, "Shaders  ", "&HF8BD38&", shader_preset_line, 34)
            add_kv(rx, y2 + 22, rr, "Picture  ", "&H99D334&", pic_preset_line, 34)
            add_kv(rx, y2 + 44, rr, "Sound    ", "&H24BFFB&", audio_preset_line, 36)
        end

        -- Divider 2
        local div2_y = y2 + 74
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H362E28&\\p1}m 0 0 l %d 0 l %d 1 l 0 1{\\p0}", ix, div2_y, iw, iw))

        -- Row 3 = Live Resource & Thermal Budget (dedicated device line + 6 full-width stacked meters)
        local y3 = div2_y + 10
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&H99D334&}▣ LIVE RESOURCE & THERMAL BUDGET",
            ix, y3, hud_fn, hdr_clip
        ))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs14\\b0\\1c&HC8B8A4&}%s",
            ix, y3 + 21, hud_fn, hdr_clip, fit_text(device_lbl, 76)
        ))

        local my = y3 + 48
        local m_step = 30
        local m_lbl_w = 136
        local m_bar_w = math.max(140, iw - m_lbl_w - 260)
        draw_meter(parts, ix, my, m_lbl_w, m_bar_w, 13, cpu_pct, meter_color(cpu_pct), "CPU / Decode", cpu_readout, ir)
        if is_sprout then
            draw_meter(parts, ix, my + m_step, m_lbl_w, m_bar_w, 13, gpu_pct, meter_color(gpu_pct), "Graphics", gpu_readout, ir)
            draw_meter(parts, ix, my + m_step * 2, m_lbl_w, m_bar_w, 13, smooth_pct, smooth_col, "Smoothness", smooth_readout, ir)
        else
            draw_meter(parts, ix, my + m_step, m_lbl_w, m_bar_w, 13, gpu_pct, meter_color(gpu_pct), "GPU Shaders", gpu_readout, ir)
            draw_meter(parts, ix, my + m_step * 2, m_lbl_w, m_bar_w, 13, piceq_pct, meter_color(piceq_pct), "Picture EQ", piceq_readout, ir)
        end
        draw_meter(parts, ix, my + m_step * 3, m_lbl_w, m_bar_w, 13, therm_pct, meter_color(therm_pct), "Thermal", therm_readout, ir)
        draw_meter(parts, ix, my + m_step * 4, m_lbl_w, m_bar_w, 13, mem_pct, meter_color(mem_pct), "Memory", ram_readout, ir)
        draw_meter(parts, ix, my + m_step * 5, m_lbl_w, m_bar_w, 13, total_pct, meter_color(total_pct), "Overall Load", total_lbl, ir)

        -- Row 4 = Buffer Ahead Bar (no emoji)
        local by = my + m_step * 6 + 10
        local buf_text_w = 264
        local buf_bx = ix + buf_text_w
        local buf_track_w = math.max(120, iw - buf_text_w)
        local buf_w = math.max(12, math.floor(buf_track_w * math.min(1.0, c_dur / 60.0)))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c%s}▸ Buffer: {\\b0\\1c&HFAF4F0&}%.0fs ready · {\\b1\\1c%s}%s",
            ix, by, hud_fn, clip_tag(ix, by - 4, buf_bx - 8, by + 22), buf_col, c_dur, buf_col, buf_health
        ))
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H2B2420&\\p1}m 0 0 l %d 0 l %d 10 l 0 10{\\p0}", buf_bx, by + 4, buf_track_w, buf_track_w))
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d 10 l 0 10{\\p0}", buf_bx, by + 4, buf_col, buf_w, buf_w))

        -- Footer Divider & Compact Keys
        local fy = by + 30
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H362E28&\\p1}m 0 0 l %d 0 l %d 1 l 0 1{\\p0}", ix, fy, iw, iw))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs14\\1c&HC8B8A4&}Keys: {\\1c&HF8BD38&}[i] Hide  [I] Pin  " ..
            "{\\1c&H99D334&}[p] Float  [P] Corner  {\\1c&H24BFFB&}[g] Tune  [f] Full  {\\1c&HFA8BA7&}[F1] Stats",
            ix, fy + 10, hud_fn, hdr_clip
        ))
    else
        -- Wide Layout: 3 balanced columns + 2x3 meters, all clipped inside card bounds
        local gap = 16
        local c1_w = math.floor((iw - gap * 2) * 0.31)
        local c2_w = math.floor((iw - gap * 2) * 0.35)
        local c1_x, c1_r = ix, ix + c1_w
        local c2_x, c2_r = c1_r + gap, c1_r + gap + c2_w
        local c3_x, c3_r = c2_r + gap, ir
        local y1 = cy0 + 114

        -- Col 1: Video & Stream
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&HF8BD38&}▶ VIDEO & STREAM", c1_x, y1, hud_fn, clip_tag(c1_x, y1 - 4, c1_r, y1 + 22)))
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\1c&HC8B8A4&}Quality  : {\\1c&HFAF4F0&\\b1}%s{\\b0\\1c&HC8B8A4&} · %dx%d", c1_x, y1 + 24, hud_fn, clip_tag(c1_x, y1 + 20, c1_r, y1 + 46), q_tag, vw, vh))
        add_kv(c1_x, y1 + 46, c1_r, "Format   ", "&H24BFFB&", string.format("%s · %s", clean_codec, vbit_s), 28)
        add_kv(c1_x, y1 + 68, c1_r, "Motion   ", "&H99D334&", string.format("%s (%.0fHz display)", fps_str, disp_fps), 28)
        add_kv(c1_x, y1 + 90, c1_r, "Playback ", drop_col, string.format("%s · %s", drops_lbl, color_range_lbl), 28)

        -- Col 2: Active Presets
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&HFA8BA7&}◈ ACTIVE PRESETS", c2_x, y1, hud_fn, clip_tag(c2_x, y1 - 4, c2_r, y1 + 22)))
        add_kv(c2_x, y1 + 24, c2_r, "Mode     ", "&HFAF4F0&", mode_preset_line, 32)
        if is_sprout then
            add_kv(c2_x, y1 + 46, c2_r, "Visuals  ", "&HF8BD38&", shader_preset_line, 32)
            add_kv(c2_x, y1 + 68, c2_r, "Subtitles", "&H99D334&", live_sub_lbl, 32)
            add_kv(c2_x, y1 + 90, c2_r, "Sound    ", "&H24BFFB&", audio_preset_line, 32)
        else
            add_kv(c2_x, y1 + 46, c2_r, "Shaders  ", "&HF8BD38&", shader_preset_line, 32)
            add_kv(c2_x, y1 + 68, c2_r, "Picture  ", "&H99D334&", pic_preset_line, 32)
            add_kv(c2_x, y1 + 90, c2_r, "Sound    ", "&H24BFFB&", audio_preset_line, 32)
        end

        -- Col 3: System & Health (no lightning emoji)
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\b1\\1c&H24BFFB&}◆ SYSTEM & HEALTH", c3_x, y1, hud_fn, clip_tag(c3_x, y1 - 4, c3_r, y1 + 22)))
        add_kv(c3_x, y1 + 24, c3_r, "Decoding ", hw_col, hw_lbl, 28)
        add_kv(c3_x, y1 + 46, c3_r, "Auto-Tune", gov_col, autotune_detail, 28)
        add_kv(c3_x, y1 + 68, c3_r, "Power    ", "&HF8BD38&", host_pwr_lbl, 28)
        add_kv(c3_x, y1 + 90, c3_r, pipeline_row_lbl, "&HFAF4F0&", pipeline_row_val, 28)

        -- Divider
        local div_y = cy0 + 236
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H362E28&\\p1}m 0 0 l %d 0 l %d 1 l 0 1{\\p0}", ix, div_y, iw, iw))

        -- Dynamic Resource & Thermal Budget Bar Charts (single clipped header line, never wraps)
        local dev_max = math.max(36, math.floor((iw - 340) / 8))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs16\\b1\\1c&H99D334&}▣ LIVE RESOURCE & THERMAL BUDGET   " ..
            "{\\b0\\fs14\\1c&HC8B8A4&}(%s)",
            ix, div_y + 12, hud_fn, clip_tag(ix, div_y + 8, ir, div_y + 34), fit_text(device_lbl, dev_max)
        ))

        local m_gap = 24
        local m_col_w = math.floor((iw - m_gap) / 2)
        local mx1, mr1 = ix, ix + m_col_w
        local mx2, mr2 = mr1 + m_gap, ir
        local m_lbl_w = 128
        local m_bar_w = math.max(96, math.min(180, m_col_w - m_lbl_w - 220))
        local my = div_y + 50

        draw_meter(parts, mx1, my, m_lbl_w, m_bar_w, 14, cpu_pct, meter_color(cpu_pct), "CPU / Decode", cpu_readout, mr1)
        if is_sprout then
            draw_meter(parts, mx1, my + 38, m_lbl_w, m_bar_w, 14, gpu_pct, meter_color(gpu_pct), "Graphics", gpu_readout, mr1)
            draw_meter(parts, mx1, my + 76, m_lbl_w, m_bar_w, 14, smooth_pct, smooth_col, "Smoothness", smooth_readout, mr1)
        else
            draw_meter(parts, mx1, my + 38, m_lbl_w, m_bar_w, 14, gpu_pct, meter_color(gpu_pct), "GPU Shaders", gpu_readout, mr1)
            draw_meter(parts, mx1, my + 76, m_lbl_w, m_bar_w, 14, piceq_pct, meter_color(piceq_pct), "Picture EQ", piceq_readout, mr1)
        end

        draw_meter(parts, mx2, my, m_lbl_w, m_bar_w, 14, therm_pct, meter_color(therm_pct), "Thermal", therm_readout, mr2)
        draw_meter(parts, mx2, my + 38, m_lbl_w, m_bar_w, 14, mem_pct, meter_color(mem_pct), "Memory", ram_readout, mr2)
        draw_meter(parts, mx2, my + 76, m_lbl_w, m_bar_w, 14, total_pct, meter_color(total_pct), "Overall Load", total_lbl, mr2)

        -- Buffer Ahead Bar (no lightning emoji)
        local by = my + 120
        local buf_text_w = 320
        local buf_bx = ix + buf_text_w
        local buf_track_w = math.max(160, iw - buf_text_w)
        local buf_w = math.max(12, math.floor(buf_track_w * math.min(1.0, c_dur / 60.0)))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs16\\b1\\1c%s}▸ Buffer: {\\b0\\1c&HFAF4F0&}%.0fs ready  ·  {\\b1\\1c%s}%s",
            ix, by, hud_fn, clip_tag(ix, by - 4, buf_bx - 10, by + 24), buf_col, c_dur, buf_col, buf_health
        ))
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H2B2420&\\p1}m 0 0 l %d 0 l %d 10 l 0 10{\\p0}", buf_bx, by + 5, buf_track_w, buf_track_w))
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c%s\\p1}m 0 0 l %d 0 l %d 10 l 0 10{\\p0}", buf_bx, by + 5, buf_col, buf_w, buf_w))

        -- Footer Divider & Keys
        local fy = by + 40
        table.insert(parts, string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H362E28&\\p1}m 0 0 l %d 0 l %d 1 l 0 1{\\p0}", ix, fy, iw, iw))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)%s%s\\bord0\\shad0\\fs15\\1c&HC8B8A4&}Keys: {\\1c&HF8BD38&}[i] Hide  [I] Pin  " ..
            "{\\1c&H99D334&}[p] Float  [P] Corner  {\\1c&H24BFFB&}[g] Auto-Tune  [f] Fullscreen  {\\1c&HFA8BA7&}[F1] Raw Stats",
            ix, fy + 16, hud_fn, hdr_clip
        ))
    end

    hud_ov.data = table.concat(parts, "\n")
    hud_ov:update()
end

mp.observe_property("osd-dimensions", "native", function()
    if hud_visible then render_info_hud() end
end)

mp.register_script_message("phaenna-set-presets", function(pic_p, aud_p, shd_p, prf_b, scl_l, deb_l, byp_s, mode_l, prof_l, ui_m, sub_l, dec_l)
    if pic_p and pic_p ~= "" then hud_pic_preset = pic_p end
    if aud_p and aud_p ~= "" then hud_audio_preset = aud_p end
    if shd_p and shd_p ~= "" then hud_shader_preset = shd_p end
    if prf_b and prf_b ~= "" then perf_mode = prf_b end
    if scl_l and scl_l ~= "" then hud_scaler_lbl = scl_l end
    if deb_l and deb_l ~= "" then hud_deband_lbl = deb_l end
    if byp_s ~= nil then hud_pic_bypass = (byp_s == "1" or byp_s == "true") end
    if mode_l and mode_l ~= "" then hud_mode_lbl = mode_l end
    if prof_l ~= nil then hud_profile_lbl = prof_l end
    if ui_m and ui_m ~= "" then hud_ui_mode = ui_m end
    if sub_l and sub_l ~= "" then hud_sub_lbl = sub_l end
    if dec_l and dec_l ~= "" then hud_decode_lbl = dec_l end
    if hud_visible then render_info_hud() end
end)

local function ensure_hud_timer()
    if not hud_tick_timer then
        hud_tick_timer = mp.add_periodic_timer(0.5, render_info_hud)
    end
end

local function toggle_info_hud()
    if hud_visible and not hud_pinned then
        hide_info_hud()
        return
    end
    hud_pinned = false
    hud_visible = true
    if hud_hide_timer then hud_hide_timer:kill() end
    hud_hide_timer = mp.add_timeout(6.0, function()
        if not hud_pinned then hide_info_hud() end
    end)
    ensure_hud_timer()
    render_info_hud()
end

local function pin_info_hud()
    if hud_visible and hud_pinned then
        hide_info_hud()
        return
    end
    if hud_hide_timer then hud_hide_timer:kill(); hud_hide_timer = nil end
    hud_visible = true
    hud_pinned = true
    ensure_hud_timer()
    render_info_hud()
end

mp.add_forced_key_binding("i", "phaenna-toggle-hud", toggle_info_hud)
mp.add_forced_key_binding("I", "phaenna-pin-hud", pin_info_hud)

-- =============================================================================
-- 5. Fullscreen Transparent Live Comment Chat ([C] toggle, [;] write/reply)
-- =============================================================================
local utils = require("mp.utils")
local chat_ov = mp.create_osd_overlay("ass-events")
chat_ov.res_x = 1280
chat_ov.res_y = 720

local chat_visible = false
local chat_style = "ink" -- "ink" (100% transparent), "glass" (subtle soft edge tint), "compact"
local chat_side = "right" -- "right" | "left"
local chat_replay = false
local chat_sort_label = "Top"
local chat_sort_newest = false
local chat_can_post = false
local chat_signed_in = false
local chat_items = {}
local chat_loading = false
local chat_live_mode = false
local chat_live_ended = false
local chat_follow_live = true
local chat_pinned_banner = nil
local chat_disabled_reason = nil
local chat_drip_queue = {}
local chat_scroll = 1
local chat_cursor = 1
local chat_loading_replies = {}
local chat_expanded = {}
local chat_translations = {}
local chat_media_assets = {}
local chat_active_sprites = {}
local chat_rendered_slots = {}
local chat_hitboxes = {}
local chat_panel_rect = nil
local chat_status_msg = nil
local chat_status_until = 0
local chat_compose = false
local chat_compose_buf = ""
local chat_compose_reply_mode = false
local chat_compose_is_sub_reply = false
local chat_compose_target_root_id = nil
local chat_compose_target_author = nil
local chat_last_click_id = nil
local chat_last_click_time = 0
local chat_last_pre_expanded = false
local chat_last_dbl_at = 0
local chat_timer = nil
local chat_last_ass_sync = 0

local author_palette = {
    "&HFFE87C&", -- Sky cyan
    "&H78FFA8&", -- Mint green
    "&HE39CFF&", -- Soft rose
    "&HDB9DB3&", -- Lavender
    "&HC4CB80&", -- Teal
    "&H91ABFF&", -- Coral peach
    "&H9DF5FF&", -- Pale lemon
    "&HFFBA82&", -- Azure
}

local function hash_author_color(name)
    local h = 0
    for i = 1, #name do
        h = (h * 31 + string.byte(name, i)) % 997
    end
    return author_palette[(h % #author_palette) + 1]
end

local function utf8_pop(s)
    local len = #s
    if len == 0 then return "" end
    local i = len
    while i > 1 and string.byte(s, i) >= 0x80 and string.byte(s, i) < 0xC0 do
        i = i - 1
    end
    return string.sub(s, 1, i - 1)
end

local function wrap_lines(str, max_col)
    local out = {}
    local raw = tostring(str or ""):gsub("\r\n", "\n"):gsub("\r", "\n")
    for para in (raw .. "\n"):gmatch("(.-)\n") do
        local clean = esc_ass(para):gsub("^%s+", ""):gsub("%s+$", "")
        if clean ~= "" then
            local rem = clean
            while #rem > max_col do
                local cut = max_col
                for i = max_col, math.max(10, max_col - 16), -1 do
                    if string.sub(rem, i, i) == " " then
                        cut = i
                        break
                    end
                end
                local head = string.sub(rem, 1, cut):gsub("%s+$", "")
                if head == "" then
                    local bcut = max_col
                    while bcut > 1 and string.byte(rem, bcut + 1) and string.byte(rem, bcut + 1) >= 0x80 and string.byte(rem, bcut + 1) < 0xC0 do
                        bcut = bcut - 1
                    end
                    head = string.sub(rem, 1, bcut)
                    rem = string.sub(rem, bcut + 1)
                else
                    rem = string.sub(rem, cut + 1):gsub("^%s+", "")
                end
                table.insert(out, head)
            end
            if #rem > 0 then
                table.insert(out, rem)
            end
        end
    end
    return out
end

local function clear_chat_media_slots()
    for id = 62, 69 do
        if chat_rendered_slots[id] then
            mp.commandv("overlay-remove", id)
            chat_rendered_slots[id] = nil
        end
    end
    chat_active_sprites = {}
end

local function step_chat_media_frames()
    if not chat_visible then
        clear_chat_media_slots()
        return
    end
    local used = {}
    local now_ms = math.floor(mp.get_time() * 1000)
    for _, sp in ipairs(chat_active_sprites) do
        used[sp.id] = true
        local paths = sp.asset.paths
        if type(paths) == "table" and #paths > 0 then
            local delay = math.max(45, sp.asset.delay_ms or 95)
            local fidx = (math.floor(now_ms / delay) % #paths) + 1
            local path = paths[fidx]
            local sig = string.format("%s|%d|%d|%d|%d", path, sp.px, sp.py, sp.pw, sp.ph)
            if chat_rendered_slots[sp.id] ~= sig then
                mp.command_native({
                    name = "overlay-add",
                    id = sp.id,
                    x = sp.px,
                    y = sp.py,
                    file = path,
                    offset = 0,
                    fmt = "bgra",
                    w = sp.asset.w,
                    h = sp.asset.h,
                    stride = sp.asset.w * 4,
                    dw = sp.pw,
                    dh = sp.ph,
                })
                chat_rendered_slots[sp.id] = sig
            end
        end
    end
    for id = 62, 69 do
        if not used[id] and chat_rendered_slots[id] then
            mp.commandv("overlay-remove", id)
            chat_rendered_slots[id] = nil
        end
    end
end

local function active_chat_roots()
    if not chat_replay then
        return chat_items
    end
    local pos = mp.get_property_number("time-pos", 0) or 0
    local timed = {}
    for _, c in ipairs(chat_items) do
        if type(c.ts) == "number" and c.ts >= math.max(0, pos - 90) and c.ts <= pos + 8 then
            table.insert(timed, c)
        end
    end
    table.sort(timed, function(a, b) return (a.ts or 0) < (b.ts or 0) end)
    if #timed > 0 then
        return timed
    end
    return chat_items
end

local function build_visible_chat_rows()
    local rows = {}
    for _, root in ipairs(active_chat_roots()) do
        local has_children = (type(root.replies) == "table" and #root.replies > 0)
            or ((root.replies_count or 0) > 0)
            or (type(root.replies_cont) == "string" and root.replies_cont ~= "")
        table.insert(rows, {
            kind = "root",
            comment = root,
            root = root,
            depth = 0,
            id = root.id,
            has_children = has_children,
        })
        if chat_expanded[root.id] then
            local reps = type(root.replies) == "table" and root.replies or {}
            if chat_loading_replies[root.id] and #reps == 0 then
                table.insert(rows, {
                    kind = "loading",
                    root = root,
                    depth = 1,
                    id = "load_" .. tostring(root.id),
                })
            else
                for r_i, rep in ipairs(reps) do
                    table.insert(rows, {
                        kind = "reply",
                        comment = rep,
                        root = root,
                        depth = 1,
                        is_last = (r_i == #reps) and not (type(root.replies_cont) == "string" and root.replies_cont ~= ""),
                        id = rep.id,
                    })
                end
                if chat_loading_replies[root.id] then
                    table.insert(rows, {
                        kind = "loading",
                        root = root,
                        depth = 1,
                        id = "load_" .. tostring(root.id),
                    })
                elseif type(root.replies_cont) == "string" and root.replies_cont ~= "" then
                    table.insert(rows, {
                        kind = "load_more",
                        root = root,
                        depth = 1,
                        cont = root.replies_cont,
                        id = "more_" .. tostring(root.id),
                    })
                end
            end
        end
    end
    return rows
end

local function add_hitbox(x0, y0, x1, y1, action, payload)
    table.insert(chat_hitboxes, {
        x0 = x0,
        y0 = y0,
        x1 = x1,
        y1 = y1,
        action = action,
        payload = payload,
    })
end

local function render_chat_overlay()
    if not chat_visible then
        chat_panel_rect = nil
        chat_hitboxes = {}
        chat_ov:remove()
        clear_chat_media_slots()
        return
    end

    local osd_w, osd_h = mp.get_osd_size()
    if not osd_w or osd_w < 320 then osd_w = 1280 end
    if not osd_h or osd_h < 200 then osd_h = 720 end
    local sc = math.min(osd_w / 1280.0, osd_h / 720.0)
    local ox = math.floor((osd_w - 1280 * sc) / 2)
    local oy = math.floor((osd_h - 720 * sc) / 2)
    local function to_px(vx) return math.floor(ox + vx * sc) end
    local function to_py(vy) return math.floor(oy + vy * sc) end
    local function to_ps(vs) return math.max(8, math.floor(vs * sc)) end

    chat_hitboxes = {}
    chat_active_sprites = {}
    local next_sprite_id = 62

    local is_right = (chat_side == "right")
    local panel_w = (chat_style == "compact") and 404 or 446
    local x0 = is_right and (1280 - panel_w - 14) or 14
    local x1 = x0 + panel_w
    local tx = x0 + 12
    local max_cols = (chat_style == "compact") and 43 or 48
    local max_msg_lines = (chat_style == "compact") and 24 or 34

    chat_panel_rect = { x0 = x0, y0 = 14, x1 = x1, y1 = 706 }

    local parts = {}

    if chat_style == "glass" then
        table.insert(parts, string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H100C09&\\1a&HC8&\\p1}m %d 16 l %d 16 l %d 704 l %d 704{\\p0}",
            x0, x1, x1, x0
        ))
        table.insert(parts, string.format(
            "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&HF8BD38&\\1a&H60&\\p1}m %d 42 l %d 42 l %d 44 l %d 44{\\p0}",
            tx, x1 - 12, x1 - 12, tx
        ))
    end

    local style_lbl = (chat_style == "ink" and "TRANSPARENT") or (chat_style == "glass" and "GLASS") or "COMPACT"
    local mode_lbl = chat_live_mode and (chat_live_ended and "ENDED" or chat_sort_label) or (chat_replay and "VOD" or chat_sort_label)
    local count_n = #chat_items
    local hdr_prefix = chat_live_mode and "{\\1c&H5252FF&}● {\\1c&HF8BD38&}LIVE CHAT" or "◈ CHAT"
    local hdr_text = string.format(
        "{\\an7\\pos(%d,18)\\bord1.6\\shad1.4\\3c&H000000&\\3a&H28&\\4c&H000000&\\4a&H38&\\fs15\\b1\\1c&HF8BD38&}%s {\\1c&H24BFFB&}[%s:%d] {\\1c&H99D334&}[%s] {\\1c&HFFE87C&}[Write ;] {\\1c&HC8B8A4&}[✕]",
        tx, hdr_prefix, mode_lbl, count_n, style_lbl
    )
    table.insert(parts, hdr_text)
    -- Clickable header controls (Sort/Mode / Style / Write / Close)
    add_hitbox(tx + 72, 16, tx + 168, 40, "toggle_sort", nil)
    add_hitbox(tx + 170, 16, tx + 266, 40, "cycle_style", nil)
    add_hitbox(tx + 268, 16, tx + 348, 40, "compose", nil)
    add_hitbox(tx + 350, 16, x1 - 4, 40, "hide", nil)

    local list_top_y = 50
    if chat_live_mode and type(chat_pinned_banner) == "table" and chat_pinned_banner.text and chat_pinned_banner.text ~= "" then
        local pin_txt = esc_ass(chat_pinned_banner.author or "Pinned") .. ": " .. esc_ass(chat_pinned_banner.text)
        if #pin_txt > max_cols + 4 then
            pin_txt = string.sub(pin_txt, 1, max_cols + 3) .. "…"
        end
        table.insert(parts, string.format(
            "{\\an7\\pos(0,0)\\bord1\\3c&H38BDF8&\\1c&H221A0E&\\1a&H58&\\p1}m %d 46 l %d 46 l %d 72 l %d 72{\\p0}",
            x0 + 8, x1 - 8, x1 - 8, x0 + 8
        ))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,51)\\bord1.2\\shad1\\3c&H000000&\\fs13\\b1\\1c&HFFE87C&}★ PIN: {\\b0\\1c&HFAF7F2&}%s",
            tx + 4, pin_txt
        ))
        list_top_y = 78
    end

    local rows = build_visible_chat_rows()
    if #rows == 0 then
        local msg = chat_loading and (chat_live_mode and "Connecting to YouTube Live Chat…" or "Loading live comments…")
            or (chat_live_mode and "Waiting for live chat messages…" or (chat_replay and "Waiting for timestamped comments…" or "No comments loaded ([Alt+s] refresh)"))
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)\\bord1.5\\shad1.2\\3c&H000000&\\fs15\\1c&HDAD4CE&}%s",
            tx, list_top_y + 6, msg
        ))
    else
        local bottom_limit_y = chat_compose and 606 or (chat_live_mode and not chat_follow_live and 646 or 672)
        if chat_live_mode and chat_follow_live and not chat_compose then
            -- Bottom-anchored window: walk backward from newest message to fill panel cleanly
            local avail_h = math.max(80, bottom_limit_y - list_top_y)
            local used_h = 0
            local start_idx = #rows
            for i = #rows, 1, -1 do
                local c = rows[i].comment
                local bl = wrap_lines(c and c.text or "", max_cols)
                local media_h = (c and type(c.media) == "table" and #c.media > 0) and 54 or 0
                local h = 25 + math.max(1, #bl) * 19 + media_h
                if used_h + h > avail_h and i < #rows then
                    break
                end
                used_h = used_h + h
                start_idx = i
            end
            chat_scroll = start_idx
            chat_cursor = #rows
        else
            if chat_cursor < 1 then chat_cursor = 1 end
            if chat_cursor > #rows then chat_cursor = #rows end
            if chat_cursor < chat_scroll then chat_scroll = chat_cursor end
            if chat_replay and not chat_compose then
                chat_scroll = math.max(1, #rows - 7)
            end
        end

        local cur_y = list_top_y
        local line_budget = max_msg_lines

        for idx = chat_scroll, #rows do
            if cur_y >= bottom_limit_y or line_budget <= 0 then break end
            local row = rows[idx]
            local is_sel = (idx == chat_cursor)
            local row_start_y = cur_y

            if row.kind == "loading" then
                table.insert(parts, string.format(
                    "{\\an7\\pos(%d,%d)\\bord1.6\\shad1.3\\3c&H000000&\\fs13\\i1\\1c&H24BFFB&}  ├─ Loading replies…",
                    tx + 6, cur_y
                ))
                cur_y = cur_y + 20
                line_budget = line_budget - 1
            elseif row.kind == "load_more" then
                local lm_col = is_sel and "&HF8BD38&" or "&H99D334&"
                local sel_mark = is_sel and "▸ " or "  "
                table.insert(parts, string.format(
                    "{\\an7\\pos(%d,%d)\\bord1.6\\shad1.4\\3c&H000000&\\fs13\\b1\\1c%s}%s├─ [+ Load more replies]",
                    tx + 6, cur_y, lm_col, sel_mark
                ))
                add_hitbox(tx, cur_y - 2, x1 - 8, cur_y + 20, "load_more", { index = idx, root = row.root, cont = row.cont })
                cur_y = cur_y + 22
                line_budget = line_budget - 1
            else
                local c = row.comment
                local is_sub = (row.depth or 0) > 0
                local indent_px = is_sub and 18 or 0
                local sub_rail = is_sub and "{\\1c&H78FFA8&}├─ {\\1c&HFFFFFF&}" or ""
                local author = esc_ass(c.author or "@user")
                local role_s = tostring(c.role or "")
                local acol = (c.creator or role_s == "OWNER") and "&H38BDF8&"
                    or (role_s == "MOD" and "&HFFB84D&")
                    or (role_s == "MEMBER" and "&H71CC2E&")
                    or (c.self_msg and "&H8CEB78&")
                    or hash_author_color(author)

                local badge = ""
                if c.creator or role_s == "OWNER" then badge = badge .. "{\\1c&H38BDF8&\\b1} [OWNER]{\\b0}" end
                if role_s == "MOD" then badge = badge .. "{\\1c&HFFB84D&\\b1} [MOD]{\\b0}" end
                if role_s == "MEMBER" or c.is_member then badge = badge .. "{\\1c&H71CC2E&\\b1} [MEM]{\\b0}" end
                if c.pinned then badge = badge .. "{\\1c&H24BFFB&\\b1} [PIN]{\\b0}" end
                if c.self_msg then badge = badge .. "{\\1c&H8CEB78&\\b1} [YOU]{\\b0}" end
                if type(c.paid_amount) == "string" and c.paid_amount ~= "" then
                    badge = badge .. string.format("{\\1c&H00D4FF&\\b1} [%s]{\\b0}", esc_ass(c.paid_amount))
                elseif type(c.member_hdr) == "string" and c.member_hdr ~= "" then
                    badge = badge .. string.format("{\\1c&H71CC2E&\\b1} [%s]{\\b0}", esc_ass(c.member_hdr))
                end
                if type(c.ts) == "number" then
                    badge = badge .. string.format("{\\1c&HF8BD38&} [%s]", fmt_clock(c.ts))
                end

                local meta_tail = ""
                if c.likes and c.likes ~= "" and c.likes ~= "0" then
                    meta_tail = meta_tail .. " ♥" .. esc_ass(c.likes)
                end

                local fold_pill = ""
                if row.kind == "root" and row.has_children then
                    local rep_n = math.max(type(c.replies) == "table" and #c.replies or 0, c.replies_count or 1)
                    fold_pill = chat_expanded[c.id] and " {\\1c&H24BFFB&\\b1}[-]{\\b0}" or string.format(" {\\1c&H24BFFB&\\b1}[+%d]{\\b0}", rep_n)
                end

                local sel_mark = is_sel and "{\\1c&HF8BD38&}▸ " or ""
                local rx_text = tx + indent_px
                table.insert(parts, string.format(
                    "{\\an7\\pos(%d,%d)\\bord1.8\\shad1.5\\3c&H000000&\\3a&H28&\\4c&H000000&\\4a&H38&\\fs14}%s%s{\\b1\\1c%s}%s{\\b0}%s{\\1c&HAAA49E&\\fs12}%s%s",
                    rx_text, cur_y, sel_mark, sub_rail, acol, author, badge, meta_tail, fold_pill
                ))

                -- Right-aligned action pills with deterministic clickable bounds on selected row
                if is_sel then
                    table.insert(parts, string.format(
                        "{\\an9\\pos(%d,%d)\\bord1.6\\shad1.4\\3c&H000000&\\fs12\\b1\\1c&H99D334&}[Reply] {\\1c&HFFE87C&}[TR]",
                        x1 - 8, cur_y + 1
                    ))
                    add_hitbox(x1 - 92, cur_y - 2, x1 - 42, cur_y + 18, "reply_row", { index = idx, row = row })
                    add_hitbox(x1 - 40, cur_y - 2, x1 - 6, cur_y + 18, "translate_row", { index = idx, row = row })
                end
                cur_y = cur_y + 19

                local body_lines = wrap_lines(c.text or "", max_cols - (is_sub and 3 or 0))
                local body_rail = is_sub and "{\\1c&H4D7058&}│  {\\1c&HFAF7F2&}" or ""
                for _, ln in ipairs(body_lines) do
                    if cur_y >= bottom_limit_y then break end
                    table.insert(parts, string.format(
                        "{\\an7\\pos(%d,%d)\\bord1.8\\shad1.5\\3c&H000000&\\3a&H20&\\4c&H000000&\\4a&H38&\\fs15\\1c&HFAF7F2&}%s%s",
                        rx_text + (is_sel and 8 or 4), cur_y, body_rail, ln
                    ))
                    cur_y = cur_y + 19
                    line_budget = line_budget - 1
                end

                if chat_translations[c.id] then
                    for _, tl in ipairs(wrap_lines("TR: " .. chat_translations[c.id], max_cols - 4)) do
                        if cur_y >= bottom_limit_y then break end
                        table.insert(parts, string.format(
                            "{\\an7\\pos(%d,%d)\\bord1.6\\shad1.3\\3c&H000000&\\fs14\\i1\\1c&HFFE87C&}%s%s",
                            rx_text + 6, cur_y, body_rail, tl
                        ))
                        cur_y = cur_y + 18
                    end
                end

                -- Reserve space & place GPU bitmap/animated GIF sprites for comment/subcomment media!
                if type(c.media) == "table" and #c.media > 0 then
                    local media_x = rx_text + 12
                    local max_row_h = 0
                    for m_i, m in ipairs(c.media) do
                        if m_i > 3 then break end
                        local asset = m.key and chat_media_assets[m.key] or nil
                        if asset and next_sprite_id <= 69 then
                            if cur_y + asset.h < bottom_limit_y and (media_x + asset.w) <= (x1 - 10) then
                                table.insert(chat_active_sprites, {
                                    id = next_sprite_id,
                                    asset = asset,
                                    px = to_px(media_x),
                                    py = to_py(cur_y + 2),
                                    pw = to_ps(asset.w),
                                    ph = to_ps(asset.h),
                                })
                                next_sprite_id = next_sprite_id + 1
                                media_x = media_x + asset.w + 8
                                if asset.h > max_row_h then max_row_h = asset.h end
                            end
                        else
                            if cur_y + 18 < bottom_limit_y then
                                table.insert(parts, string.format(
                                    "{\\an7\\pos(%d,%d)\\bord1.5\\shad1.2\\3c&H000000&\\fs13\\1c&H24BFFB&}[GIF: %s]",
                                    media_x, cur_y, esc_ass(m.label or "Sticker")
                                ))
                                max_row_h = math.max(max_row_h, 18)
                                break
                            end
                        end
                    end
                    if max_row_h > 0 then
                        cur_y = cur_y + max_row_h + 6
                        line_budget = line_budget - math.max(1, math.floor(max_row_h / 19))
                    end
                end

                -- Fallback full-row selection hitbox (added BEFORE/BELOW pill hitboxes; matched in reverse order so pills take priority!)
                add_hitbox(x0 + 4, row_start_y, x1 - 4, cur_y, "select_row", { index = idx, row = row })
                cur_y = cur_y + 6
            end
        end
    end

    if chat_live_mode and not chat_follow_live and not chat_compose then
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,650)\\bord1.6\\shad1.4\\3c&H000000&\\fs13\\b1\\1c&H38BDF8&}[↓ Jump to Live Chat]",
            tx
        ))
        add_hitbox(tx, 646, tx + 190, 670, "jump_live", nil)
    end

    if chat_status_msg and mp.get_time() < chat_status_until then
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)\\bord1.6\\shad1.4\\3c&H000000&\\fs14\\b1\\1c&H99D334&}%s",
            tx, chat_compose and 590 or 672, esc_ass(chat_status_msg)
        ))
    end

    if chat_compose then
        local box_y = 614
        table.insert(parts, string.format(
            "{\\an7\\pos(0,0)\\bord1.5\\3c&HF8BD38&\\1c&H14100D&\\1a&H42&\\p1}m %d %d l %d %d l %d %d l %d %d{\\p0}",
            x0 + 6, box_y, x1 - 6, box_y, x1 - 6, box_y + 78, x0 + 6, box_y + 78
        ))
        local target_lbl = chat_live_mode and (chat_disabled_reason and ("Chat: " .. esc_ass(chat_disabled_reason)) or "Send to Live Chat")
            or ((chat_compose_reply_mode and chat_compose_target_author)
                and ("Reply to " .. esc_ass(chat_compose_target_author) .. "  [Tab: New]")
                or "New Comment  [Tab: Reply]")
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\fs13\\b1\\1c&HF8BD38&}✎ %s   {\\1c&HC8B8A4&\\b0}[Enter] Send · [Esc] Cancel",
            tx, box_y + 8, target_lbl
        ))
        local shown_txt = esc_ass(chat_compose_buf)
        if #shown_txt > 44 then
            shown_txt = "…" .. string.sub(shown_txt, #shown_txt - 43)
        end
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,%d)\\bord0\\shad0\\fs16\\1c&HFFFFFF&}%s|",
            tx, box_y + 36, shown_txt
        ))
        add_hitbox(x0 + 6, box_y, x1 - 6, box_y + 78, "compose_box", nil)
    else
        local footer_hint = chat_live_mode
            and "[Alt+s] Live/Top · [;] Chat · [↑↓/Wheel] Scroll · [Alt+c] Style · [C] Hide"
            or "[Click] Replies · [DblClick] Reply · [↑↓/Wheel] Scroll · [-/+] Vol"
        table.insert(parts, string.format(
            "{\\an7\\pos(%d,692)\\bord1.5\\shad1.2\\3c&H000000&\\fs12\\1c&HB8B0A6&}%s",
            tx, footer_hint
        ))
    end

    chat_ov.data = table.concat(parts, "\n")
    chat_ov:update()
    step_chat_media_frames()
end

local function set_chat_status(msg, secs)
    chat_status_msg = msg
    chat_status_until = mp.get_time() + (secs or 3.5)
    render_chat_overlay()
end

local function ensure_chat_timer()
    if not chat_timer then
        chat_timer = mp.add_periodic_timer(0.12, function()
            if not chat_visible then return end
            local now = mp.get_time()
            local dripped = false
            if chat_live_mode and #chat_drip_queue > 0 then
                local take = (#chat_drip_queue > 18) and 4 or ((#chat_drip_queue > 6) and 2 or 1)
                for _ = 1, take do
                    local nxt = table.remove(chat_drip_queue, 1)
                    if not nxt then break end
                    table.insert(chat_items, nxt)
                    dripped = true
                end
                while #chat_items > 350 do
                    table.remove(chat_items, 1)
                    if not chat_follow_live and chat_scroll > 1 then
                        chat_scroll = math.max(1, chat_scroll - 1)
                        chat_cursor = math.max(1, chat_cursor - 1)
                    end
                end
            end
            if #chat_active_sprites > 0 then
                step_chat_media_frames()
            end
            if dripped or (now - chat_last_ass_sync >= 0.85) then
                chat_last_ass_sync = now
                render_chat_overlay()
            end
        end)
    end
end

local function close_chat_compose()
    if not chat_compose then return end
    chat_compose = false
    for _, name in ipairs({"chat-cap-uni", "chat-cap-enter", "chat-cap-kpe", "chat-cap-esc", "chat-cap-bs", "chat-cap-tab", "chat-cap-space"}) do
        mp.remove_key_binding(name)
    end
    render_chat_overlay()
end

local function sync_compose_target_from_cursor()
    local rows = build_visible_chat_rows()
    local row = rows[chat_cursor]
    if row and row.root then
        chat_compose_target_root_id = row.root.id
        local c = row.comment or row.root
        chat_compose_target_author = c and c.author or nil
        chat_compose_is_sub_reply = (row.kind == "reply")
        if row.kind == "reply" then
            chat_compose_reply_mode = true
        end
    else
        chat_compose_target_root_id = nil
        chat_compose_target_author = nil
        chat_compose_is_sub_reply = false
        chat_compose_reply_mode = false
    end
end

local function submit_chat_compose()
    local text = chat_compose_buf:gsub("^%s+", ""):gsub("%s+$", "")
    if text == "" then
        close_chat_compose()
        return
    end
    if not chat_signed_in then
        set_chat_status("Sign in ([L] in Phaenna TUI) to post comments", 4.0)
        close_chat_compose()
        return
    end
    local parent_id = ""
    if chat_compose_reply_mode and chat_compose_target_root_id then
        parent_id = tostring(chat_compose_target_root_id)
        if chat_compose_is_sub_reply and chat_compose_target_author and chat_compose_target_author ~= "" then
            local clean_at = chat_compose_target_author:gsub("^@", "")
            if not text:find("^@") then
                text = "@" .. clean_at .. " " .. text
            end
        end
    end
    mp.commandv("script-message", "phaenna-ipc-post-comment", parent_id, text)
    chat_compose_buf = ""
    close_chat_compose()
    set_chat_status("Posting comment to YouTube…", 4.0)
end

local function open_chat_compose(force_reply)
    if not chat_visible then
        chat_visible = true
        if #chat_items == 0 then
            chat_loading = true
            mp.commandv("script-message", "phaenna-ipc-request-comments", chat_sort_newest and "newest" or "top")
        end
    end
    if force_reply == true then
        chat_compose_reply_mode = true
    elseif force_reply == false then
        chat_compose_reply_mode = false
    end
    sync_compose_target_from_cursor()
    if chat_compose then
        render_chat_overlay()
        return
    end
    chat_compose = true
    chat_compose_buf = ""
    ensure_chat_timer()

    mp.add_forced_key_binding("ANY_UNICODE", "chat-cap-uni", function(ev)
        if ev.event == "up" then return end
        if ev.key_text and #ev.key_text > 0 then
            local b = string.byte(ev.key_text, 1)
            if b >= 32 and b ~= 127 then
                chat_compose_buf = chat_compose_buf .. ev.key_text
                render_chat_overlay()
            end
        end
    end, { repeatable = true, complex = true })

    mp.add_forced_key_binding("SPACE", "chat-cap-space", function()
        chat_compose_buf = chat_compose_buf .. " "
        render_chat_overlay()
    end, { repeatable = true })

    mp.add_forced_key_binding("BS", "chat-cap-bs", function()
        chat_compose_buf = utf8_pop(chat_compose_buf)
        render_chat_overlay()
    end, { repeatable = true })

    mp.add_forced_key_binding("TAB", "chat-cap-tab", function()
        sync_compose_target_from_cursor()
        if chat_compose_target_root_id then
            chat_compose_reply_mode = not chat_compose_reply_mode
        else
            chat_compose_reply_mode = false
        end
        render_chat_overlay()
    end)

    mp.add_forced_key_binding("ENTER", "chat-cap-enter", submit_chat_compose)
    mp.add_forced_key_binding("KP_ENTER", "chat-cap-kpe", submit_chat_compose)
    mp.add_forced_key_binding("ESC", "chat-cap-esc", close_chat_compose)
    render_chat_overlay()
end

local function toggle_chat_overlay()
    chat_visible = not chat_visible
    if chat_visible then
        ensure_chat_timer()
        if #chat_items == 0 and not chat_loading then
            chat_loading = true
            mp.commandv("script-message", "phaenna-ipc-request-comments", chat_sort_newest and "newest" or "top")
        end
        render_chat_overlay()
    else
        close_chat_compose()
        chat_ov:remove()
        clear_chat_media_slots()
    end
    if reduce_btn_refresh then reduce_btn_refresh() end
end

local function cycle_chat_style()
    if chat_style == "ink" then
        chat_style = "glass"
    elseif chat_style == "glass" then
        chat_style = "compact"
    else
        chat_style = "ink"
    end
    if not chat_visible then chat_visible = true end
    ensure_chat_timer()
    set_chat_status("Style: " .. chat_style:upper(), 2.0)
end

local function toggle_chat_replay()
    chat_replay = not chat_replay
    chat_scroll = 1
    chat_cursor = 1
    if not chat_visible then chat_visible = true end
    ensure_chat_timer()
    set_chat_status(chat_replay and "VOD Timed Replay: ON" or "VOD Timed Replay: OFF", 2.5)
end

local function toggle_chat_side()
    chat_side = (chat_side == "right") and "left" or "right"
    if not chat_visible then chat_visible = true end
    render_chat_overlay()
end

local function toggle_chat_sort()
    if chat_live_mode then
        chat_loading = true
        if not chat_visible then chat_visible = true end
        mp.commandv("script-message", "phaenna-ipc-toggle-live-chat-mode")
        set_chat_status("Switching Live/Top Chat…", 2.5)
        return
    end
    chat_sort_newest = not chat_sort_newest
    chat_loading = true
    if not chat_visible then chat_visible = true end
    mp.commandv("script-message", "phaenna-ipc-request-comments", chat_sort_newest and "newest" or "top", "refresh")
    set_chat_status("Fetching " .. (chat_sort_newest and "Newest" or "Top") .. " comments…", 2.5)
end

local function refresh_chat_comments()
    if chat_live_mode then
        chat_follow_live = true
        render_chat_overlay()
        set_chat_status("Live Chat synced", 2.0)
        return
    end
    chat_sort_newest = true
    chat_loading = true
    if not chat_visible then chat_visible = true end
    mp.commandv("script-message", "phaenna-ipc-request-comments", "newest", "refresh")
    set_chat_status("Refreshing latest comments…", 3.0)
end

local function chat_scroll_delta(d)
    if not chat_visible then return end
    local rows = build_visible_chat_rows()
    if #rows == 0 then return end
    chat_replay = false
    if chat_live_mode then
        if d < 0 then
            chat_follow_live = false
            chat_scroll = math.max(1, chat_scroll + d)
            chat_cursor = math.max(1, math.min(#rows, chat_cursor + d))
        else
            chat_cursor = math.min(#rows, chat_cursor + d)
            chat_scroll = math.min(#rows, chat_scroll + d)
            if chat_cursor >= #rows then
                chat_follow_live = true
            end
        end
        render_chat_overlay()
        return
    end
    chat_cursor = math.max(1, math.min(#rows, chat_cursor + d))
    if chat_cursor < chat_scroll then
        chat_scroll = chat_cursor
    elseif d > 0 and chat_cursor - chat_scroll >= 5 then
        chat_scroll = chat_cursor - 4
    end
    render_chat_overlay()
end

local function trigger_fold_root(root)
    if not root or not root.id then return end
    local reps = type(root.replies) == "table" and root.replies or {}
    local has_more = type(root.replies_cont) == "string" and root.replies_cont ~= ""
    if chat_expanded[root.id] then
        chat_expanded[root.id] = false
        render_chat_overlay()
    else
        chat_expanded[root.id] = true
        if #reps == 0 and (has_more or (root.replies_count or 0) > 0) and not chat_loading_replies[root.id] then
            chat_loading_replies[root.id] = true
            mp.commandv("script-message", "phaenna-ipc-request-replies", tostring(root.id), tostring(root.replies_cont or ""))
        end
        render_chat_overlay()
    end
end

local function chat_toggle_replies()
    if not chat_visible then return end
    local rows = build_visible_chat_rows()
    local cur = rows[chat_cursor]
    if cur and cur.root then
        trigger_fold_root(cur.root)
    end
end

local function chat_translate_selected()
    if not chat_visible then return end
    local rows = build_visible_chat_rows()
    local cur = rows[chat_cursor]
    if cur and cur.comment and cur.comment.id and cur.comment.text and cur.comment.text ~= "" then
        mp.commandv("script-message", "phaenna-ipc-translate-comment", tostring(cur.comment.id), tostring(cur.comment.text))
        set_chat_status("Translating comment…", 2.5)
    end
end

local function mouse_to_virtual()
    local mx, my = mp.get_mouse_pos()
    local osd_w, osd_h = mp.get_osd_size()
    if not mx or not my or not osd_w or osd_w <= 0 or not osd_h or osd_h <= 0 then
        return nil, nil
    end
    local sc = math.min(osd_w / 1280.0, osd_h / 720.0)
    local vx = (mx - (osd_w - 1280 * sc) / 2) / sc
    local vy = (my - (osd_h - 720 * sc) / 2) / sc
    return vx, vy
end

local function point_in_rect(x, y, r)
    return r and x >= r.x0 and x <= r.x1 and y >= r.y0 and y <= r.y1
end

local reduce_ov = mp.create_osd_overlay("ass-events")
local rr_state = {
    rect = nil,
    panel_rect = nil,
    hitboxes = {},
    visible = false,
    menu_open = false,
    selected_h = 1080,
    hover_key = nil,
    buffering = false,
    busy = false,
    fps_live = 0,
    tiers = nil,
    last_click = 0,
    hide_timer = nil,
    busy_timer = nil,
}
;(function()
    local FIXED_RES = { 2160, 1440, 1080, 720, 480 }

    local function res_label(h)
        if h >= 2000 then return "4K" end
        return tostring(h) .. "p"
    end

    local function rounded_path(w, h, r)
        return string.format(
            "m %d 0 l %d 0 b %d 0 %d 0 %d %d l %d %d b %d %d %d %d %d %d l %d %d b %d %d 0 %d 0 %d l 0 %d b 0 0 0 0 %d 0",
            r,
            w - r,
            w, w, w, r,
            w, h - r,
            w, h, w, h, w - r, h,
            r, h,
            0, h, h, h - r,
            r,
            r
        )
    end

    local function rect_box(x0, y0, x1, y1, bord, fill, fill_a, border, border_a, rad)
        local w = math.max(1, math.floor(x1 - x0 + 0.5))
        local h = math.max(1, math.floor(y1 - y0 + 0.5))
        return string.format(
            "{\\an7\\pos(%d,%d)\\p1\\bord%.2f\\shad0\\1c%s\\1a%s\\3c%s\\3a%s}%s{\\p0}\n",
            math.floor(x0 + 0.5), math.floor(y0 + 0.5), bord,
            fill, fill_a, border, border_a,
            rounded_path(w, h, rad)
        )
    end

    local function text_at(align, x, y, fs, bold, color, txt)
        return string.format(
            "{\\an%d\\pos(%.1f,%.1f)\\fnsans-serif\\fs%d\\b%d\\bord0\\shad1\\1c%s\\1a&H00&}%s\n",
            align, x, y, fs, bold and 1 or 0, color, txt
        )
    end

    local function compute_sc()
        local osd_w, osd_h = mp.get_osd_size()
        if not osd_w or osd_w <= 0 or not osd_h or osd_h <= 0 then
            return nil
        end
        return osd_w, osd_h, math.max(0.75, math.min(osd_w / 1280.0, osd_h / 720.0))
    end

    local function compute_rect()
        local osd_w, osd_h, sc = compute_sc()
        if not osd_w then return nil end
        local w = math.floor(168 * sc + 0.5)
        local h = math.floor(34 * sc + 0.5)
        local x1 = osd_w - math.floor(22 * sc + 0.5)
        local y1 = osd_h - math.floor(76 * sc + 0.5)
        return {
            x0 = x1 - w,
            y0 = y1 - h,
            x1 = x1,
            y1 = y1,
            osd_w = osd_w,
            osd_h = osd_h,
            sc = sc,
        }
    end

    local function can_show()
        if chat_visible or chat_compose then
            return false
        end
        if not mp.get_property_bool("demuxer-via-network", false) then
            return false
        end
        local dur = mp.get_property_number("duration", 0) or 0
        if dur <= 0 then
            return false
        end
        return true
    end

    local function current_video_info()
        local cur_h = math.floor((mp.get_property_number("video-params/h", 0) or 0) + 0.5)
        local fps = rr_state.fps_live
        if not fps or fps <= 0 then
            fps = mp.get_property_number("container-fps", 0) or 0
        end
        if fps <= 0 then
            fps = mp.get_property_number("estimated-vf-fps", 0) or 0
        end
        local fps_int = (fps > 40) and 60 or ((fps > 0) and 30 or 0)
        return cur_h, fps, fps_int
    end

    local function tier_info(h)
        if type(rr_state.tiers) == "table" and #rr_state.tiers > 0 then
            for _, t in ipairs(rr_state.tiers) do
                if t.h == h then
                    return { avail = true, f60 = t.f60 == true, f30 = t.f30 == true }
                end
            end
            return { avail = false, f60 = false, f30 = false }
        end
        return { avail = true, f60 = (h >= 720), f30 = true }
    end

    local function pick_initial_res(cur_h)
        for _, h in ipairs(FIXED_RES) do
            if cur_h > 0 and math.abs(cur_h - h) <= 30 then
                return h
            end
        end
        local best = nil
        for _, h in ipairs(FIXED_RES) do
            local info = tier_info(h)
            if info.avail then
                if not best then best = h end
                if cur_h > 0 and h <= cur_h then
                    return h
                end
            end
        end
        return best or 1080
    end

    local function hide_all()
        rr_state.visible = false
        rr_state.menu_open = false
        rr_state.panel_rect = nil
        rr_state.hitboxes = {}
        rr_state.hover_key = nil
        reduce_ov.data = ""
        reduce_ov:update()
    end

    local function render()
        if (not rr_state.visible and not rr_state.menu_open) or not can_show() then
            hide_all()
            return
        end
        local r = compute_rect()
        if not r then
            rr_state.rect = nil
            rr_state.panel_rect = nil
            rr_state.hitboxes = {}
            reduce_ov.data = ""
            reduce_ov:update()
            return
        end
        rr_state.rect = r
        reduce_ov.res_x = r.osd_w
        reduce_ov.res_y = r.osd_h

        local sc = r.sc
        local cur_h, cur_fps, cur_fps_int = current_video_info()
        local hitboxes = {}
        local parts = {}

        -- Trigger pill (bottom-right)
        local trig_hover = (rr_state.hover_key == "trigger")
        local trig_fill = (trig_hover or rr_state.menu_open) and "&H2F261F&" or "&H201B18&"
        local trig_border = (rr_state.buffering or rr_state.menu_open or trig_hover) and "&H24BFFB&" or "&HEED322&"
        local trig_rad = math.max(4, math.floor(8 * sc + 0.5))
        local trig_fs = math.max(14, math.floor(19 * sc + 0.5))
        table.insert(parts, rect_box(r.x0, r.y0, r.x1, r.y1, 1.5 * sc, trig_fill, "&H24&", trig_border, "&H14&", trig_rad))

        local arrow = rr_state.menu_open and "▾" or "▴"
        local trig_txt
        if rr_state.busy then
            trig_txt = "↓ Switching..."
        elseif cur_h > 0 and cur_fps_int > 0 then
            local short_res = (cur_h >= 2000) and "4K" or (tostring(cur_h) .. "p")
            trig_txt = string.format("%s %s · %d", arrow, short_res, cur_fps_int)
        elseif cur_h > 0 then
            local short_res = (cur_h >= 2000) and "4K" or (tostring(cur_h) .. "p")
            trig_txt = string.format("%s %s", arrow, short_res)
        else
            trig_txt = string.format("%s Quality", arrow)
        end
        table.insert(parts, text_at(5, (r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2, trig_fs, true, "&HFFFFFF&", trig_txt))
        table.insert(hitboxes, { x0 = r.x0, y0 = r.y0, x1 = r.x1, y1 = r.y1, key = "trigger", action = "toggle_menu" })

        -- Partitioned 2-column drop-up card
        rr_state.panel_rect = nil
        if rr_state.menu_open then
            local left_w = math.floor(144 * sc + 0.5)
            local right_w = math.floor(136 * sc + 0.5)
            local pw = left_w + right_w + 1
            local hdr_h = math.floor(30 * sc + 0.5)
            local row_h = math.floor(34 * sc + 0.5)
            local pad = math.floor(6 * sc + 0.5)
            local gap = math.floor(8 * sc + 0.5)
            local ph = hdr_h + 1 + pad + row_h * #FIXED_RES + pad

            local px1 = r.x1
            local px0 = math.max(math.floor(10 * sc + 0.5), px1 - pw)
            local py1 = r.y0 - gap
            local py0 = math.max(math.floor(10 * sc + 0.5), py1 - ph)
            local div_x = px0 + left_w
            local hdr_y = py0 + hdr_h
            rr_state.panel_rect = { x0 = px0, y0 = py0, x1 = px1, y1 = py1 }

            local rad_p = math.max(5, math.floor(10 * sc + 0.5))
            local rad_row = math.max(3, math.floor(6 * sc + 0.5))
            local fs_hdr = math.max(11, math.floor(13 * sc + 0.5))
            local fs_row = math.max(14, math.floor(18 * sc + 0.5))
            local border_c = rr_state.buffering and "&H24BFFB&" or "&HEED322&"

            -- Outer glass card
            table.insert(parts, rect_box(px0, py0, px1, py1, 1.4 * sc, "&H1B1714&", "&H16&", border_c, "&H24&", rad_p))

            -- Crisp horizontal & vertical partition dividers
            table.insert(parts, rect_box(px0 + 1, hdr_y, px1 - 1, hdr_y + 1, 0, "&H524A44&", "&H38&", "&H524A44&", "&HFF&", 0))
            table.insert(parts, rect_box(div_x, py0 + 1, div_x + 1, py1 - 1, 0, "&H524A44&", "&H38&", "&H524A44&", "&HFF&", 0))

            -- Headers
            table.insert(parts, text_at(5, px0 + left_w / 2, py0 + hdr_h / 2, fs_hdr, true, "&HEED322&", "RESOLUTION"))
            table.insert(parts, text_at(5, div_x + 1 + right_w / 2, py0 + hdr_h / 2, fs_hdr, true, "&HEED322&", "FRAME RATE"))

            -- Left partition: fixed 1440p, 1080p, 720p, 480p
            local sel_h = rr_state.selected_h
            for i, h in ipairs(FIXED_RES) do
                local ry0 = hdr_y + 1 + pad + (i - 1) * row_h
                local ry1 = ry0 + row_h
                local info = tier_info(h)
                local key = "q_" .. tostring(h)
                local hov = info.avail and (rr_state.hover_key == key)
                local is_sel = (h == sel_h)
                if hov then
                    table.insert(parts, rect_box(px0 + pad, ry0, div_x - pad, ry1, 0, "&H332A22&", "&H10&", "&H332A22&", "&HFF&", rad_row))
                end
                local dot = is_sel and "● " or "  "
                local txt_col
                if not info.avail then
                    txt_col = "&H66605A&"
                elseif is_sel then
                    txt_col = "&HEED322&"
                else
                    txt_col = "&HFFFFFF&"
                end
                table.insert(parts, text_at(4, px0 + pad + 18 * sc, (ry0 + ry1) / 2, fs_row, is_sel or hov, txt_col, dot .. res_label(h)))
                if info.avail then
                    table.insert(hitboxes, {
                        x0 = px0 + pad, y0 = ry0, x1 = div_x - pad, y1 = ry1,
                        key = key, action = "select_res", payload = h,
                    })
                end
            end

            -- Right partition: 60 fps & 30 fps for selected resolution
            local sel_info = tier_info(sel_h)
            local f60_avail = sel_info.avail and sel_info.f60
            local f30_avail = sel_info.avail and (sel_info.f30 or not sel_info.f60)
            local cur_matches_sel = (cur_h > 0 and math.abs(cur_h - sel_h) <= 30)
            local fps_opts = {
                { fps = 60, avail = f60_avail, active = (cur_matches_sel and cur_fps > 40) },
                { fps = 30, avail = f30_avail, active = (cur_matches_sel and cur_fps > 0 and cur_fps <= 40) },
            }
            for i, o in ipairs(fps_opts) do
                local ry0 = hdr_y + 1 + pad + (i - 1) * row_h
                local ry1 = ry0 + row_h
                local key = "fps_" .. tostring(o.fps)
                local hov = o.avail and (rr_state.hover_key == key)
                if hov then
                    table.insert(parts, rect_box(div_x + 1 + pad, ry0, px1 - pad, ry1, 0, "&H332A22&", "&H10&", "&H332A22&", "&HFF&", rad_row))
                end
                local dot = o.active and "● " or "  "
                local txt_col
                if not o.avail then
                    txt_col = "&H66605A&"
                elseif o.active then
                    txt_col = "&HEED322&"
                elseif hov then
                    txt_col = "&H24BFFB&"
                else
                    txt_col = "&HFFFFFF&"
                end
                table.insert(parts, text_at(4, div_x + 1 + pad + 14 * sc, (ry0 + ry1) / 2, fs_row, o.active or hov, txt_col, dot .. tostring(o.fps) .. " fps"))
                if o.avail then
                    table.insert(hitboxes, {
                        x0 = div_x + 1 + pad, y0 = ry0, x1 = px1 - pad, y1 = ry1,
                        key = key, action = "select_fps", payload = o.fps,
                    })
                end
            end
        end

        rr_state.hitboxes = hitboxes
        reduce_ov.data = table.concat(parts)
        reduce_ov:update()
    end

    local function schedule_hide()
        if rr_state.hide_timer then
            rr_state.hide_timer:kill()
            rr_state.hide_timer = nil
        end
        if rr_state.menu_open or rr_state.buffering or rr_state.hover_key ~= nil or rr_state.busy then
            return
        end
        rr_state.hide_timer = mp.add_timeout(2.8, function()
            rr_state.hide_timer = nil
            if not rr_state.menu_open and not rr_state.buffering and rr_state.hover_key == nil and not rr_state.busy then
                hide_all()
            end
        end)
    end

    local function bump_visibility(force_show)
        if not can_show() then
            hide_all()
            return
        end
        if not (rr_state.menu_open or rr_state.buffering or rr_state.busy or force_show) then
            return
        end
        rr_state.visible = true
        render()
        schedule_hide()
    end

    local function hit_at(mx, my)
        if not mx or not my then return nil end
        for _, hb in ipairs(rr_state.hitboxes) do
            if point_in_rect(mx, my, hb) then
                return hb
            end
        end
        return nil
    end

    local function start_busy()
        rr_state.busy = true
        if rr_state.busy_timer then
            rr_state.busy_timer:kill()
        end
        rr_state.busy_timer = mp.add_timeout(4.5, function()
            rr_state.busy_timer = nil
            rr_state.busy = false
            render()
            schedule_hide()
        end)
    end

    local function handle_click()
        if not rr_state.visible and not rr_state.menu_open then
            return false
        end
        local mx, my = mp.get_mouse_pos()
        local hb = hit_at(mx, my)
        if not hb then
            if rr_state.menu_open then
                rr_state.menu_open = false
                render()
                schedule_hide()
                return true
            end
            return false
        end

        local now = mp.get_time()
        if hb.action == "toggle_menu" then
            rr_state.menu_open = not rr_state.menu_open
            if rr_state.menu_open then
                local cur_h = current_video_info()
                rr_state.selected_h = pick_initial_res(cur_h)
            end
            rr_state.visible = true
            render()
            schedule_hide()
            return true
        elseif hb.action == "select_res" and hb.payload then
            rr_state.selected_h = hb.payload
            render()
            return true
        elseif hb.action == "select_fps" and hb.payload then
            if (now - rr_state.last_click) < 0.8 then return true end
            rr_state.last_click = now
            local h = rr_state.selected_h or 1080
            local fps = hb.payload
            rr_state.menu_open = false
            start_busy()
            render()
            mp.commandv("script-message", "phaenna-ipc-select-quality", tostring(h), tostring(fps))
            return true
        end
        return false
    end

    reduce_btn_refresh = render
    rr_state.render = render
    rr_state.schedule_hide = schedule_hide
    rr_state.handle_click = handle_click

    mp.register_script_message("phaenna-set-quality-menu", function(payload_str)
        local parsed = utils.parse_json(payload_str or "")
        if type(parsed) == "table" and #parsed > 0 then
            local clean = {}
            for _, t in ipairs(parsed) do
                if type(t) == "table" and tonumber(t.h) then
                    table.insert(clean, {
                        h = math.floor(tonumber(t.h)),
                        f60 = (t.f60 == true),
                        f30 = (t.f30 == true),
                    })
                end
            end
            if #clean > 0 then
                rr_state.tiers = clean
                if rr_state.visible or rr_state.menu_open then
                    render()
                end
            end
        end
    end)

    mp.observe_property("paused-for-cache", "bool", function(_, val)
        rr_state.buffering = (val == true)
        if rr_state.buffering then
            bump_visibility(true)
        elseif rr_state.visible or rr_state.menu_open then
            render()
            schedule_hide()
        end
    end)

    mp.observe_property("mouse-pos", "native", function(_, val)
        if type(val) == "table" and val.hover == false then
            if rr_state.hover_key ~= nil then
                rr_state.hover_key = nil
                if rr_state.visible or rr_state.menu_open then
                    render()
                    schedule_hide()
                end
            end
            return
        end
        local mx, my
        if type(val) == "table" and val.x ~= nil and val.y ~= nil then
            mx, my = val.x, val.y
        else
            mx, my = mp.get_mouse_pos()
        end
        local hb = (rr_state.visible or rr_state.menu_open) and hit_at(mx, my) or nil
        local next_key = hb and hb.key or nil
        local hover_changed = (next_key ~= rr_state.hover_key)
        rr_state.hover_key = next_key
        if not rr_state.menu_open then
            bump_visibility(true)
        elseif hover_changed then
            render()
            schedule_hide()
        end
    end)

    mp.observe_property("osd-dimensions", "native", function(_, _)
        if rr_state.visible or rr_state.menu_open then
            render()
        end
    end)

    mp.observe_property("container-fps", "number", function(_, val)
        if val and val > 0 then
            rr_state.fps_live = val
            if rr_state.busy_timer then
                rr_state.busy_timer:kill()
                rr_state.busy_timer = nil
            end
            rr_state.busy = false
            if rr_state.visible or rr_state.menu_open then
                render()
                schedule_hide()
            end
        end
    end)

    mp.observe_property("video-params/h", "number", function(_, _)
        if rr_state.busy_timer then
            rr_state.busy_timer:kill()
            rr_state.busy_timer = nil
        end
        rr_state.busy = false
        if rr_state.visible or rr_state.menu_open then
            render()
            schedule_hide()
        end
    end)
end)()

;(function()
    local SB_OVERLAY_ID = 55
    local sb_ov = mp.create_osd_overlay("ass-events")
    local sb = nil
    local shown = false
    local last_sig = nil

    local function fmt_ts(secs)
        local s = math.max(0, math.floor(secs + 0.5))
        local h = math.floor(s / 3600)
        local m = math.floor((s % 3600) / 60)
        local rem = s % 60
        if h > 0 then
            return string.format("%d:%02d:%02d", h, m, rem)
        end
        return string.format("%d:%02d", m, rem)
    end

    local function rounded_path(w, h, r)
        return string.format(
            "m %d 0 l %d 0 b %d 0 %d 0 %d %d l %d %d b %d %d %d %d %d %d l %d %d b %d %d 0 %d 0 %d l 0 %d b 0 0 0 0 %d 0",
            r,
            w - r,
            w, w, w, r,
            w, h - r,
            w, h, w, h, w - r, h,
            r, h,
            0, h, h, h - r,
            r,
            r
        )
    end

    local function clear_sb()
        if shown then
            mp.command_native({ name = "overlay-remove", id = SB_OVERLAY_ID })
            shown = false
            last_sig = nil
        end
        if sb_ov.data ~= "" then
            sb_ov.data = ""
            sb_ov:update()
        end
    end

    local function update_sb(mx, my)
        if not sb or not sb.file or sb.count <= 0 or sb.w <= 0 or sb.h <= 0 or sb.interval <= 0 then
            clear_sb()
            return
        end
        if chat_visible or chat_compose or rr_state.menu_open then
            clear_sb()
            return
        end
        local dur = mp.get_property_number("duration", 0) or 0
        if dur <= 0 then
            clear_sb()
            return
        end
        local osd_w, osd_h = mp.get_osd_size()
        if not osd_w or osd_w <= 0 or not osd_h or osd_h <= 0 then
            clear_sb()
            return
        end
        local osc_sc = math.max(0.75, math.min(osd_w / 1280.0, osd_h / 720.0))
        local bar_x0 = math.floor(236 * osc_sc)
        local bar_x1 = osd_w - math.floor(405 * osc_sc)
        local bar_y0 = osd_h - math.floor(46 * osc_sc)
        local bar_y1 = osd_h - math.floor(2 * osc_sc)
        if bar_x1 <= bar_x0 + 40 or mx < bar_x0 or mx > bar_x1 or my < bar_y0 or my > bar_y1 then
            clear_sb()
            return
        end

        local frac = (mx - bar_x0) / (bar_x1 - bar_x0)
        if frac < 0 then frac = 0 elseif frac > 1 then frac = 1 end
        local ts = frac * dur
        local idx = math.floor(ts / sb.interval)
        if idx < 0 then idx = 0 elseif idx >= sb.count then idx = sb.count - 1 end

        local disp_w = math.floor(192 * osc_sc + 0.5)
        local disp_h = math.max(36, math.floor(disp_w * sb.h / sb.w + 0.5))
        local pad = math.max(2, math.floor(3 * osc_sc + 0.5))
        local ts_h = math.floor(22 * osc_sc + 0.5)
        local card_w = disp_w + pad * 2
        local card_h = disp_h + pad * 2 + ts_h
        local cx = mx - card_w / 2
        if cx < 12 then cx = 12 elseif cx + card_w > osd_w - 12 then cx = osd_w - 12 - card_w end
        local card_x = math.floor(cx + 0.5)
        local card_y = math.floor(osd_h - 56 * osc_sc - card_h + 0.5)
        local tx = card_x + pad
        local ty = card_y + pad

        local sig = string.format("%s|%d|%d|%d|%d|%d", sb.file, idx, tx, ty, disp_w, disp_h)
        if not shown or last_sig ~= sig then
            mp.command_native({
                name = "overlay-add",
                id = SB_OVERLAY_ID,
                x = tx,
                y = ty,
                file = sb.file,
                offset = idx * sb.w * sb.h * 4,
                fmt = "bgra",
                w = sb.w,
                h = sb.h,
                stride = sb.w * 4,
                dw = disp_w,
                dh = disp_h,
            })
            shown = true
            last_sig = sig
        end

        sb_ov.res_x = osd_w
        sb_ov.res_y = osd_h
        local rad = math.max(4, math.floor(6 * osc_sc + 0.5))
        local fs = math.max(12, math.floor(14 * osc_sc + 0.5))
        sb_ov.data = string.format(
            "{\\an7\\pos(%d,%d)\\p1\\bord1.4\\shad0\\1c&H181412&\\1a&H18&\\3c&HEED322&\\3a&H28&}%s{\\p0}\n{\\an5\\pos(%.1f,%.1f)\\fnsans-serif\\fs%d\\b1\\bord0\\shad1\\1c&HFFFFFF&\\1a&H00&}%s",
            card_x, card_y, rounded_path(card_w, card_h, rad),
            card_x + card_w / 2, ty + disp_h + ts_h / 2 + 1, fs, fmt_ts(ts)
        )
        sb_ov:update()
    end

    mp.register_script_message("phaenna-set-storyboard", function(payload_str)
        local p = utils.parse_json(payload_str or "")
        if type(p) == "table" and p.file and tonumber(p.w) and tonumber(p.h) and tonumber(p.count) and tonumber(p.interval) then
            sb = {
                file = tostring(p.file),
                w = math.floor(tonumber(p.w)),
                h = math.floor(tonumber(p.h)),
                count = math.floor(tonumber(p.count)),
                interval = tonumber(p.interval),
            }
            last_sig = nil
        end
    end)

    mp.observe_property("mouse-pos", "native", function(_, val)
        if type(val) == "table" and val.hover == false then
            clear_sb()
            return
        end
        local mx, my
        if type(val) == "table" and val.x ~= nil and val.y ~= nil then
            mx, my = val.x, val.y
        else
            mx, my = mp.get_mouse_pos()
        end
        if mx and my then
            update_sb(mx, my)
        else
            clear_sb()
        end
    end)

    mp.observe_property("osd-dimensions", "native", function(_, _)
        clear_sb()
    end)

    mp.register_event("end-file", function()
        clear_sb()
    end)
end)()

local function handle_chat_left_click(is_dbl)
    if rr_state.handle_click and rr_state.handle_click() then
        return
    end
    if chat_visible and chat_panel_rect then
        local vx, vy = mouse_to_virtual()
        if vx and vy and point_in_rect(vx, vy, chat_panel_rect) then
            -- Hit-test specific pills first (stored in draw order; pill hitboxes precede full-row select_row!)
            for _, hb in ipairs(chat_hitboxes) do
                if hb.action ~= "select_row" and point_in_rect(vx, vy, hb) then
                    if hb.action == "toggle_sort" then
                        toggle_chat_sort()
                    elseif hb.action == "cycle_style" then
                        cycle_chat_style()
                    elseif hb.action == "compose" then
                        open_chat_compose(false)
                    elseif hb.action == "hide" then
                        toggle_chat_overlay()
                    elseif hb.action == "toggle_fold" and hb.payload then
                        chat_cursor = hb.payload.index or chat_cursor
                        trigger_fold_root(hb.payload.root)
                    elseif hb.action == "load_more" and hb.payload then
                        chat_cursor = hb.payload.index or chat_cursor
                        if hb.payload.root and not chat_loading_replies[hb.payload.root.id] then
                            chat_loading_replies[hb.payload.root.id] = true
                            mp.commandv("script-message", "phaenna-ipc-request-replies", tostring(hb.payload.root.id), tostring(hb.payload.cont or ""))
                            render_chat_overlay()
                        end
                    elseif hb.action == "reply_row" and hb.payload then
                        chat_cursor = hb.payload.index or chat_cursor
                        open_chat_compose(true)
                    elseif hb.action == "translate_row" and hb.payload then
                        chat_cursor = hb.payload.index or chat_cursor
                        chat_translate_selected()
                    elseif hb.action == "jump_live" then
                        chat_follow_live = true
                        render_chat_overlay()
                    elseif hb.action == "compose_box" then
                        -- already inside compose box; keep focus safely
                    end
                    return
                end
            end
            for _, hb in ipairs(chat_hitboxes) do
                if hb.action == "select_row" and point_in_rect(vx, vy, hb) and hb.payload then
                    local next_idx = hb.payload.index or chat_cursor
                    local row = hb.payload.row
                    local row_id = row and tostring(row.id or next_idx) or tostring(next_idx)
                    local now = mp.get_time()
                    if is_dbl and (now - chat_last_dbl_at) < 0.14 then
                        return
                    end
                    local double_hit = is_dbl
                        or (chat_last_click_id == row_id and (now - chat_last_click_time) < 0.45)

                    chat_cursor = next_idx
                    if double_hit then
                        chat_last_click_id = nil
                        chat_last_click_time = 0
                        chat_last_dbl_at = now
                        if row and row.kind == "root" and row.has_children and row.root then
                            if chat_last_pre_expanded then
                                chat_expanded[row.root.id] = true
                            end
                        end
                        open_chat_compose(true)
                    else
                        chat_last_click_id = row_id
                        chat_last_click_time = now
                        chat_last_pre_expanded = (row and row.root and chat_expanded[row.root.id]) and true or false
                        if row and row.kind == "root" and row.has_children then
                            trigger_fold_root(row.root)
                        else
                            render_chat_overlay()
                        end
                    end
                    return
                end
            end
            return
        end
    end
    if not chat_compose then
        if is_dbl then
            toggle_fullscreen()
        else
            mp.command("cycle pause")
        end
    end
end

mp.register_script_message("phaenna-overlay-comments-data", function(payload_str)
    local parsed = utils.parse_json(payload_str or "")
    chat_loading = false
    if type(parsed) == "table" then
        chat_live_mode = false
        chat_live_ended = false
        chat_pinned_banner = nil
        chat_disabled_reason = nil
        chat_drip_queue = {}
        chat_sort_label = parsed.sort or "Top"
        chat_can_post = parsed.can_post == true
        chat_signed_in = parsed.signed_in == true
        chat_items = type(parsed.items) == "table" and parsed.items or {}
        chat_cursor = 1
        chat_scroll = 1
        if chat_visible then
            set_chat_status("Loaded " .. tostring(#chat_items) .. " comments (" .. chat_sort_label .. ")", 2.5)
        end
    end
end)

mp.register_script_message("phaenna-overlay-live-chat-state", function(payload_str)
    local parsed = utils.parse_json(payload_str or "")
    if type(parsed) ~= "table" then return end
    chat_live_mode = true
    chat_loading = parsed.loading == true
    chat_live_ended = parsed.ended == true
    chat_sort_label = parsed.mode or "Live"
    chat_can_post = parsed.can_post == true
    chat_signed_in = parsed.signed_in == true
    chat_disabled_reason = (type(parsed.disabled_reason) == "string" and parsed.disabled_reason ~= "") and parsed.disabled_reason or nil
    chat_pinned_banner = (type(parsed.pinned_banner) == "table") and parsed.pinned_banner or nil
    chat_drip_queue = {}
    chat_items = type(parsed.items) == "table" and parsed.items or {}
    chat_follow_live = true
    chat_cursor = math.max(1, #chat_items)
    ensure_chat_timer()
    if chat_visible then
        render_chat_overlay()
    end
end)

mp.register_script_message("phaenna-overlay-live-chat-batch", function(payload_str)
    local parsed = utils.parse_json(payload_str or "")
    if type(parsed) ~= "table" then return end
    chat_live_mode = true
    chat_loading = false
    if parsed.ended ~= nil then chat_live_ended = parsed.ended == true end
    if type(parsed.mode) == "string" and parsed.mode ~= "" then chat_sort_label = parsed.mode end
    if parsed.can_post ~= nil then chat_can_post = parsed.can_post == true end
    if parsed.signed_in ~= nil then chat_signed_in = parsed.signed_in == true end
    if parsed.disabled_reason ~= nil then
        chat_disabled_reason = (type(parsed.disabled_reason) == "string" and parsed.disabled_reason ~= "") and parsed.disabled_reason or nil
    end
    if parsed.pinned_update == "set" and type(parsed.pinned_banner) == "table" then
        chat_pinned_banner = parsed.pinned_banner
    elseif parsed.pinned_update == "clear" then
        chat_pinned_banner = nil
    end

    if type(parsed.deleted_ids) == "table" and #parsed.deleted_ids > 0 then
        local del_set = {}
        for _, id in ipairs(parsed.deleted_ids) do del_set[tostring(id)] = true end
        local kept = {}
        for _, it in ipairs(chat_items) do
            if not del_set[tostring(it.id or "")] then table.insert(kept, it) end
        end
        chat_items = kept
    end
    if type(parsed.deleted_authors) == "table" and #parsed.deleted_authors > 0 then
        local del_a = {}
        for _, ch in ipairs(parsed.deleted_authors) do del_a[tostring(ch)] = true end
        local kept = {}
        for _, it in ipairs(chat_items) do
            if not del_a[tostring(it.author_ch or "")] then table.insert(kept, it) end
        end
        chat_items = kept
    end

    if type(parsed.added) == "table" and #parsed.added > 0 then
        for _, msg in ipairs(parsed.added) do
            if chat_visible then
                table.insert(chat_drip_queue, msg)
            else
                table.insert(chat_items, msg)
            end
        end
        while #chat_items > 350 do table.remove(chat_items, 1) end
        while #chat_drip_queue > 120 do table.remove(chat_drip_queue, 1) end
        ensure_chat_timer()
    end
    if chat_visible then render_chat_overlay() end
end)

mp.register_script_message("phaenna-overlay-comment-result", function(payload_str)
    local res = utils.parse_json(payload_str or "")
    if type(res) ~= "table" then return end
    if res.ok and type(res.new_comment_json) == "string" and res.new_comment_json ~= "" then
        local c = utils.parse_json(res.new_comment_json)
        if type(c) == "table" then
            if type(res.parent_id) == "string" and res.parent_id ~= "" then
                for _, item in ipairs(chat_items) do
                    if item.id == res.parent_id then
                        if type(item.replies) ~= "table" then item.replies = {} end
                        table.insert(item.replies, 1, c)
                        item.replies_count = (item.replies_count or 0) + 1
                        chat_expanded[item.id] = true
                        break
                    end
                end
            else
                if chat_live_mode then
                    table.insert(chat_items, c)
                    while #chat_items > 350 do table.remove(chat_items, 1) end
                    chat_follow_live = true
                    chat_cursor = #chat_items
                else
                    table.insert(chat_items, 1, c)
                    chat_cursor = 1
                    chat_scroll = 1
                end
            end
        end
    end
    set_chat_status(res.status or (res.ok and "Comment posted!" or "Post failed"), 4.0)
end)

mp.register_script_message("phaenna-overlay-comment-replies", function(payload_str)
    local rep = utils.parse_json(payload_str or "")
    if type(rep) ~= "table" or not rep.root_id then return end
    chat_loading_replies[rep.root_id] = nil
    local parsed_arr = utils.parse_json(rep.replies_json or "[]")
    if type(parsed_arr) == "table" then
        for _, item in ipairs(chat_items) do
            if item.id == rep.root_id then
                if type(item.replies) ~= "table" then item.replies = {} end
                local existing = {}
                for _, er in ipairs(item.replies) do
                    if er.id then existing[er.id] = true end
                end
                for _, nr in ipairs(parsed_arr) do
                    if nr.id and not existing[nr.id] then
                        table.insert(item.replies, nr)
                        existing[nr.id] = true
                    end
                end
                item.replies_cont = rep.continuation
                chat_expanded[item.id] = true
                break
            end
        end
    end
    if chat_visible then render_chat_overlay() end
end)

mp.register_script_message("phaenna-overlay-comment-media", function(payload_str)
    local asset = utils.parse_json(payload_str or "")
    if type(asset) == "table" and asset.key and type(asset.paths) == "table" and #asset.paths > 0 then
        chat_media_assets[asset.key] = asset
        if chat_visible then render_chat_overlay() end
    end
end)

mp.register_script_message("phaenna-overlay-comment-translation", function(payload_str)
    local tr = utils.parse_json(payload_str or "")
    if type(tr) == "table" and tr.comment_id and tr.translated_text then
        chat_translations[tr.comment_id] = tr.translated_text
        if chat_visible then render_chat_overlay() end
    end
end)

local chat_highlight_ts = nil
mp.register_script_message("phaenna-set-highlight", function(ts_str)
    local n = tonumber(ts_str or "")
    if n and n >= 0 then
        chat_highlight_ts = n
    else
        chat_highlight_ts = nil
    end
end)

mp.add_forced_key_binding("H", "phaenna-jump-highlight", function()
    if chat_highlight_ts then
        mp.commandv("seek", tostring(chat_highlight_ts), "absolute")
        local mm = math.floor(chat_highlight_ts / 60)
        local ss = math.floor(chat_highlight_ts % 60)
        mp.osd_message(string.format("★ Jumped to Community Highlight (%d:%02d)", mm, ss), 2.5)
    else
        mp.osd_message("No community highlight available for this video", 1.8)
    end
end)

mp.add_forced_key_binding("C", "phaenna-toggle-chat", toggle_chat_overlay)
mp.add_forced_key_binding("Alt+c", "phaenna-cycle-chat-style", cycle_chat_style)
mp.add_forced_key_binding("Alt+r", "phaenna-refresh-comments", refresh_chat_comments)
mp.add_forced_key_binding("Alt+p", "phaenna-toggle-chat-replay", toggle_chat_replay)
mp.add_forced_key_binding("Alt+l", "phaenna-toggle-chat-side", toggle_chat_side)
mp.add_forced_key_binding("Alt+s", "phaenna-toggle-chat-sort", toggle_chat_sort)
mp.add_forced_key_binding("Alt+t", "phaenna-translate-chat-comment", chat_translate_selected)
mp.add_forced_key_binding("UP", "phaenna-chat-scroll-up", function() chat_scroll_delta(-1) end, { repeatable = true })
mp.add_forced_key_binding("DOWN", "phaenna-chat-scroll-down", function() chat_scroll_delta(1) end, { repeatable = true })
mp.add_forced_key_binding("WHEEL_UP", "phaenna-chat-wheel-up", function() chat_scroll_delta(-1) end, { repeatable = true })
mp.add_forced_key_binding("WHEEL_DOWN", "phaenna-chat-wheel-down", function() chat_scroll_delta(1) end, { repeatable = true })
mp.add_forced_key_binding("PGUP", "phaenna-chat-scroll-up-pg", function() chat_scroll_delta(-1) end, { repeatable = true })
mp.add_forced_key_binding("PGDWN", "phaenna-chat-scroll-down-pg", function() chat_scroll_delta(1) end, { repeatable = true })
mp.add_forced_key_binding("Alt+UP", "phaenna-chat-scroll-up-alt", function() chat_scroll_delta(-1) end, { repeatable = true })
mp.add_forced_key_binding("Alt+DOWN", "phaenna-chat-scroll-down-alt", function() chat_scroll_delta(1) end, { repeatable = true })
mp.add_forced_key_binding("MBTN_LEFT", "phaenna-chat-left-click", function() handle_chat_left_click(false) end)
mp.add_forced_key_binding("MBTN_LEFT_DBL", "phaenna-chat-left-dbl", function() handle_chat_left_click(true) end)
mp.add_forced_key_binding(";", "phaenna-chat-compose", function() open_chat_compose(nil) end)
mp.add_forced_key_binding("\\", "phaenna-chat-compose-bsl", function() open_chat_compose(nil) end)
mp.add_forced_key_binding("'", "phaenna-chat-toggle-replies", chat_toggle_replies)

L.start_anim()
"##;

fn player_support_dir() -> PathBuf {
    Config::cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("phaenna"))
        .join("player")
}

/// Write YouTube-parity keybindings config (`input.conf`) and return its path.
pub fn prepare_youtube_input_conf() -> Option<PathBuf> {
    let dir = player_support_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("phaenna_yt_input.conf");
    std::fs::write(&path, YOUTUBE_INPUT_CONF).ok().map(|_| path)
}

/// Write animated `mpv` Lua ASS loading overlay script and return its path.
pub fn prepare_loading_overlay_script() -> Option<PathBuf> {
    let dir = player_support_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("phaenna_loader.lua");
    std::fs::write(&path, PHAENNA_LOADER_LUA).ok().map(|_| path)
}

/// Write `mpv` live-edge controller Lua script and return its path.
pub fn prepare_live_controller_script() -> Option<PathBuf> {
    let dir = player_support_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("phaenna_live.lua");
    std::fs::write(&path, PHAENNA_LIVE_LUA).ok().map(|_| path)
}

fn sanitize_script_opt(s: &str) -> String {
    // mpv's `--script-opts` keyvalue_list parser treats double-quotes `"` as quoted string
    // delimiters (crashing with exit code 1 if any text/emoji follows the closing quote)
    // and treats a leading `%` as `%<byte_len>%` framing. Replace `"` with `'` and strip
    // delimiters & leading `%` so arbitrary YouTube titles/channel names never crash mpv.
    let cleaned = s
        .replace('"', "'")
        .replace([',', '\n', '\r', '=', '\\'], " ");
    cleaned.trim().trim_start_matches('%').trim().to_string()
}

pub fn youtube_watch_url(video_id: &str) -> String {
    let clean_id = video_id.trim_start_matches("RD");
    format!("https://www.youtube.com/watch?v={}", clean_id)
}

/// RAM-aware limits for `mpv`'s software-only decoded-frame lookahead queue (`--vd-queue-enable=yes`).
/// Caps memory conservatively so low-RAM hosts (e.g. 4 GB Raspberry Pi) never OOM.
pub fn sw_decode_queue_limits(ram_gb: Option<u32>) -> (&'static str, u32) {
    match ram_gb {
        Some(gb) if gb <= 4 => ("64MiB", 6),
        _ => ("128MiB", 8),
    }
}

fn shared_mpv_kv_flags(opts: &PlayOptions, profile: RenderProfile) -> Vec<String> {
    let use_live_pipeline = opts.is_live && opts.live_mode != LiveStreamMode::Off;
    let mut eff_master = if opts.performance_mode == PerformanceMode::Manual {
        opts.manual_mastering
    } else {
        ManualMasteringConfig::from_preset(opts.performance_mode)
    };
    eff_master.hwdec = opts.manual_mastering.hwdec;
    let dev = crate::services::platform::detect_device_profile();
    let caps = crate::services::platform::detect_player_capabilities();
    let (max_buf, back_buf) = if use_live_pipeline {
        opts.live_mode.demuxer_limits()
    } else {
        eff_master
            .demuxer_cache
            .effective_for_host(opts.performance_mode, dev.ram_gb)
            .limits()
    };
    let hwdec_val = eff_master.hwdec.resolve_mpv_hwdec(dev, caps);
    let sw_queue_active = eff_master.hwdec.wants_sw_decode_queue(dev, caps);
    let is_terminal_box = !opts.audio_headless && opts.terminal_box.is_piped_terminal();
    let is_gpu_overlay = !opts.audio_headless && opts.terminal_box.is_gpu_overlay();
    let mut flags = if opts.audio_headless {
        vec![
            "cache=yes".to_string(),
            "demuxer-readahead-secs=25".to_string(),
            format!("demuxer-max-bytes={max_buf}"),
            format!("demuxer-max-back-bytes={back_buf}"),
            format!("force-media-title={}", opts.title),
            "ao=pipewire,pulse,alsa".to_string(),
            "audio-format=float".to_string(),
            "audio-normalize-downmix=yes".to_string(),
            "audio-stream-silence=yes".to_string(),
            "vid=no".to_string(),
            "audio-display=no".to_string(),
            "video-sync=audio".to_string(),
            "interpolation=no".to_string(),
            "gapless-audio=yes".to_string(),
            "audio-buffer=0.35".to_string(),
            if opts.music_replaygain {
                "replaygain=track".to_string()
            } else {
                "replaygain=no".to_string()
            },
            "replaygain-preamp=0".to_string(),
            "replaygain-clip=no".to_string(),
            "volume-max=100".to_string(),
            "audio-pitch-correction=yes".to_string(),
            "pause=no".to_string(),
            "cache-pause-initial=no".to_string(),
        ]
    } else if is_terminal_box {
        let mut f = vec![
            "hwdec=auto-safe".to_string(),
            "cache=yes".to_string(),
            format!("demuxer-max-bytes={max_buf}"),
            format!("demuxer-max-back-bytes={back_buf}"),
            "audio-stream-silence=yes".to_string(),
            format!("force-media-title={}", opts.title),
        ];
        match opts.terminal_box {
            TerminalBoxVo::Kitty {
                width,
                height,
                fps,
                use_shm,
            } => {
                f.push("vo=kitty".to_string());
                f.push("vo-kitty-alt-screen=no".to_string());
                f.push("vo-kitty-config-clear=no".to_string());
                f.push(format!(
                    "vo-kitty-use-shm={}",
                    if use_shm { "yes" } else { "no" }
                ));
                f.push(format!("vo-kitty-width={}", width.clamp(160, 1920)));
                f.push(format!("vo-kitty-height={}", height.clamp(90, 1080)));
                f.push("vo-kitty-cols=80".to_string());
                f.push("vo-kitty-rows=24".to_string());
                f.push(format!("vf=fps={}", fps.clamp(12, 60)));
            }
            TerminalBoxVo::Tct { cols, rows, fps } => {
                f.push("vo=tct".to_string());
                f.push("vo-tct-algo=half-blocks".to_string());
                f.push(format!("vo-tct-width={}", cols.max(32)));
                f.push(format!("vo-tct-height={}", rows.max(12)));
                f.push(format!("vf=fps={}", fps.clamp(12, 24)));
            }
            TerminalBoxVo::Off | TerminalBoxVo::GpuOverlay => {}
        }
        if opts.quality_format.starts_with("bestaudio") {
            f.push("vid=no".to_string());
        }
        f
    } else {
        let effective_gpu_api = if opts.wayland_compat_tier == WaylandCompatTier::OpenGlFallback
            || matches!(
                opts.gpu_backend,
                GpuBackendPreference::OpenGl | GpuBackendPreference::SafeWayland
            ) {
            if caps.has_opengl {
                "opengl"
            } else {
                caps.effective_gpu_api(dev)
            }
        } else if opts.gpu_backend == GpuBackendPreference::Vulkan && caps.has_vulkan {
            "vulkan"
        } else {
            caps.effective_gpu_api(dev)
        };
        let mut f = vec![
            format!("hwdec={hwdec_val}"),
            format!("vo={}", caps.effective_vo()),
            format!("gpu-api={effective_gpu_api}"),
            "cache=yes".to_string(),
            format!("demuxer-max-bytes={max_buf}"),
            format!("demuxer-max-back-bytes={back_buf}"),
            "audio-stream-silence=yes".to_string(),
            format!("force-media-title={}", opts.title),
        ];
        if sw_queue_active {
            let (q_bytes, q_samples) = sw_decode_queue_limits(dev.ram_gb);
            f.push("vd-queue-enable=yes".to_string());
            f.push(format!("vd-queue-max-bytes={q_bytes}"));
            f.push(format!("vd-queue-max-samples={q_samples}"));
        }
        let wayland_safe_surface = opts.wayland_compat_tier
            >= WaylandCompatTier::SafeColorSurface
            || opts.gpu_backend == GpuBackendPreference::SafeWayland;
        if dev.os_label == "Linux" && dev.display_server == "Wayland" {
            if caps.has_swapchain_depth && effective_gpu_api != "opengl" {
                f.push("swapchain-depth=3".to_string());
            }
            if caps.has_wayland_content_type && !wayland_safe_surface {
                f.push("wayland-content-type=video".to_string());
            }
        }
        if is_gpu_overlay {
            f.push("border=no".to_string());
            f.push("ontop=yes".to_string());
            f.push("keepaspect=yes".to_string());
            f.push("keepaspect-window=no".to_string());
            f.push("auto-window-resize=no".to_string());
            f.push("osc=no".to_string());
            f.push("osd-bar=no".to_string());
        }
        if opts.quality_format.starts_with("bestaudio") {
            f.push("vid=no".to_string());
        }
        f
    };

    // Label the audio stream cleanly as "Phaenna" in PipeWire / PulseAudio / OS mixers.
    flags.push("audio-client-name=Phaenna".to_string());
    if opts.suppress_external_mpv_scripts {
        flags.push("load-scripts=no".to_string());
    }

    if !opts.audio_headless && !is_terminal_box {
        if let Some(focus_flag) = caps.focus_on_open_flag() {
            flags.push(focus_flag.to_string());
        }
        #[cfg(target_os = "linux")]
        {
            flags.push(format!(
                "wayland-app-id={}",
                crate::services::pip::PHAENNA_WAYLAND_APP_ID
            ));
            flags.push(format!(
                "x11-name={}",
                crate::services::pip::PHAENNA_WAYLAND_APP_ID
            ));
        }
        if opts.auto_pip {
            flags.push("fullscreen=no".to_string());
            flags.push("ontop=yes".to_string());
            flags.push("border=no".to_string());
            flags.push("keepaspect-window=yes".to_string());
            flags.push("window-scale=0.30".to_string());
            flags.push("geometry=30%x30%-24-24".to_string());
        } else if opts.auto_fullscreen {
            flags.push("fullscreen=yes".to_string());
        }

        if let Some(conf_path) = prepare_youtube_input_conf() {
            flags.push(format!("input-conf={}", conf_path.to_string_lossy()));
        }
    }

    let mut script_opt_parts: Vec<String> = Vec::new();
    if let Some(ytdlp_path) = find_binary("yt-dlp") {
        script_opt_parts.push(format!(
            "ytdl_hook-ytdl_path={}",
            sanitize_script_opt(&ytdlp_path.to_string_lossy())
        ));
    }

    if !opts.audio_headless && !is_terminal_box {
        if let Some(lua_path) = prepare_loading_overlay_script() {
            flags.push(format!("script={}", lua_path.to_string_lossy()));
            let safe_title = sanitize_script_opt(&opts.title);
            let mut safe_meta = if use_live_pipeline {
                format!("PHAENNA LIVE | {}", opts.live_mode.short_badge())
            } else {
                format!(
                    "PHAENNA {} | {}",
                    opts.performance_mode.short_badge(),
                    opts.motion_mode.short_badge()
                )
            };
            if opts.network_mode.is_congested() {
                safe_meta.push_str(&format!(" | {}", opts.network_mode.short_badge()));
            }
            script_opt_parts.push(format!("phaenna_title={safe_title}"));
            script_opt_parts.push(format!("phaenna_meta={safe_meta}"));
            let safe_ch = sanitize_script_opt(&opts.loading_channel);
            if !safe_ch.is_empty() {
                script_opt_parts.push(format!("phaenna_channel={safe_ch}"));
            }
            let safe_q = sanitize_script_opt(&opts.loading_quality);
            if !safe_q.is_empty() {
                script_opt_parts.push(format!("phaenna_quality={safe_q}"));
            }
            if let Some(dir) = opts
                .loading_art_dir
                .as_deref()
                .filter(|d| !d.trim().is_empty())
            {
                script_opt_parts.push(format!("phaenna_card_dir={}", sanitize_script_opt(dir)));
                script_opt_parts.push(format!(
                    "phaenna_card_count={}",
                    crate::services::loading_art::LOADING_ART_COUNT
                ));
                script_opt_parts.push(format!(
                    "phaenna_card_idx={}",
                    opts.loading_variant_idx % crate::services::loading_art::LOADING_ART_COUNT
                ));
            }
            script_opt_parts.push(format!("phaenna_auto_pip={}", if opts.auto_pip { "1" } else { "0" }));
            script_opt_parts.push(format!("phaenna_perf={}", opts.performance_mode.short_badge()));
            script_opt_parts.push(format!("phaenna_gov={}", eff_master.governor_mode.mpv_opt_value()));
            script_opt_parts.push(format!("phaenna_grain={:.3}", eff_master.organic_grain.luma_strength()));
            script_opt_parts.push(format!(
                "phaenna_deband={}",
                if eff_master.deband != DebandTier::Off { "1" } else { "0" }
            ));
            script_opt_parts.push(format!(
                "phaenna_hdr_peak={}",
                if eff_master.hdr_compute_peak { "1" } else { "0" }
            ));
            script_opt_parts.push(format!("phaenna_shader_opts={}", if caps.has_shader_opts { "1" } else { "0" }));
            script_opt_parts.push(format!(
                "phaenna_motion={}",
                match opts.motion_mode {
                    MotionMode::Off => "off",
                    MotionMode::Cadence => "cadence",
                    MotionMode::Smooth120Hz => "smooth120",
                }
            ));
            script_opt_parts.push(format!("phaenna_device={}", sanitize_script_opt(&dev.inspector_header())));
            let hud_lbls = build_hud_preset_labels(
                opts.picture_preset,
                opts.audio_eq_preset,
                opts.audio_loudnorm,
                opts.shader_mode,
                opts.performance_mode,
                opts.content_profile,
                eff_master,
                opts.is_sprout,
                opts.subtitles_enabled,
                opts.sub_lang.as_deref(),
            );
            script_opt_parts.push(format!(
                "phaenna_ui_mode={}",
                sanitize_script_opt(&hud_lbls.ui_mode)
            ));
            script_opt_parts.push(format!(
                "phaenna_sub_lbl={}",
                sanitize_script_opt(&hud_lbls.sub_lbl)
            ));
            script_opt_parts.push(format!(
                "phaenna_hud_font={}",
                sanitize_script_opt(resolve_hud_font_family())
            ));
            script_opt_parts.push(format!(
                "phaenna_serif_font={}",
                sanitize_script_opt(resolve_serif_font_family())
            ));
            script_opt_parts.push(format!(
                "phaenna_mono_font={}",
                sanitize_script_opt(resolve_mono_font_family())
            ));
            script_opt_parts.push(format!(
                "phaenna_pic_preset={}",
                sanitize_script_opt(&hud_lbls.pic_preset)
            ));
            script_opt_parts.push(format!(
                "phaenna_audio_preset={}",
                sanitize_script_opt(&hud_lbls.audio_preset)
            ));
            script_opt_parts.push(format!(
                "phaenna_shader_preset={}",
                sanitize_script_opt(&hud_lbls.shader_preset)
            ));
            script_opt_parts.push(format!(
                "phaenna_mode_lbl={}",
                sanitize_script_opt(&hud_lbls.mode_lbl)
            ));
            if !hud_lbls.profile_lbl.is_empty() {
                script_opt_parts.push(format!(
                    "phaenna_profile_lbl={}",
                    sanitize_script_opt(&hud_lbls.profile_lbl)
                ));
            }
            script_opt_parts.push(format!(
                "phaenna_scaler={}",
                sanitize_script_opt(&hud_lbls.scaler_lbl)
            ));
            script_opt_parts.push(format!(
                "phaenna_deband_lbl={}",
                sanitize_script_opt(&hud_lbls.deband_lbl)
            ));
            script_opt_parts.push(format!(
                "phaenna_decode_lbl={}",
                sanitize_script_opt(&hud_lbls.decode_lbl)
            ));
            if let Some(gb) = dev.ram_gb {
                script_opt_parts.push(format!("phaenna_ram_gb={gb}"));
            }
        }
    }

    if opts.local_file.is_none() {
        flags.push(format!(
            "network-timeout={}",
            opts.network_mode.network_timeout_secs()
        ));
        // Do NOT set `reconnect_streamed=1` or `reconnect_at_eof=1` here:
        // FFmpeg's HTTP protocol treats normal EOF at the end of each HLS live segment
        // as a dropped streamed connection and enters exponential reconnect backoff,
        // throttling live playback to ~230 KB/s regardless of network speed.
        flags.push(
            "stream-lavf-o=reconnect=1,reconnect_on_network_error=1,reconnect_on_http_error=5xx,reconnect_delay_max=3,reconnect_max_retries=5,multiple_requests=1"
                .to_string(),
        );
        if opts.is_live {
            // HLS-demuxer-specific options: retry failed segments cleanly at the HLS layer
            // instead of HTTP EOF reconnect, and keep persistent/pipelined connections active.
            flags.push(
                "demuxer-lavf-o=seg_max_retry=3,http_persistent=1,http_multiple=1".to_string(),
            );
        }
    }

    if use_live_pipeline {
        flags.push(format!(
            "demuxer-readahead-secs={}",
            opts.live_mode.readahead_secs()
        ));
        flags.push(format!(
            "cache-pause-initial={}",
            if opts.live_mode.cache_pause_initial() { "yes" } else { "no" }
        ));
        let live_pause_wait = if opts.network_mode.is_congested() {
            opts.live_mode.cache_pause_wait_secs().max(3.5)
        } else {
            opts.live_mode.cache_pause_wait_secs()
        };
        flags.push(format!("cache-pause-wait={:.1}", live_pause_wait));
        flags.push(format!(
            "hls-bitrate={}",
            opts.network_mode.live_hls_bitrate()
        ));
        flags.push("video-sync=audio".to_string());
        flags.push("interpolation=no".to_string());

        if let Some(live_lua) = prepare_live_controller_script() {
            flags.push(format!("scripts-append={}", live_lua.to_string_lossy()));
            let (trig, tgt, spd) = opts
                .live_mode
                .catchup_threshold_and_speed()
                .unwrap_or((999.0, 15.0, 1.0));
            let active_catchup = opts.live_auto_catchup
                && opts.live_mode.catchup_threshold_and_speed().is_some();
            script_opt_parts.push(format!(
                "phaenna_live_catchup={}",
                if active_catchup { "1" } else { "0" }
            ));
            script_opt_parts.push(format!("phaenna_live_trigger={trig:.1}"));
            script_opt_parts.push(format!("phaenna_live_target={tgt:.1}"));
            script_opt_parts.push(format!("phaenna_live_speed={spd:.2}"));
        }
    } else if opts.performance_mode == PerformanceMode::Swift {
        flags.push("video-sync=audio".to_string());
        flags.push("interpolation=no".to_string());
        if !opts.is_live {
            flags.push("hr-seek=yes".to_string());
        }
        if opts.local_file.is_none() {
            let readahead = if opts.network_mode.is_congested() {
                opts.network_mode.vod_readahead_secs()
            } else {
                25
            };
            flags.push(format!("demuxer-readahead-secs={readahead}"));
            flags.push("cache-pause-initial=no".to_string());
            flags.push("cache-pause-wait=0.5".to_string());
            if opts.network_mode.use_disk_cache() {
                flags.push("cache-on-disk=yes".to_string());
            }
        }
    } else if opts.audio_headless
        || is_terminal_box
        || opts.performance_mode == PerformanceMode::Efficient
    {
        flags.push("video-sync=audio".to_string());
        flags.push("interpolation=no".to_string());
        if is_terminal_box && !opts.is_live {
            flags.push("hr-seek=yes".to_string());
        }
        if opts.local_file.is_none() {
            flags.push(format!(
                "demuxer-readahead-secs={}",
                opts.network_mode.vod_readahead_secs()
            ));
            flags.push("cache-pause-initial=yes".to_string());
            flags.push(format!(
                "cache-pause-wait={:.1}",
                opts.network_mode.vod_cache_pause_wait_secs()
            ));
            if opts.network_mode.use_disk_cache() {
                flags.push("cache-on-disk=yes".to_string());
            }
        }
    } else {
        match opts.motion_mode {
            MotionMode::Off => {
                flags.push("video-sync=audio".to_string());
                flags.push("interpolation=no".to_string());
            }
            MotionMode::Cadence => {
                // Lock directly to true hardware VSync (`display-resample`) with fast clock
                // convergence (`video-sync-max-video-change=5`) to eliminate VSync drift micro-stutter.
                // Dynamic Governor keeps interpolation OFF on integer refresh ratios (zero blur/lag)
                // and engages crisp oversample on non-integer panels (e.g. 60fps on 144/165Hz).
                flags.push("video-sync=display-resample".to_string());
                flags.push("video-sync-max-video-change=5".to_string());
                flags.push("interpolation=no".to_string());
                flags.push("tscale=oversample".to_string());
            }
            MotionMode::Smooth120Hz => {
                // Lock to the display's real hardware refresh rate (never fake `override-display-fps=120`,
                // which caused periodic beat judder on non-120.000Hz panels) with clean `oversample` pacing.
                flags.push("video-sync=display-resample".to_string());
                flags.push("video-sync-max-video-change=5".to_string());
                flags.push("interpolation=yes".to_string());
                flags.push("tscale=oversample".to_string());
                flags.push("interpolation-threshold=0.01".to_string());
            }
        }
        if !opts.is_live {
            // Keep relative seeks (`j`/`l`/`LEFT`/`RIGHT`) frame- & audio-aligned across
            // separate YouTube video/audio streams so audio resumes immediately after seeking.
            flags.push("hr-seek=yes".to_string());
        }
        if opts.local_file.is_none() {
            flags.push(format!(
                "demuxer-readahead-secs={}",
                opts.network_mode.vod_readahead_secs()
            ));
            flags.push("cache-pause-initial=yes".to_string());
            flags.push(format!(
                "cache-pause-wait={:.1}",
                opts.network_mode.vod_cache_pause_wait_secs()
            ));
            if opts.network_mode.use_disk_cache() {
                flags.push("cache-on-disk=yes".to_string());
            }
        }
    }

    if profile != RenderProfile::Normal {
        script_opt_parts.push("phaenna_recovery=1".to_string());
    }
    let allow_shaders = profile == RenderProfile::Normal
        && !opts.audio_headless
        && !is_terminal_box
        && opts.performance_mode != PerformanceMode::Swift
        && (!use_live_pipeline || opts.live_mode == LiveStreamMode::SmoothDvr);
    let fused_sharp_active = allow_shaders
        && caps.has_shader_opts
        && opts.shader_mode != VideoShaderMode::Off
        && matches!(
            eff_master.glsl_stage,
            GlslStageMode::Guided444 | GlslStageMode::FullMastering
        );
    let eff_picture = if opts.is_sprout {
        PictureGrade::default()
    } else {
        opts.picture.clamped()
    };
    if !opts.audio_headless && !is_terminal_box && fused_sharp_active {
        let eq_s = ((eff_picture.sharpness as f64 / 50.0) * 0.55).clamp(-0.50, 0.55);
        script_opt_parts.push(format!("phaenna_eq_sharp={eq_s:.2}"));
        script_opt_parts.push(format!("phaenna_eq_sharp_int={}", eff_picture.sharpness));
    }

    if !script_opt_parts.is_empty() {
        flags.push(format!("script-opts={}", script_opt_parts.join(",")));
    }

    if opts.local_file.is_none() {
        let direct_opt = if use_live_pipeline {
            None
        } else {
            opts.direct_stream.as_ref()
        };
        if let Some(direct) = direct_opt {
            flags.push("ytdl=no".to_string());
            if let Some(ref ua) = direct.user_agent {
                if !ua.trim().is_empty() {
                    flags.push(format!("user-agent={ua}"));
                }
            }
            if let Some(ref aurl) = direct.audio_url {
                flags.push(format!("audio-file={aurl}"));
            }
        } else {
            flags.push(format!("ytdl-format={}", opts.quality_format));
            let vcodec_order = eff_master.codec_priority.format_sort_vcodec();
            let sort_spec = if opts.audio_headless {
                "abr,asr,lang".to_string()
            } else {
                match opts.dub_preference {
                    // Keep `lang` ahead of `abr` so YouTube's `language_preference=10` (Original)
                    // never loses to slightly higher-bitrate AI-dubbed audio tracks.
                    DubPreference::OriginalOnly => {
                        format!("lang,res:2160,fps,hdr,vcodec:{vcodec_order},vbr,abr")
                    }
                    DubPreference::PreferDubbed => {
                        format!("res:2160,fps,hdr,vcodec:{vcodec_order},vbr,abr")
                    }
                }
            };
            flags.push(format!("ytdl-raw-options-append=format-sort={sort_spec}"));
            flags.push("ytdl-raw-options-append=ignore-config=".to_string());
            flags.push("ytdl-raw-options-append=no-playlist=".to_string());
            if let Some(deno_path) = find_binary("deno") {
                flags.push(format!(
                    "ytdl-raw-options-append=js-runtimes=deno:{}",
                    deno_path.to_string_lossy()
                ));
            }
            if opts.force_ipv4 {
                flags.push("ytdl-raw-options-append=force-ipv4=".to_string());
            }
            if let Some(ref ytdl_proxy) = opts.ytdl_proxy {
                if !ytdl_proxy.trim().is_empty() {
                    flags.push(format!("ytdl-raw-options-append=proxy={}", ytdl_proxy.trim()));
                }
            }
            if !use_live_pipeline
                && opts
                    .network_mode
                    .effective_multistreams(opts.audio_multistreams, opts.performance_mode)
            {
                flags.push("ytdl-raw-options-append=audio-multistreams=".to_string());
            }
            if use_live_pipeline && opts.live_from_start {
                flags.push("ytdl-raw-options-append=live-from-start=".to_string());
            }
            if !opts.audio_headless {
                flags.push("ytdl-raw-options-append=write-sub=".to_string());
                flags.push("ytdl-raw-options-append=sub-langs=all".to_string());
            }
            if let Some(ref cpath) = opts.cookies_path {
                if cpath.exists() {
                    flags.push(format!(
                        "ytdl-raw-options-append=cookies={}",
                        cpath.to_string_lossy()
                    ));
                    if opts.mark_watched {
                        flags.push("ytdl-raw-options-append=mark-watched=".to_string());
                    }
                }
            }
        }
    }

    if opts.local_file.is_none() {
        if let Some(ref http_proxy) = opts.http_proxy {
            if !http_proxy.trim().is_empty() {
                flags.push(format!("http-proxy={}", http_proxy.trim()));
            }
        }
    }

    let alang = match opts.dub_preference {
        DubPreference::OriginalOnly => "und,orig".to_string(),
        DubPreference::PreferDubbed => {
            if opts.dub_lang.trim().is_empty() {
                "en".to_string()
            } else {
                opts.dub_lang.trim().to_string()
            }
        }
    };
    flags.push(format!("alang={alang}"));

    if let Some(ref af) = opts.audio_filter_chain {
        if !af.trim().is_empty() {
            flags.push(format!("af={af}"));
        }
    } else if opts.audio_loudnorm {
        flags.push(format!("af={LOUDNORM_FILTER}"));
    }

    if !use_live_pipeline {
        if let Some(start) = opts.start_pos {
            if start > 3.0 {
                flags.push(format!("start={:.1}", start));
            }
        }
    }

    if !opts.audio_headless {
        let lang = opts
            .sub_lang
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(crate::api::subtitles::subtitle_slang_arg)
            .unwrap_or_else(|| "en,eng,en-US,en-GB,en-orig".to_string());
        flags.push(format!("slang={}", lang));
        flags.push("sub-auto=fuzzy".to_string());
        flags.push(format!(
            "sub-visibility={}",
            if opts.subtitles_enabled { "yes" } else { "no" }
        ));
        if let Some(sub_url) = opts.sub_url.as_deref() {
            flags.push(format!("sub-file={}", sub_url));
        }
        for flag in opts.sub_style.to_mpv_flags() {
            flags.push(flag.trim_start_matches("--").to_string());
        }
    }

    let want_disable_colorspace_hint = opts.disable_colorspace_hint
        || opts.wayland_compat_tier >= WaylandCompatTier::SafeColorSurface
        || opts.gpu_backend == GpuBackendPreference::SafeWayland;

    // Bypass heavy 4K GLSL shader chains in LowLatency / BalancedLive, Terminal Box, or headless audio mode.
    if allow_shaders {
        if let Some(shaders) = prepare_video_shaders_with_mastering(
            opts.shader_mode,
            opts.performance_mode,
            Some(eff_master),
        ) {
            flags.push(format!("glsl-shaders={}", shaders));
        }
        let eq_s = ((eff_picture.sharpness as f64 / 50.0) * 0.55).clamp(-0.50, 0.55);
        for flag in mpv_mastering_flags_with_manual(
            opts.shader_mode,
            opts.mastering_profile,
            opts.performance_mode,
            Some(eff_master),
        ) {
            let trimmed = flag.trim_start_matches("--");
            if want_disable_colorspace_hint && trimmed.starts_with("target-colorspace-hint=") {
                continue;
            }
            if fused_sharp_active && trimmed.starts_with("glsl-shader-opts=") {
                flags.push(format!("{trimmed},eq_sharp={eq_s:.2}"));
            } else {
                flags.push(trimmed.to_string());
            }
        }
    }

    if want_disable_colorspace_hint
        && !opts.audio_headless
        && !is_terminal_box
        && caps.has_target_colorspace_hint
    {
        flags.push("target-colorspace-hint=no".to_string());
    }

    if !opts.audio_headless && !opts.is_sprout {
        let g = eff_picture;
        if g.brightness != 0 {
            flags.push(format!("brightness={}", g.brightness));
        }
        if g.contrast != 0 {
            flags.push(format!("contrast={}", g.contrast));
        }
        if g.saturation != 0 {
            flags.push(format!("saturation={}", g.saturation));
        }
        if g.gamma != 0 {
            flags.push(format!("gamma={}", g.gamma));
        }
        if g.hue != 0 {
            flags.push(format!("hue={}", g.hue));
        }
        // Only spawn mpv's separate unsharp-mask pass when fused GLSL RCAS is NOT active.
        if g.sharpness != 0 && !fused_sharp_active {
            flags.push(format!("sharpen={:.2}", g.sharpness as f64 / 50.0));
        }
    }

    if profile != RenderProfile::Normal {
        flags.push("glsl-shaders-clr".into());
        if caps.has_shader_opts_clear {
            flags.push("glsl-shader-opts-clr".into());
        }
    }
    if let RenderProfile::Independent(output) = profile {
        flags.retain(|flag| {
            let key = flag.split('=').next().unwrap_or_default();
            !matches!(
                key,
                "vo" | "gpu-api"
                    | "hwdec"
                    | "video-sync"
                    | "video-sync-max-video-change"
                    | "interpolation"
                    | "interpolation-threshold"
                    | "tscale"
                    | "swapchain-depth"
                    | "wayland-content-type"
                    | "target-colorspace-hint"
                    | "sharpen"
            )
        });
        flags.push(format!("vo={}", output.vo()));
        if output.uses_gpu() {
            flags.push("gpu-api=opengl".into());
            if caps.has_target_colorspace_hint {
                flags.push("target-colorspace-hint=no".into());
            }
        }
        flags.push("hwdec=no".into());
        flags.push("video-sync=audio".into());
        flags.push("interpolation=no".into());
    }
    flags
}

fn resolved_mpv_target(opts: &PlayOptions) -> String {
    let use_live_pipeline = opts.is_live && opts.live_mode != LiveStreamMode::Off;
    opts.local_file
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| {
            if !use_live_pipeline {
                opts.direct_stream.as_ref().map(|d| d.primary_url.clone())
            } else {
                None
            }
        })
        .unwrap_or_else(|| youtube_watch_url(&opts.video_id))
}

#[cfg(test)]
fn build_mpv_args(opts: &PlayOptions) -> Vec<String> {
    build_profile_args(opts, RenderProfile::Normal)
}

/// Build once per child. This also materializes the scripts and any active shaders.
pub fn build_profile_args(opts: &PlayOptions, profile: RenderProfile) -> Vec<String> {
    let mut args = if opts.audio_headless {
        vec![
            "--idle=yes".to_string(),
            "--force-window=no".to_string(),
        ]
    } else if opts.terminal_box.is_piped_terminal() {
        vec![
            "--idle=yes".to_string(),
            "--no-input-terminal".to_string(),
            "--really-quiet".to_string(),
        ]
    } else if matches!(profile, RenderProfile::Independent(_))
        || opts.wayland_compat_tier >= WaylandCompatTier::SafeColorSurface
        || opts.gpu_backend == GpuBackendPreference::SafeWayland
    {
        // Fallback for Wayland compositors (e.g. Hyprland + mpv 0.42 + Vulkan)
        // where `--force-window=immediate` triggers `CM Surface already exists`
        // (`wp_color_management_surface_v1` duplicate surface disconnect).
        vec!["--force-window=yes".to_string()]
    } else {
        vec!["--force-window=immediate".to_string()]
    };
    if let Some(ref sock) = opts.ipc_socket {
        args.push(format!("--input-ipc-server={}", sock));
    }
    for kv in shared_mpv_kv_flags(opts, profile) {
        args.push(format!("--{kv}"));
    }
    if let Some(ref log_path) = opts.log_file {
        args.push(format!("--log-file={}", log_path.display()));
        let level = if opts.debug_logging {
            "all=v"
        } else {
            "all=status,ytdl_hook=v,ffmpeg=warn"
        };
        args.push(format!("--msg-level={level}"));
    }
    args.push(resolved_mpv_target(opts));
    args
}

/// Launch `mpv` asynchronously in the background without blocking the TUI event loop.
pub fn spawn_player(opts: &PlayOptions, args: &[String]) -> Result<Child> {
    let bin = find_mpv_binary().ok_or_else(|| {
        AppError::Player(
            "mpv not found in PATH. Install mpv (e.g. brew/winget/pacman/apt) to launch streams."
                .to_string(),
        )
    })?;
    let mut cmd = Command::new(bin);
    if opts.local_file.is_none() {
        if let Some(ref http_proxy) = opts.http_proxy {
            let trimmed = http_proxy.trim();
            if !trimmed.is_empty() {
                cmd.env("http_proxy", trimmed)
                    .env("https_proxy", trimmed)
                    .env("HTTP_PROXY", trimmed)
                    .env("HTTPS_PROXY", trimmed);
                if let Some(ref np) = opts.no_proxy {
                    let np_trimmed = np.trim();
                    if !np_trimmed.is_empty() {
                        cmd.env("no_proxy", np_trimmed).env("NO_PROXY", np_trimmed);
                    }
                }
            }
        }
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Own process group on Unix so terminate can reap the whole tree
    // (mpv + its yt-dlp/deno children), mirroring Windows `taskkill /T`.
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd
        .spawn()
        .map_err(|e| AppError::Player(format!("Failed to launch mpv: {}", e)))?;
    Ok(child)
}

/// Extract a missing shared library name from Linux `ld.so` or macOS `dyld` errors.
fn extract_missing_shared_lib(stderr_text: &str) -> Option<String> {
    if let Some(idx) = stderr_text.find("error while loading shared libraries:") {
        let rest = &stderr_text[idx + "error while loading shared libraries:".len()..];
        let lib = rest.lines().next()?.split(':').next()?.trim();
        if !lib.is_empty() {
            return Some(lib.to_string());
        }
    }
    if let Some(idx) = stderr_text.find("Library not loaded:") {
        let rest = &stderr_text[idx + "Library not loaded:".len()..];
        let raw = rest.lines().next()?.trim();
        let lib = if raw.starts_with('/') || raw.starts_with('@') {
            raw.rsplit('/').next().unwrap_or(raw).trim()
        } else {
            raw
        };
        if !lib.is_empty() {
            return Some(lib.to_string());
        }
    }
    None
}

/// Inspect `mpv`/`ytdl_hook` `stdout` + `stderr` and exit code to surface actionable toast errors on crash.
pub fn classify_player_crash_stderr(stderr_text: &str, exit_code: Option<i32>) -> Option<String> {
    if stderr_text.contains("addOnDisposeCallback")
        || stderr_text.contains("Signature solving failed")
        || stderr_text.contains("n challenge solving failed")
        || stderr_text.contains("The page needs to be reloaded")
        || stderr_text.contains("Requested format is not available")
        || stderr_text.contains("Only images are available")
    {
        return Some(
            "Playback failed: yt-dlp YouTube extractor outdated — update `yt-dlp` and ensure `deno` is installed"
                .to_string(),
        );
    }
    if stderr_text.contains("HTTP Error 413") {
        return Some(
            "Playback failed: YouTube rejected oversized cookies (HTTP 413) — refresh session"
                .to_string(),
        );
    }
    if stderr_text.contains("Sign in to confirm")
        || stderr_text.contains("confirm you're not a bot")
        || stderr_text.contains("confirm you\u{2019}re not a bot")
    {
        return Some(
            "Playback failed: YouTube bot check — sign in via Google Account Hub [s]"
                .to_string(),
        );
    }
    if let Some(lib) = extract_missing_shared_lib(stderr_text) {
        return Some(format!(
            "System mpv is broken (missing {lib}) — update/reinstall mpv & ffmpeg (e.g. `sudo pacman -Syu`) and run `phaenna doctor`"
        ));
    }
    if stderr_text.contains("error while loading shared libraries")
        || stderr_text.contains("cannot open shared object file")
        || stderr_text.contains("Library not loaded:")
    {
        return Some(
            "System mpv is broken (missing shared library) — update/reinstall mpv & ffmpeg and run `phaenna doctor`"
                .to_string(),
        );
    }
    if is_wayland_color_surface_crash(stderr_text) {
        return Some(
            "Wayland color-surface conflict (mpv + Vulkan) — switch GPU API to OpenGL or Safe Wayland in Playback Studio [p] -> Mastering"
                .to_string(),
        );
    }
    if let Some(code) = exit_code {
        if code != 0 {
            let is_generic_exit = |l: &str| {
                l.starts_with("Exiting... (")
                    || l.starts_with("Failed to recognize file format")
                    || l.starts_with("Opening failed")
            };
            // First pass: prefer true root-cause lines ([ytdl_hook], yt-dlp ERROR, HTTP 403/429/404)
            // over generic downstream FFmpeg fallback messages like "Failed to recognize file format.".
            let err_line = stderr_text
                .lines()
                .rev()
                .map(str::trim)
                .find(|l| {
                    if l.is_empty() || is_generic_exit(l) {
                        return false;
                    }
                    let low = l.to_ascii_lowercase();
                    l.contains("[ytdl_hook]")
                        || l.contains("ERROR:")
                        || low.contains("http error 403")
                        || low.contains("http error 429")
                        || low.contains("http error 404")
                        || low.contains("private video")
                        || low.contains("video unavailable")
                        || low.contains("members-only")
                })
                .or_else(|| {
                    stderr_text
                        .lines()
                        .rev()
                        .map(str::trim)
                        .find(|l| {
                            if l.is_empty() || is_generic_exit(l) {
                                return false;
                            }
                            let low = l.to_ascii_lowercase();
                            low.contains("error")
                                || low.contains("failed")
                                || low.contains("removed")
                        })
                })
                .or_else(|| {
                    stderr_text
                        .lines()
                        .rev()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && !l.starts_with("Exiting... ("))
                })
                .or_else(|| stderr_text.lines().rev().map(str::trim).find(|l| !l.is_empty()));
            if let Some(line) = err_line {
                let mut clipped: String = line.chars().take(110).collect();
                if line.chars().count() > 110 {
                    clipped.push_str("...");
                }
                return Some(format!("Playback exited (code {code}): {clipped}"));
            }
            return Some(format!("Playback exited unexpectedly (code {code})"));
        }
    }
    None
}

/// Generate platform-appropriate mpv IPC socket/pipe path for a playback session.
pub fn ipc_socket_path(video_id: &str, session_id: u64) -> String {
    #[cfg(windows)]
    {
        format!(r"\\.\pipe\phaenna-{}-{}", video_id, session_id)
    }
    #[cfg(not(windows))]
    {
        std::env::temp_dir()
            .join(format!(
                "phaenna-{}-{video_id}-{session_id}.sock",
                std::process::id()
            ))
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn test_build_mpv_args_and_watch_url() {
        assert_eq!(
            youtube_watch_url("RDdQw4w9WgXcQ"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );

        let opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Test Video".to_string(),
            local_file: None,
            quality_format: "bestvideo[height<=1080]+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: Some(42.5),
            ipc_socket: Some("/tmp/yt-test.sock".to_string()),
            subtitles_enabled: true,
            sub_lang: Some("en".to_string()),
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Balanced,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Quality,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Smooth120Hz,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: true,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::BalancedLive,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            auto_fullscreen: false,
            auto_pip: false,
            audio_headless: false,
            music_replaygain: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: String::new(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };

        let args = build_mpv_args(&opts);
        assert!(args.iter().any(|a| a == "--input-ipc-server=/tmp/yt-test.sock"));
        assert!(args.iter().any(|a| a == "--start=42.5"));
        assert!(args.iter().any(|a| a.starts_with("--glsl-shaders=")));
        let dev = crate::services::platform::detect_device_profile();
        let expected_max = crate::config::DemuxerCachePreset::Medium160M
            .effective_for_host(PerformanceMode::Quality, dev.ram_gb)
            .limits()
            .0;
        assert!(args
            .iter()
            .any(|a| a == &format!("--demuxer-max-bytes={expected_max}")));
        assert!(args.iter().any(|a| a.contains("format-sort=")));
        assert!(args.iter().any(|a| a == "--ytdl-raw-options-append=audio-multistreams="));
        assert!(args.iter().any(|a| a == "--alang=und,orig"));
        assert!(args.iter().any(|a| a == "--af=lavfi=[dynaudnorm=f=50:g=7:p=0.9]"));
        assert!(args.iter().any(|a| a == "--audio-stream-silence=yes"));
        assert!(args.iter().any(|a| a == "--hr-seek=yes"));
        assert!(args.iter().any(|a| a == "--video-sync=display-resample"));
        assert!(args.iter().any(|a| a == "--video-sync-max-video-change=5"));
        assert!(!args.iter().any(|a| a.starts_with("--override-display-fps=")));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna-set-motion"));
        assert!(PHAENNA_LOADER_LUA.contains("RESOLUTION"));
        assert!(PHAENNA_LOADER_LUA.contains("FRAME RATE"));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna-ipc-select-quality"));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna-set-quality-menu"));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna-set-storyboard"));
        assert!(args.iter().any(|a| a.starts_with("--input-conf=")));
        assert!(args.iter().any(|a| a.starts_with("--script=")));
        assert!(args.last().unwrap().ends_with("v=dQw4w9WgXcQ"));

        let mut swift_opts = opts.clone();
        swift_opts.performance_mode = PerformanceMode::Swift;
        swift_opts.motion_mode = MotionMode::Cadence;
        let swift_args = build_mpv_args(&swift_opts);
        assert!(swift_args.iter().any(|a| a == "--cache-pause-initial=no"));
        assert!(swift_args.iter().any(|a| a == "--cache-pause-wait=0.5"));
        assert!(swift_args.iter().any(|a| a == "--demuxer-readahead-secs=25"));
        assert!(swift_args.iter().any(|a| a == "--video-sync=audio"));
        assert!(swift_args.iter().any(|a| a == "--interpolation=no"));
        assert!(swift_args.iter().any(|a| a == "--hr-seek=yes"));
        assert!(!swift_args.iter().any(|a| a.starts_with("--glsl-shaders=")));
        assert!(!swift_args.iter().any(|a| a.contains("audio-multistreams")));

        let mut eco_opts = opts.clone();
        eco_opts.performance_mode = PerformanceMode::Efficient;
        eco_opts.motion_mode = MotionMode::Cadence;
        let eco_args = build_mpv_args(&eco_opts);
        assert!(eco_args.iter().any(|a| a == "--demuxer-max-bytes=48MiB"));
        assert!(!eco_args.iter().any(|a| a.contains("audio-multistreams")));
        assert!(eco_args.iter().any(|a| a == "--scale=spline36"));
        assert!(eco_args.iter().any(|a| a == "--dscale=hermite"));
        assert!(eco_args.iter().any(|a| a == "--interpolation=no"));
        assert!(eco_args.iter().any(|a| a == "--video-sync=audio"));
        assert!(eco_args.iter().any(|a| a == "--audio-stream-silence=yes"));
        assert!(!eco_args.iter().any(|a| a == "--hr-seek=yes"));

        let mut bal_opts = opts.clone();
        bal_opts.performance_mode = PerformanceMode::Balanced;
        let bal_args = build_mpv_args(&bal_opts);
        assert!(bal_args.iter().any(|a| a == "--hdr-compute-peak=no"));
        assert!(bal_args.iter().any(|a| a == "--cscale=bilinear"));
        let expected_bal_dscale = if crate::services::shaders::ssim_shader_installed() {
            "--dscale=mitchell"
        } else {
            "--dscale=hermite"
        };
        assert!(bal_args.iter().any(|a| a == expected_bal_dscale));
        assert!(bal_args.iter().any(|a| a.contains("phaenna_gov=auto")));
        assert!(bal_args.iter().any(|a| a.contains("phaenna_grain=0.008")));

        let mut av1_opts = opts.clone();
        av1_opts.performance_mode = PerformanceMode::Manual;
        av1_opts.manual_mastering.codec_priority = crate::config::CodecPriority::Av1First;
        assert!(build_mpv_args(&av1_opts)
            .iter()
            .any(|a| a.contains("format-sort=lang,res:2160,fps,hdr,vcodec:av01")));

        let mut man_opts = opts.clone();
        man_opts.performance_mode = PerformanceMode::Manual;
        man_opts.manual_mastering.super_res = crate::config::SuperResMode::Auto1080p;
        man_opts.manual_mastering.tone_map = crate::config::ToneMapMode::Bt2446a;
        man_opts.manual_mastering.hdr_compute_peak = true;
        let man_args = build_mpv_args(&man_opts);
        assert!(man_args.iter().any(|a| a == "--tone-mapping=bt.2446a"));
        assert!(man_args.iter().any(|a| a == "--hdr-compute-peak=yes"));
    }

    #[test]
    fn test_build_mpv_full_shader_ipc_parity() {
        let opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Reference 4K Test".to_string(),
            local_file: None,
            quality_format: "bestvideo[height<=?4320][vcodec^=av01]+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: Some(18.0),
            ipc_socket: Some("/tmp/phaenna-mpv.sock".to_string()),
            subtitles_enabled: true,
            sub_lang: Some("en".to_string()),
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Reference4K,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Quality,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Cadence,
            dub_preference: DubPreference::PreferDubbed,
            dub_lang: "ar".to_string(),
            audio_multistreams: true,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::BalancedLive,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            auto_fullscreen: true,
            auto_pip: false,
            audio_headless: false,
            music_replaygain: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: String::new(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };

        let m_args = build_mpv_args(&opts);
        assert!(m_args
            .iter()
            .any(|a| a == "--input-ipc-server=/tmp/phaenna-mpv.sock"));
        assert!(m_args.iter().any(|a| a.starts_with("--glsl-shaders=")));
        assert!(m_args.iter().any(|a| a == "--deband=yes"));
        assert!(m_args.iter().any(|a| a == "--tone-mapping=spline"));
        assert!(m_args.iter().any(|a| a == "--fullscreen=yes"));
        assert!(m_args.iter().any(|a| a == "--start=18.0"));
        assert!(m_args.iter().any(|a| a == "--alang=ar"));
        assert!(m_args.iter().any(|a| a == "--slang=en,eng,en-US,en-GB,en-orig"));
        assert!(m_args
            .iter()
            .any(|a| a == "--ytdl-raw-options-append=write-sub="));
        assert!(m_args
            .iter()
            .any(|a| a == "--ytdl-raw-options-append=sub-langs=all"));
        assert!(m_args.last().unwrap().ends_with("v=dQw4w9WgXcQ"));
    }

    #[test]
    fn test_live_stream_mode_mpv_flags() {
        let opts = PlayOptions {
            video_id: "liveStream1".to_string(),
            title: "24/7 Live Stream".to_string(),
            local_file: None,
            quality_format: "best[height<=?1080][vcodec!^=av01][protocol^=m3u8]/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: Some(120.0),
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Reference4K,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Quality,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Smooth120Hz,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: true,
            live_mode: LiveStreamMode::LowLatency,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            auto_fullscreen: false,
            auto_pip: false,
            audio_headless: false,
            music_replaygain: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: String::new(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };

        let args = build_mpv_args(&opts);
        assert!(args.iter().any(|a| a == "--video-sync=audio"));
        assert!(args.iter().any(|a| a == "--interpolation=no"));
        assert!(args.iter().any(|a| a == "--cache-pause-initial=no"));
        assert!(args.iter().any(|a| a == "--cache-pause-wait=1.2"));
        assert!(args.iter().any(|a| a == "--demuxer-readahead-secs=3"));
        assert!(args.iter().any(|a| a.contains("reconnect=1")));
        assert!(args.iter().any(|a| a == "--stream-lavf-o=reconnect=1,reconnect_on_network_error=1,reconnect_on_http_error=5xx,reconnect_delay_max=3,reconnect_max_retries=5,multiple_requests=1"));
        assert!(args.iter().any(|a| a == "--demuxer-lavf-o=seg_max_retry=3,http_persistent=1,http_multiple=1"));
        assert!(!args.iter().any(|a| a.contains("reconnect_streamed")));
        assert!(!args.iter().any(|a| a.contains("reconnect_at_eof")));
        assert!(args.iter().any(|a| a.starts_with("--scripts-append=")));
        assert!(!args.iter().any(|a| a.starts_with("--start=")));
        assert!(!args.iter().any(|a| a.starts_with("--glsl-shaders=")));
        assert!(!args.iter().any(|a| a.contains("audio-multistreams")));
        assert!(!args.iter().any(|a| a == "--hr-seek=yes"));

        // LiveStreamMode::Off still plays live HLS and must also avoid reconnect_streamed
        // while keeping HLS demuxer segment retries & pipelining.
        let mut live_off_opts = opts.clone();
        live_off_opts.live_mode = LiveStreamMode::Off;
        let live_off_args = build_mpv_args(&live_off_opts);
        assert!(!live_off_args.iter().any(|a| a.contains("reconnect_streamed")));
        assert!(live_off_args.iter().any(|a| a == "--demuxer-lavf-o=seg_max_retry=3,http_persistent=1,http_multiple=1"));
        assert!(!live_off_args.iter().any(|a| a == "--hr-seek=yes"));
    }

    #[test]
    fn test_congested_wifi_and_direct_stream_mpv_flags() {
        let mut opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Congested WiFi Test".to_string(),
            local_file: None,
            quality_format: "bestvideo[height<=?720]+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Balanced,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Balanced,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Cadence,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::BalancedLive,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::CongestedWifi,
            force_ipv4: true,
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
            auto_fullscreen: false,
            auto_pip: false,
            audio_headless: false,
            music_replaygain: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: String::new(),
        };

        let wifi_args = build_mpv_args(&opts);
        assert!(wifi_args.iter().any(|a| a.contains("reconnect=1")));
        assert!(!wifi_args.iter().any(|a| a.contains("reconnect_streamed")));
        assert!(!wifi_args.iter().any(|a| a.contains("reconnect_at_eof")));
        assert!(!wifi_args.iter().any(|a| a.starts_with("--demuxer-lavf-o=")));
        assert!(wifi_args.iter().any(|a| a == "--network-timeout=12"));
        assert!(wifi_args.iter().any(|a| a == "--cache-pause-wait=4.5"));
        assert!(wifi_args.iter().any(|a| a == "--demuxer-readahead-secs=120"));
        assert!(wifi_args.iter().any(|a| a == "--cache-on-disk=yes"));
        assert!(wifi_args.iter().any(|a| a == "--ytdl-raw-options-append=force-ipv4="));
        assert!(!wifi_args.iter().any(|a| a.contains("audio-multistreams")));

        opts.direct_stream = Some(SelectedStreamPair {
            primary_url: "https://cdn.example.com/video_720p.webm".to_string(),
            audio_url: Some("https://cdn.example.com/audio_opus.webm".to_string()),
            height: 720,
            fps: 30.0,
            tbr_kbps: 1050.0,
            vcodec: "vp9".to_string(),
            user_agent: Some("PhaennaTest/1.0".to_string()),
            sub_url: None,
        });
        let direct_args = build_mpv_args(&opts);
        assert!(direct_args.iter().any(|a| a == "--ytdl=no"));
        assert!(direct_args
            .iter()
            .any(|a| a == "--audio-file=https://cdn.example.com/audio_opus.webm"));
        assert!(direct_args.iter().any(|a| a == "--user-agent=PhaennaTest/1.0"));
        assert_eq!(
            direct_args.last().unwrap(),
            "https://cdn.example.com/video_720p.webm"
        );

        let mut auto_fs_opts = opts.clone();
        auto_fs_opts.auto_fullscreen = true;
        auto_fs_opts.loading_art_dir = Some("/tmp/phaenna-portraits".to_string());
        auto_fs_opts.loading_variant_idx = 4;
        auto_fs_opts.loading_channel = "ByteByteGo".to_string();
        auto_fs_opts.loading_quality = "1080P".to_string();
        auto_fs_opts.start_pos = Some(65.0);
        let fs_args = build_mpv_args(&auto_fs_opts);
        assert!(fs_args.iter().any(|a| a == "--fullscreen=yes"));
        assert!(!fs_args.iter().any(|a| a == "--image-display-duration=2"));
        assert!(fs_args.iter().any(|a| a.contains("phaenna_card_dir=/tmp/phaenna-portraits")));
        assert!(fs_args.iter().any(|a| a.contains("phaenna_card_idx=4")));
        assert!(fs_args.iter().any(|a| a == "--start=65.0"));

        let mut pip_opts = opts;
        pip_opts.auto_pip = true;
        let pip_args = build_mpv_args(&pip_opts);
        assert!(pip_args.iter().any(|a| a == "--ontop=yes"));
        assert!(pip_args.iter().any(|a| a == "--border=no"));
        assert!(pip_args.iter().any(|a| a == "--window-scale=0.30"));
    }

    #[test]
    fn test_build_mpv_audio_filter_chain_composition() {
        assert!(build_mpv_audio_filter_chain(
            [0; 10],
            0,
            false,
            AudioChannelMode::Stereo,
            false,
            false
        )
        .is_none());

        let chain = build_mpv_audio_filter_chain(
            crate::config::AudioEqPreset::VoiceClarity.band_gains_db(),
            -2,
            false,
            AudioChannelMode::Crossfeed,
            true,
            true,
        )
        .unwrap();
        assert!(chain.starts_with("lavfi=["));
        assert!(chain.contains("volume=-2dB"));
        assert!(chain.contains("highpass=f=80"));
        assert!(chain.contains("equalizer=f=2000:t=q:w=1.4:g=3"));
        assert!(chain.contains("dynaudnorm=f=50:g=7:p=0.9"));
        assert!(chain.contains("crossfeed=strength=0.45:range=0.5"));

        // Bypass skips preamp + EQ bands while keeping spatial + loudnorm
        let bypassed = build_mpv_audio_filter_chain(
            crate::config::AudioEqPreset::BassBoost.band_gains_db(),
            -3,
            true,
            AudioChannelMode::WideStage,
            false,
            false,
        )
        .unwrap();
        assert!(!bypassed.contains("equalizer="));
        assert!(!bypassed.contains("volume="));
        assert!(bypassed.contains("extrastereo=m=1.45"));
    }

    #[test]
    fn test_classify_player_crash_stderr_and_ignore_config_flag() {
        assert!(classify_player_crash_stderr("", Some(0)).is_none());
        let outdated = classify_player_crash_stderr(
            "[ytdl_hook] ERROR: TypeError: a.addOnDisposeCallback is not a function",
            Some(2),
        )
        .unwrap();
        assert!(outdated.contains("yt-dlp YouTube extractor outdated"));

        let err413 = classify_player_crash_stderr(
            "[ytdl_hook] WARNING: HTTP Error 413: Request Entity Too Large",
            Some(2),
        )
        .unwrap();
        assert!(err413.contains("HTTP 413"));

        let generic = classify_player_crash_stderr(
            "[ffmpeg] TLS fatal error\nERROR: failed to open stream",
            Some(1),
        )
        .unwrap();
        assert!(generic.contains("code 1"));
        assert!(generic.contains("ERROR: failed to open stream"));

        let stdout_opt = classify_player_crash_stderr(
            "Option --focus-on-open was removed: Replaced by --focus-on\nError parsing option focus-on-open (option not found)\nExiting... (Fatal error)",
            Some(1),
        )
        .unwrap();
        assert!(stdout_opt.contains("code 1"));
        assert!(stdout_opt.contains("Error parsing option focus-on-open"));
        assert!(!stdout_opt.contains("Exiting..."));

        let missing_so = classify_player_crash_stderr(
            "/usr/bin/mpv: error while loading shared libraries: libx265.so.224: cannot open shared object file: No such file or directory",
            Some(127),
        )
        .unwrap();
        assert!(missing_so.contains("System mpv is broken (missing libx265.so.224)"));
        assert!(missing_so.contains("sudo pacman -Syu"));
        assert!(missing_so.contains("phaenna doctor"));

        let missing_dylib = classify_player_crash_stderr(
            "dyld: Library not loaded: /opt/homebrew/opt/x265/lib/libx265.224.dylib\n  Referenced from: /opt/homebrew/bin/mpv",
            Some(134),
        )
        .unwrap();
        assert!(missing_dylib.contains("System mpv is broken (missing libx265.224.dylib)"));

        let non_linker_127 = classify_player_crash_stderr("mpv: command not found", Some(127))
            .unwrap();
        assert!(non_linker_127.contains("Playback exited (code 127): mpv: command not found"));
        assert!(!non_linker_127.contains("System mpv is broken"));

        let host_caps = crate::services::platform::detect_player_capabilities();
        let mut vid_opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Test Video".to_string(),
            local_file: None,
            quality_format: "bestvideo+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Off,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Balanced,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Off,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: false,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::Off,
            live_from_start: false,
            live_auto_catchup: false,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            audio_headless: false,
            music_replaygain: false,
            auto_fullscreen: false,
            auto_pip: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: String::new(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };
        let vid_args = build_mpv_args(&vid_opts);
        if host_caps.has_focus_on {
            assert!(vid_args.iter().any(|a| a == "--focus-on=open"));
            assert!(!vid_args.iter().any(|a| a.starts_with("--focus-on-open")));
        }
        vid_opts.audio_headless = true;
        let aud_args = build_mpv_args(&vid_opts);
        assert!(!aud_args.iter().any(|a| a.starts_with("--focus-on")));
    }

    #[test]
    fn test_audio_headless_mpv_flags() {
        let opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Music Track".to_string(),
            local_file: None,
            quality_format: "bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: Some("/tmp/phaenna-music.sock".to_string()),
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Reference4K,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Quality,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Smooth120Hz,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: true,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::BalancedLive,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            auto_fullscreen: false,
            auto_pip: false,
            audio_headless: true,
            music_replaygain: true,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: String::new(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };
        let args = build_mpv_args(&opts);
        assert!(args.iter().any(|a| a == "--idle=yes"));
        assert!(args.iter().any(|a| a == "--force-window=no"));
        assert!(args.iter().any(|a| a == "--vid=no"));
        assert!(args.iter().any(|a| a == "--audio-display=no"));
        assert!(args.iter().any(|a| a == "--ao=pipewire,pulse,alsa"));
        assert!(args.iter().any(|a| a == "--audio-format=float"));
        assert!(args.iter().any(|a| a == "--audio-stream-silence=yes"));
        assert!(args.iter().any(|a| a == "--gapless-audio=yes"));
        assert!(args.iter().any(|a| a == "--audio-buffer=0.35"));
        assert!(args.iter().any(|a| a == "--replaygain=track"));
        assert!(args.iter().any(|a| a == "--audio-normalize-downmix=yes"));
        assert!(args.iter().any(|a| a == "--replaygain-preamp=0"));
        assert!(args.iter().any(|a| a == "--replaygain-clip=no"));
        assert!(args.iter().any(|a| a == "--volume-max=100"));
        assert!(args.iter().any(|a| a == "--video-sync=audio"));
        assert!(args.iter().any(|a| a == "--pause=no"));
        assert!(args.iter().any(|a| a == "--cache-pause-initial=no"));
        assert!(!args.iter().any(|a| a.starts_with("--glsl-shaders=")));
        assert!(!args.iter().any(|a| a.starts_with("--wayland-app-id=")));
        assert!(!args.iter().any(|a| a.starts_with("--vo=")));
        assert!(!args.iter().any(|a| a.starts_with("--hwdec=")));
        assert!(!args.iter().any(|a| a.starts_with("--tscale=")));
        assert!(!args.iter().any(|a| a == "--interpolation"));
        assert!(!args.iter().any(|a| a == "--video-sync=display-resample"));

        let mut raw_opts = opts;
        raw_opts.music_replaygain = false;
        let raw_args = build_mpv_args(&raw_opts);
        assert!(raw_args.iter().any(|a| a == "--replaygain=no"));
    }

    #[test]
    fn test_music_audio_filter_chain_prevents_clipping() {
        use crate::config::{
            AudioChannelMode, AudioEqPreset, MusicNormMode, MusicSettingsConfig,
            SavedMusicEqPreset,
        };

        let def_chain = build_music_audio_filter_chain(&MusicSettingsConfig::default()).unwrap();
        assert!(def_chain.contains("aformat=sample_fmts=dblp"));
        assert!(!def_chain.contains("volume="));
        assert!(def_chain.contains("alimiter=limit=0.985:attack=0.5:release=40:asc=true"));

        let bass_cfg = MusicSettingsConfig {
            eq_preset: AudioEqPreset::BassBoost,
            normalization: MusicNormMode::DynamicSoft,
            channel_mode: AudioChannelMode::Crossfeed,
            ..Default::default()
        };
        let bass_chain = build_music_audio_filter_chain(&bass_cfg).unwrap();
        // BassBoost max peak (+5 dB) -> exact -5 dB headroom compensation
        assert!(bass_chain.contains("volume=-5dB"), "got {bass_chain}");
        assert!(bass_chain.contains("equalizer=f=31:"));
        assert!(bass_chain.contains("dynaudnorm="));
        assert!(bass_chain.contains("crossfeed="));
        assert!(bass_chain.contains("alimiter="));

        // Saved custom EQ preset takes priority and applies its own bands cleanly
        let custom_cfg = MusicSettingsConfig {
            eq_preset: AudioEqPreset::Custom,
            preamp_db: -1,
            active_saved_eq: Some("Studio Punch".to_string()),
            saved_eq_presets: vec![SavedMusicEqPreset {
                name: "Studio Punch".to_string(),
                bands: [4, 2, 0, 0, 0, 1, 2, 3, 2, 1],
                preamp_db: -1,
            }],
            ..Default::default()
        };
        let custom_chain = build_music_audio_filter_chain(&custom_cfg).unwrap();
        assert!(custom_chain.contains("volume=-5dB"), "got {custom_chain}");
        assert!(custom_chain.contains("equalizer=f=31:t=q:w=1.4:g=4"));

        // Pure direct pass-through when Flat + preamp 0 + limiter disabled
        let raw_cfg = MusicSettingsConfig {
            anti_clip_limiter: false,
            normalization: MusicNormMode::Off,
            eq_preset: AudioEqPreset::Flat,
            preamp_db: 0,
            channel_mode: AudioChannelMode::Stereo,
            ..Default::default()
        };
        assert!(build_music_audio_filter_chain(&raw_cfg).is_none());
    }

    #[test]
    fn test_owned_player_process_registry_and_cleanup() {
        register_owned_player_process(0, None);
        unregister_owned_player_process(0);

        let mut child = std::process::Command::new("true")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let _ = child.wait();

        let tmp = tempfile::NamedTempFile::new().unwrap();
        let sock_path = tmp.path().to_string_lossy().into_owned();
        register_owned_player_process(pid, Some(sock_path.clone()));
        unregister_owned_player_process(pid);
        register_owned_player_process(pid, Some(sock_path));
        // Double termination should be safe and idempotent once drained
        terminate_owned_player_processes();
        terminate_owned_player_processes();
    }

    #[test]
    fn test_karaoke_audio_filter_chain_builds_stereotools_and_rubberband() {
        let cfg = crate::config::MusicSettingsConfig::default();
        let dsp = KaraokeAudioDsp {
            vocal_mode: KaraokeVocalMode::InstrumentalCut,
            pitch_semitones: -2,
            speed_pct: 90,
        };
        let chain = build_karaoke_audio_filter_chain_with_caps(&cfg, &dsp, true, true).unwrap();
        assert!(chain.contains("stereotools=mlev=0.06:slev=1.35"), "got {chain}");
        assert!(chain.contains("rubberband=pitch="), "got {chain}");
        assert!(chain.contains(":tempo=0.9000:formant=preserved"), "got {chain}");

        let fallback = build_karaoke_audio_filter_chain_with_caps(&cfg, &dsp, false, true).unwrap();
        assert!(fallback.contains("stereotools="));
        assert!(fallback.contains("atempo=0.9000"), "got {fallback}");
        assert!(!fallback.contains("rubberband"));
    }

    #[test]
    fn test_terminal_box_mpv_args_for_kitty_and_tct() {
        let base = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Test Stream".to_string(),
            local_file: None,
            quality_format: "bestvideo[height<=?720]+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Kitty {
                width: 1280,
                height: 720,
                fps: 30,
                use_shm: true,
            },
            start_pos: None,
            ipc_socket: Some("/tmp/phaenna-tbox.sock".to_string()),
            subtitles_enabled: true,
            sub_lang: Some("en".to_string()),
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Reference4K,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Balanced,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Cadence,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: false,
            audio_filter_chain: Some("lavfi=[equalizer=f=60:t=q:w=1.4:g=3]".to_string()),
            is_live: false,
            live_mode: LiveStreamMode::BalancedLive,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            audio_headless: false,
            music_replaygain: false,
            auto_fullscreen: true,
            auto_pip: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: "Test".to_string(),
            loading_quality: "720P".to_string(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };

        let kitty_args = build_mpv_args(&base);
        assert!(kitty_args.contains(&"--no-input-terminal".to_string()));
        assert!(kitty_args.contains(&"--really-quiet".to_string()));
        assert!(kitty_args.contains(&"--vo=kitty".to_string()));
        assert!(kitty_args.contains(&"--vo-kitty-alt-screen=no".to_string()));
        assert!(kitty_args.contains(&"--vo-kitty-config-clear=no".to_string()));
        assert!(kitty_args.contains(&"--vo-kitty-use-shm=yes".to_string()));
        assert!(kitty_args.contains(&"--vo-kitty-width=1280".to_string()));
        assert!(kitty_args.contains(&"--vo-kitty-height=720".to_string()));
        assert!(kitty_args.contains(&"--vf=fps=30".to_string()));
        assert!(kitty_args.iter().any(|a| a.starts_with("--input-ipc-server=")));
        assert!(kitty_args.iter().any(|a| a.starts_with("--af=")));
        assert!(!kitty_args.iter().any(|a| a.starts_with("--glsl-shaders=")));
        assert!(!kitty_args.contains(&"--force-window=immediate".to_string()));
        assert!(!kitty_args.contains(&"--fullscreen=yes".to_string()));

        let mut tct_opts = base;
        tct_opts.terminal_box = TerminalBoxVo::Tct {
            cols: 100,
            rows: 28,
            fps: 20,
        };
        let tct_args = build_mpv_args(&tct_opts);
        assert!(tct_args.contains(&"--vo=tct".to_string()));
        assert!(tct_args.contains(&"--vo-tct-algo=half-blocks".to_string()));
        assert!(tct_args.contains(&"--vo-tct-width=100".to_string()));
        assert!(tct_args.contains(&"--vo-tct-height=28".to_string()));
        assert!(tct_args.contains(&"--vf=fps=20".to_string()));
        assert!(!tct_args.iter().any(|a| a.starts_with("--glsl-shaders=")));
    }

    #[test]
    fn test_governor_script_opts_respect_deband_and_stable_cadence() {
        let mut manual_off = ManualMasteringConfig::from_preset(PerformanceMode::Balanced);
        manual_off.deband = DebandTier::Off;
        manual_off.hdr_compute_peak = false;

        let opts = PlayOptions {
            video_id: "gov_test".to_string(),
            title: "Governor Stability".to_string(),
            local_file: None,
            quality_format: "bestvideo+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: false,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Reference4K,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Manual,
            manual_mastering: manual_off,
            motion_mode: MotionMode::Cadence,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: false,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::Off,
            live_from_start: false,
            live_auto_catchup: false,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            audio_headless: false,
            music_replaygain: false,
            auto_fullscreen: false,
            auto_pip: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: "4K".to_string(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };

        let args = build_mpv_args(&opts);
        let script_opts = args
            .iter()
            .find(|a| a.starts_with("--script-opts="))
            .expect("script-opts emitted");
        assert!(script_opts.contains("phaenna_deband=0"));
        assert!(script_opts.contains("phaenna_hdr_peak=0"));
        assert!(script_opts.contains("phaenna_pic_preset=Neutral"));
        assert!(script_opts.contains("phaenna_audio_preset=Flat"));
        assert!(script_opts.contains("phaenna_shader_preset="));
        assert!(script_opts.contains("phaenna_scaler=Spline36"));
        assert!(script_opts.contains("phaenna_deband_lbl=OFF"));

        // Verify Lua governor no longer has the drop_delta feedback loop or VBR deband recompile
        assert!(PHAENNA_LOADER_LUA.contains("user_deband_enabled"));
        assert!(PHAENNA_LOADER_LUA.contains("user_hdr_peak_enabled"));
        assert!(PHAENNA_LOADER_LUA.contains("sync_motion_cadence"));
        assert!(PHAENNA_LOADER_LUA.contains("mp.get_property_number(\"container-fps\""));
        assert!(!PHAENNA_LOADER_LUA.contains("drop_delta >= 3"));
        assert!(!PHAENNA_LOADER_LUA.contains("deband-iterations"));
        // Verify upgraded Bento HUD has live preset sync + dynamic bar charts
        assert!(PHAENNA_LOADER_LUA.contains("phaenna-set-presets"));
        assert!(PHAENNA_LOADER_LUA.contains("vo-passes"));
        assert!(PHAENNA_LOADER_LUA.contains("draw_meter"));
        assert!(PHAENNA_LOADER_LUA.contains("LIVE RESOURCE & THERMAL BUDGET"));
        assert!(PHAENNA_LOADER_LUA.contains("ACTIVE PRESETS"));
        assert!(PHAENNA_LOADER_LUA.contains("Picture EQ"));
        assert!(PHAENNA_LOADER_LUA.contains("Overall Load"));
        assert!(PHAENNA_LOADER_LUA.contains("Memory"));
        assert!(PHAENNA_LOADER_LUA.contains("SYSTEM & HEALTH"));
        assert!(PHAENNA_LOADER_LUA.contains("Smoothness"));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna_hud_font"));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna_ui_mode"));
        assert!(PHAENNA_LOADER_LUA.contains("\\fs17"));
        assert!(PHAENNA_LOADER_LUA.contains("ram_budget_mb"));
        assert!(PHAENNA_LOADER_LUA.contains("phaenna-set-eq-sharp"));
        assert!(PHAENNA_LOADER_LUA.contains("host_heatpipe_w"));
        assert!(!resolve_hud_font_family().is_empty());
        assert!(script_opts.contains("phaenna_hud_font="));
        assert!(script_opts.contains("phaenna_ui_mode=savage"));

        // Verify root-cause error beats generic FFmpeg "Failed to recognize file format."
        let masked = "[ytdl_hook] ERROR: HTTP Error 403: Forbidden\nFailed to recognize file format.\nExiting... (Errors when loading file)\n";
        let classified = classify_player_crash_stderr(masked, Some(2)).expect("classified");
        assert!(classified.contains("403"), "expected root cause 403, got: {classified}");
        assert!(!classified.contains("Failed to recognize file format"));

        // Verify quoted & percent-prefixed titles are safely sanitized for mpv --script-opts
        let quoted_title = sanitize_script_opt("\"YOU'LL NEVER GUESS WHO MY SUPPORT IS\" 😂");
        assert!(!quoted_title.contains('"'));
        let pct_title = sanitize_script_opt("%100% REAL");
        assert!(!pct_title.starts_with('%'));

        // Verify Mode + Content Profile labels are emitted cleanly to Savage mpv HUD
        let mut prof_opts = opts.clone();
        prof_opts.content_profile = Some(ContentProfile::GamingFast);
        let prof_args = build_mpv_args(&prof_opts);
        let prof_so = prof_args
            .iter()
            .find(|a| a.starts_with("--script-opts="))
            .expect("script-opts");
        assert!(prof_so.contains("phaenna_mode_lbl=Custom"));
        assert!(prof_so.contains("phaenna_profile_lbl=Gaming & Fast Motion"));
        assert!(PHAENNA_LOADER_LUA.contains("SAVAGE · "));
        assert!(PHAENNA_LOADER_LUA.contains("SPROUT · "));
        assert!(!PHAENNA_LOADER_LUA.contains("gpu_pct >= 25 and \"Balanced\""));

        // Verify Sprout mode NEVER leaks Savage Picture EQ or Content Profiles into mpv
        let mut sprout_opts = opts;
        sprout_opts.is_sprout = true;
        sprout_opts.picture_preset = PicturePreset::AnimeVivid;
        sprout_opts.picture = PicturePreset::AnimeVivid.grade();
        sprout_opts.content_profile = Some(ContentProfile::GamingFast);
        sprout_opts.subtitles_enabled = true;
        sprout_opts.sub_lang = Some("en".to_string());
        let sprout_args = build_mpv_args(&sprout_opts);
        let sprout_so = sprout_args
            .iter()
            .find(|a| a.starts_with("--script-opts="))
            .expect("script-opts");
        assert!(sprout_so.contains("phaenna_ui_mode=sprout"));
        assert!(sprout_so.contains("phaenna_pic_preset=Standard"));
        assert!(!sprout_so.contains("Anime Vivid"));
        assert!(!sprout_so.contains("phaenna_profile_lbl="));
        assert!(sprout_so.contains("phaenna_mode_lbl=Balanced"));
        assert!(sprout_so.contains("phaenna_sub_lbl=English"));
        assert!(!sprout_args.iter().any(|a| a.starts_with("--contrast=")));
        assert!(!sprout_args.iter().any(|a| a.starts_with("--saturation=")));
        assert!(!sprout_args.iter().any(|a| a.starts_with("--sharpen=")));
    }

    #[test]
    fn test_sw_decode_queue_limits_and_hwdec_queue_safety_in_mpv_args() {
        assert_eq!(sw_decode_queue_limits(Some(2)), ("64MiB", 6));
        assert_eq!(sw_decode_queue_limits(Some(4)), ("64MiB", 6));
        assert_eq!(sw_decode_queue_limits(Some(16)), ("128MiB", 8));
        assert_eq!(sw_decode_queue_limits(None), ("128MiB", 8));

        // Verify CpuSmoothQueue forces --hwdec=no whenever --vd-queue-enable=yes is emitted
        let mut manual = ManualMasteringConfig::from_preset(PerformanceMode::Quality);
        manual.hwdec = crate::config::HwdecMode::CpuSmoothQueue;
        let mut opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Test".to_string(),
            local_file: None,
            quality_format: "best".to_string(),
            cookies_path: None,
            mark_watched: false,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Off,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Quality,
            manual_mastering: manual,
            motion_mode: MotionMode::Cadence,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: false,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::Off,
            live_from_start: false,
            live_auto_catchup: false,
            network_mode: NetworkMode::Normal,
            force_ipv4: false,
            audio_headless: false,
            music_replaygain: false,
            auto_fullscreen: false,
            auto_pip: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: "1080p".to_string(),
            picture: PictureGrade::default(),
            picture_preset: PicturePreset::default(),
            audio_eq_preset: AudioEqPreset::default(),
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };
        let args = build_mpv_args(&opts);
        assert!(args.iter().any(|a| a == "--hwdec=no"));
        if args.iter().any(|a| a == "--vd-queue-enable=yes") {
            assert!(args.iter().any(|a| a.starts_with("--vd-queue-max-bytes=")));
            assert!(args.iter().any(|a| a.starts_with("--vd-queue-max-samples=")));
        }

        // Verify FullGpu NEVER emits --vd-queue-enable=yes
        opts.manual_mastering.hwdec = crate::config::HwdecMode::FullGpu;
        let gpu_args = build_mpv_args(&opts);
        assert!(!gpu_args.iter().any(|a| a == "--vd-queue-enable=yes"));
        let gpu_so = gpu_args
            .iter()
            .find(|a| a.starts_with("--script-opts="))
            .expect("script-opts");
        assert!(gpu_so.contains("phaenna_decode_lbl=Full GPU (Vulkan First)"));

        // Verify responsive HUD layout, accurate Decoding status, hard clipping, and zero lightning emoji
        assert!(PHAENNA_LOADER_LUA.contains("osd-dimensions"));
        assert!(PHAENNA_LOADER_LUA.contains("format_decode_status"));
        assert!(PHAENNA_LOADER_LUA.contains("Smooth CPU Queue"));
        assert!(PHAENNA_LOADER_LUA.contains("GPU · VideoToolbox"));
        assert!(PHAENNA_LOADER_LUA.contains("GPU · VA-API"));
        assert!(PHAENNA_LOADER_LUA.contains("local compact = (aspect < 1.35)"));
        assert!(PHAENNA_LOADER_LUA.contains("\\clip("));
        assert!(!PHAENNA_LOADER_LUA.contains('⚡'));

        // Verify mpv proxy flags are emitted only when configured
        assert!(!gpu_args.iter().any(|a| a.starts_with("--http-proxy=")));
        assert!(!gpu_args
            .iter()
            .any(|a| a.starts_with("--ytdl-raw-options-append=proxy=")));

        opts.http_proxy = Some("http://127.0.0.1:54321".to_string());
        opts.ytdl_proxy = Some("socks5h://127.0.0.1:10808".to_string());
        let proxy_args = build_mpv_args(&opts);
        assert!(proxy_args
            .iter()
            .any(|a| a == "--http-proxy=http://127.0.0.1:54321"));
        assert!(proxy_args
            .iter()
            .any(|a| a == "--ytdl-raw-options-append=proxy=socks5h://127.0.0.1:10808"));

        // Verify optional diagnostic log flags
        assert!(!proxy_args.iter().any(|a| a.starts_with("--log-file=")));
        opts.log_file = Some(PathBuf::from("/tmp/mpv-last.log"));
        opts.debug_logging = false;
        let log_args = build_mpv_args(&opts);
        assert!(log_args.iter().any(|a| a == "--log-file=/tmp/mpv-last.log"));
        assert!(log_args
            .iter()
            .any(|a| a == "--msg-level=all=status,ytdl_hook=v,ffmpeg=warn"));

        opts.debug_logging = true;
        let dbg_args = build_mpv_args(&opts);
        assert!(dbg_args.iter().any(|a| a == "--log-file=/tmp/mpv-last.log"));
        assert!(dbg_args.iter().any(|a| a == "--msg-level=all=v"));
    }

    #[test]
    fn test_mpv_audio_client_name_and_load_scripts_guard() {
        let mut opts = PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Mixer Test".to_string(),
            local_file: None,
            quality_format: "bestvideo[height<=1080]+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Off,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Balanced,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Off,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::Off,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::default(),
            force_ipv4: false,
            audio_headless: false,
            music_replaygain: false,
            auto_fullscreen: false,
            auto_pip: false,
            loading_art_dir: None,
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: String::new(),
            loading_quality: "1080p".to_string(),
            picture: PictureGrade::default(),
            picture_preset: crate::config::PicturePreset::Neutral,
            audio_eq_preset: crate::config::AudioEqPreset::Flat,
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        };

        let video_args = build_mpv_args(&opts);
        assert_eq!(
            video_args
                .iter()
                .filter(|a| a.as_str() == "--audio-client-name=Phaenna")
                .count(),
            1
        );
        assert_eq!(
            video_args
                .iter()
                .filter(|a| a.as_str() == "--load-scripts=no")
                .count(),
            0
        );

        opts.audio_headless = true;
        opts.suppress_external_mpv_scripts = true;
        let audio_args = build_mpv_args(&opts);
        assert_eq!(
            audio_args
                .iter()
                .filter(|a| a.as_str() == "--audio-client-name=Phaenna")
                .count(),
            1
        );
        assert_eq!(
            audio_args
                .iter()
                .filter(|a| a.as_str() == "--load-scripts=no")
                .count(),
            1
        );
    }

    pub(crate) fn wayland_opts() -> PlayOptions {
        PlayOptions {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "Wayland Test".to_string(),
            local_file: None,
            quality_format: "bestvideo[height<=1080]+bestaudio/best".to_string(),
            cookies_path: None,
            mark_watched: true,
            terminal_box: TerminalBoxVo::Off,
            start_pos: None,
            ipc_socket: None,
            subtitles_enabled: false,
            sub_lang: None,
            sub_url: None,
            sub_style: SubtitleStyleConfig::default(),
            shader_mode: VideoShaderMode::Off,
            mastering_profile: VideoMasteringProfile::StandardHd,
            performance_mode: PerformanceMode::Balanced,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::Off,
            dub_preference: DubPreference::OriginalOnly,
            dub_lang: "en".to_string(),
            audio_multistreams: true,
            audio_loudnorm: false,
            audio_filter_chain: None,
            is_live: false,
            live_mode: LiveStreamMode::Off,
            live_from_start: false,
            live_auto_catchup: true,
            network_mode: NetworkMode::default(),
            force_ipv4: false,
            audio_headless: false,
            music_replaygain: false,
            auto_fullscreen: false,
            auto_pip: false,
            loading_art_dir: Some("/tmp/phaenna-portraits".to_string()),
            loading_variant_idx: 0,
            suppress_external_mpv_scripts: false,
            wayland_compat_tier: WaylandCompatTier::Standard,
            gpu_backend: GpuBackendPreference::Auto,
            disable_colorspace_hint: false,
            loading_channel: "Test".to_string(),
            loading_quality: "1080P".to_string(),
            picture: PictureGrade::default(),
            picture_preset: crate::config::PicturePreset::Neutral,
            audio_eq_preset: crate::config::AudioEqPreset::Flat,
            content_profile: None,
            is_sprout: false,
            direct_stream: None,
            http_proxy: None,
            ytdl_proxy: None,
            no_proxy: None,
            log_file: None,
            debug_logging: false,
        }
    }

    #[test]
    fn test_wayland_color_surface_fallback_and_detection() {
        let mut opts = wayland_opts();
        let imm_args = build_mpv_args(&opts);
        assert!(imm_args.iter().any(|a| a == "--force-window=immediate"));
        assert!(!imm_args.iter().any(|a| a == "--force-window=yes"));
        assert!(imm_args
            .iter()
            .any(|a| a.contains("phaenna_card_dir=/tmp/phaenna-portraits")));

        opts.wayland_compat_tier = WaylandCompatTier::SafeColorSurface;
        let yes_args = build_mpv_args(&opts);
        assert!(yes_args.iter().any(|a| a == "--force-window=yes"));
        assert!(!yes_args.iter().any(|a| a == "--force-window=immediate"));
        assert!(yes_args
            .iter()
            .any(|a| a.contains("phaenna_card_dir=/tmp/phaenna-portraits")));
        assert!(!yes_args.iter().any(|a| a == "--target-colorspace-hint=auto"));

        opts.wayland_compat_tier = WaylandCompatTier::OpenGlFallback;
        let gl_args = build_mpv_args(&opts);
        assert!(gl_args.iter().any(|a| a == "--force-window=yes"));
        assert!(!gl_args.iter().any(|a| a == "--swapchain-depth=3"));
        assert!(!gl_args.iter().any(|a| a == "--wayland-content-type=video"));
        if crate::services::platform::detect_player_capabilities().has_opengl {
            assert!(gl_args.iter().any(|a| a == "--gpu-api=opengl"));
        }

        // Respect explicit user GPU backend preferences when computing next fallback tier
        assert_eq!(
            WaylandCompatTier::Standard.next_fallback_for(GpuBackendPreference::Auto),
            Some(WaylandCompatTier::SafeColorSurface)
        );
        assert_eq!(
            WaylandCompatTier::SafeColorSurface.next_fallback_for(GpuBackendPreference::Auto),
            Some(WaylandCompatTier::OpenGlFallback)
        );
        assert_eq!(
            WaylandCompatTier::Standard.next_fallback_for(GpuBackendPreference::SafeWayland),
            None
        );
        assert_eq!(
            WaylandCompatTier::SafeColorSurface.next_fallback_for(GpuBackendPreference::OpenGl),
            None
        );
        assert_eq!(
            WaylandCompatTier::SafeColorSurface.next_fallback_for(GpuBackendPreference::Vulkan),
            None
        );

        // Hard protocol errors always trigger, even if mpv prints Exiting... (Quit)
        assert!(is_wayland_color_surface_crash("wp_color_management_v1: CM Surface already exists"));
        assert!(is_wayland_color_surface_crash(
            "wp_color_management_v1: CM Surface already exists\nExiting... (Quit)"
        ));
        assert!(is_wayland_color_surface_crash("[vo/gpu-next/vulkan] VK_ERROR_SURFACE_LOST_KHR"));
        assert!(is_wayland_color_surface_crash("wp_color_management_surface_v1 error: already exists"));
        assert!(!is_wayland_color_surface_crash("Exiting... (End of file)"));
        // Long-running teardown ignores benign VK_ERROR_SURFACE_LOST_KHR on clean quit/EOF
        assert!(!is_wayland_color_surface_crash_with_elapsed(
            "[vo/gpu-next/vulkan] VK_ERROR_SURFACE_LOST_KHR\nExiting... (Quit)",
            Some(30_000),
        ));
        assert!(!is_wayland_color_surface_crash(
            "[vo/gpu-next/vulkan] VK_ERROR_SURFACE_LOST_KHR\nExiting... (End of file)"
        ));
        // Early startup (< 12s) VK_ERROR_SURFACE_LOST_KHR MUST trigger even with Exiting... (Quit)/(EOF)
        assert!(is_wayland_color_surface_crash_with_elapsed(
            "[   1.602][e][vo/gpu-next/libplacebo] Failed acquiring swapchain image: VK_ERROR_SURFACE_LOST_KHR\nExiting... (Quit)",
            Some(1_640),
        ));
        assert!(is_wayland_color_surface_crash_with_elapsed(
            "[   1.602][e][vo/gpu-next/libplacebo] Failed acquiring swapchain image: VK_ERROR_SURFACE_LOST_KHR\nExiting... (End of file)",
            Some(1_640),
        ));

        let classified = classify_player_crash_stderr(
            "[vo/gpu-next/vulkan] VK_ERROR_SURFACE_LOST_KHR",
            Some(0),
        )
        .expect("should classify Wayland color-surface crash");
        assert!(classified.contains("Wayland color-surface conflict"));
    }

    #[test]
    fn test_youtube_input_conf_includes_arabic_layout_bindings() {
        assert!(YOUTUBE_INPUT_CONF.contains("f script-binding phaenna-toggle-fullscreen"));
        assert!(YOUTUBE_INPUT_CONF.contains("ب script-binding phaenna-toggle-fullscreen"));
        assert!(YOUTUBE_INPUT_CONF.contains("ن cycle pause"));
        assert!(YOUTUBE_INPUT_CONF.contains("ت seek -10"));
        assert!(YOUTUBE_INPUT_CONF.contains("م seek 10"));
        assert!(YOUTUBE_INPUT_CONF.contains("ح script-binding phaenna-toggle-pip"));
        assert!(YOUTUBE_INPUT_CONF.contains("ه script-binding phaenna-toggle-hud"));
        assert!(YOUTUBE_INPUT_CONF.contains("ض quit"));
    }
}
