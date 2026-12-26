//! Non-blocking GitHub Releases SemVer + Rolling Main Commit Auto-Updater for `phaenna`.
//!
//! Mirrors Solus's release & auto-update architecture:
//! - Evaluates both tagged SemVer releases (`v1.0.1`) and rolling `main` commit releases (`v1.0.0-rolling`).
//! - Compares embedded `<!-- phaenna-sha:... -->` & `<!-- phaenna-ts:... -->` against `PHAENNA_GIT_SHA` & `PHAENNA_COMMIT_TS`.
//! - Streams binary downloads with live speed/percentage progress and atomically replaces the executable.

use crate::error::{AppError, Result};
use crate::messages::AppMessage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;

static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static UPDATE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn is_update_in_progress() -> bool {
    UPDATE_IN_PROGRESS.load(Ordering::Acquire)
}

struct UpdateInProgressGuard;

impl UpdateInProgressGuard {
    fn try_acquire() -> Option<Self> {
        UPDATE_IN_PROGRESS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for UpdateInProgressGuard {
    fn drop(&mut self) {
        UPDATE_IN_PROGRESS.store(false, Ordering::Release);
    }
}

const GITHUB_RELEASES_URL: &str =
    "https://api.github.com/repos/abdullah-binmadhi/Phaenna/releases/latest";
const USER_AGENT: &str = concat!("phaenna/", env!("CARGO_PKG_VERSION"));
const MIN_BINARY_BYTES: u64 = 1_000_000;

fn has_valid_native_magic(hdr: &[u8]) -> bool {
    if hdr.len() < 4 {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        matches!(
            [hdr[0], hdr[1], hdr[2], hdr[3]],
            [0xFE, 0xED, 0xFA, 0xCE]
                | [0xCE, 0xFA, 0xED, 0xFE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCF, 0xFA, 0xED, 0xFE]
                | [0xCA, 0xFE, 0xBA, 0xBE]
        )
    }
    #[cfg(target_os = "linux")]
    {
        hdr.starts_with(&[0x7F, b'E', b'L', b'F'])
    }
    #[cfg(target_os = "windows")]
    {
        hdr.starts_with(b"MZ")
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        true
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InstallChannel {
    #[default]
    Standalone,
    Cargo,
    Homebrew,
    Pacman,
    Apt,
    Dnf,
    Scoop,
    Nix,
    SystemReadOnly,
}

impl InstallChannel {
    /// Returns true when the binary is managed by an external package manager or non-writable system path
    /// and should not be overwritten in-place by Phaenna's self-updater.
    pub fn is_externally_managed(self) -> bool {
        !matches!(self, Self::Standalone | Self::Cargo)
    }

    /// Standalone GitHub Releases installs receive both SemVer tags and rolling `main@sha` updates.
    /// Package-manager and Cargo installs only publish clean SemVer releases, so rolling commits are ignored.
    pub fn allows_rolling_updates(self) -> bool {
        matches!(self, Self::Standalone)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standalone => "Standalone",
            Self::Cargo => "Cargo (crates.io)",
            Self::Homebrew => "Homebrew",
            Self::Pacman => "Arch / AUR",
            Self::Apt => "Debian / APT",
            Self::Dnf => "Fedora / RPM",
            Self::Scoop => "Windows Scoop",
            Self::Nix => "Nix",
            Self::SystemReadOnly => "System Package",
        }
    }

    pub fn upgrade_command(self) -> Option<&'static str> {
        match self {
            Self::Homebrew => Some("brew upgrade phaenna"),
            Self::Pacman => Some("yay -Syu phaenna-bin  (or: paru -Syu phaenna-bin)"),
            Self::Apt => Some("sudo apt update && sudo apt upgrade"),
            Self::Dnf => Some("sudo dnf upgrade phaenna"),
            Self::Scoop => Some("scoop update phaenna"),
            Self::Nix => Some("nix profile upgrade phaenna"),
            Self::SystemReadOnly => Some("Update via your system package manager or install script"),
            Self::Standalone | Self::Cargo => None,
        }
    }

    pub fn upgrade_banner(self) -> Option<String> {
        let cmd = self.upgrade_command()?;
        Some(format!("Managed by {} — run: {cmd}", self.label()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub download_url: String,
    pub asset_name: String,
    #[serde(default)]
    pub sha256sums_url: Option<String>,
    pub release_notes: Option<String>,
    #[serde(default)]
    pub simple_notes: Vec<String>,
    pub is_homebrew: bool,
    #[serde(default)]
    pub install_channel: InstallChannel,
}

impl UpdateInfo {
    pub fn effective_channel(&self) -> InstallChannel {
        if self.is_homebrew && self.install_channel == InstallChannel::Standalone {
            InstallChannel::Homebrew
        } else {
            self.install_channel
        }
    }

    pub fn is_externally_managed(&self) -> bool {
        self.effective_channel().is_externally_managed()
    }

    pub fn external_upgrade_hint(&self) -> Option<String> {
        self.effective_channel().upgrade_banner()
    }
}

/// Persisted state tracking the last seen build SHA/version and any pending Post-Update "What's New" popup.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LastSeenBuild {
    pub last_seen_sha: String,
    pub last_seen_version: String,
    #[serde(default)]
    pub pending_whats_new: Vec<String>,
    #[serde(default)]
    pub updated_to_label: Option<String>,
}

const BUILTIN_CURRENT_RELEASE_NOTES: &[&str] = &[
    "[FIXED] v2.9.0 — Instant Fullscreen [f] & Hyprland 0.57+ Window Focus (Including Arabic Keyboards): Fixed a bug where pressing [f] after playing a video wouldn't enter fullscreen unless you hovered back and forth between Phaenna and the video window and pressed [f] multiple times. Phaenna now uses native Hyprland 0.57+ Lua window focus and raise commands so the video window immediately receives keyboard focus when launched, forwards [f] to toggle fullscreen from Home, Detail, Channel, and Studio even while the player is still starting up, and maps Arabic keyboard layout equivalents inside mpv so shortcuts like fullscreen, play/pause, seek, mute, PiP, and HUD work on the first press without switching layouts.",
    "[NEW] v2.8.9 — Connected Arabic Lyrics & Karaoke (HarfBuzz Shaping): Arabic (and mixed Arabic/English) lyrics in YouTube Music and Fullscreen Karaoke now render with properly connected cursive letters and clean right-to-left alignment instead of detached characters, while preserving live synced highlights and click-to-seek. How to use: Works automatically on Kitty-capable terminals! Customize or switch modes anytime in Settings [s] -> Arabic Text Shaping (Connected · Native Terminal · Classic Cells).",
    "[NEW] v2.8.9 — Right-Click Add to Playlist in YouTube Music & Videos (Synced with YouTube): Right-click any track, album/playlist song, Up Next item, Karaoke track, or YouTube video and pick Add to Playlist... (or press [P]) to save it directly into any of your YouTube playlists—verified with YouTube's server so tracks show up right away in the YouTube & YouTube Music apps on your phone, with automatic Music sidebar library refresh. How to use: Right-click any song in YouTube Music (or any video card) -> Add to Playlist..., then click or press [Enter] on the destination playlist.",
    "[FIXED] v2.8.9 — Strict Windowless [ Audio ] Mode for Music Videos in Playlists: Fixed a bug where tracks tagged as official or user-uploaded music videos still launched a video window even when [ Audio ] mode was selected. [ Audio ] mode now strictly plays windowless background audio across playlists, albums, and Up Next with seamless gapless switching, and toggling [ Audio ] / [ Video ] (or pressing [v]) now switches immediately even while a track is still buffering.",
    "[NEW] v2.8.8 — Watch History Subtabs (All · Videos · Shorts): Subdivide your Watch History into All, Videos, and Shorts with live item counts, just like the YouTube app and website, while keeping your full history sync untouched. How to use: Open History [4] and click All, Videos, or Shorts — or press [<] / [>] to switch subtabs.",
    "[FIXED] v2.8.8 — Hyprland & Wayland 3-Tier Playback Recovery + Persistent GPU API Selector: Fixed the issue on Hyprland (and Wayland desktops running mpv 0.42 + Vulkan) where videos could still close right after opening on a Vulkan swapchain surface error. Phaenna now proactively disables conflicting Wayland colorspace hints on Hyprland, inspects early exits alongside mpv logs, escalates smoothly across Safe Color Surface and OpenGL fallback tiers, and adds a persistent GPU API selector (Auto · Vulkan · OpenGL · Safe Wayland) that stays saved across updates. How to use: Automatic by default, or change anytime in Settings [s] -> Video Backend (GPU API) or Playback Studio / Presets [p] (works in both Sprout and Savage modes; press [G] to cycle).",
    "[IMPROVED] v2.8.8 — Richer, Privacy-Safe Bug Reports & Diagnostics: Exported bug reports and phaenna doctor now capture your OS/distro, Wayland compositor version, GPU/VO stack, whether a local mpv.conf is present (without reading its contents), last playback exit telemetry with redacted mpv flags, startup + tail player logs, and deduplicated error timelines — while automatically stripping cookies, OAuth/PO tokens, auth headers, emails, proxy credentials, non-loopback IPs, media titles, Hyprland signatures, and your home path. How to use: Open Settings [s] -> Report a Bug / Export Logs or run phaenna report / phaenna doctor.",
    "[FIXED] v2.8.7 — Hyprland & Wayland Color-Surface Crash Auto-Recovery: Fixed an issue on Hyprland (and other Wayland desktops running mpv 0.42 + Vulkan) where videos could open briefly and close on the first frame due to a duplicate Wayland color-management surface error. Phaenna keeps instant Y2K loading art by default, reliably catches instant startup crashes without race conditions or false triggers on normal quits, retries cleanly in safe window mode for the rest of your session, and extends Hyprland PiP/Fullscreen window detection (with zombie-process checks) so Auto-PiP and Auto-Fullscreen stay rock-solid even on slower streams.",
    "[NEW] v2.8.7 — Native Linux OS Media Controls, Lock-Screen Widget & System Mixer Name: Phaenna now registers directly with your Linux desktop's media player system (MPRIS) and labels its audio stream cleanly as Phaenna in PipeWire and PulseAudio. See live song/video titles, artist or channel names, and album art on your desktop bar and lock screen, and control Play, Pause, Next, Previous, Volume/Mute, and Seek from keyboard media keys, Bluetooth headphones, or playerctl — with smart video-vs-music key protection, clean instant D-Bus toggle/shutdown, and a built-in guard against duplicate mpv-mpris widgets. How to use: Works automatically on Linux! Toggle OS Media Controls (MPRIS) anytime in Settings [s].",
    "[NEW] v2.8.6 — Always-On Debug Logs & One-Click Bug Reports: Phaenna now records lightweight rotating logs in the background (app events, crash info, and your last mpv session) with zero setup needed. How to use: Open Settings [s] -> Report a Bug / Export Logs, click [ Report Issue ] in Playback Studio [p] -> Stream Health [6], or run phaenna report / phaenna logs in your terminal (add --debug for extra detail).",
    "[NEW] v2.8.6 — Auto-Opening Bug Reports Folder & Privacy Scrubber: Every report saves to ~/Phaenna/Bug Reports/ (keeping the latest 10 automatically) and opens that folder right alongside a pre-filled GitHub Issue for easy drag-and-drop. What is shared: version, OS, tool health check, playback mode, and recent logs. Automatically removed before saving or sharing: cookies, OAuth tokens, auth headers, emails, proxy passwords, stream IP addresses, and your home folder path.",
    "[NEW] v2.8.5 — YouTube-Style Timeline Hover Previews: Hover anywhere along the bottom seekbar inside the mpv player window to preview a crisp thumbnail and exact timestamp before you seek—just like YouTube. Storyboard frames load quietly in the background and cache locally, so playback starts instantaneously and previews stay working even after switching video quality. How to use: Move your mouse along the player's bottom progress bar during any YouTube video.",
    "[NEW] v2.8.5 — Swift Mode (Default Instant-Start Preset): Phaenna now defaults to Swift mode for new setups—built for instant playback with sharp 1440p hardware-decoded video, zero shader overhead, tiny memory footprint (~210 MB), and cool fans. Competing quality, profile, decode, and shader controls lock cleanly while Swift is active, and switching to Eco, Balanced, Quality, or Custom immediately restores your saved settings. How to use: Active automatically for new installs, or open Playback Studio [p] -> Mode -> Swift (also available in Settings [s]).",
    "[NEW] v2.8.5 — In-Player Quality & Frame Rate Drop-Up Menu (All Modes + 4K): Change video resolution and frame rate live right inside the mpv player window across every mode (Swift, Eco, Balanced, Quality, and Custom). A sleek partitioned drop-up menu above the bottom-right player controls lets you pick 4K, 1440p, 1080p, 720p, or 480p on the left and 60 fps or 30 fps on the right—with larger, easy-to-read uniform text and zero automatic quality hijacking. How to use: Move your mouse in the video window (or click the pill when buffering) to open the Quality & Frame Rate menu, or use [Reduce Resolution] in the Now-Playing bar and Studio.",
    "[FIXED] v2.8.3 — No More Instant Window Close on Intro Skips: Fixed a SponsorBlock timing bug where videos with an intro right at 0:00 could try to skip before the video finished loading, causing the player window to close immediately on the loading screen. SponsorBlock now waits until the stream is fully loaded and seekable before skipping.",
    "[FIXED] v2.8.2 — Clearer Broken-Player Diagnostics & Safer Arch Installs: If your system's mpv player is missing a shared library (such as libx265 after a partial system upgrade), Phaenna now names the exact missing library with a simple fix, automatically falls back to another working mpv on your system if available, and reports BROKEN instead of READY in phaenna doctor. The Arch Linux install script now also runs a full pacman -Syu upgrade and respects AUR packages like mpv-git to prevent library mismatches.",
    "[NEW] v2.8.0 — Automatic Updates & Instant Relaunch: Phaenna now downloads, verifies, installs, and automatically restarts itself inside your same terminal window whenever a new version is ready—no commands to re-type! If you are watching a video, playing Music, or downloading, Phaenna finishes quietly in the background and waits until you are done before restarting. How to use: Works automatically by default! Press [U] anytime to check status, or open Settings [s] -> Auto-Update Mode to switch between Auto-Install, Notify Me, or Disabled.",
    "[NEW] v2.8.0 — Official Package Manager Support (AUR, Homebrew, APT, Cargo & Scoop): Prefer updating all your apps together with one system command? Phaenna is now built to publish automatically to Arch AUR, Homebrew, Debian/Ubuntu APT, Fedora/openSUSE RPM, Cargo, and Windows Scoop—and automatically detects how you installed it so it shows your matching update command. How to use: Check the Installation & Updates guide on our GitHub README to install via your system's package manager, or run phaenna doctor in your terminal to see your active install method.",
    "[IMPROVED] v2.8.0 — Which Update Method Should I Pick?: Installed Phaenna using the normal installer? You are all set—Phaenna already updates and restarts itself automatically with zero extra steps. Prefer managing all your apps through your computer's own updater (yay, brew, apt, cargo, or scoop)? Install Phaenna through that package manager instead so it updates alongside your system. How to use: Keeping the normal installer requires no action—just enjoy automatic updates. To switch to a package manager later, delete the old standalone file first (rm ~/.local/bin/phaenna on Mac/Linux), then install once from your package manager; all your settings, login, playlists, and watch history stay completely safe.",
    "[FIXED] v2.8.0 — Reliable Startup Updates & Verified Downloads: Fixed a startup issue where the Sprout / Savage mode screen could hide update alerts, added a new phaenna update terminal command, and added automatic SHA256 checksum verification to every in-app update before installing.",
    "[NEW] v2.7.2 — Native KDE Konsole Integration & Terminal Graphics Selector: Phaenna now automatically detects KDE Konsole (and Yakuake) and renders crisp, cell-locked HD thumbnails without garbled placeholder characters, HiDPI scaling drift, or ghost images when scrolling or opening menus — plus clean in-terminal video playback. How to use: Just launch Phaenna in Konsole (works automatically!), or open Settings [s] -> Terminal Graphics to switch live between Auto, Kitty, Konsole / iTerm2, Sixel, or Half-Block anytime.",
    "[NEW] v2.7.2 — One-Key Home & Shorts Feed Cleanup ([x], [X] & [u] Undo): Instantly dismiss unwanted recommendations or silence a channel right from your Home Feed or Shorts without opening a menu, synced with YouTube and saved locally. How to use: Select any video in Home or Shorts and press [x] for Not Interested (hides that video), [X] (Shift+x) to remove the video and stop recommending its channel, or [u] to instantly undo your last hide.",
    "[NEW] v2.7.1 — Automatic Sharpness & 4K Upscaling Setup: Removed the old broken 4K pack and replaced it with a faster, lighter picture-enhancement pack that installs itself quietly in the background after you update. 1080p videos look crisper on big screens, and 4K videos look sharper on laptop screens — with zero manual setup needed.",
    "[NEW] v2.7.1 — Matching Picture Colors for Every Preset: Picking a viewing preset (Cinema, HDR, Anime, Code & Text, Sports, or Gaming) now automatically selects a matching color and contrast look in Picture Equalizer so you see the upgrade right away. Your saved Custom sliders stay safe, and you can switch back to Neutral or Custom anytime in Playback Studio [p].",
    "[FIXED] v2.7.1 — Smoother Gaming & Sports Playback (No More Micro-Stutter): Fixed tiny stutters when watching fast 60fps Gaming and Sports videos, and made switching presets while a video is playing update smoothly without glitches.",
    "[IMPROVED] v2.7.1 — Cooler Laptops, Less Memory & Fewer Dropped Frames on Battery: Phaenna now automatically eases heavy effects during 4K 60fps videos on battery or when your device gets warm, and uses less memory on lighter profiles and 8 GB laptops so playback stays smooth and quiet.",
    "[NEW] Built-In Proxy & Tunnel for Phaenna + Video Playback: Route both browsing and video playback through your SOCKS5 or HTTP proxy right inside Phaenna — with zero extra tools needed. How to use: Press [s] for Settings, open Proxy & Tunnel, and press [a] for One-Click Auto-Setup (automatically detects V2Ray, Clash, Sing-box, Hiddify, Tor, SSH tunnels, or your system proxy), or press [v] to paste a proxy link.",
    "[NEW] Simple Quick View + Full Manual Pro Controls: Casual users get a clean 1-click setup screen with popular app presets ([p]) and a live connection test ([t]). Power users can press [Tab] for full manual control over protocol, host, port, masked login credentials, separate video-player proxy override, bypass rules, custom local port, and timeouts.",
    "[NEW] Live Top-Bar Proxy Badge & Instant Switching: See your active proxy type and speed right in the top bar (e.g. [⇄ SOCKS5 · 48ms]). Turning your proxy on, off, or switching servers applies immediately to feeds, thumbnails, downloads, updates, and videos without restarting Phaenna, while keeping local TV casting and phone remote working directly on your home Wi-Fi.",
    "[NEW] Redesigned Music Artist Pages & Instant Search Filter: Opening any artist in YouTube Music now gives you clean tabs (All · Top Songs · Albums · Singles · Videos · About) with expandable [More >] shelves ([m]) to browse their full discography. Press [/] inside any artist, album, or playlist popup to filter songs and releases on the spot.",
    "[FIXED] Full YouTube Music Playlists & Liked Songs Loading: Large playlists and Liked Songs now load all of your tracks completely instead of cutting off early, and no longer accidentally mix unrelated bottom-of-page suggestions into your playlists.",
    "[FIXED] Crisp Alignment for International Song Titles: Japanese, Chinese, Korean, and other wide-character titles inside Music popups now align cleanly so play counts, like hearts, and click targets never drift out of place.",
];

/// Permanent Community Shoutouts & Contributors credited in the Update Modal's Shoutouts tab.
/// Names here are permanent and never removed across future releases.
pub const COMMUNITY_SHOUTOUTS: &[(&str, &str, &str)] = &[
    (
        "@Dospoint0",
        "v2.8.2, v2.8.3, v2.8.7 & v2.8.8",
        "Four-time contributor! Reported the playback repro (Issue #13) behind v2.8.2 & v2.8.3, diagnosed & submitted PR #15 for Wayland color-surface handling (v2.8.7), and in v2.8.8 suggested Watch History Subtabs (Issue #17) and submitted the Hyprland VK_ERROR_SURFACE_LOST_KHR report (Issue #16) that powered 3-tier Wayland recovery, the Playback Studio GPU API selector, and upgraded privacy-safe diagnostics!",
    ),
    (
        "TheFlowingDuckling",
        "v2.8.7",
        "Suggested native Linux OS media player integration so Phaenna registers with desktop media widgets, lock screens, hardware media keys, and system audio mixers with live track metadata and cover art!",
    ),
    (
        "@DrozdMensch",
        "v2.6, v2.7.2 & v2.8.0",
        "Three-time contributor! Suggested the built-in SOCKS5/HTTP Proxy & Tunnel (v2.6), inspired native KDE Konsole HD graphics (v2.7.2), and pushed for official system package repositories (Issue #12) — bringing automated AUR, Homebrew, crates.io, APT & Scoop distribution plus hardened package-aware auto-updates to v2.8.0!",
    ),
    (
        "@Liferenko",
        "v2.3 & v2.7.2",
        "Contributed Search Studio query debouncing (PR #7, v2.3) and returned with one-key Home & Shorts feed curation shortcuts [x] Not Interested and [X] Don't Recommend Channel (PR #10, v2.7.2)!",
    ),
    (
        "@its-Du",
        "v2.3",
        "Reported the audio quality drop on certain songs/videos compared to YouTube Music, uncovering the 5.1 surround vs stereo Opus selection issue and inspiring stereo Opus-first audio & live Music quality sync!",
    ),
    (
        "Charming_Cap_5812",
        "v2.1",
        "Inspired Phaenna's Retro Crisp (Mid) & Lo-Fi thumbnail aesthetic styles and the new movable, live-resizable In-Terminal Video Box!",
    ),
    (
        "@ppaauuoo",
        "v2.0.1",
        "Contributed the fix for sharp full-resolution Kitty thumbnails in libghostty on Windows and pioneered YouTube brand channel profile switching via accounts_list + X-Goog-PageId (PR #6).",
    ),
    (
        "@phamTuan207",
        "v1.7 & v1.9.2",
        "Reported and contributed fixes for the background yt-dlp process pile-up (PR #2) and the HLS livestream buffering/throttling bug (PR #5).",
    ),
    (
        "pirate-boop",
        "v1.9.2",
        "Shared thoughtful NixOS feedback that inspired Phaenna's modular browser-independent sign-in system supporting 30+ browsers without requiring Chrome.",
    ),
    (
        "Ba77yogurt",
        "v1.9",
        "Caught and reported the '/' search shortcut bug where starting a query with 'p' auto-played a video instead of typing into the search bar.",
    ),
    (
        "Budget_Confection498",
        "v1.8 & v2.0",
        "Reported the backwards Hebrew/Arabic RTL video titles bug (bringing full BiDi & Arabic shaping to Phaenna) and inspired the new Sprout Mode & preset-first experience!",
    ),
];

/// Formats a SemVer string like `"1.1.0"` into `"1.1"` while preserving non-zero patches like `"1.9.1"`.
pub fn short_version_from(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(maj), Some(min), Some(patch))
            if !maj.is_empty() && !min.is_empty() && !patch.is_empty() && patch != "0" =>
        {
            format!("{maj}.{min}.{patch}")
        }
        (Some(maj), Some(min), _) if !maj.is_empty() && !min.is_empty() => {
            format!("{maj}.{min}")
        }
        _ => trimmed.to_string(),
    }
}

/// Clean 2-number version string for the currently running binary (e.g. `"1.1"`).
pub fn short_version() -> String {
    short_version_from(env!("CARGO_PKG_VERSION"))
}

/// Return plain-English release highlights for the currently running Phaenna build.
/// Prefers curated `BUILTIN_CURRENT_RELEASE_NOTES` when present, falling back to baked git commits.
pub fn default_current_release_notes() -> Vec<String> {
    if !BUILTIN_CURRENT_RELEASE_NOTES.is_empty() {
        return BUILTIN_CURRENT_RELEASE_NOTES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }
    let baked = option_env!("PHAENNA_RECENT_COMMITS").unwrap_or("");
    if !baked.trim().is_empty() {
        let raw_lines = baked
            .split("||")
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| format!("- {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        let parsed = simplify_release_notes(&raw_lines);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    Vec::new()
}

/// Return a readable display label for the currently running binary version (e.g. `v1.1 (abc1234)`).
pub fn current_display_version_label() -> String {
    let ver = short_version();
    let sha = current_build_sha();
    if sha != "unknown" && !sha.is_empty() {
        format!("v{} ({})", ver, short_sha(sha))
    } else {
        format!("v{}", ver)
    }
}

/// Translate raw GitHub Release notes or commit summaries into up to 6 plain-English,
/// jargon-free bullet points prefixed with `[NEW]`, `[FIXED]`, or `[IMPROVED]`.
pub fn simplify_release_notes(raw_body: &str) -> Vec<String> {
    let mut bullets: Vec<String> = Vec::new();

    for (start_tag, end_tag) in [
        ("<!-- phaenna-notes-start -->", "<!-- phaenna-notes-end -->"),
        ("<!-- solus-notes-start -->", "<!-- solus-notes-end -->"),
    ] {
        if let (Some(start_idx), Some(end_idx)) = (raw_body.find(start_tag), raw_body.find(end_tag)) {
            let inner_start = start_idx + start_tag.len();
            if inner_start < end_idx {
                for line in raw_body[inner_start..end_idx].lines() {
                    for translated in translate_note_lines(line) {
                        push_unique_bullet(&mut bullets, translated);
                    }
                }
            }
        }
        if !bullets.is_empty() {
            break;
        }
    }

    if bullets.is_empty() {
        for line in raw_body.lines() {
            for translated in translate_note_lines(line) {
                push_unique_bullet(&mut bullets, translated);
            }
            if bullets.len() >= 16 {
                break;
            }
        }
    }

    bullets.truncate(16);
    if bullets.is_empty() {
        bullets.push(
            "[IMPROVED] Smoother video playback, cleaner YouTube Music browsing, and stability fixes."
                .to_string(),
        );
    }
    bullets
}

fn push_unique_bullet(bullets: &mut Vec<String>, candidate: String) {
    if bullets.len() >= 16 {
        return;
    }
    let norm = candidate.to_ascii_lowercase();
    if !bullets.iter().any(|b| b.to_ascii_lowercase() == norm) {
        bullets.push(candidate);
    }
}

fn translate_note_lines(raw_line: &str) -> Vec<String> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<!--")
        || trimmed.starts_with('#')
        || trimmed.starts_with("Full Changelog")
        || trimmed.starts_with("**Full Changelog**")
    {
        return Vec::new();
    }

    let mut line = trimmed.trim_start_matches(['-', '*', '+', '•']).trim();
    if let Some((num, rest)) = line.split_once('.') {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            line = rest.trim();
        }
    }
    if line.is_empty() {
        return Vec::new();
    }

    if let Some(rest) = line.strip_prefix("Automated build for commit") {
        if let Some((_, msg)) = rest.split_once(':') {
            line = msg.trim();
        }
    }
    if line.is_empty() {
        return Vec::new();
    }

    for prefix in ["Simple:", "simple:", "Note:", "note:"] {
        if let Some(custom) = line.strip_prefix(prefix) {
            let clean = custom.trim();
            if !clean.is_empty() {
                if clean.starts_with("[NEW]")
                    || clean.starts_with("[FIXED]")
                    || clean.starts_with("[IMPROVED]")
                {
                    return vec![ensure_period(clean)];
                }
                return vec![format!("[IMPROVED] {}", ensure_period(clean))];
            }
        }
    }

    for badge in ["[NEW]", "[FIXED]", "[IMPROVED]"] {
        if let Some(rest) = line.strip_prefix(badge) {
            let cleaned = strip_github_trailers(rest.trim());
            if !cleaned.is_empty() {
                return vec![format!("{} {}", badge, ensure_period(&cleaned))];
            }
        }
    }

    let lower = line.to_ascii_lowercase();
    if lower.starts_with("merge pull request")
        || lower.starts_with("merge branch")
        || lower.starts_with("chore")
        || lower.starts_with("ci:")
        || lower.starts_with("ci(")
        || lower.starts_with("test:")
        || lower.starts_with("test(")
        || lower.starts_with("tests:")
        || lower.starts_with("docs:")
        || lower.starts_with("docs(")
        || lower.starts_with("style:")
        || lower.starts_with("build:")
        || lower.starts_with("bump ")
    {
        return Vec::new();
    }

    let badge = if lower.starts_with("feat")
        || lower.starts_with("add ")
        || lower.starts_with("added ")
        || lower.starts_with("introduce")
    {
        "[NEW]"
    } else if lower.starts_with("fix")
        || lower.starts_with("resolve")
        || lower.starts_with("prevent")
        || lower.starts_with("repair")
        || lower.contains("bug")
        || lower.contains("crash")
    {
        "[FIXED]"
    } else {
        "[IMPROVED]"
    };

    let stripped = strip_conventional_prefix(line);
    let stripped = strip_github_trailers(&stripped);
    if stripped.is_empty() {
        return Vec::new();
    }

    let s_lower = stripped.to_ascii_lowercase();
    let mut matched = Vec::new();

    if s_lower.contains("preview") || s_lower.contains("inspector") || s_lower.contains("two-click") {
        matched.push(format!(
            "{} Clean Two-Click Preview & Inspector: Single-clicking songs or albums previews their cover and details without pausing playback; double-click (or press Enter) to play or open. How to use: Click any item in Music (7) to preview it on the right drawer, and press 'd' to toggle the drawer.",
            badge
        ));
    }
    if s_lower.contains("eq") || s_lower.contains("equalizer") || s_lower.contains("harman") {
        matched.push(format!(
            "{} 10-Band Audiophile Equalizer & Preset Menu: Switch between 18 tuned presets (like Harman Target, Warm Tube, Jazz, and Bass+) from a clean dropdown menu. How to use: Press 'e' in the Music tab (or click [EQ:] below) and press 'p' to browse presets.",
            badge
        ));
    }
    if s_lower.contains("mpv video") || s_lower.contains("music video") {
        matched.push(format!(
            "{} Music Videos Play With Full Video: Double-clicking a Music Video now opens the video window cleanly alongside lossless audio tracks. How to use: Open an Artist's Videos tab or search results and double-click any video.",
            badge
        ));
    }
    if s_lower.contains("fullscreen") || s_lower.contains("super+v") || s_lower.contains("front") {
        matched.push(format!(
            "{} Video Windows Always Open in Front: Playing a video while your terminal is maximized or fullscreen now brings the video right to the front and restores your terminal fullscreen when done. How to use: Launch any video normally—no extra shortcuts needed.",
            badge
        ));
    }
    if s_lower.contains("comment") || s_lower.contains("reply") || s_lower.contains("subcomment") {
        matched.push(format!(
            "{} Easier Comment Replies: Double-click any main comment or nested reply to respond right away, and single-click comments to expand or collapse replies. How to use: Open comments on a video or press 'C' in playback and double-click any comment.",
            badge
        ));
    }
    if (s_lower.contains("update") || s_lower.contains("what's new"))
        && (s_lower.contains("plain") || s_lower.contains("popup") || s_lower.contains("solus"))
    {
        matched.push(format!(
            "{} Plain-English Update Summaries: Updates now show clear, jargon-free notes explaining what changed and how to use new features. How to use: Open Settings ('s') and pick 'What's New & Release Notes' anytime.",
            badge
        ));
    }
    if !matched.is_empty() {
        return matched;
    }

    let humanized = humanize_free_text(&stripped);
    if humanized.len() < 4 {
        return Vec::new();
    }
    vec![format!("{} {}", badge, ensure_period(&humanized))]
}

fn strip_conventional_prefix(line: &str) -> String {
    if let Some((head, tail)) = line.split_once(':') {
        let h = head.trim().to_ascii_lowercase();
        let known = [
            "feat", "fix", "perf", "refactor", "ui", "audio", "playback", "music", "update",
            "updater", "improve", "remote", "network", "settings",
        ];
        if known
            .iter()
            .any(|k| h == *k || h.starts_with(&format!("{k}(")) || h.starts_with(&format!("{k}!")))
        {
            return tail.trim().to_string();
        }
    }
    line.trim().to_string()
}

fn strip_github_trailers(line: &str) -> String {
    let mut s = line.trim().to_string();
    if let Some(idx) = s.find(" by @") {
        s.truncate(idx);
    }
    if let Some(idx) = s.find(" in https://") {
        s.truncate(idx);
    }
    if let Some(open) = s.rfind("(#") {
        if s.ends_with(')') && s[open + 2..s.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            s.truncate(open);
        }
    }
    s.trim().to_string()
}

fn humanize_free_text(input: &str) -> String {
    let mut words = Vec::new();
    for raw_word in input.split_whitespace() {
        let clean = raw_word.trim_matches(['`', '*']);
        if clean.is_empty()
            || clean.contains("src/")
            || clean.contains(".rs")
            || clean.contains("::")
            || clean.starts_with("0x")
        {
            continue;
        }
        words.push(clean);
    }
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn ensure_period(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.ends_with('.') || trimmed.ends_with('!') || trimmed.ends_with('?') {
        trimmed.to_string()
    } else {
        format!("{trimmed}.")
    }
}

/// Path to `last_seen_build.json` used to trigger the one-time Post-Update "What's New" welcome popup.
pub fn last_seen_build_path() -> Option<PathBuf> {
    crate::config::Config::config_dir()
        .ok()
        .map(|d| d.join("last_seen_build.json"))
}

/// Save plain-English release notes before restart so the next launch shows "What's New & Fixed".
pub fn record_pending_post_update_welcome(info: &UpdateInfo) {
    if let Some(path) = last_seen_build_path() {
        let _ = record_pending_post_update_welcome_at(&path, info);
    }
}

pub fn record_pending_post_update_welcome_at(
    path: &Path,
    info: &UpdateInfo,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let notes = if info.simple_notes.is_empty() {
        simplify_release_notes(info.release_notes.as_deref().unwrap_or(""))
    } else {
        info.simple_notes.clone()
    };
    let state = LastSeenBuild {
        last_seen_sha: current_build_sha().to_string(),
        last_seen_version: info.latest_version.clone(),
        pending_whats_new: notes,
        updated_to_label: Some(info.latest_version.clone()),
    };
    let json = serde_json::to_string_pretty(&state)?;
    std::fs::write(path, json)
}

/// Consume pending Post-Update Welcome notes on startup, or detect an external upgrade (`cargo install` / Homebrew).
pub fn check_or_take_post_update_welcome() -> Option<(String, Vec<String>)> {
    let path = last_seen_build_path()?;
    check_or_take_post_update_welcome_at(
        &path,
        env!("CARGO_PKG_VERSION"),
        current_build_sha(),
    )
}

pub fn check_or_take_post_update_welcome_at(
    path: &Path,
    running_version: &str,
    running_sha: &str,
) -> Option<(String, Vec<String>)> {
    let short_ver = short_version_from(running_version);
    let running_label = if running_sha != "unknown" && !running_sha.is_empty() {
        format!("v{} ({})", short_ver, short_sha(running_sha))
    } else {
        format!("v{}", short_ver)
    };

    let Ok(raw) = std::fs::read_to_string(path) else {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let initial = LastSeenBuild {
            last_seen_sha: running_sha.to_string(),
            last_seen_version: running_version.to_string(),
            pending_whats_new: Vec::new(),
            updated_to_label: None,
        };
        if let Ok(json) = serde_json::to_string_pretty(&initial) {
            let _ = std::fs::write(path, json);
        }
        return None;
    };

    let Ok(mut state) = serde_json::from_str::<LastSeenBuild>(&raw) else {
        return None;
    };

    if !state.pending_whats_new.is_empty() {
        let pending_notes = std::mem::take(&mut state.pending_whats_new);
        let label = state
            .updated_to_label
            .take()
            .unwrap_or_else(|| running_label.clone());
        state.last_seen_sha = running_sha.to_string();
        state.last_seen_version = running_version.to_string();
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = std::fs::write(path, json);
        }
        // Prefer the newly installed binary's curated release notes so the post-update
        // popup always matches "What's New & Release Notes" even when the previous binary
        // only saved a short auto-generated commit summary before restarting.
        let notes = if !BUILTIN_CURRENT_RELEASE_NOTES.is_empty() {
            default_current_release_notes()
        } else {
            pending_notes
        };
        return Some((label, notes));
    }

    let version_changed = !state.last_seen_version.is_empty()
        && state.last_seen_version.trim_start_matches(['v', 'V'])
            != running_version.trim_start_matches(['v', 'V']);
    let sha_changed = !state.last_seen_sha.is_empty()
        && state.last_seen_sha != "unknown"
        && running_sha != "unknown"
        && !state.last_seen_sha.eq_ignore_ascii_case(running_sha);

    if version_changed || sha_changed {
        state.last_seen_sha = running_sha.to_string();
        state.last_seen_version = running_version.to_string();
        state.updated_to_label = None;
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = std::fs::write(path, json);
        }
        return Some((running_label, default_current_release_notes()));
    }

    None
}

pub fn parse_semver(ver: &str) -> Option<(u32, u32, u32)> {
    let clean = ver.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch_raw = parts.next().unwrap_or("0");
    let patch_num = patch_raw
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("0");
    let patch: u32 = patch_num.parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

pub fn target_asset_name() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "phaenna-macos-aarch64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "phaenna-macos-x86_64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "phaenna-linux-x86_64"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "phaenna-linux-aarch64"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "phaenna-windows-x86_64.exe"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    {
        "phaenna"
    }
}

fn resolved_current_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

pub fn current_executable_display_path() -> String {
    resolved_current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn is_homebrew_binary_path(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    norm.contains("/Cellar/") || norm.contains("/Caskroom/")
}

/// Pure, side-effect-free path classification for well-known package manager install roots.
pub fn classify_install_channel_by_path(path: &Path) -> Option<InstallChannel> {
    let norm = path.to_string_lossy().replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if is_homebrew_binary_path(path) {
        return Some(InstallChannel::Homebrew);
    }
    if norm.starts_with("/nix/store/") || norm.contains("/.nix-profile/") {
        return Some(InstallChannel::Nix);
    }
    if lower.contains("/scoop/apps/phaenna/") || lower.contains("/scoop/shims/") {
        return Some(InstallChannel::Scoop);
    }
    if lower.contains("/.cargo/bin/") {
        return Some(InstallChannel::Cargo);
    }
    None
}

pub fn is_system_binary_prefix(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let norm = path.to_string_lossy();
        norm.starts_with("/usr/bin/")
            || norm.starts_with("/usr/local/bin/")
            || norm.starts_with("/bin/")
            || norm.starts_with("/opt/")
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

#[cfg(unix)]
fn probe_unix_package_owner(path: &Path) -> Option<InstallChannel> {
    use std::process::{Command, Stdio};
    let probes: &[(&str, &[&str], InstallChannel)] = &[
        ("/usr/bin/pacman", &["-Qo"], InstallChannel::Pacman),
        ("/usr/bin/dpkg", &["-S"], InstallChannel::Apt),
        ("/usr/bin/rpm", &["-qf"], InstallChannel::Dnf),
    ];
    for (bin, args, channel) in probes {
        if !Path::new(bin).is_file() {
            continue;
        }
        let ok = Command::new(bin)
            .args(*args)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Some(*channel);
        }
    }
    None
}

#[cfg(unix)]
fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".phaenna-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Detect how the currently running `phaenna` executable was installed (cached for process lifetime).
/// Uses pure path checks first; only probes OS package databases when running from a system prefix.
pub fn detect_install_channel() -> InstallChannel {
    static CACHED: std::sync::OnceLock<InstallChannel> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        let Some(exe) = resolved_current_exe() else {
            return InstallChannel::Standalone;
        };
        if let Some(ch) = classify_install_channel_by_path(&exe) {
            return ch;
        }
        #[cfg(unix)]
        if is_system_binary_prefix(&exe) {
            if let Some(ch) = probe_unix_package_owner(&exe) {
                return ch;
            }
            if let Some(parent) = exe.parent() {
                if !is_dir_writable(parent) {
                    return InstallChannel::SystemReadOnly;
                }
            }
        }
        InstallChannel::Standalone
    })
}

