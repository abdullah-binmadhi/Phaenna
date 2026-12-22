//! `phaenna doctor` CLI diagnostics:
//! Probes external media tools with trimmed versions, side-effect-free terminal graphics
//! detection (zero escape sequences written to stdout), and active Config/DB paths.

use crate::api::player::{find_binary, find_mpv_binary};
use crate::config::Config;
#[cfg(unix)]
use ratatui_image::picker::Picker;
use std::path::Path;
use std::process::Stdio;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolProbe {
    Missing,
    Ready(String),
    Broken { code: Option<i32>, detail: String },
}

fn clip_detail(raw: &str, max_chars: usize) -> String {
    let mut clipped: String = raw.chars().take(max_chars).collect();
    if raw.chars().count() > max_chars {
        clipped.push_str("...");
    }
    clipped
}

fn probe_tool(bin_path: Option<&Path>, arg: &str) -> ToolProbe {
    let Some(path) = bin_path else {
        return ToolProbe::Missing;
    };
    let output = match std::process::Command::new(path)
        .arg(arg)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            return ToolProbe::Broken {
                code: None,
                detail: clip_detail(&e.to_string(), 120),
            };
        }
    };
    if output.status.success() {
        let ver = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();
        return ToolProbe::Ready(ver);
    }
    let stderr_line = String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.to_string());
    let stdout_line = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.to_string());
    let detail = stderr_line
        .or(stdout_line)
        .map(|s| clip_detail(&s, 120))
        .unwrap_or_else(|| "failed to start".to_string());
    ToolProbe::Broken {
        code: output.status.code(),
        detail,
    }
}

pub fn format_tool_probe(probe: &ToolProbe, missing_msg: &str) -> String {
    match probe {
        ToolProbe::Ready(v) if !v.is_empty() => format!("READY ({})", trim_version_line(v)),
        ToolProbe::Ready(_) => "READY".to_string(),
        ToolProbe::Broken { code, detail } => {
            let mut out = match code {
                Some(c) => format!("BROKEN (exit {c}: {detail})"),
                None => format!("BROKEN ({detail})"),
            };
            if detail.contains("error while loading shared libraries")
                || detail.contains("cannot open shared object file")
                || detail.contains("Library not loaded")
            {
                out.push_str(" — update/reinstall system package");
            }
            out
        }
        ToolProbe::Missing => missing_msg.to_string(),
    }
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

/// Collect a clean, pipe-safe diagnostic summary shared by `phaenna doctor` and `phaenna report`.
pub fn collect_doctor_report() -> String {
    use std::fmt::Write as _;
    let mpv_bin = find_mpv_binary();
    let ytdlp_bin = find_binary("yt-dlp");
    let deno_bin = find_binary("deno");
    let ffmpeg_bin = find_binary("ffmpeg");
    let popup_browser = crate::services::auth::detect_popup_browser().map(|(label, _)| label);

    let mpv_probe = probe_tool(mpv_bin.as_deref(), "--version");
    let ytdlp_probe = probe_tool(ytdlp_bin.as_deref(), "--version");
    let deno_probe = probe_tool(deno_bin.as_deref(), "--version");
    let ffmpeg_probe = probe_tool(ffmpeg_bin.as_deref(), "-version");

    let mpv_ver = format_tool_probe(&mpv_probe, "MISSING (install mpv)");
    let ytdlp_ver = format_tool_probe(&ytdlp_probe, "MISSING (install yt-dlp)");
    let deno_ver = format_tool_probe(
        &deno_probe,
        "MISSING (recommended for yt-dlp YouTube JS challenges)",
    );
    let ffmpeg_ver = format_tool_probe(&ffmpeg_probe, "MISSING (install ffmpeg)");

    let any_broken = matches!(mpv_probe, ToolProbe::Broken { .. })
        || matches!(ytdlp_probe, ToolProbe::Broken { .. })
        || matches!(deno_probe, ToolProbe::Broken { .. })
        || matches!(ffmpeg_probe, ToolProbe::Broken { .. });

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
    let logs_dir_str = Config::logs_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    let install_channel = crate::services::updater::detect_install_channel();
    let exe_path = crate::services::updater::current_executable_display_path();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "Phaenna v{} ({})",
        crate::services::updater::short_version(),
        env!("PHAENNA_GIT_SHA")
    );
    let _ = writeln!(out, "  Install  : {} ({})", install_channel.label(), exe_path);
    let _ = writeln!(out, "  mpv      : {mpv_ver}");
    let _ = writeln!(out, "  yt-dlp   : {ytdlp_ver}");
    let _ = writeln!(out, "  deno     : {deno_ver}");
    let _ = writeln!(out, "  ffmpeg   : {ffmpeg_ver}");
    if any_broken {
        #[cfg(target_os = "macos")]
        let lib_env_var = "DYLD_LIBRARY_PATH";
        #[cfg(not(target_os = "macos"))]
        let lib_env_var = "LD_LIBRARY_PATH";
        if let Ok(val) = std::env::var(lib_env_var) {
            if !val.trim().is_empty() {
                let _ = writeln!(
                    out,
                    "  Warning  : {lib_env_var}={val} is set and may shadow system libraries"
                );
            }
        }
    }
    let _ = writeln!(out, "  Graphics : {term_gfx}");
    let _ = writeln!(
        out,
        "  Sign-In  : {}",
        match popup_browser {
            Some(b) => format!("READY ({b} Popup + Cookie Import + OAuth PKCE)"),
            None => {
                "READY (Cookie Import + OAuth PKCE; install Firefox or Chromium for Popup)"
                    .to_string()
            }
        }
    );
    let _ = writeln!(out, "  Config   : {cfg_path}");
    let _ = writeln!(out, "  Database : {db_path_str}");
    let _ = writeln!(out, "  Logs     : {logs_dir_str}");
    out
}

/// Execute `phaenna doctor` and print a clean, pipe-safe diagnostic summary.
pub fn run_doctor() {
    print!("{}", collect_doctor_report());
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

    #[test]
    fn test_format_tool_probe_states() {
        assert_eq!(
            format_tool_probe(
                &ToolProbe::Ready("mpv v0.42.0 Copyright © 2000-2026 mpv/MPlayer projects".to_string()),
                "MISSING (install mpv)"
            ),
            "READY (mpv v0.42.0)"
        );
        assert_eq!(
            format_tool_probe(&ToolProbe::Ready(String::new()), "MISSING (install mpv)"),
            "READY"
        );
        assert_eq!(
            format_tool_probe(&ToolProbe::Missing, "MISSING (install mpv)"),
            "MISSING (install mpv)"
        );
        assert_eq!(
            format_tool_probe(
                &ToolProbe::Broken {
                    code: Some(127),
                    detail: "/usr/bin/mpv: error while loading shared libraries: libx265.so.224: cannot open shared object file: No such file or directory".to_string(),
                },
                "MISSING (install mpv)"
            ),
            "BROKEN (exit 127: /usr/bin/mpv: error while loading shared libraries: libx265.so.224: cannot open shared object file: No such file or directory) — update/reinstall system package"
        );
        assert_eq!(
            format_tool_probe(
                &ToolProbe::Broken {
                    code: None,
                    detail: "permission denied".to_string(),
                },
                "MISSING (install mpv)"
            ),
            "BROKEN (permission denied)"
        );
    }

    #[test]
    fn test_collect_doctor_report_includes_version_and_logs() {
        let report = collect_doctor_report();
        assert!(report.contains("Phaenna v"));
        assert!(report.contains("Logs     :"));
    }
}
