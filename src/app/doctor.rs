//! `phaenna doctor` CLI diagnostics:
//! Probes external media tools with trimmed versions, side-effect-free terminal graphics
//! detection (zero escape sequences written to stdout), and active Config/DB paths.

use crate::api::player::detect_dependencies;
use crate::config::Config;
#[cfg(unix)]
use ratatui_image::picker::Picker;

fn probe_cmd_version(bin: &str, arg: &str) -> Option<String> {
    std::process::Command::new(bin)
        .arg(arg)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .map(|l| l.trim().to_string())
        })
        .filter(|s| !s.is_empty())
}

/// Strip noisy copyright / build-target suffixes from tool `--version` first lines.
pub fn trim_version_line(raw: &str) -> String {
    let s = raw.split(" Copyright").next().unwrap_or(raw).trim();
    let s = s.split(" (stable").next().unwrap_or(s).trim();
    s.to_string()
}

/// Side-effect-free terminal graphics protocol classification from environment variables.
#[allow(clippy::too_many_arguments)]
pub fn classify_graphics_protocol(
    term_env: &str,
    term_prog: Option<&str>,
    has_kitty_window_id: bool,
    has_wezterm_exec: bool,
    konsole_version: Option<&str>,
    konsole_dbus_session: Option<&str>,
    in_tmux: bool,
    in_screen: bool,
) -> &'static str {
    if in_tmux || in_screen {
        "Halfblocks (multiplexer)"
    } else if crate::is_konsole_terminal(
        konsole_version,
        konsole_dbus_session,
        term_prog,
        in_tmux,
        in_screen,
    ) {
        if crate::konsole_supports_hd_inline(konsole_version) {
            "Konsole HD (iTerm2 Cell-Locked)"
        } else {
            "Konsole (Halfblocks — Konsole < 22.04)"
        }
    } else if has_kitty_window_id
        || term_env.contains("kitty")
        || crate::should_force_ghostty_kitty(term_prog, Some(term_env), in_tmux, in_screen)
        || has_wezterm_exec
        || term_prog.is_some_and(|p| p.eq_ignore_ascii_case("wezterm"))
    {
        "Kitty Graphics"
    } else if term_prog.is_some_and(|p| p.eq_ignore_ascii_case("iTerm.app")) {
        "iTerm2 Inline Images"
    } else {
        "Halfblocks / Sixel (auto)"
    }
}

/// Execute `phaenna doctor` and print a clean, pipe-safe diagnostic summary.
pub fn run_doctor() {
    let d = detect_dependencies();

    let format_tool = |present: bool, bin: &str, arg: &str, missing_msg: &str| -> String {
        if present {
            probe_cmd_version(bin, arg)
                .map(|v| format!("READY ({})", trim_version_line(&v)))
                .unwrap_or_else(|| "READY".to_string())
        } else {
            missing_msg.to_string()
        }
    };

    let mpv_ver = format_tool(d.has_mpv, "mpv", "--version", "MISSING (install mpv)");
    let ytdlp_ver = format_tool(d.has_ytdlp, "yt-dlp", "--version", "MISSING (install yt-dlp)");
    let deno_ver = format_tool(
        d.has_deno,
        "deno",
        "--version",
        "MISSING (recommended for yt-dlp YouTube JS challenges)",
    );
    let ffmpeg_ver = format_tool(
        d.has_ffmpeg,
        "ffmpeg",
        "-version",
        "MISSING (install ffmpeg)",
    );

    let term_env = std::env::var("TERM").unwrap_or_else(|_| "unknown".to_string());
    let term_prog = std::env::var("TERM_PROGRAM").ok();
    let konsole_ver = std::env::var("KONSOLE_VERSION").ok();
    let konsole_dbus = std::env::var("KONSOLE_DBUS_SESSION").ok();
    let in_tmux = std::env::var_os("TMUX").is_some();
    let in_screen = std::env::var_os("STY").is_some();
    let proto_guess = classify_graphics_protocol(
        &term_env,
        term_prog.as_deref(),
        std::env::var_os("KITTY_WINDOW_ID").is_some(),
        std::env::var_os("WEZTERM_EXECUTABLE").is_some(),
        konsole_ver.as_deref(),
        konsole_dbus.as_deref(),
        in_tmux,
        in_screen,
    );

    #[cfg(unix)]
    let cell_info = Picker::from_termios()
        .map(|p| format!("cell {}x{}px, ", p.font_size.0, p.font_size.1))
        .unwrap_or_default();
    #[cfg(not(unix))]
    let cell_info = String::new();

    let mut env_parts = vec![format!("TERM={term_env}")];
    if let Some(ref tp) = term_prog {
        env_parts.push(format!("TERM_PROGRAM={tp}"));
    }
    if let Some(ref kv) = konsole_ver {
        env_parts.push(format!("KONSOLE_VERSION={kv}"));
    }
    let term_gfx = format!("{proto_guess} ({cell_info}{})", env_parts.join(", "));

    let cfg_path = Config::config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let db_path_str = Config::db_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    let install_channel = crate::services::updater::detect_install_channel();
    let exe_path = crate::services::updater::current_executable_display_path();

    println!(
        "Phaenna v{} ({})",
        crate::services::updater::short_version(),
        env!("PHAENNA_GIT_SHA")
    );
    println!("  Install  : {} ({})", install_channel.label(), exe_path);
    println!("  mpv      : {mpv_ver}");
    println!("  yt-dlp   : {ytdlp_ver}");
    println!("  deno     : {deno_ver}");
    println!("  ffmpeg   : {ffmpeg_ver}");
    println!("  Graphics : {term_gfx}");
    println!(
        "  Sign-In  : {}",
        match d.popup_browser {
            Some(b) => format!("READY ({b} Popup + Cookie Import + OAuth PKCE)"),
            None => {
                "READY (Cookie Import + OAuth PKCE; install Firefox or Chromium for Popup)"
                    .to_string()
            }
        }
    );
    println!("  Config   : {cfg_path}");
    println!("  Database : {db_path_str}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_trim_version_line_and_graphics_classification() {
        assert_eq!(
            trim_version_line("mpv v0.42.0 Copyright © 2000-2026 mpv/MPlayer projects"),
            "mpv v0.42.0"
        );
        assert_eq!(
            trim_version_line("deno 2.9.8 (stable, release, aarch64-unknown-linux-gnu)"),
            "deno 2.9.8"
        );
        assert_eq!(
            trim_version_line("ffmpeg version n9.1 Copyright (c) 2000-2026 FFmpeg"),
            "ffmpeg version n9.1"
        );

        assert_eq!(
            classify_graphics_protocol("xterm-kitty", None, true, false, None, None, false, false),
            "Kitty Graphics"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", Some("ghostty"), false, false, None, None, false, false),
            "Kitty Graphics"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", Some("iTerm.app"), false, false, None, None, false, false),
            "iTerm2 Inline Images"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", None, false, false, Some("240802"), Some("/Sessions/1"), false, false),
            "Konsole HD (iTerm2 Cell-Locked)"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", None, false, false, Some("211203"), Some("/Sessions/1"), false, false),
            "Konsole (Halfblocks — Konsole < 22.04)"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", None, false, false, Some("240802"), Some("/Sessions/1"), true, false),
            "Halfblocks (multiplexer)"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-kitty", Some("kitty"), true, false, None, None, true, false),
            "Halfblocks (multiplexer)"
        );
    }
}