/// Git SHA baked in at compile time (`build.rs`), or `"unknown"`.
pub fn current_build_sha() -> &'static str {
    option_env!("PHAENNA_GIT_SHA").unwrap_or("unknown")
}

/// Commit Unix timestamp baked in at compile time (`build.rs`), preventing downgrades of newer local dev builds.
pub fn current_commit_timestamp() -> i64 {
    option_env!("PHAENNA_COMMIT_TS")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
}

pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

pub fn extract_release_sha(body: Option<&str>) -> Option<String> {
    extract_marker(body, "phaenna-sha:")
        .filter(|s| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn extract_release_timestamp(body: Option<&str>) -> Option<i64> {
    extract_marker(body, "phaenna-ts:")?.parse::<i64>().ok()
}

fn extract_marker(body: Option<&str>, prefix: &str) -> Option<String> {
    let text = body?;
    let start = text.find(prefix)? + prefix.len();
    let rest = &text[start..];
    let end = rest.find("-->").unwrap_or(rest.len());
    let val = rest[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn clean_release_notes(body: Option<String>) -> Option<String> {
    let text = body?;
    let cleaned: Vec<&str> = text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !((trimmed.starts_with("<!-- phaenna-sha:")
                || trimmed.starts_with("<!-- phaenna-ts:"))
                && trimmed.ends_with("-->"))
        })
        .collect();
    let joined = cleaned.join("\n").trim().to_string();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// Pure update decision logic supporting both tagged SemVer releases and rolling `main` commit releases.
pub fn evaluate_release_update(
    release: GitHubRelease,
    current_version: &str,
    local_sha: &str,
    local_ts: i64,
) -> Option<UpdateInfo> {
    evaluate_release_update_for_channel(
        release,
        current_version,
        local_sha,
        local_ts,
        detect_install_channel(),
    )
}

/// Channel-aware update evaluator.
/// Package-manager and Cargo installs only trigger on newer SemVer tags so users never get
/// false-positive alerts for same-SemVer `-rolling` commits not yet published to external repos.
pub fn evaluate_release_update_for_channel(
    release: GitHubRelease,
    current_version: &str,
    local_sha: &str,
    local_ts: i64,
    channel: InstallChannel,
) -> Option<UpdateInfo> {
    let semver_newer = is_newer_version(current_version, &release.tag_name);
    let is_rolling = release.tag_name.ends_with("-rolling") || release.tag_name == "latest";
    let remote_sha = extract_release_sha(release.body.as_deref());
    let remote_ts = extract_release_timestamp(release.body.as_deref()).unwrap_or(0);

    let semver_not_older = !is_newer_version(&release.tag_name, current_version);
    let rolling_sha_newer = channel.allows_rolling_updates()
        && is_rolling
        && semver_not_older
        && local_sha != "unknown"
        && matches!(
            remote_sha.as_deref(),
            Some(rsha) if rsha != local_sha && (remote_ts == 0 || local_ts == 0 || remote_ts >= local_ts)
        );

    if !semver_newer && !rolling_sha_newer {
        return None;
    }

    let (display_curr, display_latest) = if !semver_newer && rolling_sha_newer {
        (
            format!(
                "v{} ({})",
                current_version.trim_start_matches(['v', 'V']),
                short_sha(local_sha)
            ),
            format!(
                "main@{}",
                short_sha(remote_sha.as_deref().unwrap_or("latest"))
            ),
        )
    } else {
        (current_version.to_string(), release.tag_name.clone())
    };

    let target = target_asset_name();
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == target && a.size >= MIN_BINARY_BYTES)?;
    let sha256sums_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());

    let cleaned_notes = clean_release_notes(release.body);
    let simple_notes = cleaned_notes
        .as_deref()
        .map(simplify_release_notes)
        .unwrap_or_else(default_current_release_notes);

    Some(UpdateInfo {
        current_version: display_curr,
        latest_version: display_latest,
        download_url: asset.browser_download_url.clone(),
        asset_name: asset.name.clone(),
        sha256sums_url,
        release_notes: cleaned_notes,
        simple_notes,
        is_homebrew: channel == InstallChannel::Homebrew,
        install_channel: channel,
    })
}

/// Parse a `SHA256SUMS.txt` body (`<hex>  <filename>` or `<hex> *<filename>`) for a specific asset.
pub fn parse_sha256sum_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let file = parts
            .next()?
            .trim_start_matches('*')
            .trim_start_matches("./");
        if file == asset_name
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Compute lowercase hex SHA256 digest of a file on disk using streaming reads.
pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

pub async fn check_for_updates(client: &reqwest::Client) -> Result<Option<UpdateInfo>> {
    let resp = client
        .get(GITHUB_RELEASES_URL)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(6))
        .send()
        .await?;

    if !resp.status().is_success() {
        return Ok(None);
    }

    let release: GitHubRelease = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(e.to_string()))?;

    Ok(evaluate_release_update(
        release,
        env!("CARGO_PKG_VERSION"),
        current_build_sha(),
        current_commit_timestamp(),
    ))
}

pub fn build_download_client() -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .tcp_keepalive(Duration::from_secs(15))
        .timeout(Duration::from_secs(600));
    let (proxy_url, no_proxy) = crate::services::proxy::active_app_proxy();
    if let Some(ref url) = proxy_url {
        if let Ok(mut p) = reqwest::Proxy::all(url) {
            if !no_proxy.trim().is_empty() {
                p = p.no_proxy(reqwest::NoProxy::from_string(&no_proxy));
            }
            builder = builder.proxy(p);
        }
    }
    builder.build().map_err(AppError::Network)
}

fn range_header_value(downloaded: u64) -> Option<String> {
    (downloaded > 0).then(|| format!("bytes={downloaded}-"))
}

fn compute_progress_pct(downloaded: u64, expected_total: u64) -> f32 {
    if expected_total > 0 {
        ((downloaded as f32 / expected_total as f32) * 100.0).clamp(1.0, 95.0)
    } else {
        15.0
    }
}

async fn open_download_file(tmp_path: &Path, resume_offset: u64) -> Result<tokio::fs::File> {
    if resume_offset > 0 {
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(tmp_path)
            .await
            .map_err(AppError::Io)
    } else {
        tokio::fs::File::create(tmp_path).await.map_err(AppError::Io)
    }
}

async fn download_binary_with_resume(
    dl_client: &reqwest::Client,
    meta_client: &reqwest::Client,
    info: &UpdateInfo,
    tmp_path: &Path,
    tx: &Sender<AppMessage>,
) -> Result<(u64, Option<String>)> {
    const MAX_ATTEMPTS: usize = 4;
    let mut current_url = info.download_url.clone();
    let mut current_sums_url = info.sha256sums_url.clone();
    let mut downloaded = 0u64;
    let mut expected_total = 0u64;
    let mut last_emit = Instant::now();
    let start_time = Instant::now();
    let mut last_err: Option<AppError> = None;

    for attempt in 1..=MAX_ATTEMPTS {
        let mut req = dl_client
            .get(&current_url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/octet-stream");
        if let Some(range_hdr) = range_header_value(downloaded) {
            req = req.header(reqwest::header::RANGE, range_hdr);
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(AppError::Network(e));
                if attempt < MAX_ATTEMPTS {
                    let pct = compute_progress_pct(downloaded, expected_total);
                    let _ = tx
                        .send(AppMessage::UpdateProgress(
                            pct,
                            format!(
                                "Network hiccup at {:.0}% — resuming (attempt {}/{})...",
                                pct,
                                attempt + 1,
                                MAX_ATTEMPTS
                            ),
                        ))
                        .await;
                    tokio::time::sleep(Duration::from_millis(600 * attempt as u64)).await;
                    continue;
                }
                break;
            }
        };

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
            || status.is_server_error()
        {
            if let Ok(Some(fresh)) = check_for_updates(meta_client).await {
                current_url = fresh.download_url;
                current_sums_url = fresh.sha256sums_url;
            }
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
                || status == reqwest::StatusCode::NOT_FOUND
            {
                downloaded = 0;
                expected_total = 0;
            }
            last_err = Some(AppError::Http(format!("Download HTTP {status}")));
            if attempt < MAX_ATTEMPTS {
                tokio::time::sleep(Duration::from_millis(600 * attempt as u64)).await;
                continue;
            }
            break;
        }

        let mut resp = match resp.error_for_status() {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(AppError::Http(format!("Download failed: {e}")));
                if attempt < MAX_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(600 * attempt as u64)).await;
                    continue;
                }
                break;
            }
        };

        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            if expected_total == 0 {
                if let Some(rem) = resp.content_length() {
                    expected_total = downloaded + rem;
                }
            }
        } else {
            // Server returned full 200 OK instead of 206 Partial Content; reset partial file cleanly.
            downloaded = 0;
            expected_total = resp.content_length().unwrap_or(0);
        }

        let mut file = open_download_file(tmp_path, downloaded).await?;
        let mut stream_err: Option<AppError> = None;

        loop {
            match tokio::time::timeout(Duration::from_secs(30), resp.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await?;
                    downloaded += chunk.len() as u64;

                    if last_emit.elapsed() >= Duration::from_millis(120) {
                        let pct = compute_progress_pct(downloaded, expected_total);
                        let elapsed_secs = start_time.elapsed().as_secs_f64().max(0.001);
                        let speed_mb = (downloaded as f64 / 1_048_576.0) / elapsed_secs;
                        let _ = tx
                            .send(AppMessage::UpdateProgress(
                                pct,
                                format!("Downloading {} ({:.1} MB/s)...", info.asset_name, speed_mb),
                            ))
                            .await;
                        last_emit = Instant::now();
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    stream_err = Some(AppError::Network(e));
                    break;
                }
                Err(_) => {
                    stream_err = Some(AppError::Http("Download stream stalled (30s timeout)".into()));
                    break;
                }
            }
        }

        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        drop(file);

        if let Some(err) = stream_err {
            last_err = Some(err);
            if attempt < MAX_ATTEMPTS {
                let pct = compute_progress_pct(downloaded, expected_total);
                let _ = tx
                    .send(AppMessage::UpdateProgress(
                        pct,
                        format!(
                            "Network hiccup at {:.0}% — resuming (attempt {}/{})...",
                            pct,
                            attempt + 1,
                            MAX_ATTEMPTS
                        ),
                    ))
                    .await;
                tokio::time::sleep(Duration::from_millis(600 * attempt as u64)).await;
                continue;
            }
            break;
        }

        if expected_total > 0 && downloaded < expected_total {
            last_err = Some(AppError::Http(format!(
                "Incomplete download ({downloaded}/{expected_total} bytes)"
            )));
            if attempt < MAX_ATTEMPTS {
                let pct = compute_progress_pct(downloaded, expected_total);
                let _ = tx
                    .send(AppMessage::UpdateProgress(
                        pct,
                        format!(
                            "Incomplete stream at {:.0}% — resuming (attempt {}/{})...",
                            pct,
                            attempt + 1,
                            MAX_ATTEMPTS
                        ),
                    ))
                    .await;
                tokio::time::sleep(Duration::from_millis(600 * attempt as u64)).await;
                continue;
            }
            break;
        }

        return Ok((downloaded, current_sums_url));
    }

    let _ = std::fs::remove_file(tmp_path);
    Err(last_err.unwrap_or_else(|| AppError::Http("Update download failed".into())))
}

async fn download_and_install_inner(
    client: &reqwest::Client,
    info: &UpdateInfo,
    tx: &Sender<AppMessage>,
) -> Result<()> {
    let Some(_guard) = UpdateInProgressGuard::try_acquire() else {
        return Err(AppError::Player(
            "An update download is already in progress.".to_string(),
        ));
    };

    if info.is_externally_managed() {
        let hint = info
            .external_upgrade_hint()
            .unwrap_or_else(|| "Update via your system package manager.".to_string());
        return Err(AppError::Player(hint));
    }

    let exe_path = capture_launch_exe_path()
        .or_else(resolved_current_exe)
        .map(clean_relaunch_exe_path)
        .ok_or_else(|| AppError::Player("Unable to resolve executable path".to_string()))?;
    let parent_dir = exe_path
        .parent()
        .ok_or_else(|| AppError::Player("Unable to resolve binary parent directory".to_string()))?;

    let seq = UPDATE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent_dir.join(format!(
        ".phaenna-update-{}-{seq}.tmp",
        std::process::id()
    ));
    let dl_client = build_download_client().unwrap_or_else(|_| client.clone());
    let (downloaded, active_sums_url) =
        download_binary_with_resume(&dl_client, client, info, &tmp_path, tx).await?;

    if downloaded < MIN_BINARY_BYTES {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AppError::Http(format!(
            "Downloaded asset `{}` is too small ({} bytes); aborting binary replace",
            info.asset_name, downloaded
        )));
    }
    {
        use std::io::Read;
        let mut hdr = [0u8; 4];
        let valid_magic = std::fs::File::open(&tmp_path)
            .and_then(|mut f| f.read_exact(&mut hdr))
            .map(|()| has_valid_native_magic(&hdr))
            .unwrap_or(false);
        if !valid_magic {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::Http(format!(
                "Downloaded asset `{}` is not a valid native executable; aborting update",
                info.asset_name
            )));
        }
    }

    if let Some(ref sums_url) = active_sums_url {
        let _ = tx
            .send(AppMessage::UpdateProgress(
                95.5,
                "Verifying SHA256 checksum...".to_string(),
            ))
            .await;
        let mut sums_text_opt: Option<String> = None;
        for attempt in 1..=2u64 {
            if let Ok(resp) = dl_client
                .get(sums_url)
                .header("User-Agent", USER_AGENT)
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(text) = resp.text().await {
                        sums_text_opt = Some(text);
                        break;
                    }
                }
            }
            if attempt < 2 {
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
        }
        if let Some(sums_text) = sums_text_opt {
            if let Some(expected) = parse_sha256sum_for_asset(&sums_text, &info.asset_name) {
                let hash_path = tmp_path.clone();
                let actual = tokio::task::spawn_blocking(move || sha256_file_hex(&hash_path))
                    .await
                    .map_err(|e| {
                        let _ = std::fs::remove_file(&tmp_path);
                        AppError::Player(format!("SHA256 verification task failed: {e}"))
                    })?
                    .map_err(|e| {
                        let _ = std::fs::remove_file(&tmp_path);
                        AppError::Io(e)
                    })?;
                if actual != expected {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(AppError::Http(format!(
                        "SHA256 checksum mismatch for `{}` (expected {}…, got {}…); aborting update",
                        info.asset_name,
                        &expected[..12],
                        &actual[..12]
                    )));
                }
            }
        }
    }

    let _ = tx
        .send(AppMessage::UpdateProgress(
            96.0,
            "Replacing binary atomically...".to_string(),
        ))
        .await;

    #[cfg(windows)]
    {
        let old_exe = exe_path.with_extension("exe.old");
        let _ = std::fs::remove_file(&old_exe);
        if let Err(e) = std::fs::rename(&exe_path, &old_exe) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::Player(format!("Rename running exe failed: {e}")));
        }
        if let Err(e) = std::fs::rename(&tmp_path, &exe_path) {
            let _ = std::fs::rename(&old_exe, &exe_path);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::Player(format!("Install new exe failed: {e}")));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755));
        if let Err(e) = std::fs::rename(&tmp_path, &exe_path) {
            let _ = std::fs::remove_file(&exe_path);
            if let Err(e2) = std::fs::copy(&tmp_path, &exe_path) {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(AppError::Player(format!(
                    "Replace binary failed: {e} (copy fallback: {e2})"
                )));
            }
            let _ = std::fs::remove_file(&tmp_path);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("codesign")
                .args(["-s", "-", "-f"])
                .arg(&exe_path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }

    Ok(())
}

pub async fn download_and_install_update(
    client: &reqwest::Client,
    info: &UpdateInfo,
    tx: &Sender<AppMessage>,
) -> Result<()> {
    download_and_install_inner(client, info, tx).await?;
    record_pending_post_update_welcome(info);
    Ok(())
}

pub fn spawn_self_update(client: reqwest::Client, info: UpdateInfo, tx: Sender<AppMessage>) {
    if is_update_in_progress() {
        return;
    }
    tokio::spawn(async move {
        let target_version = info.latest_version.clone();
        match download_and_install_inner(&client, &info, &tx).await {
            Ok(()) => {
                record_pending_post_update_welcome(&info);
                let _ = tx.send(AppMessage::UpdateSuccess(target_version)).await;
            }
            Err(e) => {
                let _ = tx.send(AppMessage::UpdateFailed(e.to_string())).await;
            }
        }
    });
}

static LAUNCH_EXE_PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Strip the Linux `/proc/self/exe` `" (deleted)"` suffix produced after an atomic in-place binary swap.
pub fn clean_relaunch_exe_path(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(clean) = s.strip_suffix(" (deleted)") {
        PathBuf::from(clean)
    } else {
        path
    }
}

/// Capture and cache the running executable path early at startup (before any self-update replaces it).
pub fn capture_launch_exe_path() -> Option<PathBuf> {
    LAUNCH_EXE_PATH
        .get_or_init(|| resolved_current_exe().map(clean_relaunch_exe_path))
        .clone()
}

/// Environment guard set when Phaenna auto-relaunches itself after applying an update,
/// preventing any chance of an infinite restart loop on the freshly launched process.
pub const AUTO_RELAUNCH_GUARD_ENV: &str = "PHAENNA_AUTO_RELAUNCHED";

pub fn was_just_auto_relaunched() -> bool {
    std::env::var(AUTO_RELAUNCH_GUARD_ENV).as_deref() == Ok("1")
}

/// Cleanly relaunch the updated `phaenna` executable inside the same terminal window,
/// preserving the user's original CLI flags without requiring them to re-type `phaenna`.
pub fn relaunch_current_binary() -> ! {
    let exe = capture_launch_exe_path()
        .or_else(resolved_current_exe)
        .or_else(|| std::env::current_exe().ok())
        .map(clean_relaunch_exe_path);
    let Some(exe_path) = exe else {
        eprintln!("Phaenna updated successfully! Please run `phaenna` to launch the new version.");
        std::process::exit(0);
    };

    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = std::process::Command::new(&exe_path);
    cmd.args(&args).env(AUTO_RELAUNCH_GUARD_ENV, "1");

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        eprintln!(
            "Phaenna updated, but automatic relaunch failed ({err}). Run `phaenna` to launch the new version."
        );
        std::process::exit(0);
    }

    #[cfg(windows)]
    {
        use std::process::Stdio;
        match cmd
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
        {
            Ok(status) => std::process::exit(status.code().unwrap_or(0)),
            Err(err) => {
                eprintln!(
                    "Phaenna updated, but automatic relaunch failed ({err}). Run `phaenna` to launch the new version."
                );
                std::process::exit(0);
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd.status();
        std::process::exit(0);
    }
}

/// Clean up leftover temporary update files or `.exe.old` backups from previous updates.
pub fn cleanup_legacy_update_files() {
    if let Some(current_exe) = resolved_current_exe() {
        if let Some(parent) = current_exe.parent() {
            #[cfg(windows)]
            {
                let old_exe = current_exe.with_extension("exe.old");
                let _ = std::fs::remove_file(old_exe);
            }
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if name_str.starts_with(".phaenna-update-") && name_str.ends_with(".tmp") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_and_homebrew_detection() {
        assert_eq!(parse_semver("v1.2.3-rc1"), Some((1, 2, 3)));
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(!is_newer_version("1.2.0", "1.1.9"));
        assert!(is_homebrew_binary_path(Path::new(
            "/opt/homebrew/Cellar/phaenna/1.0.0/bin/phaenna"
        )));
        assert!(!is_homebrew_binary_path(Path::new(
            "/Users/me/.cargo/bin/phaenna"
        )));
    }

    #[test]
    fn test_evaluate_release_update_rolling_sha_and_semver() {
        let body = "<!-- phaenna-sha:abcdef1234567890abcdef1234567890abcdef12 -->\n<!-- phaenna-ts:2000 -->\nAutomated build for commit `abcdef1`: Fix reply threads";
        let mk = |tag: &str| GitHubRelease {
            tag_name: tag.to_string(),
            name: Some(tag.to_string()),
            body: Some(body.to_string()),
            html_url: "https://github.com/abdullah-binmadhi/Phaenna/releases".to_string(),
            assets: vec![ReleaseAsset {
                name: target_asset_name().to_string(),
                browser_download_url: "https://example.com/phaenna".to_string(),
                size: 16_000_000,
            }],
        };

        // 1. Older SemVer upgrades to newer rolling tag.
        let info1 = evaluate_release_update(mk("v1.0.1-rolling"), "1.0.0", "unknown", 0).unwrap();
        assert_eq!(info1.latest_version, "v1.0.1-rolling");
        assert!(!info1.release_notes.as_deref().unwrap().contains("phaenna-sha"));

        // 2. Same SemVer 1.0.0 with older commit SHA upgrades to newer commit SHA.
        let info2 = evaluate_release_update(
            mk("v1.0.0-rolling"),
            "1.0.0",
            "1111111222222233333334444444555555566666",
            1500,
        )
        .unwrap();
        assert_eq!(info2.latest_version, "main@abcdef1");
        assert_eq!(info2.current_version, "v1.0.0 (1111111)");

        // 3. Matching SHA reports no update.
        assert!(evaluate_release_update(
            mk("v1.0.0-rolling"),
            "1.0.0",
            "abcdef1234567890abcdef1234567890abcdef12",
            2000,
        )
        .is_none());

        // 4. Newer local dev build (local_ts > remote_ts) is never downgraded.
        assert!(evaluate_release_update(
            mk("v1.0.0-rolling"),
            "1.0.0",
            "9999999888888877777776666666555555544444",
            2500,
        )
        .is_none());

        // 5. Never fall back to checksums or wrong-arch assets if native binary is missing/too small.
        let mut only_checksums = mk("v1.0.1-rolling");
        only_checksums.assets = vec![ReleaseAsset {
            name: "SHA256SUMS.txt".to_string(),
            browser_download_url: "https://example.com/SHA256SUMS.txt".to_string(),
            size: 355,
        }];
        assert!(evaluate_release_update(only_checksums, "1.0.0", "unknown", 0).is_none());
        assert!(!has_valid_native_magic(b"f659"));
        assert!(build_download_client().is_ok());
        assert_eq!(range_header_value(0), None);
        assert_eq!(range_header_value(4096).as_deref(), Some("bytes=4096-"));
        assert!((compute_progress_pct(8_000_000, 16_000_000) - 50.0).abs() < 0.01);
    }

    #[test]
    fn test_simplify_release_notes_and_post_update_welcome_state() {
        let raw = "<!-- phaenna-sha:1234567abcdef1234567abcdef1234567abcdef12 -->\nAutomated build for commit `1234567`: feat(music): add 10-band eq presets and harman curve";
        let notes = simplify_release_notes(raw);
        assert!(!notes.is_empty());
        assert!(notes[0].contains("[NEW]"));
        assert!(notes[0].contains("How to use:"));
        assert!(!notes[0].contains("src/"));

        let tmp = std::env::temp_dir().join(format!("phaenna_update_test_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        // First run creates baseline without popup
        assert!(check_or_take_post_update_welcome_at(&tmp, "1.0.0", "1111111").is_none());

        let info = UpdateInfo {
            current_version: "v1.0.0 (1111111)".to_string(),
            latest_version: "main@2222222".to_string(),
            download_url: "https://example.com/phaenna".to_string(),
            asset_name: "phaenna-linux-x86_64".to_string(),
            sha256sums_url: None,
            release_notes: Some(raw.to_string()),
            simple_notes: notes.clone(),
            is_homebrew: false,
            install_channel: InstallChannel::Standalone,
        };
        record_pending_post_update_welcome_at(&tmp, &info).unwrap();
        let welcome = check_or_take_post_update_welcome_at(&tmp, "1.0.0", "2222222").unwrap();
        assert_eq!(welcome.0, "main@2222222");
        assert_eq!(welcome.1, default_current_release_notes());
        // Consumed once so subsequent launch doesn't re-show unless upgraded again
        assert!(check_or_take_post_update_welcome_at(&tmp, "1.0.0", "2222222").is_none());
        let _ = std::fs::remove_file(&tmp);

        // Curated notes markers survive clean_release_notes so evaluate_release_update
        // extracts the exact curated notes without mixing in commit or PR lines.
        let curated_body = "\
<!-- phaenna-sha:abcdef1234567890abcdef1234567890abcdef12 -->
<!-- phaenna-ts:2000 -->
<!-- phaenna-notes-start -->
- [FIXED] Smooth livestreams everywhere.
- [NEW] Any-browser sign-in support.
<!-- phaenna-notes-end -->

Automated build for commit `abcdef1`: chore: release";
        let release = GitHubRelease {
            tag_name: "v9.9.9-rolling".to_string(),
            name: Some("Phaenna v9.9.9".to_string()),
            body: Some(curated_body.to_string()),
            html_url: "https://github.com/abdullah-binmadhi/Phaenna/releases".to_string(),
            assets: vec![ReleaseAsset {
                name: target_asset_name().to_string(),
                browser_download_url: "https://example.com/phaenna".to_string(),
                size: 16_000_000,
            }],
        };
        let evaluated = evaluate_release_update(release, "1.0.0", "unknown", 0).unwrap();
        assert_eq!(
            evaluated.simple_notes,
            vec![
                "[FIXED] Smooth livestreams everywhere.".to_string(),
                "[NEW] Any-browser sign-in support.".to_string(),
            ]
        );

        // Verify v2.9.0 notes prepend on top of existing v2.8.9–v2.6.0 notes and repeat shoutouts exist.
        let current_notes = default_current_release_notes();
        assert!(current_notes.len() >= 30);
        assert!(current_notes[0].contains("v2.9.0") && current_notes[0].contains("Instant Fullscreen"));
        assert!(!current_notes[0].contains('`'));
        assert!(current_notes[1].contains("v2.8.9") && current_notes[1].contains("Connected Arabic Lyrics"));
        assert!(!current_notes[1].contains('`'));
        assert!(current_notes[2].contains("v2.8.9") && current_notes[2].contains("Add to Playlist"));
        assert!(!current_notes[2].contains('`'));
        assert!(current_notes[3].contains("v2.8.9") && current_notes[3].contains("Windowless [ Audio ]"));
        assert!(!current_notes[3].contains('`'));
        assert!(current_notes[4].contains("v2.8.8") && current_notes[4].contains("Watch History Subtabs"));
        assert!(!current_notes[4].contains('`'));
        assert!(current_notes[5].contains("v2.8.8") && current_notes[5].contains("GPU API"));
        assert!(!current_notes[5].contains('`'));
        assert!(current_notes[6].contains("v2.8.8") && current_notes[6].contains("Privacy-Safe Bug Reports"));
        assert!(!current_notes[6].contains('`'));
        assert!(current_notes[7].contains("v2.8.7") && current_notes[7].contains("Color-Surface"));
        assert!(!current_notes[7].contains('`'));
        assert!(current_notes[8].contains("v2.8.7") && current_notes[8].contains("OS Media Controls"));
        assert!(!current_notes[8].contains('`'));
        assert!(current_notes[9].contains("v2.8.6") && current_notes[9].contains("Debug Logs"));
        assert!(!current_notes[9].contains('`'));
        assert!(current_notes[10].contains("v2.8.6") && current_notes[10].contains("Bug Reports Folder"));
        assert!(!current_notes[10].contains('`'));
        assert!(current_notes[11].contains("v2.8.5") && current_notes[11].contains("Timeline Hover Previews"));
        assert!(!current_notes[11].contains('`'));
        assert!(current_notes[12].contains("v2.8.5") && current_notes[12].contains("Swift Mode"));
        assert!(!current_notes[12].contains('`'));
        assert!(current_notes[13].contains("v2.8.5") && current_notes[13].contains("Quality & Frame Rate") && current_notes[13].contains("4K"));
        assert!(!current_notes[13].contains('`'));
        assert!(current_notes[14].contains("v2.8.3") && current_notes[14].contains("SponsorBlock"));
        assert!(!current_notes[14].contains('`'));
        assert!(current_notes[15].contains("v2.8.2") && current_notes[15].contains("pacman -Syu"));
        assert!(!current_notes[15].contains('`'));
        assert!(current_notes[16].contains("v2.8.0") && current_notes[16].contains("Instant Relaunch"));
        assert!(current_notes[17].contains("v2.8.0") && current_notes[17].contains("AUR"));
        assert!(current_notes[18].contains("v2.8.0") && current_notes[18].contains("Which Update Method Should I Pick?"));
        assert!(!current_notes[18].contains('`'));
        assert!(current_notes[19].contains("v2.8.0") && current_notes[19].contains("SHA256"));
        assert!(current_notes.iter().any(|n| n.contains("v2.7.2") && n.contains("Konsole")));
        assert!(current_notes.iter().any(|n| n.contains("v2.7.1")));
        assert!(current_notes.iter().any(|n| n.contains("Built-In Proxy & Tunnel")));
        assert!(COMMUNITY_SHOUTOUTS
            .iter()
            .any(|(name, ver, _)| *name == "TheFlowingDuckling" && ver.contains("v2.8.7")));
        assert!(COMMUNITY_SHOUTOUTS
            .iter()
            .any(|(name, ver, _)| *name == "@Dospoint0" && ver.contains("v2.8.3") && ver.contains("v2.8.7") && ver.contains("v2.8.8")));
        assert!(COMMUNITY_SHOUTOUTS
            .iter()
            .any(|(name, ver, _)| *name == "@DrozdMensch" && ver.contains("v2.8.0")));
        assert!(COMMUNITY_SHOUTOUTS
            .iter()
            .any(|(name, ver, _)| *name == "@Liferenko" && ver.contains("v2.7.2")));
    }

    #[test]
    fn test_install_channel_classification_and_rolling_suppression() {
        assert_eq!(
            classify_install_channel_by_path(Path::new("/opt/homebrew/Cellar/phaenna/2.8.0/bin/phaenna")),
            Some(InstallChannel::Homebrew)
        );
        assert_eq!(
            classify_install_channel_by_path(Path::new("/nix/store/abc123-phaenna-2.8.0/bin/phaenna")),
            Some(InstallChannel::Nix)
        );
        assert_eq!(
            classify_install_channel_by_path(Path::new(
                r"C:\Users\alice\scoop\apps\phaenna\current\phaenna.exe"
            )),
            Some(InstallChannel::Scoop)
        );
        assert_eq!(
            classify_install_channel_by_path(Path::new("/home/alice/.cargo/bin/phaenna")),
            Some(InstallChannel::Cargo)
        );
        assert_eq!(
            classify_install_channel_by_path(Path::new("/home/alice/.local/bin/phaenna")),
            None
        );

        assert!(!InstallChannel::Standalone.is_externally_managed());
        assert!(!InstallChannel::Cargo.is_externally_managed());
        assert!(InstallChannel::Pacman.is_externally_managed());
        assert!(InstallChannel::Apt.is_externally_managed());
        assert!(InstallChannel::Homebrew.is_externally_managed());
        assert!(InstallChannel::Scoop.is_externally_managed());
        assert!(InstallChannel::Pacman
            .upgrade_banner()
            .unwrap()
            .contains("yay -Syu phaenna-bin"));
        assert!(InstallChannel::Scoop
            .upgrade_banner()
            .unwrap()
            .contains("scoop update phaenna"));

        // Package-manager installs ignore same-SemVer rolling commits, but still receive real SemVer upgrades.
        let rolling_body = "<!-- phaenna-sha:abcdef1234567890abcdef1234567890abcdef12 -->\n<!-- phaenna-ts:2000 -->\nAutomated build";
        let mk_rel = |tag: &str| GitHubRelease {
            tag_name: tag.to_string(),
            name: Some(tag.to_string()),
            body: Some(rolling_body.to_string()),
            html_url: "https://github.com/abdullah-binmadhi/Phaenna/releases".to_string(),
            assets: vec![
                ReleaseAsset {
                    name: target_asset_name().to_string(),
                    browser_download_url: "https://example.com/phaenna".to_string(),
                    size: 16_000_000,
                },
                ReleaseAsset {
                    name: "SHA256SUMS.txt".to_string(),
                    browser_download_url: "https://example.com/SHA256SUMS.txt".to_string(),
                    size: 400,
                },
            ],
        };

        assert!(evaluate_release_update_for_channel(
            mk_rel("v2.8.0-rolling"),
            "2.8.0",
            "1111111222222233333334444444555555566666",
            1500,
            InstallChannel::Pacman,
        )
        .is_none());
        assert!(evaluate_release_update_for_channel(
            mk_rel("v2.8.0-rolling"),
            "2.8.0",
            "1111111222222233333334444444555555566666",
            1500,
            InstallChannel::Cargo,
        )
        .is_none());
        let semver_up = evaluate_release_update_for_channel(
            mk_rel("v2.9.0"),
            "2.8.0",
            "1111111222222233333334444444555555566666",
            1500,
            InstallChannel::Pacman,
        )
        .unwrap();
        assert_eq!(semver_up.install_channel, InstallChannel::Pacman);
        assert_eq!(
            semver_up.sha256sums_url.as_deref(),
            Some("https://example.com/SHA256SUMS.txt")
        );
    }

    #[test]
    fn test_sha256sum_parsing_and_file_hashing() {
        let sample = "\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  phaenna-linux-x86_64
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *./phaenna-windows-x86_64.exe
";
        assert_eq!(
            parse_sha256sum_for_asset(sample, "phaenna-linux-x86_64").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(
            parse_sha256sum_for_asset(sample, "phaenna-windows-x86_64.exe").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parse_sha256sum_for_asset(sample, "missing"), None);

        let tmp = tempfile::NamedTempFile::new().unwrap();
        assert_eq!(
            sha256_file_hex(tmp.path()).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            clean_relaunch_exe_path(PathBuf::from("/home/alice/.local/bin/phaenna (deleted)")),
            PathBuf::from("/home/alice/.local/bin/phaenna")
        );
        assert_eq!(
            clean_relaunch_exe_path(PathBuf::from("/home/alice/.local/bin/phaenna")),
            PathBuf::from("/home/alice/.local/bin/phaenna")
        );

        // Concurrent update download guard blocks a second acquisition until dropped.
        assert!(!is_update_in_progress());
        {
            let _g1 = UpdateInProgressGuard::try_acquire().expect("first acquire succeeds");
            assert!(is_update_in_progress());
            assert!(UpdateInProgressGuard::try_acquire().is_none());
        }
        assert!(!is_update_in_progress());
    }
}
