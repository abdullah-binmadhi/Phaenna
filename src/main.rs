//! Phaenna v1.0.0 — Zero-Lag Native Rust Terminal Video Theatre.

mod api;
mod app;
mod config;
mod db;
mod error;
mod karaoke_ops;
mod messages;
mod services;
mod state;
mod ui;

use crate::api::dislike::fetch_dislikes;
use crate::api::innertube::{
    bootstrap_live_chat, browse_id_for_feed_key, fetch_channel_rss, fetch_channel_shorts,
    fetch_comment_replies, fetch_innertube_home_chip, fetch_innertube_shelf,
    fetch_innertube_video_details, fetch_public_guest_home_feed, fetch_search_suggestions,
    fetch_suggested_shorts, fetch_video_card_enrichment, innertube_edit_watch_later,
    invalidate_innertube_context_cache, poll_live_chat, post_comment_reply, post_video_comment,
    report_youtube_watch_progress, search_innertube, send_innertube_feedback,
    send_live_chat_message, send_video_vote, LiveChatItemKind, LiveChatMessage, LiveChatMode,
    LiveChatPinnedBanner, SearchChannelCard, VideoComment, VideoVote,
};
use crate::api::player::{
    build_karaoke_audio_filter_chain, build_mpv_audio_filter_chain, build_music_audio_filter_chain,
    cached_dependencies, classify_player_crash_stderr, ipc_socket_path,
    register_owned_player_process, spawn_player, terminate_owned_player_processes,
    unregister_owned_player_process, youtube_watch_url, KaraokeAudioDsp, PlayOptions, TerminalBoxVo,
};
use crate::api::translate::{
    next_preset_lang, normalize_target_lang, prev_preset_lang, translate_text,
};
use crate::api::sponsorblock::{
    fetch_sponsor_segments, filter_segments_for_config, from_db_rows, to_db_rows,
};
use crate::api::ytdlp::{
    fetch_channel_videos, fetch_feed_range, fetch_feed_range_stream,
    fetch_video_details_with_ladder, fetch_video_subtitles, resolve_stream_ladder, search_youtube,
};
use crate::api::ytmusic::{
    fetch_lrclib_synced_lyrics, fetch_ytm_browse, fetch_ytm_browse_all_pages, fetch_ytm_home,
    fetch_ytm_lyrics, fetch_ytm_search, fetch_ytm_up_next, merge_ytm_page_continuation,
    submit_ytm_like, YtmItemKind, YtmPage, YtmShelfItem, YtmTrack,
};
use crate::config::{
    next_dub_lang, AudioEqPreset, Config, ManualMasteringConfig, MotionMode, PerformanceMode,
    PictureGrade, PicturePreset, Quality, SavedMusicEqPreset, SponsorBlockMode,
    SponsorCategoryPolicy, VideoShaderMode, EQ_BAND_LABELS,
};
use crate::db::{delete_account, set_active_account, upsert_account};
use crate::db::cache::{
    batch_upsert_feed, build_thumb_candidate_urls, clear_feed_cache, enrich_video_stats,
    extract_yt_url_id, get_all_cached_videos, get_feed_videos, get_thumb_blob,
    load_home_topic_chips, save_home_topic_chips, search_cached_videos, store_thumb_blob,
    upsert_video, VideoItem,
};
use crate::db::sync::{
    is_stale, last_synced, mark_synced, HISTORY, RECOMMENDED, SHORTS_SUBSCRIBED, SHORTS_SUGGESTED,
    SUBSCRIPTIONS, WATCH_LATER,
};
use crate::db::user::{
    add_to_watch_later, backfill_session_video_metadata, clear_finished_continue_watching,
    compute_user_analytics_with_options, get_all_progress_map, get_continue_watching,
    get_continue_watching_meta_map, get_local_watch_history_videos, get_offline_videos,
    get_sponsorblock_segments, get_user_video_comments, get_video_vote, get_watch_later_sources,
    get_watched_ids, move_continue_watching_item, pin_to_continue_watching,
    remove_continue_watching, remove_from_watch_later, save_sponsorblock_segments,
    save_user_video_comment, set_video_vote, sort_channels_by, sync_youtube_watched_items,
    touch_watch_history, AnalysisTab, WatchLaterSource,
};
use crate::messages::AppMessage;
use crate::services::auth::{
    cached_browser_catalog, discover_brand_profiles, import_cookies_from_file, now_unix_secs,
    open_url_in_specific_browser, refresh_session_token, resolve_oauth_client,
    run_browser_popup_google_signin_for, run_oauth_pkce_signin, AuthVault, BrowserSignInEngine,
    LoginStep, LoginTab, GOOGLE_YOUTUBE_SERVICE_LOGIN_URL,
};
use crate::services::calendar::{bucket_videos_by_week, compute_week_bounds};
use crate::services::cast::{discover_devices, resolve_tv_stream_url, start_casting};
use crate::services::comment_media::decode_comment_media_bytes;
use crate::services::downloader::{spawn_download_task, DownloadTask};
use crate::services::ipc::{
    build_overlay_chat_payload, overlay_comment_json_value, overlay_replies_json_value,
    spawn_mpv_ipc_monitor, IpcMonitorConfig, LiveIpcEvent, PlayerCommand,
};
use crate::services::remote::start_remote_server;
use crate::services::shaders::{
    cleanup_legacy_shader_files, download_shader_pack, shader_pack_installed, VideoMasteringProfile,
};
use crate::services::substyler::SubtitleStyleConfig;
use crate::services::terminal_video::{
    clear_kitty_video, hide_kitty_video_placement, place_existing_kitty_video,
    spawn_terminal_video_reader, TerminalVideoFrame,
};
use crate::services::updater::{
    check_for_updates, cleanup_legacy_update_files, short_sha, spawn_self_update,
};
use crate::state::{
    parse_search_query, ActiveOverlay, AnalysisHit, AppState, CaptionsTab, Category,
    CommentTranslation, ContentFilter, ContentProfile, DetailHit, DetailViewMode, DownloadJobState,
    FailedThumbEntry, HelpHit, LoginHit, ManualToggle, MusicEqHit, MusicHit, MusicSettingsHit,
    NowPlayingHit, PlayOptionsHit, ReplyTarget, Screen, SearchFocus, SearchHit, SearchScope,
    SearchSortOrder, SearchTypeFilter, SearchViewMode, ShortsSource, SleepTimerMode, SortOrder,
    StudioPage, TerminalVideoHit, ThumbPriority, YtmAlbumPopupHit, YtmArtistSectionTab,
    YtmRightPaneTab, YtmSection,
};
use crate::ui::components::cover::{is_yt_grey_placeholder, prepare_16_9_thumbnail};
use crate::ui::help::confirm_quit_button_rects;
use crate::ui::home::{
    compute_grid_metrics_for_size, continue_watching_row_at, effective_grid_area_with_chips,
    footer_action_at, grid_card_index_at_for_size, home_layout_for_mode, shorts_source_at,
    top_bar_shelf_at, HomeFooterAction,
};
use crate::ui::settings::{filtered_hub_items, HubActionId};
use clap::{Parser, Subcommand};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste,
        EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    execute,
    terminal::{
        disable_raw_mode, enable_raw_mode, BeginSynchronizedUpdate, EndSynchronizedUpdate,
        EnterAlternateScreen, LeaveAlternateScreen,
    },
};
use ratatui::{backend::CrosstermBackend, Terminal};
use ratatui_image::picker::{Picker, ProtocolType};

/// Returns `true` when running directly inside Ghostty / libghostty (not multiplexed inside
/// `tmux` or GNU `screen`), where the Kitty graphics protocol is natively supported even on
/// Windows where `ratatui-image` cannot query stdio and falls back to half-blocks.
pub(crate) fn should_force_ghostty_kitty(
    term_program: Option<&str>,
    term: Option<&str>,
    in_tmux: bool,
    in_screen: bool,
) -> bool {
    if in_tmux || in_screen {
        return false;
    }
    term_program.is_some_and(|p| p.eq_ignore_ascii_case("ghostty"))
        || term.is_some_and(|t| t.to_ascii_lowercase().contains("ghostty"))
}

/// Minimum `KONSOLE_VERSION` (22.04.0 = `220400`) with KDE Konsole inline image graphics support.
pub(crate) const KONSOLE_HD_MIN_VERSION: u32 = 220400;

/// Parse `KONSOLE_VERSION` (e.g. `"240802"` -> `Some(240802)`).
pub(crate) fn parse_konsole_version(raw: Option<&str>) -> Option<u32> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
}

/// Returns `true` when running directly inside KDE Konsole or a Konsole KPart host (e.g. Yakuake)
/// without a terminal multiplexer (`tmux` / GNU `screen`).
pub(crate) fn is_konsole_terminal(
    konsole_version: Option<&str>,
    konsole_dbus_session: Option<&str>,
    term_program: Option<&str>,
    in_tmux: bool,
    in_screen: bool,
) -> bool {
    if in_tmux || in_screen {
        return false;
    }
    konsole_version.is_some_and(|s| !s.trim().is_empty())
        || konsole_dbus_session.is_some_and(|s| !s.trim().is_empty())
        || term_program.is_some_and(|p| p.eq_ignore_ascii_case("konsole"))
}

/// Returns `true` when the detected Konsole version supports inline HD OSC 1337 graphics (>= 22.04).
pub(crate) fn konsole_supports_hd_inline(konsole_version: Option<&str>) -> bool {
    match parse_konsole_version(konsole_version) {
        Some(v) => v >= KONSOLE_HD_MIN_VERSION,
        None => true,
    }
}

pub(crate) fn is_current_env_konsole() -> bool {
    is_konsole_terminal(
        std::env::var("KONSOLE_VERSION").ok().as_deref(),
        std::env::var("KONSOLE_DBUS_SESSION").ok().as_deref(),
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var_os("TMUX").is_some(),
        std::env::var_os("STY").is_some(),
    )
}

/// Resolve the active `ratatui-image` `ProtocolType` and whether to use cell-locked
/// `StatefulKonsoleIterm2` (`OSC 1337` in cell units) for the current terminal & config override.
pub(crate) fn resolve_effective_graphics_protocol(
    pref: crate::config::TerminalGraphicsProtocol,
    detected: ProtocolType,
    is_konsole: bool,
    konsole_version: Option<&str>,
    force_ghostty_kitty: bool,
) -> (ProtocolType, bool) {
    use crate::config::TerminalGraphicsProtocol;
    match pref {
        TerminalGraphicsProtocol::Kitty => (ProtocolType::Kitty, false),
        TerminalGraphicsProtocol::KonsoleIterm2 => (ProtocolType::Iterm2, true),
        TerminalGraphicsProtocol::Sixel => (ProtocolType::Sixel, false),
        TerminalGraphicsProtocol::Halfblocks => (ProtocolType::Halfblocks, false),
        TerminalGraphicsProtocol::Auto => {
            if is_konsole {
                if konsole_supports_hd_inline(konsole_version) {
                    (ProtocolType::Iterm2, true)
                } else {
                    (ProtocolType::Halfblocks, false)
                }
            } else if force_ghostty_kitty {
                (ProtocolType::Kitty, false)
            } else {
                (detected, false)
            }
        }
    }
}

/// Apply `state.config.terminal_graphics_protocol` live to `state.picker` & `state.use_konsole_cell_iterm2`.
fn apply_terminal_graphics_protocol(state: &mut AppState) {
    let konsole_ver = std::env::var("KONSOLE_VERSION").ok();
    let force_ghostty = should_force_ghostty_kitty(
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
        std::env::var_os("TMUX").is_some(),
        std::env::var_os("STY").is_some(),
    );
    let (proto, use_cell_iterm2) = resolve_effective_graphics_protocol(
        state.config.terminal_graphics_protocol,
        state.detected_protocol_type,
        state.is_konsole,
        konsole_ver.as_deref(),
        force_ghostty,
    );
    let prev_proto = state.picker.as_ref().map(|p| p.protocol_type);
    let prev_konsole_hd = state.use_konsole_cell_iterm2;
    if let Some(ref mut picker) = state.picker {
        picker.protocol_type = proto;
    }
    state.use_konsole_cell_iterm2 = use_cell_iterm2;
    if prev_proto != Some(proto) || prev_konsole_hd != use_cell_iterm2 {
        state.protocol_switch_clear_needed = true;
    }
}

/// Lightweight layout/scroll fingerprint used in KDE Konsole to issue atomic synchronized
/// screen clears on view, scroll, modal, or focus-preview transitions (preventing stale
/// inline graphic placements from ghosting across frames).
#[derive(Debug, Clone, PartialEq, Eq)]
struct KonsoleViewportKey {
    screen: Screen,
    overlay: ActiveOverlay,
    has_ctx_menu: bool,
    has_playlist_prompt: bool,
    has_settings_dropdown: bool,
    has_toast: bool,
    active_category: usize,
    active_home_chip: usize,
    shorts_source: crate::state::ShortsSource,
    active_playlist_idx: usize,
    active_grid_scroll: usize,
    active_cursor: usize,
    cw_grid_mode: bool,
    detail_scroll: u16,
    channel_cursor: usize,
    search_cursor: usize,
    music_section: crate::state::YtmSection,
    music_scroll: usize,
    music_right_drawer: bool,
    update_modal_tab: usize,
    update_modal_preview_idx: usize,
    term_video_active: bool,
    term_video_rect: Option<ratatui::layout::Rect>,
    term_size: (u16, u16),
}

impl KonsoleViewportKey {
    fn capture(state: &AppState, term_size: (u16, u16)) -> Self {
        Self {
            screen: state.screen,
            overlay: state.overlay,
            has_ctx_menu: state.context_menu.is_some()
                || state.music_context_menu.is_some()
                || state.terminal_video.context_menu.is_some(),
            has_playlist_prompt: state.playlist_prompt.is_some(),
            has_settings_dropdown: state.settings_dropdown.is_some(),
            has_toast: state.toast.is_some(),
            active_category: state.active_category,
            active_home_chip: state.active_home_chip,
            shorts_source: state.shorts_source,
            active_playlist_idx: state.active_playlist_idx,
            active_grid_scroll: state
                .grid_scroll_rows
                .get(state.active_category)
                .copied()
                .unwrap_or(0),
            active_cursor: state
                .category_cursors
                .get(state.active_category)
                .copied()
                .unwrap_or(0),
            cw_grid_mode: state.continue_watching_grid_mode,
            detail_scroll: state.detail_scroll,
            channel_cursor: state.channel_cursor,
            search_cursor: state.search_cursor,
            music_section: state.music.section,
            music_scroll: state.music.scroll,
            music_right_drawer: state.music.right_drawer_open,
            update_modal_tab: state.update_modal_tab,
            update_modal_preview_idx: state.update_modal_preview_idx,
            term_video_active: state.terminal_video.active,
            term_video_rect: state.terminal_video.viewport_rect,
            term_size,
        }
    }
}
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, Semaphore};

static SIGNAL_EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

struct OwnedPlayerCleanupGuard;

impl Drop for OwnedPlayerCleanupGuard {
    fn drop(&mut self) {
        terminate_owned_player_processes();
    }
}

#[derive(Parser)]
#[command(
    name = "phaenna",
    version,
    about = "Phaenna — Cinema-Grade Terminal YouTube Client"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Clear cached feeds & thumbnails on startup
    #[arg(long)]
    clear_cache: bool,

    /// Override Netscape cookies.txt path for this session
    #[arg(long)]
    cookies: Option<PathBuf>,

    /// Import a Netscape cookies.txt file into Phaenna's isolated auth.json vault (0600) and exit
    #[arg(long, value_name = "PATH")]
    import_cookies: Option<PathBuf>,

    /// Disable launching the LAN Mobile Companion Remote server
    #[arg(long)]
    no_remote: bool,

    /// Enable verbose debug logging in phaenna.log and mpv-last.log
    #[arg(long)]
    debug: bool,

    /// Internal hidden flag: launch native macOS WKWebView Google Sign-In popup and exit
    #[arg(long, hide = true, value_name = "PATH")]
    internal_webview_login: Option<PathBuf>,

    /// Internal hidden flag: custom title for the native macOS WKWebView sign-in window
    #[arg(long, hide = true, default_value = "Phaenna — Sign in with Google")]
    internal_webview_title: String,
}

#[derive(Subcommand)]
enum Commands {
    /// Start standalone LAN Mobile Companion Remote QR server
    Remote {
        #[arg(short, long, default_value_t = 8485)]
        port: u16,
    },
    /// Run System Doctor runtime dependency diagnostic
    Doctor,
    /// View Phaenna's recent debug logs (app or mpv)
    Logs {
        /// Number of lines to display
        #[arg(short = 'n', long, default_value_t = 80)]
        lines: usize,
        /// Show the latest mpv player log instead of phaenna.log
        #[arg(long)]
        mpv: bool,
        /// Only print log file paths
        #[arg(long)]
        path: bool,
    },
    /// Export a privacy-scrubbed bug report bundle for GitHub Issues
    Report {
        /// Automatically open the pre-filled GitHub New Issue page in your browser
        #[arg(long)]
        open: bool,
    },
    /// Check for or install the latest Phaenna update from the terminal
    Update {
        /// Only check if a newer version is available without installing
        #[arg(long)]
        check: bool,
    },
}

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Some(ref output_path) = cli.internal_webview_login {
        let code = crate::services::auth::run_internal_macos_webview_login(
            output_path,
            &cli.internal_webview_title,
        );
        std::process::exit(code);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main(cli))
}

async fn async_main(cli: Cli) -> anyhow::Result<()> {
    let mut cfg = Config::load().unwrap_or_default();

    if let Some(ref cpath) = cli.cookies {
        cfg.custom_cookies_path = Some(cpath.clone());
    }
    if cli.no_remote {
        cfg.remote.enabled = false;
    }

    if let Some(ref import_path) = cli.import_cookies {
        let client = reqwest::Client::new();
        let raw_str = import_path.to_string_lossy();
        match import_cookies_from_file(&client, &raw_str).await {
            Ok(session) => {
                let vpath = Config::auth_vault_path()?;
                let mut vault = AuthVault::load_or_default(&vpath);
                let display = session.display_name.clone();
                let handle = session.channel_handle.clone().unwrap_or_default();
                let email = session.email.clone();
                let caps = session.capabilities();
                vault.upsert_session(session);
                vault.save_to_path(&vpath)?;
                if let Ok(cpath) = cfg.cookies_path() {
                    let _ = vault.sync_isolated_cookie_jar(&cpath);
                }
                let handle_suffix = if handle.is_empty() {
                    String::new()
                } else {
                    format!(" ({handle})")
                };
                println!("Imported Google/YouTube session into {}", vpath.display());
                println!("  Account  : {display}{handle_suffix} <{email}>");
                println!("  Method   : Imported Cookies (Isolated Vault · mode 0600)");
                println!(
                    "  Access   : InnerTube={} · YTMusic={} · yt-dlp={}",
                    if caps.innertube_cookies { "yes" } else { "no" },
                    if caps.ytmusic_auth { "yes" } else { "no" },
                    if caps.ytdlp_cookies { "yes" } else { "no" },
                );
                return Ok(());
            }
            Err(e) => {
                eprintln!("Cookie import failed: {e}");
                std::process::exit(1);
            }
        }
    }

    if let Some(cmd) = cli.command {
        match cmd {
            Commands::Doctor => {
                app::doctor::run_doctor();
                return Ok(());
            }
            Commands::Logs { lines, mpv, path } => {
                let app_log = Config::app_log_path()?;
                let prev_log = Config::prev_app_log_path()?;
                let mpv_log = Config::mpv_last_log_path()?;
                println!("phaenna.log      : {}", app_log.display());
                println!("phaenna-prev.log : {}", prev_log.display());
                println!("mpv-last.log     : {}", mpv_log.display());
                if !path {
                    let target = if mpv { &mpv_log } else { &app_log };
                    let tail = services::diagnostics::read_log_tail(target, lines);
                    println!();
                    if tail.is_empty() {
                        println!("(no entries found in {} yet)", target.display());
                    } else {
                        for line in tail {
                            println!("{}", services::diagnostics::scrub_sensitive_text(&line));
                        }
                    }
                }
                return Ok(());
            }
            Commands::Report { open } => {
                let export = services::diagnostics::export_bug_report(None)?;
                println!("Saved bug report : {}", export.report_path.display());
                println!(
                    "Clipboard copy   : {}",
                    if export.copied_to_clipboard {
                        "YES (summary copied)"
                    } else {
                        "NO (copy manually or attach the file above)"
                    }
                );
                println!("Privacy          : Cookies, OAuth tokens, emails, proxy passwords, and home paths were automatically removed.");
                println!("GitHub Issue URL : {}", export.github_issue_url);
                if open {
                    let opened_browser =
                        services::auth::open_url_in_default_browser(&export.github_issue_url);
                    let opened_folder =
                        services::diagnostics::open_bug_report_in_file_manager(&export.report_path);
                    if opened_browser {
                        println!("Opened GitHub New Issue page in your browser.");
                    } else {
                        println!("Could not open browser automatically — open the URL above and drag-and-drop the saved file.");
                    }
                    if opened_folder {
                        println!("Opened Bug Reports folder in your file manager.");
                    }
                }
                return Ok(());
            }
            Commands::Update { check } => {
                run_cli_update(&cfg, check).await?;
                return Ok(());
            }
            Commands::Remote { port } => {
                if let Some(handle) = start_remote_server(port).await {
                    println!("Phaenna LAN Remote active at {}", handle.url);
                    for line in &handle.qr_lines {
                        println!("{}", line);
                    }
                    println!("Press Ctrl+C to stop.");
                    tokio::signal::ctrl_c().await?;
                } else {
                    eprintln!("Failed to bind LAN remote on port {}", port);
                }
                return Ok(());
            }
        }
    }

    // 0. Capture launch executable path (before any in-place self-update) and clean leftover update files
    let _ = services::updater::capture_launch_exe_path();
    cleanup_legacy_update_files();

    // 0.5 Initialize always-on rotating session log & crash panic hook
    let debug_mode = cli.debug
        || std::env::var("PHAENNA_DEBUG")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
    let _ = services::diagnostics::init_session_log(debug_mode);
    services::diagnostics::log_debug("INIT", "Verbose debug logging enabled");
    services::diagnostics::install_panic_hook();

    // 1. Initialize SQLite WAL Pool (<15ms cold boot)
    let db_path = Config::db_path()?;
    let pool = db::init(&db_path.to_string_lossy()).await?;
    if cli.clear_cache {
        let _ = sqlx::query("DELETE FROM feed_entries").execute(&pool).await;
        let _ = sqlx::query("DELETE FROM sync_meta").execute(&pool).await;
        let _ = sqlx::query("UPDATE videos SET thumb_blob = NULL").execute(&pool).await;
    }

    // 2. Setup AppState and hydrate immediately from SQLite & isolated auth vault
    ui::bidi::set_native_terminal_shaping(
        cfg.arabic_text_shaping == crate::config::ArabicTextShaping::NativeTerminal,
    );
    let mut state = AppState::new(cfg.clone());
    state.debug_mode = debug_mode;
    if let Ok(cpath) = cfg.cookies_path() {
        let _ = state.auth_vault.sync_isolated_cookie_jar(&cpath);
    }
    hydrate_state_from_db(&mut state, &pool).await;
    state.sync_calendar_tz(&pool).await;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let _player_cleanup_guard = OwnedPlayerCleanupGuard;
    #[cfg(unix)]
    {
        tokio::spawn(async move {
            use tokio::signal::unix::{signal, SignalKind};
            let mut hup = signal(SignalKind::hangup()).ok();
            let mut term = signal(SignalKind::terminate()).ok();
            let mut int = signal(SignalKind::interrupt()).ok();
            tokio::select! {
                _ = async { if let Some(ref mut s) = hup { s.recv().await; } else { std::future::pending::<()>().await; } } => {}
                _ = async { if let Some(ref mut s) = term { s.recv().await; } else { std::future::pending::<()>().await; } } => {}
                _ = async { if let Some(ref mut s) = int { s.recv().await; } else { std::future::pending::<()>().await; } } => {}
            }
            SIGNAL_EXIT_REQUESTED.store(true, Ordering::SeqCst);
            terminate_owned_player_processes();
            // Watchdog: if the main loop is blocked in an await/syscall when the terminal
            // closes (SIGHUP/SIGTERM/SIGINT), guarantee the process exits instead of
            // lingering or spinning CPU cores.
            tokio::time::sleep(Duration::from_millis(600)).await;
            let _ = disable_raw_mode();
            let _ = execute!(
                io::stdout(),
                LeaveAlternateScreen,
                DisableMouseCapture,
                DisableBracketedPaste
            );
            std::process::exit(0);
        });
    }
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // 3. Setup Protocol Picker AFTER AlternateScreen (Kitty/iTerm2/Sixel/Halfblocks)
    #[cfg(unix)]
    let mut picker = Picker::from_termios().unwrap_or_else(|_| Picker::new((8, 16)));
    #[cfg(not(unix))]
    let mut picker = Picker::new((8, 16));
    let is_konsole = is_current_env_konsole();
    // Avoid sending Kitty Unicode-placeholder probes when Konsole is already detected via env
    // so Konsole never gets misclassified as Unicode-placeholder Kitty.
    let detected_proto = if is_konsole {
        ProtocolType::Iterm2
    } else {
        picker.guess_protocol()
    };
    state.is_konsole = is_konsole;
    state.detected_protocol_type = detected_proto;
    state.picker = Some(picker);
    apply_terminal_graphics_protocol(&mut state);

    let (tx, mut rx) = mpsc::channel::<AppMessage>(256);
    let (mut client, mut thumb_client, proxy_init_warn) =
        services::proxy::build_http_clients(&state.config.proxy);
    if let Some(warn) = proxy_init_warn {
        state.proxy_modal.health = crate::state::ProxyHealthStatus::Error(warn.clone());
        state.show_toast(format!("Proxy warning: {warn}"));
    }
    let mut socks_bridge: Option<services::proxy::SocksToHttpBridge> = None;
    let mut last_synced_proxy_cfg = state.config.proxy.clone();
    sync_proxy_runtime(
        &mut state,
        &mut client,
        &mut thumb_client,
        &mut socks_bridge,
        false,
    )
    .await;
    if state.config.proxy.enabled {
        state.proxy_modal.test_generation = state.proxy_modal.test_generation.wrapping_add(1);
        let gen = state.proxy_modal.test_generation;
        let cfg_probe = state.config.proxy.clone();
        let tx_probe = tx.clone();
        tokio::spawn(async move {
            let result = services::proxy::test_proxy_connection(&cfg_probe).await;
            let _ = tx_probe
                .send(AppMessage::ProxyTestDone {
                    generation: gen,
                    result,
                })
                .await;
        });
    }
    let focused_thumb_sem = Arc::new(Semaphore::new(4));
    let thumb_sem = Arc::new(Semaphore::new(8));
    let congested_thumb_sem = Arc::new(Semaphore::new(3));

    // 4. Start LAN Companion Remote Server if configured
    if state.config.remote.enabled {
        state.remote_handle = start_remote_server(state.config.remote.port).await;
    }
    // 4b. Start Linux MPRIS2 D-Bus media player service if enabled (no-op on non-Linux / headless)
    if state.config.os_media_controls {
        state.mpris_handle = services::mpris::MprisHandle::start(tx.clone()).await;
    }

    // 5. Silent token refresh if active OAuth2 session is expiring, one-time brand profile
    // discovery for existing cookie-authenticated logins, plus SWR feed hydration
    if let Some(mut acct) = state.auth_vault.active_account().cloned() {
        if acct.is_token_expiring(now_unix_secs()) && acct.refresh_token.is_some() {
            let oauth = resolve_oauth_client(&state.config.google_oauth);
            let c_auth = client.clone();
            let tx_auth = tx.clone();
            tokio::spawn(async move {
                match refresh_session_token(&c_auth, oauth.as_ref(), &mut acct).await {
                    Ok(true) => {
                        let _ = tx_auth.send(AppMessage::AuthRefreshed(acct)).await;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        let _ = tx_auth.send(AppMessage::AuthFailed(e.to_string())).await;
                    }
                }
            });
        } else if acct.sapisid().is_some() && !acct.profiles_checked {
            spawn_brand_profile_sync(acct, &tx, &client, false);
        }
    }
    trigger_swr_feed_refreshes(&mut state, &pool, &tx, &client, false);

    // 5b. Show one-time plain-English "What's New & Fixed" welcome popup after upgrades,
    // and always show the Sprout / Savage mode selector on every launch (immediately if no
    // update welcome is showing, or automatically right after closing the update welcome popup).
    if let Some((ver_label, notes)) = services::updater::check_or_take_post_update_welcome() {
        state.mode_picker_pending = true;
        state.open_post_update_welcome(ver_label, notes);
    } else {
        state.mode_picker_pending = false;
        state.mode_picker_lite = state.config.ui_mode.is_lite() || !state.config.ui_mode_chosen;
        state.overlay = ActiveOverlay::ModePicker;
    }

    // 6. Optional non-blocking GitHub Releases check (supports SemVer & rolling main@sha).
    // Guarded against immediate re-checks right after an automatic self-relaunch.
    if state.config.update.check_on_startup && !services::updater::was_just_auto_relaunched() {
        spawn_update_check(
            &pool,
            &tx,
            &client,
            state.config.update.auto_install,
            state.config.update.check_interval,
            true,
        );
    }

    // 6b. Clean deprecated FSRCNNX cache & auto-sync unified ArtCNN-C4F16 + SSimDownscaler pack
    // in the background so users never have to hunt in Settings after installing or updating.
    cleanup_legacy_shader_files();
    spawn_auto_shader_pack_sync(&state.config, &client);

    // ── Main Event Loop ───────────────────────────────────────────────────────
    const SEARCH_LOCAL_DEBOUNCE: Duration = Duration::from_millis(120);
    const SEARCH_SUGGEST_DEBOUNCE: Duration = Duration::from_millis(240);
    const SEARCH_REMOTE_DEBOUNCE: Duration = Duration::from_millis(350);
    let mut needs_redraw = true;
    let mut last_konsole_viewport_key: Option<KonsoleViewportKey> = None;
    loop {
        if SIGNAL_EXIT_REQUESTED.load(Ordering::Relaxed) {
            break;
        }
        // Handle debounced Search Studio execution:
        // 120ms async local SQLite search, 240ms autocomplete suggestions, 350ms InnerTube remote search.
        if state.search_pending_local || state.search_pending_suggest || state.search_pending_remote
        {
            if let Some(ts) = state.search_last_typed {
                let elapsed = ts.elapsed();
                let q = state.search_query.trim().to_string();
                if state.search_pending_local && elapsed >= SEARCH_LOCAL_DEBOUNCE {
                    state.search_pending_local = false;
                    if let Some(prev) = state.search_local_task.take() {
                        prev.abort();
                    }
                    state.search_local_task = Some(spawn_local_search(
                        &pool,
                        state.search_query.clone(),
                        state.search_generation,
                        &tx,
                    ));
                    needs_redraw = true;
                }
                if state.search_pending_suggest && elapsed >= SEARCH_SUGGEST_DEBOUNCE {
                    state.search_pending_suggest = false;
                    if !q.is_empty()
                        && matches!(state.search_scope, SearchScope::All | SearchScope::LiveYt)
                    {
                        if let Some(prev) = state.search_suggest_task.take() {
                            prev.abort();
                        }
                        state.search_suggest_task = Some(spawn_search_suggestions(
                            &client,
                            q.clone(),
                            state.search_generation,
                            &tx,
                        ));
                    }
                }
                if state.search_pending_remote && elapsed >= SEARCH_REMOTE_DEBOUNCE {
                    state.search_pending_remote = false;
                    if !q.is_empty()
                        && matches!(state.search_scope, SearchScope::All | SearchScope::LiveYt)
                    {
                        state.push_search_history(&q);
                        state.search_last_executed_query = q.clone();
                        if let Some(prev) = state.search_remote_task.take() {
                            prev.abort();
                        }
                        state.search_remote_task = Some(spawn_remote_search(
                            &client,
                            state.auth_vault.active_account().cloned(),
                            &state.config,
                            q,
                            state.search_params_token(),
                            state.search_generation,
                            &tx,
                        ));
                        state.is_searching_remote = true;
                        needs_redraw = true;
                    }
                }
            }
        }

        state.clear_expired_toast();

        if state.screen == Screen::Home && state.overlay == ActiveOverlay::None {
            if let Some(v) = state.current_home_video() {
                let grid_size = state.config.grid_card_size;
                let card_inner_w = crossterm::terminal::size()
                    .map(|(w, h)| {
                        let [_, _, grid, _] = home_layout_for_mode(
                            ratatui::layout::Rect::new(0, 0, w, h),
                            state.is_lite_mode(),
                        );
                        let m = compute_grid_metrics_for_size(grid, grid_size);
                        m.base_card_width.saturating_sub(2) as usize
                    })
                    .unwrap_or(34);
                if v.title.chars().count() > card_inner_w.max(12)
                    && state.ticker_focus_started_at.elapsed() >= Duration::from_millis(640)
                    && state.ticker_last_step_at.elapsed() >= Duration::from_millis(160)
                {
                    state.ticker_step = state.ticker_step.wrapping_add(1);
                    state.ticker_last_step_at = Instant::now();
                    needs_redraw = true;
                }
            }
        }

        if let Some(deadline) = state.live_playback.sleep_timer_deadline {
            if Instant::now() >= deadline {
                state.live_playback.sleep_timer_deadline = None;
                state.live_playback.sleep_timer_mode = SleepTimerMode::Off;
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::Stop);
                }
                state.log_studio_event("SLEEP", "Sleep timer elapsed — stopped playback");
                state.show_toast("Sleep Timer expired — stopped playback");
                needs_redraw = true;
            }
        }

        if state.deferred_auto_relaunch
            && !state.is_busy_for_auto_relaunch()
            && state.overlay == ActiveOverlay::None
        {
            state.deferred_auto_relaunch = false;
            state.auto_relaunch_at = Some(Instant::now() + Duration::from_millis(1300));
            if let Some(ver) = state.update_completed_version.clone() {
                let notes = state
                    .available_update
                    .as_ref()
                    .map(|i| {
                        if i.simple_notes.is_empty() {
                            services::updater::default_current_release_notes()
                        } else {
                            i.simple_notes.clone()
                        }
                    })
                    .unwrap_or_else(services::updater::default_current_release_notes);
                state.update_modal_phase =
                    Some(crate::state::UpdateModalPhase::RestartRequired {
                        new_version: ver.clone(),
                        simple_notes: notes,
                    });
                state.overlay = ActiveOverlay::Update;
                state.update_status = Some(format!(
                    "Updated to {} — relaunching Phaenna automatically...",
                    ver
                ));
                state.show_toast(format!(
                    "◈ Relaunching Phaenna into {}... ([Esc] to cancel)",
                    ver
                ));
            }
            needs_redraw = true;
        }
        if let Some(deadline) = state.auto_relaunch_at {
            if Instant::now() >= deadline {
                state.auto_relaunch_at = None;
                state.should_relaunch = true;
                state.should_quit = true;
                break;
            }
        }

        while let Ok(msg) = rx.try_recv() {
            needs_redraw = true;
            handle_app_message(msg, &mut state, &pool, &tx, &client).await;
        }
        if state.config.proxy != last_synced_proxy_cfg {
            last_synced_proxy_cfg = state.config.proxy.clone();
            sync_proxy_runtime(
                &mut state,
                &mut client,
                &mut thumb_client,
                &mut socks_bridge,
                true,
            )
            .await;
            needs_redraw = true;
        }

        // Advance animated GIF frames smoothly when viewing TUI comments with GIF/sticker media
        if state.screen == Screen::Detail
            && !state.comment_media_cache.is_empty()
            && state.ticker_last_step_at.elapsed() >= Duration::from_millis(90)
        {
            let has_anim = state.detail_comments.iter().any(|c| {
                c.media.iter().chain(c.replies.iter().flat_map(|r| r.media.iter())).any(|m| {
                    state
                        .comment_media_cache
                        .get(&m.key)
                        .is_some_and(|d| d.frames.len() > 1)
                })
            });
            if has_anim {
                state.ticker_last_step_at = Instant::now();
                needs_redraw = true;
            }
        }

        // Debounced focused-card stream prefetch (750 ms settle, single in-flight cap)
        app::prefetch::maybe_spawn_focused_prefetch(&mut state, Instant::now(), now_unix(), &tx);

        // Advance karaoke lyric sweep smoothly when synced lyrics or Stage countdown are visible
        let in_music_tab = state
            .categories
            .get(state.active_category)
            .is_some_and(|(c, _)| *c == Category::Music);
        if in_music_tab
            && state.overlay == ActiveOverlay::None
            && state.music.section == YtmSection::Karaoke
        {
            if let Some(dl) = state.music.karaoke.intermission_deadline {
                if !state.music.karaoke.intermission_paused {
                    if Instant::now() >= dl {
                        if let Some(ni) = state.music.karaoke.intermission_next_idx.take() {
                            state.music.karaoke.intermission_deadline = None;
                            karaoke_ops::play_karaoke_entry_at(
                                ni,
                                &mut state,
                                &pool,
                                &tx,
                                &client,
                            )
                            .await;
                            needs_redraw = true;
                        }
                    } else if state.ticker_last_step_at.elapsed() >= Duration::from_millis(120) {
                        state.ticker_last_step_at = Instant::now();
                        needs_redraw = true;
                    }
                }
            } else if ((state.music.lyrics.as_ref().is_some_and(|l| l.is_timed)
                && state.has_live_ipc()
                && !state.live_playback.paused
                && !state.live_playback.paused_for_cache)
                || state.music.karaoke.tap_sync_active)
                && state.ticker_last_step_at.elapsed() >= Duration::from_millis(45)
            {
                state.ticker_last_step_at = Instant::now();
                needs_redraw = true;
            }
        } else if state.overlay == ActiveOverlay::None
            && in_music_tab
            && state.music.right_drawer_open
            && state.music.right_tab == YtmRightPaneTab::Lyrics
            && state.music.lyrics.as_ref().is_some_and(|l| l.is_timed)
            && state.has_live_ipc()
            && !state.live_playback.paused
            && !state.live_playback.paused_for_cache
            && state.ticker_last_step_at.elapsed() >= Duration::from_millis(90)
        {
            state.ticker_last_step_at = Instant::now();
            needs_redraw = true;
        }

        let mut kitty_video_only_dirty = false;
        if state.terminal_video.active {
            if state.terminal_video.frame_slot.take_dirty() {
                if state.terminal_video.is_kitty
                    && state.terminal_video.viewport_rect.is_some()
                    && state.terminal_video.last_kitty_emitted_seq > 0
                {
                    // Fast path: only a new Kitty video frame arrived — skip full ratatui redraw
                    // so ratatui never touches/flickers cells inside the video viewport!
                    kitty_video_only_dirty = true;
                } else {
                    needs_redraw = true;
                }
            }
            let startup_grace_elapsed = state.terminal_video.frame_slot.seq() > 0
                || state
                    .terminal_video
                    .started_at
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(2));
            if state.terminal_video.frame_slot.has_ended()
                && !state.has_live_ipc()
                && startup_grace_elapsed
            {
                state.terminal_video.stop_session();
                needs_redraw = true;
            }
        }

        if needs_redraw || kitty_video_only_dirty {
            let mut out_handle = io::stdout();
            let _ = execute!(out_handle, BeginSynchronizedUpdate);
            let mut flushed_all_kitty = false;
            if needs_redraw {
                let mut force_screen_clear = false;
                if state.kitty_flush_needed {
                    state.kitty_flush_needed = false;
                    let proto_switched = std::mem::take(&mut state.protocol_switch_clear_needed);
                    state.image_cache.clear();
                    state.image_cache_order.clear();
                    let is_kitty = state
                        .picker
                        .as_ref()
                        .is_some_and(|p| p.protocol_type == ProtocolType::Kitty);
                    let kitty_capable =
                        is_kitty || state.detected_protocol_type == ProtocolType::Kitty || state.is_konsole;
                    if is_kitty {
                        if state.terminal_video.active && state.terminal_video.is_kitty {
                            // Clear all screen placements while preserving GPU image `999_001` so
                            // paused SHM video frames stay intact through resizes, menus, and modals.
                            let _ = std::io::Write::write_all(&mut out_handle, b"\x1b_Ga=d,d=a\x1b\\");
                            state.terminal_video.last_kitty_emitted_rect = None;
                        } else {
                            let _ = std::io::Write::write_all(&mut out_handle, b"\x1b_Ga=d,d=A\x1b\\");
                            state.terminal_video.last_kitty_emitted_rect = None;
                            state.terminal_video.last_kitty_emitted_seq = 0;
                        }
                        flushed_all_kitty = true;
                        if proto_switched {
                            force_screen_clear = true;
                        }
                    } else if proto_switched || state.is_konsole {
                        // Wipe any leftover Kitty/OSC1337/Sixel placements on live protocol switch
                        // (including Kitty -> Half-Block or Konsole HD -> Half-Block).
                        if kitty_capable {
                            let _ = std::io::Write::write_all(&mut out_handle, b"\x1b_Ga=d,d=A\x1b\\");
                            flushed_all_kitty = true;
                        }
                        force_screen_clear = true;
                    }
                }
                if state.konsole_needs_clear_on_transition() {
                    let tsz = terminal
                        .size()
                        .map(|s| (s.width, s.height))
                        .unwrap_or((0, 0));
                    let vkey = KonsoleViewportKey::capture(&state, tsz);
                    if force_screen_clear || last_konsole_viewport_key.as_ref() != Some(&vkey) {
                        // Atomic CSI 2 J clear inside BeginSynchronizedUpdate wipes Konsole's
                        // _graphicsImages buffer cleanly so thumbnails never ghost over modals or scrolls.
                        let _ = terminal.clear();
                        last_konsole_viewport_key = Some(vkey);
                    }
                } else {
                    if force_screen_clear {
                        let _ = terminal.clear();
                    }
                    last_konsole_viewport_key = None;
                }
                terminal.draw(|frame| ui::render_app(frame, &mut state))?;
                ui::rtl_canvas::flush_kitty_rtl_lyrics(&mut out_handle, flushed_all_kitty);
            }

            // Atomically replace isolated Kitty image ID `999_001` (`p=1`) in-place inside
            // BeginSynchronizedUpdate..EndSynchronizedUpdate (NO `d=I` between frames -> zero flicker!).
            if state.terminal_video.active && state.terminal_video.is_kitty {
                if let Some(vp) = state.terminal_video.viewport_rect {
                    let seq = state.terminal_video.frame_slot.seq();
                    let rect_changed = state.terminal_video.last_kitty_emitted_rect != Some(vp);
                    let has_new_frame = seq != state.terminal_video.last_kitty_emitted_seq;
                    if has_new_frame {
                        if let Some(TerminalVideoFrame::Kitty(kframe)) =
                            state.terminal_video.frame_slot.snapshot()
                        {
                            let _ = kframe.write_placed_in_place(&mut out_handle, vp);
                            state.terminal_video.last_kitty_emitted_rect = Some(vp);
                            state.terminal_video.last_kitty_emitted_seq = seq;
                        }
                    } else if rect_changed || flushed_all_kitty {
                        if let Some(TerminalVideoFrame::Kitty(kframe)) =
                            state.terminal_video.frame_slot.snapshot()
                        {
                            if kframe.is_shm {
                                let _ = place_existing_kitty_video(&mut out_handle, vp);
                                state.terminal_video.last_kitty_emitted_rect = Some(vp);
                            } else {
                                let _ = kframe.write_placed_in_place(&mut out_handle, vp);
                                state.terminal_video.last_kitty_emitted_rect = Some(vp);
                            }
                        }
                    }
                } else if state.terminal_video.last_kitty_emitted_rect.is_some() {
                    let _ = hide_kitty_video_placement(&mut out_handle);
                    state.terminal_video.last_kitty_emitted_rect = None;
                }
            } else if state.terminal_video.last_kitty_emitted_rect.is_some() {
                let _ = clear_kitty_video(&mut out_handle);
                state.terminal_video.last_kitty_emitted_rect = None;
                state.terminal_video.last_kitty_emitted_seq = 0;
            }

            // Engine B: Keep borderless GPU `mpv` window synced to Phaenna's Split Screen viewport
            // and auto-hide whenever a TUI modal or Right-Click Menu opens.
            if state.terminal_video.active && state.terminal_video.is_gpu_overlay {
                let desired_vp = state.terminal_video.viewport_rect;
                let desired_vis = desired_vp.is_some();
                let vis_changed = state.terminal_video.last_overlay_visible != Some(desired_vis);
                let rect_changed = state.terminal_video.last_overlay_rect != desired_vp;
                // Debounce 25ms ONLY while actively dragging the divider; fire immediately on release!
                let drag_ready = !state.terminal_video.dragging_divider
                    || state
                        .terminal_video
                        .last_overlay_sync
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(25));
                if vis_changed || (rect_changed && drag_ready) {
                    state.terminal_video.last_overlay_rect = desired_vp;
                    state.terminal_video.last_overlay_visible = Some(desired_vis);
                    state.terminal_video.last_overlay_sync = Some(Instant::now());
                    let backend = crate::services::pip::detect_linux_pip_backend();
                    match backend {
                        crate::services::pip::LinuxPipBackend::Hyprland
                        | crate::services::pip::LinuxPipBackend::Sway => {
                            let pid = state.terminal_video.player_pid;
                            let fa = terminal
                                .size()
                                .map(|s| ratatui::layout::Rect::new(0, 0, s.width, s.height))
                                .unwrap_or_else(|_| ratatui::layout::Rect::new(0, 0, 160, 48));
                            let handle = tokio::spawn(async move {
                                let _ = crate::services::pip::sync_gpu_overlay_window(
                                    pid, fa, desired_vp, false,
                                )
                                .await;
                            });
                            state.terminal_video.replace_overlay_sync(handle.abort_handle());
                        }
                        crate::services::pip::LinuxPipBackend::X11OrNative
                        | crate::services::pip::LinuxPipBackend::UnsupportedWayland(_) => {}
                    }
                }
            }

            let _ = execute!(out_handle, EndSynchronizedUpdate);
            needs_redraw = false;
        }

        // Dispatch priority-sorted thumbnail fetches whenever not actively rebuffering
        if !state.pending_thumb_requests.is_empty()
            && !(state.has_live_ipc() && state.live_playback.paused_for_cache)
        {
            let mut pending = std::mem::take(&mut state.pending_thumb_requests);
            pending.sort_by_key(|req| req.priority);
            let prefer_compact = state.config.network_mode.prefer_compact_thumbs();
            for req in pending {
                if state.loading_thumbs.contains(&req.video_id) {
                    continue;
                }
                state.loading_thumbs.insert(req.video_id.clone());
                let active_sem = if req.priority == ThumbPriority::Focused {
                    focused_thumb_sem.clone()
                } else if state.config.network_mode.is_congested() {
                    congested_thumb_sem.clone()
                } else {
                    thumb_sem.clone()
                };
                spawn_thumb_loader(
                    req.video_id,
                    req.url,
                    pool.clone(),
                    thumb_client.clone(),
                    active_sem,
                    tx.clone(),
                    prefer_compact,
                );
            }
        }

        if !state.pending_comment_media.is_empty() {
            let pending_cm = std::mem::take(&mut state.pending_comment_media);
            for (key, url) in pending_cm {
                if state.loading_comment_media.contains(&key)
                    || state.comment_media_cache.contains_key(&key)
                {
                    continue;
                }
                state.loading_comment_media.insert(key.clone());
                let c_cm = thumb_client.clone();
                let tx_cm = tx.clone();
                tokio::spawn(async move {
                    if let Ok(resp) = c_cm
                        .get(&url)
                        .header("Referer", "https://www.youtube.com/")
                        .timeout(Duration::from_secs(10))
                        .send()
                        .await
                    {
                        if resp.status().is_success() {
                            if let Ok(bytes) = resp.bytes().await {
                                let k_clone = key.clone();
                                let decoded = tokio::task::spawn_blocking(move || {
                                    decode_comment_media_bytes(&k_clone, &bytes)
                                })
                                .await
                                .ok()
                                .flatten();
                                if let Some(entry) = decoded {
                                    let _ = tx_cm.send(AppMessage::CommentMediaReady(entry)).await;
                                    return;
                                }
                            }
                        }
                    }
                    let _ = tx_cm.send(AppMessage::CommentMediaFailed(key)).await;
                });
            }
        }

        let is_animating = state.toast.is_some()
            || state.auto_relaunch_at.is_some()
            || state.has_live_ipc()
            || state.terminal_video.active
            || !state.loading_feeds.is_empty()
            || !state.loading_thumbs.is_empty()
            || !state.loading_comment_media.is_empty()
            || (state.screen == Screen::Detail && !state.comment_media_cache.is_empty())
            || state.is_searching_remote
            || state.is_loading_channel
            || state.search_pending_local
            || state.search_pending_suggest
            || state.search_pending_remote;
        let poll_ms = if is_animating { 8 } else { 45 };
        let has_event = match event::poll(Duration::from_millis(poll_ms)) {
            Ok(ready) => ready,
            Err(_) => {
                // Terminal/PTY closed or broken pipe — exit cleanly instead of spinning.
                break;
            }
        };
        if SIGNAL_EXIT_REQUESTED.load(Ordering::Relaxed) {
            break;
        }
        if has_event {
            let prev_focus = (
                state.screen,
                state.active_category,
                state.category_cursors[state.active_category],
            );
            let ev = match event::read() {
                Ok(ev) => ev,
                Err(_) => break,
            };
            match ev {
                Event::Resize(_, _) => needs_redraw = true,
                Event::Mouse(mouse) => {
                    let prev_vid_focused = state.terminal_video.focused;
                    if handle_mouse_event(mouse, &mut state, &pool, &tx, &client).await
                        || state.terminal_video.focused != prev_vid_focused
                    {
                        needs_redraw = true;
                    }
                    if state.should_quit {
                        break;
                    }
                }
                Event::Paste(text) => {
                    if state.overlay == ActiveOverlay::Search {
                        let cleaned: String = text
                            .chars()
                            .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
                            .filter(|c| !c.is_control())
                            .collect();
                        if !cleaned.is_empty() {
                            state.search_focus = SearchFocus::Query;
                            state.search_query.push_str(&cleaned);
                            state.schedule_debounced_search();
                            needs_redraw = true;
                        }
                    } else if state.overlay == ActiveOverlay::Proxy {
                        let cleaned: String = text
                            .chars()
                            .filter(|c| !c.is_control())
                            .collect::<String>()
                            .trim()
                            .to_string();
                        if !cleaned.is_empty() {
                            if state.proxy_modal.editing {
                                state.proxy_modal.edit_buf.push_str(&cleaned);
                            } else {
                                apply_pasted_proxy_uri(&mut state, &cleaned, &tx);
                            }
                            needs_redraw = true;
                        }
                    } else if state.overlay == ActiveOverlay::MusicAlbum
                        && state.music.album_popup.filter_editing
                    {
                        let cleaned: String = text
                            .chars()
                            .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
                            .filter(|c| !c.is_control())
                            .collect();
                        if !cleaned.is_empty() {
                            state.music.album_popup.filter_query.push_str(&cleaned);
                            state.music.album_popup.cursor = 0;
                            state.music.album_popup.scroll = 0;
                            needs_redraw = true;
                        }
                    }
                }
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    needs_redraw = true;
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c')
                    {
                        break;
                    }
                    if handle_key_event(key.code, key.modifiers, &mut state, &pool, &tx, &client).await
                        || state.should_quit
                    {
                        break;
                    }
                }
                _ => {}
            }
            let new_focus = (
                state.screen,
                state.active_category,
                state.category_cursors[state.active_category],
            );
            if new_focus != prev_focus {
                state.reset_ticker();
            }
            if state.config.proxy != last_synced_proxy_cfg {
                last_synced_proxy_cfg = state.config.proxy.clone();
                sync_proxy_runtime(
                    &mut state,
                    &mut client,
                    &mut thumb_client,
                    &mut socks_bridge,
                    true,
                )
                .await;
                needs_redraw = true;
            }
        }
    }

    if (state.music.active_audio_session_id == Some(state.active_session_id)
        || state
            .categories
            .get(state.active_category)
            .is_some_and(|(c, _)| *c == Category::Music))
        && state.has_live_ipc()
    {
        state.send_player_cmd(PlayerCommand::Stop);
    }
    if state.terminal_video.active || state.terminal_video.last_kitty_emitted_rect.is_some() {
        state.terminal_video.stop_session();
        let _ = clear_kitty_video(&mut io::stdout());
    }
    terminate_owned_player_processes();

    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    );
    let _ = terminal.show_cursor();
    drop(terminal);

    // Release local listeners (proxy bridge / LAN remote) and flush SQLite WAL cleanly
    // before exiting or seamlessly exec-relaunching into the updated binary.
    drop(socks_bridge);
    state.remote_handle.take();
    if let Some(mpris) = state.mpris_handle.take() {
        mpris.shutdown().await;
    }
    let _ = tokio::time::timeout(Duration::from_millis(300), pool.close()).await;
    if state.should_relaunch {
        services::updater::relaunch_current_binary();
    }
    std::process::exit(0);
}

async fn hydrate_state_from_db(state: &mut AppState, pool: &SqlitePool) {
    if let Ok(watched) = get_watched_ids(pool).await {
        state.watched_ids = watched;
    }
    if let Ok(prog) = get_all_progress_map(pool).await {
        state.progress_map = prog;
    }
    if let Ok(wl) = get_watch_later_sources(pool).await {
        state.watch_later_sources = wl;
    }
    if let Ok(off) = get_offline_videos(pool).await {
        state.offline_paths = off;
    }
    if let Ok(subs) = crate::db::user::get_subscribed_channel_ids(pool).await {
        state.subscribed_channel_ids = subs;
    }
    if let Ok(dis) = crate::db::user::get_dismissed_video_ids(pool).await {
        state.dismissed_video_ids = dis;
    }
    if let Ok(muted) = crate::db::user::get_muted_channel_keys(pool).await {
        state.muted_channel_keys = muted;
    }

    if let Ok(cw) = get_continue_watching(pool).await {
        if let Some(entry) = state
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::ContinueWatching)
        {
            entry.1 = cw;
        }
    }
    if let Ok(cw_meta) = get_continue_watching_meta_map(pool).await {
        state.continue_watching_meta = cw_meta;
    }

    for (cat, items) in &mut state.categories {
        if *cat == Category::ContinueWatching || *cat == Category::Shorts {
            continue;
        }
        if let Ok(mut cached) = get_feed_videos(pool, cat.feed_key()).await {
            if *cat == Category::Recommended {
                cached.retain(|v| !v.is_shorts());
            }
            *items = cached;
        }
    }

    if let Ok(cached_sug) = get_feed_videos(pool, SHORTS_SUGGESTED).await {
        state.shorts_suggested = cached_sug;
    }
    if let Ok(cached_sub) = get_feed_videos(pool, SHORTS_SUBSCRIBED).await {
        state.shorts_subscribed = cached_sub;
    }
    if let Ok(cached_chips) = load_home_topic_chips(pool).await {
        if !cached_chips.is_empty() {
            let sel = cached_chips.iter().position(|c| c.selected).unwrap_or(0);
            state.home_topic_chips = cached_chips;
            state.active_home_chip = sel;
        }
    }
    state.sync_active_shorts_list();
    state.purge_hidden_videos();
    karaoke_ops::hydrate_karaoke_from_db(state, pool).await;

    if let Ok(local_hist) = get_local_watch_history_videos(pool, 200).await {
        if let Some((_, hist_list)) = state
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::History)
        {
            let mut merged = Vec::new();
            let mut seen = HashSet::new();
            for v in local_hist.into_iter().chain(std::mem::take(hist_list)) {
                let cid = v.clean_id().to_string();
                state.watched_ids.insert(v.id.clone());
                state.watched_ids.insert(cid.clone());
                if seen.insert(cid) {
                    merged.push(v);
                }
            }
            *hist_list = merged;
        }
    } else if let Some((_, hist_list)) = state
        .categories
        .iter()
        .find(|(c, _)| *c == Category::History)
    {
        for v in hist_list {
            state.watched_ids.insert(v.id.clone());
            state.watched_ids.insert(v.clean_id().to_string());
        }
    }

    state.prune_watched_from_recommended();
}

fn trigger_swr_feed_refreshes(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    force: bool,
) {
    spawn_refresh_user_playlists(state, tx, client);
    let session_opt = state.auth_vault.active_account().cloned();
    let cookies = if session_opt.is_some() {
        state.config.cookies_path().ok()
    } else {
        None
    };
    let cfg_cache = state.config.cache.clone();
    let congested = state.config.network_mode.is_congested();
    let show_members_only = state.config.show_members_only_videos;
    let id_gen_arc = state.identity_gen.clone();
    let expected_gen = id_gen_arc.load(std::sync::atomic::Ordering::Acquire);

    let jobs = [
        (Category::Recommended, RECOMMENDED, cfg_cache.recommended_ttl),
        (Category::Subscriptions, SUBSCRIPTIONS, cfg_cache.subscriptions_ttl),
        (Category::History, HISTORY, cfg_cache.history_ttl),
        (Category::WatchLater, WATCH_LATER, cfg_cache.watch_later_ttl),
    ];

    for (cat, key, ttl) in jobs {
        let Some(url) = cat.url() else { continue };
        let empty = state
            .categories
            .iter()
            .find(|(c, _)| *c == cat)
            .map(|(_, v)| v.is_empty())
            .unwrap_or(true);

        state.loading_feeds.insert(key.to_string());
        let p_clone = pool.clone();
        let tx_clone = tx.clone();
        let c_clone = cookies.clone();
        let client_clone = client.clone();
        let session_clone = session_opt.clone();
        let key_s = key.to_string();
        let url_s = url.to_string();
        let gen_ref = id_gen_arc.clone();

        let needs_home_chips = cat == Category::Recommended
            && session_opt.is_some()
            && state.home_topic_chips.is_empty();
        tokio::spawn(async move {
            let force_history = key_s == HISTORY && session_clone.is_some();
            let stale = force
                || empty
                || needs_home_chips
                || force_history
                || is_stale(&p_clone, &key_s, ttl, now_unix()).await.unwrap_or(true);
            if !stale {
                let _ = tx_clone
                    .send(AppMessage::FeedLoaded {
                        feed_key: key_s,
                        items: Vec::new(),
                        continuation: None,
                        is_from_cache: true,
                    })
                    .await;
                return;
            }

            let mut fetched = Vec::new();
            let mut next_continuation: Option<String> = None;
            let mut all_watched_progress: Vec<(String, u8)> = Vec::new();
            let watched_set = if key_s == RECOMMENDED {
                get_watched_ids(&p_clone).await.unwrap_or_default()
            } else {
                HashSet::new()
            };

            if let Some(ref session) = session_clone {
                if let Some(browse_id) = browse_id_for_feed_key(&key_s) {
                    if let Ok(page) =
                        fetch_innertube_shelf(&client_clone, session, browse_id, None).await
                    {
                        all_watched_progress.extend(page.watched_progress);
                        next_continuation = page.continuation;
                        if key_s == RECOMMENDED && !page.topic_chips.is_empty() {
                            if gen_ref.load(std::sync::atomic::Ordering::Acquire) == expected_gen {
                                let _ = save_home_topic_chips(&p_clone, &page.topic_chips).await;
                                let _ = tx_clone
                                    .send(AppMessage::HomeTopicChipsLoaded {
                                        chips: page.topic_chips,
                                    })
                                    .await;
                            }
                        }
                        if key_s == RECOMMENDED {
                            let overlay_watched: HashSet<&str> = all_watched_progress
                                .iter()
                                .filter(|(_, pct)| *pct >= 70)
                                .map(|(id, _)| id.as_str())
                                .collect();
                            fetched = page
                                .videos
                                .into_iter()
                                .filter(|v| {
                                    !v.is_shorts()
                                        && !watched_set.contains(&v.id)
                                        && !watched_set.contains(v.clean_id())
                                        && !overlay_watched.contains(v.id.as_str())
                                        && !overlay_watched.contains(v.clean_id())
                                })
                                .collect();
                        } else {
                            fetched = page.videos;
                        }

                        // Automatically chain up to 2 pages (1 when congested) if visible shelf has fewer than target items
                        let target_min = if key_s == RECOMMENDED { 24 } else { 30 };
                        let chain_pages = if congested && !force { 1 } else { 2 };
                        for _ in 0..chain_pages {
                            let visible_count = if key_s == RECOMMENDED && !show_members_only {
                                fetched.iter().filter(|v| !v.is_members_only).count()
                            } else {
                                fetched.len()
                            };
                            if visible_count >= target_min {
                                break;
                            }
                            let Some(tok) = next_continuation.take() else {
                                break;
                            };
                            if let Ok(page2) = fetch_innertube_shelf(
                                &client_clone,
                                session,
                                browse_id,
                                Some(&tok),
                            )
                            .await
                            {
                                all_watched_progress.extend(page2.watched_progress);
                                let overlay_watched: HashSet<&str> = all_watched_progress
                                    .iter()
                                    .filter(|(_, pct)| *pct >= 70)
                                    .map(|(id, _)| id.as_str())
                                    .collect();
                                let mut seen: HashSet<String> =
                                    fetched.iter().map(|v| v.id.clone()).collect();
                                for v in page2.videos {
                                    if key_s == RECOMMENDED
                                        && (v.is_shorts()
                                            || watched_set.contains(&v.id)
                                            || watched_set.contains(v.clean_id())
                                            || overlay_watched.contains(v.id.as_str())
                                            || overlay_watched.contains(v.clean_id()))
                                    {
                                        continue;
                                    }
                                    if seen.insert(v.id.clone()) {
                                        fetched.push(v);
                                    }
                                }
                                next_continuation = page2.continuation;
                            } else {
                                next_continuation = Some(tok);
                                break;
                            }
                        }
                    }
                }
            } else if key_s == RECOMMENDED {
                // Guest Mode: fetch a clean, unauthenticated public Home/Explore feed (never using user cookies).
                if let Ok(page) = fetch_public_guest_home_feed(&client_clone, None).await {
                    next_continuation = page.continuation;
                    if !page.topic_chips.is_empty()
                        && gen_ref.load(std::sync::atomic::Ordering::Acquire) == expected_gen
                    {
                        let _ = save_home_topic_chips(&p_clone, &page.topic_chips).await;
                        let _ = tx_clone
                            .send(AppMessage::HomeTopicChipsLoaded {
                                chips: page.topic_chips,
                            })
                            .await;
                    }
                    fetched = page
                        .videos
                        .into_iter()
                        .filter(|v| {
                            !v.is_shorts()
                                && !watched_set.contains(&v.id)
                                && !watched_set.contains(v.clean_id())
                        })
                        .collect();
                    if fetched.len() < 24 {
                        if let Some(tok) = next_continuation.take() {
                            if let Ok(page2) =
                                fetch_public_guest_home_feed(&client_clone, Some(&tok)).await
                            {
                                let mut seen: HashSet<String> =
                                    fetched.iter().map(|v| v.id.clone()).collect();
                                for v in page2.videos {
                                    if v.is_shorts()
                                        || watched_set.contains(&v.id)
                                        || watched_set.contains(v.clean_id())
                                    {
                                        continue;
                                    }
                                    if seen.insert(v.id.clone()) {
                                        fetched.push(v);
                                    }
                                }
                                next_continuation = page2.continuation;
                            } else {
                                next_continuation = Some(tok);
                            }
                        }
                    }
                }
            }
            if fetched.is_empty() && next_continuation.is_none() {
                if session_clone.is_some() {
                    let raw = fetch_feed_range(c_clone.as_deref(), &url_s, 1, 28).await;
                    if key_s == RECOMMENDED {
                        fetched = raw
                            .into_iter()
                            .filter(|v| {
                                !v.is_shorts()
                                    && !watched_set.contains(&v.id)
                                    && !watched_set.contains(v.clean_id())
                            })
                            .collect();
                    } else {
                        fetched = raw;
                    }
                } else if key_s == RECOMMENDED {
                    let raw = fetch_feed_range(None, "https://www.youtube.com/feed/trending", 1, 28)
                        .await;
                    fetched = raw
                        .into_iter()
                        .filter(|v| {
                            !v.is_shorts()
                                && !watched_set.contains(&v.id)
                                && !watched_set.contains(v.clean_id())
                        })
                        .collect();
                }
            }

            let ts = now_unix();
            if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            if !fetched.is_empty() || !all_watched_progress.is_empty() {
                let _ = sync_youtube_watched_items(
                    &p_clone,
                    &fetched,
                    &all_watched_progress,
                    key_s == HISTORY,
                    ts,
                )
                .await;
            }

            if key_s == HISTORY {
                if let Ok(local_hist) = get_local_watch_history_videos(&p_clone, 200).await {
                    let mut merged = Vec::new();
                    let mut seen = HashSet::new();
                    for v in local_hist.into_iter().chain(fetched) {
                        if seen.insert(v.clean_id().to_string()) {
                            merged.push(v);
                        }
                    }
                    fetched = merged;
                }
            }

            if !fetched.is_empty() {
                let _ = batch_upsert_feed(&p_clone, &key_s, &fetched, ts).await;
                let _ = mark_synced(&p_clone, &key_s, ts).await;
            }
            let _ = tx_clone
                .send(AppMessage::FeedLoaded {
                    feed_key: key_s,
                    items: fetched,
                    continuation: next_continuation,
                    is_from_cache: false,
                })
                .await;
        });
    }

    // Refresh Shorts (Algorithm Suggested + Subscribed) concurrently
    let sub_channel_ids: Vec<String> = state
        .categories
        .iter()
        .find(|(c, _)| *c == Category::Subscriptions)
        .map(|(_, list)| {
            let mut ch_seen = HashSet::new();
            let mut ch_ids = Vec::new();
            for v in list {
                if let Some(ref cid) = v.channel_id {
                    if cid.starts_with("UC") && ch_seen.insert(cid.clone()) {
                        ch_ids.push(cid.clone());
                        if ch_ids.len() >= 10 {
                            break;
                        }
                    }
                }
            }
            ch_ids
        })
        .unwrap_or_default();

    let sug_empty = state.shorts_suggested.is_empty();
    state.loading_feeds.insert(SHORTS_SUGGESTED.to_string());
    {
        let p_sh = pool.clone();
        let tx_sh = tx.clone();
        let c_sh = client.clone();
        let sess_sh = session_opt.clone();
        let ck_sh = cookies.clone();
        let gen_sh = id_gen_arc.clone();
        tokio::spawn(async move {
            let stale = force
                || sug_empty
                || is_stale(&p_sh, SHORTS_SUGGESTED, cfg_cache.recommended_ttl, now_unix())
                    .await
                    .unwrap_or(true);
            if !stale {
                let _ = tx_sh
                    .send(AppMessage::FeedLoaded {
                        feed_key: SHORTS_SUGGESTED.to_string(),
                        items: Vec::new(),
                        continuation: None,
                        is_from_cache: true,
                    })
                    .await;
                return;
            }
            let mut fetched = Vec::new();
            let mut next_cont = None;
            if let Ok(mut p1) = fetch_suggested_shorts(&c_sh, sess_sh.as_ref(), None).await {
                next_cont = p1.continuation.take();
                fetched.append(&mut p1.videos);
                for _ in 0..2 {
                    if fetched.len() >= 18 {
                        break;
                    }
                    let Some(tok) = next_cont.take() else {
                        break;
                    };
                    if let Ok(p2) = fetch_suggested_shorts(&c_sh, sess_sh.as_ref(), Some(&tok)).await {
                        let mut seen: HashSet<String> = fetched.iter().map(|v| v.id.clone()).collect();
                        for v in p2.videos {
                            if seen.insert(v.id.clone()) {
                                fetched.push(v);
                            }
                        }
                        next_cont = p2.continuation;
                    } else {
                        next_cont = Some(tok);
                        break;
                    }
                }
            }
            if fetched.is_empty() {
                let fallback = search_youtube(ck_sh.as_deref(), "#shorts", 20).await;
                fetched = filter_short_items(fallback);
            }
            let ts = now_unix();
            if gen_sh.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            if !fetched.is_empty() {
                let _ = batch_upsert_feed(&p_sh, SHORTS_SUGGESTED, &fetched, ts).await;
                let _ = mark_synced(&p_sh, SHORTS_SUGGESTED, ts).await;
            }
            let _ = tx_sh
                .send(AppMessage::FeedLoaded {
                    feed_key: SHORTS_SUGGESTED.to_string(),
                    items: fetched,
                    continuation: next_cont,
                    is_from_cache: false,
                })
                .await;
        });
    }

    if session_opt.is_none() {
        return;
    }

    let sub_shorts_empty = state.shorts_subscribed.is_empty();
    state.loading_feeds.insert(SHORTS_SUBSCRIBED.to_string());
    {
        let p_sub = pool.clone();
        let tx_sub = tx.clone();
        let c_sub = client.clone();
        let sess_sub = session_opt.clone();
        let sub_ttl = cfg_cache.subscriptions_ttl;
        let max_sub_ch = if congested && !force { 3 } else { 8 };
        let gen_sub = id_gen_arc.clone();
        tokio::spawn(async move {
            let stale = force
                || sub_shorts_empty
                || is_stale(&p_sub, SHORTS_SUBSCRIBED, sub_ttl, now_unix())
                    .await
                    .unwrap_or(true);
            if !stale {
                let _ = tx_sub
                    .send(AppMessage::FeedLoaded {
                        feed_key: SHORTS_SUBSCRIBED.to_string(),
                        items: Vec::new(),
                        continuation: None,
                        is_from_cache: true,
                    })
                    .await;
                return;
            }
            let fetched = fetch_subscribed_shorts_merged(
                &p_sub,
                &c_sub,
                sess_sub.as_ref(),
                sub_channel_ids,
                max_sub_ch,
            )
            .await;
            let ts = now_unix();
            if gen_sub.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            if !fetched.is_empty() {
                let _ = batch_upsert_feed(&p_sub, SHORTS_SUBSCRIBED, &fetched, ts).await;
                let _ = mark_synced(&p_sub, SHORTS_SUBSCRIBED, ts).await;
            }
            let _ = tx_sub
                .send(AppMessage::FeedLoaded {
                    feed_key: SHORTS_SUBSCRIBED.to_string(),
                    items: fetched,
                    continuation: None,
                    is_from_cache: false,
                })
                .await;
        });
    }
}

fn filter_short_items(items: Vec<VideoItem>) -> Vec<VideoItem> {
    items
        .into_iter()
        .filter_map(|mut v| {
            if !v.is_shorts() {
                return None;
            }
            if v.duration_string.is_none() {
                v.duration_string = Some("SHORT".to_string());
            }
            Some(v)
        })
        .collect()
}

async fn fetch_subscribed_shorts_merged(
    pool: &SqlitePool,
    client: &reqwest::Client,
    session: Option<&crate::services::auth::GoogleAccountSession>,
    seed_channel_ids: Vec<String>,
    max_channels: usize,
) -> Vec<VideoItem> {
    let mut sub_items = get_feed_videos(pool, SUBSCRIPTIONS)
        .await
        .unwrap_or_default();
    if sub_items.is_empty() {
        if let Some(sess) = session {
            if let Ok(page) = fetch_innertube_shelf(client, sess, "FEsubscriptions", None).await {
                sub_items = page.videos;
            }
        }
    }

    let mut ch_seen = HashSet::new();
    let mut ch_ids = Vec::new();
    for cid in seed_channel_ids {
        if cid.starts_with("UC") && ch_seen.insert(cid.clone()) {
            ch_ids.push(cid);
        }
    }
    for v in &sub_items {
        if let Some(ref cid) = v.channel_id {
            if cid.starts_with("UC") && ch_seen.insert(cid.clone()) {
                ch_ids.push(cid.clone());
                if ch_ids.len() >= max_channels {
                    break;
                }
            }
        }
    }
    ch_ids.truncate(max_channels);

    let mut seen_vids = HashSet::new();
    let mut out = Vec::new();

    for mut v in sub_items {
        if v.is_shorts() && seen_vids.insert(v.clean_id().to_string()) {
            if v.duration_string.is_none() {
                v.duration_string = Some("SHORT".to_string());
            }
            out.push(v);
        }
    }

    let mut handles = Vec::with_capacity(ch_ids.len());
    for cid in ch_ids {
        let c = client.clone();
        let s = session.cloned();
        handles.push(tokio::spawn(async move {
            fetch_channel_shorts(&c, s.as_ref(), &cid)
                .await
                .unwrap_or_default()
        }));
    }

    let mut per_channel: Vec<Vec<VideoItem>> = Vec::new();
    for h in handles {
        if let Ok(vids) = h.await {
            if !vids.is_empty() {
                per_channel.push(vids);
            }
        }
    }

    let max_depth = per_channel.iter().map(|v| v.len()).max().unwrap_or(0).min(8);
    for round in 0..max_depth {
        for ch_vids in &per_channel {
            if let Some(v) = ch_vids.get(round) {
                if seen_vids.insert(v.clean_id().to_string()) {
                    out.push(v.clone());
                }
            }
        }
    }

    out
}

fn spawn_card_metadata_enrichment(
    items: &[VideoItem],
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    session: Option<crate::services::auth::GoogleAccountSession>,
    congested: bool,
) {
    let max_items = if congested { 6 } else { 18 };
    let conc = if congested { 2 } else { 6 };
    let missing_ids: Vec<String> = items
        .iter()
        .filter(|v| {
            !v.is_members_only
                && (v.view_count.is_none()
                    || (v.timestamp.is_none() && v.published_text.is_none())
                    || v.display_uploader() == "Unknown")
        })
        .take(max_items)
        .map(|v| v.id.clone())
        .collect();

    if missing_ids.is_empty() {
        return;
    }

    let _ = session; // Never send user cookies on background `/next` metadata lookups (avoids polluting recommendation telemetry).
    let p_e = pool.clone();
    let tx_e = tx.clone();
    let c_e = client.clone();
    tokio::spawn(async move {
        let sem = Arc::new(Semaphore::new(conc));
        let mut handles = Vec::with_capacity(missing_ids.len());
        for vid in missing_ids {
            let permit = sem.clone().acquire_owned().await;
            let c_i = c_e.clone();
            handles.push(tokio::spawn(async move {
                let _p = permit;
                fetch_video_card_enrichment(&c_i, None, &vid)
                    .await
                    .map(|(up, vw, pt, ts)| (vid, up, vw, pt, ts))
            }));
        }

        let mut updates = Vec::new();
        for h in handles {
            if let Ok(Some(upd)) = h.await {
                updates.push(upd);
            }
        }
        if !updates.is_empty() {
            let _ = enrich_video_stats(&p_e, &updates).await;
            let _ = tx_e
                .send(AppMessage::VideosMetadataEnriched { updates })
                .await;
        }
    });
}

struct LoadingThumbGuard {
    video_id: String,
    tx: mpsc::Sender<AppMessage>,
    completed: bool,
}

impl Drop for LoadingThumbGuard {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.tx.try_send(AppMessage::ThumbnailFailed {
                video_id: self.video_id.clone(),
            });
        }
    }
}

fn spawn_thumb_loader(
    video_id: String,
    url: String,
    pool: SqlitePool,
    client: reqwest::Client,
    sem: Arc<Semaphore>,
    tx: mpsc::Sender<AppMessage>,
    prefer_compact: bool,
) {
    tokio::spawn(async move {
        let mut guard = LoadingThumbGuard {
            video_id: video_id.clone(),
            tx: tx.clone(),
            completed: false,
        };
        let Ok(_permit) = sem.acquire().await else {
            return;
        };

        // 1. Instant SQLite thumb_blobs/videos cache check before network
        if let Ok(Some(bytes)) = get_thumb_blob(&pool, &video_id).await {
            let dec = tokio::task::spawn_blocking(move || {
                image::load_from_memory(&bytes)
                    .ok()
                    .filter(|img| !is_yt_grey_placeholder(img))
                    .map(prepare_16_9_thumbnail)
            })
            .await
            .ok()
            .flatten();
            if let Some(img) = dec {
                guard.completed = true;
                let _ = tx
                    .send(AppMessage::ThumbnailReady {
                        video_id,
                        image: img,
                        raw_bytes: None,
                    })
                    .await;
                return;
            }
        }

        // 2. Normalized multi-tier fallback ladder (skips 404 & 120x90 grey placeholders)
        let candidates = build_thumb_candidate_urls(&video_id, &url, prefer_compact);
        for cand in candidates {
            if let Ok(resp) = client
                .get(&cand)
                .header("Referer", "https://www.youtube.com/")
                .header("Accept", "image/jpeg,image/webp,*/*")
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        let raw_vec = bytes.to_vec();
                        let dec = tokio::task::spawn_blocking(move || {
                            image::load_from_memory(&raw_vec)
                                .ok()
                                .filter(|img| !is_yt_grey_placeholder(img))
                                .map(|img| (prepare_16_9_thumbnail(img), raw_vec))
                        })
                        .await
                        .ok()
                        .flatten();

                        if let Some((img, raw)) = dec {
                            let _ = store_thumb_blob(&pool, &video_id, &raw).await;
                            guard.completed = true;
                            let _ = tx
                                .send(AppMessage::ThumbnailReady {
                                    video_id,
                                    image: img,
                                    raw_bytes: Some(raw),
                                })
                                .await;
                            return;
                        }
                    }
                }
            }
        }

        guard.completed = true;
        let _ = tx.send(AppMessage::ThumbnailFailed { video_id }).await;
    });
}

fn spawn_local_search(
    pool: &SqlitePool,
    query: String,
    generation: u64,
    tx: &mpsc::Sender<AppMessage>,
) -> tokio::task::JoinHandle<()> {
    let pool_clone = pool.clone();
    let tx_clone = tx.clone();
    tokio::spawn(async move {
        let items = search_cached_videos(&pool_clone, &query)
            .await
            .unwrap_or_default();
        let _ = tx_clone
            .send(AppMessage::LocalSearchResults { generation, items })
            .await;
    })
}

fn spawn_remote_search(
    client: &reqwest::Client,
    session: Option<crate::services::auth::GoogleAccountSession>,
    cfg: &Config,
    query: String,
    params: Option<String>,
    generation: u64,
    tx: &mpsc::Sender<AppMessage>,
) -> tokio::task::JoinHandle<()> {
    let cookies = cfg.cookies_path().ok();
    let tx_clone = tx.clone();
    let client_clone = client.clone();
    tokio::spawn(async move {
        let started = Instant::now();
        let parsed = parse_search_query(&query);
        let api_q = if parsed.api_query.trim().is_empty() {
            query.trim().to_string()
        } else {
            parsed.api_query
        };
        let mut continuation = None;
        let mut shorts = Vec::new();
        let mut channels: Vec<SearchChannelCard> = Vec::new();
        let mut did_you_mean = None;
        let mut estimated_results = None;

        let items = match search_innertube(
            &client_clone,
            session.as_ref(),
            &api_q,
            params.as_deref(),
            None,
        )
        .await
        {
            Ok(page)
                if !page.videos.is_empty()
                    || !page.shorts.is_empty()
                    || !page.channels.is_empty() =>
            {
                continuation = page.continuation;
                shorts = page.shorts;
                channels = page.channels;
                did_you_mean = page.did_you_mean;
                estimated_results = page.estimated_results;
                page.videos
            }
            _ => {
                let mut fb = search_youtube(cookies.as_deref(), &api_q, 18).await;
                for (i, v) in fb.iter_mut().enumerate() {
                    v.yt_rank = Some(i);
                }
                fb
            }
        };
        let latency_ms = started.elapsed().as_millis() as u64;
        let _ = tx_clone
            .send(AppMessage::SearchResults {
                generation,
                query,
                items,
                shorts,
                channels,
                did_you_mean,
                estimated_results,
                latency_ms,
                continuation,
            })
            .await;
    })
}

fn spawn_more_search_results(
    client: &reqwest::Client,
    session: Option<crate::services::auth::GoogleAccountSession>,
    query: String,
    params: Option<String>,
    continuation: String,
    generation: u64,
    tx: &mpsc::Sender<AppMessage>,
) {
    let tx_clone = tx.clone();
    let client_clone = client.clone();
    tokio::spawn(async move {
        let parsed = parse_search_query(&query);
        let api_q = if parsed.api_query.trim().is_empty() {
            query
        } else {
            parsed.api_query
        };
        let page = search_innertube(
            &client_clone,
            session.as_ref(),
            &api_q,
            params.as_deref(),
            Some(&continuation),
        )
        .await
        .unwrap_or_default();
        let _ = tx_clone
            .send(AppMessage::MoreSearchResults {
                generation,
                items: page.videos,
                shorts: page.shorts,
                continuation: page.continuation,
            })
            .await;
    });
}

fn spawn_search_suggestions(
    client: &reqwest::Client,
    query: String,
    generation: u64,
    tx: &mpsc::Sender<AppMessage>,
) -> tokio::task::JoinHandle<()> {
    let tx_clone = tx.clone();
    let client_clone = client.clone();
    tokio::spawn(async move {
        let suggestions = fetch_search_suggestions(&client_clone, &query).await;
        let _ = tx_clone
            .send(AppMessage::SearchSuggestionsReady {
                generation,
                suggestions,
            })
            .await;
    })
}

fn open_channel_for_video(
    v: &VideoItem,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let ch_name = v.display_uploader().to_string();
    let ch_id = v.channel_id.clone();
    state.channel_title = ch_name.clone();
    state.channel_id = ch_id.clone();
    state.channel_videos.clear();
    state.channel_cursor = 0;
    state.is_loading_channel = true;
    if state.screen != Screen::Channel {
        state.channel_return_screen = state.screen;
    }
    state.overlay = ActiveOverlay::None;
    state.screen = Screen::Channel;

    let target = ch_id.unwrap_or_else(|| format!("@{}", ch_name.replace(' ', "")));
    let cookies = state.config.cookies_path().ok();
    let tx_ch = tx.clone();
    let c_ch = client.clone();
    tokio::spawn(async move {
        let mut vids = if target.starts_with("UC") {
            fetch_channel_rss(&c_ch, &target).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        if vids.is_empty() {
            vids = fetch_channel_videos(cookies.as_deref(), &target, 20).await;
        }
        let _ = tx_ch
            .send(AppMessage::ChannelVideosLoaded {
                channel_key: target,
                items: vids,
            })
            .await;
    });
}

fn extract_youtube_video_id(input: &str) -> Option<String> {
    extract_yt_url_id(input)
}

async fn handle_app_message(
    msg: AppMessage,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(msg) = karaoke_ops::handle_karaoke_message(msg, state) else {
        return;
    };
    match msg {
        AppMessage::FeedLoaded {
            feed_key,
            items,
            continuation,
            is_from_cache,
        } => {
            state.loading_feeds.remove(&feed_key);
            if !is_from_cache {
                state.exhausted_feeds.remove(&feed_key);
                if let Some(tok) = continuation {
                    state.feed_continuations.insert(feed_key.clone(), tok);
                } else {
                    state.feed_continuations.remove(&feed_key);
                }
                if let Ok(watched) = get_watched_ids(pool).await {
                    state.watched_ids.extend(watched);
                }
                if let Ok(prog) = get_all_progress_map(pool).await {
                    for (k, v) in prog {
                        state.progress_map.entry(k).or_insert(v);
                    }
                }
            }
            let items: Vec<VideoItem> = items
                .into_iter()
                .filter(|v| !state.is_video_hidden_by_user(v))
                .collect();
            if !is_from_cache && feed_key == HISTORY {
                for v in &items {
                    state.watched_ids.insert(v.id.clone());
                    state.watched_ids.insert(v.clean_id().to_string());
                }
                let local_hist = get_local_watch_history_videos(pool, 200)
                    .await
                    .unwrap_or_default();
                let mut merged = Vec::new();
                let mut seen = HashSet::new();
                for v in local_hist.into_iter().chain(items) {
                    let cid = v.clean_id().to_string();
                    state.watched_ids.insert(v.id.clone());
                    state.watched_ids.insert(cid.clone());
                    if seen.insert(cid) {
                        merged.push(v);
                    }
                }
                if !merged.is_empty() {
                    if let Some((_, list)) = state
                        .categories
                        .iter_mut()
                        .find(|(c, _)| *c == Category::History)
                    {
                        *list = merged;
                    }
                }
            } else if !is_from_cache && (feed_key == SHORTS_SUGGESTED || feed_key == SHORTS_SUBSCRIBED) {
                let enrich_slice = items.clone();
                if feed_key == SHORTS_SUGGESTED {
                    state.shorts_suggested = items;
                } else {
                    state.shorts_subscribed = items;
                }
                state.sync_active_shorts_list();
                spawn_card_metadata_enrichment(
                    &enrich_slice,
                    pool,
                    tx,
                    client,
                    state.auth_vault.active_account().cloned(),
                    state.config.network_mode.is_congested(),
                );
            } else if !is_from_cache && !items.is_empty() {
                let filtered_items: Vec<VideoItem> = if feed_key == RECOMMENDED {
                    items
                        .into_iter()
                        .filter(|v| !v.is_shorts() && !state.is_video_watched(&v.id))
                        .collect()
                } else {
                    items
                };
                spawn_card_metadata_enrichment(
                    &filtered_items,
                    pool,
                    tx,
                    client,
                    state.auth_vault.active_account().cloned(),
                    state.config.network_mode.is_congested(),
                );
                let skip_wl_overwrite =
                    feed_key == WATCH_LATER && state.active_playlist_idx != 0;
                if !skip_wl_overwrite {
                    if let Some((_, list)) = state
                        .categories
                        .iter_mut()
                        .find(|(c, _)| c.feed_key() == feed_key)
                    {
                        *list = filtered_items;
                    }
                }
            }
            if !is_from_cache {
                state.prune_watched_from_recommended();
            }
        }
        AppMessage::FetchProgress {
            feed_key,
            current,
            total,
        } => {
            if state.active_feed_key_for(state.categories[state.active_category].0) == feed_key {
                state.pagination_progress = Some((current, total));
            }
        }
        AppMessage::VideosMetadataEnriched { updates } => {
            let apply_updates = |list: &mut Vec<VideoItem>| {
                for (vid, up, vw, pt, ts) in &updates {
                    let clean = vid.trim_start_matches("RD");
                    if let Some(item) = list
                        .iter_mut()
                        .find(|v| v.id == *vid || v.clean_id() == clean)
                    {
                        if let Some(u) = up {
                            if item.display_uploader() == "Unknown" {
                                item.uploader = Some(u.clone());
                                item.channel = Some(u.clone());
                            }
                        }
                        if item.view_count.is_none() {
                            item.view_count = *vw;
                        }
                        if item.published_text.is_none() {
                            item.published_text = pt.clone();
                        }
                        if item.timestamp.is_none() {
                            item.timestamp = *ts;
                        }
                    }
                }
            };
            for (_, list) in &mut state.categories {
                apply_updates(list);
            }
            apply_updates(&mut state.shorts_suggested);
            apply_updates(&mut state.shorts_subscribed);
        }
        AppMessage::MoreFeedLoaded {
            feed_key,
            items,
            continuation,
        } => {
            state.is_fetching_more = false;
            state.pagination_progress = None;
            if let Some(tok) = continuation {
                state.feed_continuations.insert(feed_key.clone(), tok);
                state.exhausted_feeds.remove(&feed_key);
            } else {
                state.feed_continuations.remove(&feed_key);
            }
            if let Ok(watched) = get_watched_ids(pool).await {
                state.watched_ids.extend(watched);
            }
            if let Ok(prog) = get_all_progress_map(pool).await {
                for (k, v) in prog {
                    state.progress_map.entry(k).or_insert(v);
                }
            }

            let target_cat = if feed_key == SHORTS_SUGGESTED || feed_key == SHORTS_SUBSCRIBED {
                Some(Category::Shorts)
            } else {
                state
                    .categories
                    .iter()
                    .find(|(c, _)| c.feed_key() == feed_key)
                    .map(|(c, _)| *c)
            };
            let mut added_items: Vec<VideoItem> = Vec::new();
            if feed_key == SHORTS_SUGGESTED || feed_key == SHORTS_SUBSCRIBED {
                let target_buf = if feed_key == SHORTS_SUGGESTED {
                    &mut state.shorts_suggested
                } else {
                    &mut state.shorts_subscribed
                };
                let mut seen: HashSet<String> = target_buf.iter().map(|v| v.id.clone()).collect();
                for v in &items {
                    if seen.insert(v.id.clone()) {
                        target_buf.push(v.clone());
                        added_items.push(v.clone());
                    }
                }
                if !items.is_empty() {
                    let _ = batch_upsert_feed(pool, &feed_key, target_buf, now_unix()).await;
                }
                state.sync_active_shorts_list();
            } else if let Some((_, list)) = state
                .categories
                .iter_mut()
                .find(|(c, _)| c.feed_key() == feed_key)
            {
                let mut seen: HashSet<String> = list.iter().map(|v| v.id.clone()).collect();
                for v in &items {
                    if feed_key == RECOMMENDED
                        && (v.is_shorts()
                            || state.watched_ids.contains(&v.id)
                            || state.watched_ids.contains(v.clean_id()))
                    {
                        continue;
                    }
                    if seen.insert(v.id.clone()) {
                        list.push(v.clone());
                        added_items.push(v.clone());
                    }
                }
                if !items.is_empty() {
                    let _ = batch_upsert_feed(pool, &feed_key, list, now_unix()).await;
                }
            }
            if !added_items.is_empty() {
                spawn_card_metadata_enrichment(
                    &added_items,
                    pool,
                    tx,
                    client,
                    state.auth_vault.active_account().cloned(),
                    state.config.network_mode.is_congested(),
                );
                state.show_toast(format!("Loaded +{} videos", added_items.len()));
            } else if state.feed_continuations.contains_key(&feed_key) {
                if let Some(cat) = target_cat {
                    maybe_trigger_infinite_scroll_for(cat, state, pool, tx, client, true);
                }
            } else {
                state.exhausted_feeds.insert(feed_key);
            }
        }
        AppMessage::HomeTopicChipsLoaded { chips } => {
            if !chips.is_empty() {
                let selected_idx = chips.iter().position(|c| c.selected).unwrap_or(0);
                state.home_topic_chips = chips;
                state.active_home_chip = selected_idx;
            }
        }
        AppMessage::HomeTopicFeedLoaded {
            generation,
            chip_idx,
            items,
            continuation,
        } => {
            if generation == state.home_chip_generation {
                state.loading_feeds.remove(RECOMMENDED);
                state.active_home_chip = chip_idx;
                if let Some(tok) = continuation {
                    state.feed_continuations.insert(RECOMMENDED.to_string(), tok);
                    state.exhausted_feeds.remove(RECOMMENDED);
                } else {
                    state.feed_continuations.remove(RECOMMENDED);
                }
                let filtered: Vec<VideoItem> = items
                    .into_iter()
                    .filter(|v| !v.is_shorts() && !state.is_video_watched(&v.id))
                    .collect();
                if !filtered.is_empty() {
                    spawn_card_metadata_enrichment(
                        &filtered,
                        pool,
                        tx,
                        client,
                        state.auth_vault.active_account().cloned(),
                        state.config.network_mode.is_congested(),
                    );
                    if let Some(rec_idx) = state
                        .categories
                        .iter()
                        .position(|(c, _)| *c == Category::Recommended)
                    {
                        state.categories[rec_idx].1 = filtered;
                        state.category_cursors[rec_idx] = 0;
                        state.grid_scroll_rows[rec_idx] = 0;
                    }
                    state.purge_hidden_videos();
                    state.kitty_flush_needed = true;
                }
            }
        }
        AppMessage::SearchResults {
            generation,
            query: _,
            items,
            shorts,
            channels,
            did_you_mean,
            estimated_results,
            latency_ms,
            continuation,
        } => {
            if generation == state.search_generation {
                state.is_searching_remote = false;
                state.search_results = items;
                state.search_shorts = shorts;
                state.search_channels = channels;
                state.search_did_you_mean = did_you_mean;
                state.search_estimated_results = estimated_results;
                state.search_latency_ms = Some(latency_ms);
                state.search_continuation = continuation;
                state.search_cursor = 0;
                state.kitty_flush_needed = true;
            }
        }
        AppMessage::LocalSearchResults { generation, items } => {
            if generation == state.search_generation {
                state.search_local_results = items;
                let total = state.combined_search_items().len();
                if total == 0 {
                    state.search_cursor = 0;
                } else if state.search_cursor >= total {
                    state.search_cursor = total - 1;
                }
            }
        }
        AppMessage::MoreSearchResults {
            generation,
            items,
            shorts,
            continuation,
        } => {
            if generation == state.search_generation {
                state.is_searching_remote = false;
                state.search_continuation = continuation;
                let mut seen: std::collections::HashSet<String> = state
                    .search_results
                    .iter()
                    .map(|v| v.clean_id().to_string())
                    .collect();
                for mut item in items {
                    if seen.insert(item.clean_id().to_string()) {
                        item.yt_rank = Some(state.search_results.len());
                        state.search_results.push(item);
                    }
                }
                let mut seen_shorts: std::collections::HashSet<String> = state
                    .search_shorts
                    .iter()
                    .map(|v| v.clean_id().to_string())
                    .collect();
                for s in shorts {
                    if seen_shorts.insert(s.clean_id().to_string()) {
                        state.search_shorts.push(s);
                    }
                }
            }
        }
        AppMessage::SearchSuggestionsReady {
            generation,
            suggestions,
        } => {
            if generation == state.search_generation {
                state.search_suggestions = suggestions;
            }
        }
        AppMessage::ChannelVideosLoaded { channel_key: _, items } => {
            state.is_loading_channel = false;
            state.channel_videos = items;
            state.channel_cursor = 0;
        }
        AppMessage::VideoDetailsLoaded {
            video_id,
            mut item,
            subtitles,
            ladder,
        } => {
            if let Some(lad) = ladder {
                state.cache_stream_ladder(&video_id, lad);
            }
            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                if let Some(ref existing) = state.detail_video {
                    if item.description.as_deref().map(str::is_empty).unwrap_or(true) {
                        item.description = existing.description.clone();
                    }
                    if item.chapters.as_ref().map(|c| c.is_empty()).unwrap_or(true) {
                        item.chapters = existing.chapters.clone();
                    }
                    if item.tags.as_ref().map(|t| t.is_empty()).unwrap_or(true) {
                        item.tags = existing.tags.clone();
                    }
                }
                state.detail_metadata_loading = false;
                let now_is_live = item.is_live_stream();
                state.detail_video = Some(item.clone());
                state.detail_subtitles = subtitles;
                state.detail_selected_sub_idx =
                    crate::api::subtitles::select_preferred_subtitle_index(
                        &state.detail_subtitles,
                        &state.config.default_sub_lang,
                    );
                if now_is_live
                    && !(state.live_chat.active && state.live_chat.is_for_video(&video_id))
                    && !(state.live_chat.fallback_to_comments
                        && state.live_chat.is_for_video(&video_id))
                {
                    start_live_chat_for_video(&video_id, state.live_chat.mode, state, tx, client);
                } else if !now_is_live
                    && state.live_chat.active
                    && state.live_chat.is_for_video(&video_id)
                {
                    if let Some(handle) = state.live_chat.poller_abort.take() {
                        handle.abort();
                    }
                    state.live_chat.active = false;
                    state.live_chat.loading = false;
                    state.live_chat.reconnecting = false;
                    state.live_chat.ended = true;
                    state.live_chat.fallback_to_comments = true;
                    if state.detail_comments.is_empty() {
                        state.detail_comments_loading = true;
                        spawn_overlay_comments_fetch(video_id.clone(), state, pool, tx, client);
                    }
                }
            }
            let _ = upsert_video(pool, &item, now_unix()).await;
            let _ = backfill_session_video_metadata(
                pool,
                &video_id,
                item.channel_id.as_deref(),
                item.display_uploader(),
                item.duration.unwrap_or(0) as f64,
            )
            .await;
        }
        AppMessage::VideoSynopsisLoaded { video_id, details } => {
            let matches_detail = state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false);
            if matches_detail {
                state.detail_metadata_loading = false;
            }
            if let Some(d) = details {
                let updated_item = if matches_detail {
                    if let Some(ref mut v) = state.detail_video {
                        if v.description.as_deref().map(str::is_empty).unwrap_or(true)
                            && d.description.is_some()
                        {
                            v.description = d.description.clone();
                        }
                        if v.chapters.as_ref().map(|c| c.is_empty()).unwrap_or(true)
                            && !d.chapters.is_empty()
                        {
                            v.chapters = Some(d.chapters.clone());
                        }
                        if v.tags.as_ref().map(|t| t.is_empty()).unwrap_or(true)
                            && !d.tags.is_empty()
                        {
                            v.tags = Some(d.tags.clone());
                        }
                        if v.channel_id.is_none() && d.channel_id.is_some() {
                            v.channel_id = d.channel_id.clone();
                        }
                        if d.uploader.is_some()
                            && v.uploader
                                .as_deref()
                                .map(|s| s.is_empty() || s == "Unknown")
                                .unwrap_or(true)
                        {
                            v.uploader = d.uploader.clone();
                        }
                        if v.view_count.is_none() && d.view_count.is_some() {
                            v.view_count = d.view_count;
                        }
                        if v.published_text.is_none() && d.published_text.is_some() {
                            v.published_text = d.published_text.clone();
                        }
                        if v.timestamp.is_none() && d.timestamp.is_some() {
                            v.timestamp = d.timestamp;
                        }
                        Some(v.clone())
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(item) = updated_item {
                    let _ = upsert_video(pool, &item, now_unix()).await;
                }
            }
        }
        AppMessage::VideoDetailsFailed { video_id } => {
            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                state.detail_metadata_loading = false;
                let has_synopsis = state
                    .detail_video
                    .as_ref()
                    .and_then(|v| v.description.as_deref())
                    .is_some_and(|d| !d.is_empty());
                let clean = video_id.trim_start_matches("RD");
                let has_ladder = state.stream_ladder_cache.contains_key(&video_id)
                    || state.stream_ladder_cache.contains_key(clean);
                if !has_synopsis && !has_ladder {
                    state.show_toast(
                        "Stream details failed — press [r] to retry or run 'phaenna doctor'",
                    );
                }
            }
        }
        AppMessage::StreamLadderResolved { video_id, ladder } => {
            let subs = ladder.subtitles.clone();
            state.cache_stream_ladder(&video_id, ladder);
            app::prefetch::finish_prefetch_flight(state, &video_id);
            if state.has_live_ipc()
                && !state.live_playback.is_local_file
                && !subs.is_empty()
                && state.active_playback_video_id.as_deref() == Some(video_id.as_str())
            {
                let added = attach_subtitles_to_mpv(state, &subs, None, tx, client);
                if added > 0 {
                    state.log_studio_event("SUBS", format!("Attached {added} subtitle track(s)"));
                }
            }
            if state.live_playback.pending_reduce_resolution
                && state.has_live_ipc()
                && state.active_playback_video_id.as_deref() == Some(video_id.as_str())
            {
                state.live_playback.pending_reduce_resolution = false;
                trigger_manual_reduce_resolution(state, tx);
            }
            if state.has_live_ipc()
                && state.active_playback_video_id.as_deref() == Some(video_id.as_str())
            {
                sync_quality_menu_to_player(state);
                spawn_storyboard_task_if_available(state, tx, client);
                if let Some((h, fps)) = state.live_playback.pending_quality_switch.take() {
                    trigger_manual_select_quality(state, h, fps, tx);
                }
            }
        }
        AppMessage::StreamLadderPrefetchDone { video_id } => {
            app::prefetch::finish_prefetch_flight(state, &video_id);
        }
        AppMessage::LiveSubtitlesLoaded {
            video_id,
            subtitles,
            is_reload,
        } => {
            let clean = video_id.trim_start_matches("RD").to_string();
            if !subtitles.is_empty() {
                if let Some(lad) = state.stream_ladder_cache.get_mut(&video_id) {
                    lad.subtitles = subtitles.clone();
                }
                if let Some(lad) = state.stream_ladder_cache.get_mut(&clean) {
                    lad.subtitles = subtitles.clone();
                }
                if state
                    .detail_video
                    .as_ref()
                    .is_some_and(|v| v.id == video_id)
                {
                    state.detail_subtitles = subtitles.clone();
                    state.detail_selected_sub_idx =
                        crate::api::subtitles::select_preferred_subtitle_index(
                            &state.detail_subtitles,
                            &state.config.default_sub_lang,
                        );
                }
            }
            if state.has_live_ipc()
                && state.active_playback_video_id.as_deref() == Some(video_id.as_str())
            {
                if is_reload {
                    state.live_playback.loaded_sub_keys.clear();
                }
                let added = attach_subtitles_to_mpv(state, &subtitles, None, tx, client);
                if is_reload {
                    if !subtitles.is_empty() && state.config.subtitles_enabled {
                        let target = state.config.default_sub_lang.clone();
                        spawn_on_demand_subtitle_load(
                            video_id.clone(),
                            subtitles.clone(),
                            target,
                            state,
                            tx,
                            client,
                        );
                    } else if added > 0 {
                        state.log_studio_event(
                            "SUBS",
                            format!("Reloaded & attached {added} subtitle track(s)"),
                        );
                        state.show_toast(format!("Loaded {added} subtitle track(s)"));
                    } else {
                        state.show_toast("No subtitle tracks found for this video");
                    }
                } else if added > 0 {
                    state.log_studio_event("SUBS", format!("Attached {added} subtitle track(s)"));
                }
            }
        }
        AppMessage::LiveSubtitleFileReady { video_id, file } => {
            if state.active_playback_video_id.as_deref() == Some(video_id.as_str()) {
                state.live_playback.sub_loading_lang = None;
                if state.has_live_ipc() {
                    let key = format!("file::{}", file.lang.to_ascii_lowercase());
                    state.live_playback.loaded_sub_keys.insert(key);
                    state.live_playback.sub_visible = true;
                    state.send_player_cmd(PlayerCommand::AddSubtitleTrack {
                        url: file.path,
                        title: file.title.clone(),
                        lang: file.lang.clone(),
                        select: true,
                    });
                    state.send_player_cmd(PlayerCommand::SetSubVisible(true));
                    if file.was_translated {
                        state.log_studio_event(
                            "SUBS",
                            format!("Auto-translated & loaded {}", file.title),
                        );
                        state.show_toast(format!("Subtitles ready: {}", file.title));
                    } else {
                        state.log_studio_event("SUBS", format!("Loaded {}", file.title));
                        state.show_toast(format!("Subtitles: {}", file.title));
                    }
                }
            }
        }
        AppMessage::LiveSubtitleLoadFailed {
            video_id,
            lang_label,
            error,
        } => {
            if state.active_playback_video_id.as_deref() == Some(video_id.as_str()) {
                state.live_playback.sub_loading_lang = None;
                state.log_studio_event("SUBS", format!("Failed loading {lang_label}: {error}"));
                state.show_toast(format!("Could not load {lang_label} subtitles: {error}"));
            }
        }
        AppMessage::SponsorSegmentsLoaded { video_id, segments } => {
            let rows = to_db_rows(&video_id, &segments);
            let _ = save_sponsorblock_segments(pool, &video_id, &rows, now_unix()).await;
            let count = segments.len();
            let matches_detail = state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false);
            let matches_live =
                state.active_playback_video_id.as_deref() == Some(video_id.as_str());
            if matches_detail || matches_live {
                state.detail_sponsor_segments = segments;
            }
            if matches_live {
                sync_live_sponsorblock_segments(state);
                let hl = crate::api::sponsorblock::find_highlight_timestamp(
                    &state.detail_sponsor_segments,
                );
                state.send_player_cmd(PlayerCommand::SetHighlightTimestamp(hl));
            }
            if matches_detail || matches_live {
                state.log_studio_event("SPONSOR", format!("SponsorBlock loaded {count} segments"));
            }
        }
        AppMessage::DislikesLoaded { video_id, info } => {
            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                state.detail_dislikes = Some(info);
            }
        }
        AppMessage::VideoVoteLoaded { video_id, vote } => {
            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                state.detail_video_vote = vote;
            }
        }
        AppMessage::CommentsLoaded {
            video_id,
            comments,
            create_params,
        } => {
            let incoming_comments = comments.clone();
            let is_playing_vid = state
                .active_playback_video_id
                .as_deref()
                .is_some_and(|v| v.trim_start_matches("RD") == video_id.trim_start_matches("RD"))
                && state.music.active_audio_session_id != Some(state.active_session_id);

            let live_chat_owns_overlay =
                state.live_chat.active && state.live_chat.is_for_video(&video_id);
            if is_playing_vid && !live_chat_owns_overlay {
                state.overlay_comments_video_id = Some(video_id.clone());
                if create_params.is_some() {
                    state.overlay_comment_params = create_params.clone();
                }
                let mut merged_ov: Vec<VideoComment> = state
                    .overlay_comments
                    .iter()
                    .filter(|c| c.is_self && c.parent_id.is_none())
                    .cloned()
                    .collect();
                for c in &incoming_comments {
                    if c.parent_id.is_none() && !merged_ov.iter().any(|m| m.id == c.id) {
                        merged_ov.push(c.clone());
                    }
                }
                state.overlay_comments = merged_ov;
                let newest = state.overlay_comments_sort_newest;
                push_overlay_comments_to_mpv(state, newest);
            }

            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                state.detail_comments_loading = false;
                if create_params.is_some() {
                    state.detail_create_comment_params = create_params;
                }
                let mut merged: Vec<VideoComment> = state
                    .detail_comments
                    .iter()
                    .filter(|c| c.is_self && c.parent_id.is_none())
                    .cloned()
                    .collect();
                let mut orphan_replies: Vec<VideoComment> = Vec::new();
                for c in comments {
                    if c.parent_id.is_some() {
                        orphan_replies.push(c);
                    } else if !merged.iter().any(|m| m.id == c.id) {
                        merged.push(c);
                    }
                }
                state.detail_comments = merged;
                for rep in orphan_replies {
                    if let Some(pid) = rep.parent_id.clone() {
                        if let Some(root_idx) = state.detail_comments.iter().position(|c| {
                            c.id == pid || c.replies.iter().any(|r| r.id == pid)
                        }) {
                            let root_id = state.detail_comments[root_idx].id.clone();
                            state.insert_comment_reply(&root_id, &pid, rep);
                        } else {
                            state.detail_comments.insert(0, rep);
                        }
                    }
                }
            }
        }
        AppMessage::CommentRepliesLoaded {
            video_id,
            parent_comment_id,
            replies,
            continuation,
        } => {
            enqueue_overlay_comments_media(state, &replies);
            if state
                .active_playback_video_id
                .as_deref()
                .is_some_and(|v| v.trim_start_matches("RD") == video_id.trim_start_matches("RD"))
            {
                if let Some(root) = state
                    .overlay_comments
                    .iter_mut()
                    .find(|c| c.id == parent_comment_id)
                {
                    root.replies_continuation = continuation.clone();
                    for r in &replies {
                        if !root.replies.iter().any(|existing| existing.id == r.id) {
                            root.replies.push(r.clone());
                        }
                    }
                    let replies_json = overlay_replies_json_value(
                        &replies,
                        state.overlay_comments_uploader.as_deref(),
                    );
                    state.send_player_cmd(PlayerCommand::PushOverlayCommentReplies {
                        root_id: parent_comment_id.clone(),
                        replies_json,
                        continuation: continuation.clone(),
                    });
                }
            }
            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                if let Some(parent) = state
                    .detail_comments
                    .iter_mut()
                    .find(|c| c.id == parent_comment_id)
                {
                    parent.replies_loading = false;
                    parent.replies_continuation = continuation;
                    for r in replies {
                        if !parent.replies.iter().any(|existing| existing.id == r.id) {
                            parent.replies.push(r);
                        }
                    }
                }
            }
        }
        AppMessage::CommentPosted {
            video_id,
            comment,
            parent_comment_id,
            synced_remote,
        } => {
            if state
                .detail_video
                .as_ref()
                .map(|v| v.id == video_id)
                .unwrap_or(false)
            {
                if let Some(pid) = parent_comment_id {
                    if let Some(root_idx) = state.detail_comments.iter().position(|c| {
                        c.id == pid || c.replies.iter().any(|r| r.id == pid)
                    }) {
                        let root_id = state.detail_comments[root_idx].id.clone();
                        state.insert_comment_reply(&root_id, &pid, comment);
                    }
                } else if !state.detail_comments.iter().any(|c| c.id == comment.id) {
                    state.detail_comments.insert(0, comment);
                    state.detail_comment_cursor = 0;
                }
            }
            if synced_remote {
                state.show_toast("Comment posted to YouTube!");
            }
        }
        AppMessage::CommentTranslated {
            comment_id,
            target_lang,
            source_lang,
            translated_text,
            error,
        } => {
            state.detail_comment_translating.remove(&comment_id);
            if let Some(text) = translated_text {
                state.detail_comment_translations.insert(
                    comment_id,
                    CommentTranslation {
                        target_lang,
                        source_lang,
                        text,
                    },
                );
            } else if let Some(err) = error {
                state.show_toast(format!("Translate failed: {err}"));
            }
        }
        AppMessage::ThumbnailReady {
            video_id, image, ..
        } => {
            state.insert_loaded_thumbnail(video_id, image);
        }
        AppMessage::CommentMediaReady(decoded) => {
            state.loading_comment_media.remove(&decoded.key);
            if state.has_live_ipc()
                && state.music.active_audio_session_id != Some(state.active_session_id)
            {
                let media_json = serde_json::json!({
                    "key": decoded.key,
                    "w": decoded.overlay_w,
                    "h": decoded.overlay_h,
                    "delay_ms": decoded.frame_delay_ms,
                    "paths": decoded.bgra_paths,
                })
                .to_string();
                state.send_player_cmd(PlayerCommand::PushOverlayCommentMedia { media_json });
            }
            if state.comment_media_cache.len() >= 96
                && !state.comment_media_cache.contains_key(&decoded.key)
            {
                let mut active_keys: std::collections::HashSet<&str> =
                    std::collections::HashSet::new();
                for c in &state.detail_comments {
                    for m in &c.media {
                        active_keys.insert(m.key.as_str());
                    }
                    for r in &c.replies {
                        for m in &r.media {
                            active_keys.insert(m.key.as_str());
                        }
                    }
                }
                for msg in &state.live_chat.messages {
                    for m in &msg.media {
                        active_keys.insert(m.key.as_str());
                    }
                }
                let stale: Vec<String> = state
                    .comment_media_cache
                    .keys()
                    .filter(|k| !active_keys.contains(k.as_str()))
                    .cloned()
                    .collect();
                for k in stale {
                    state.comment_media_cache.remove(&k);
                }
                while state.comment_media_cache.len() >= 96 {
                    if let Some(any_k) = state.comment_media_cache.keys().next().cloned() {
                        state.comment_media_cache.remove(&any_k);
                    } else {
                        break;
                    }
                }
            }
            state
                .comment_media_cache
                .insert(decoded.key.clone(), decoded);
        }
        AppMessage::CommentMediaFailed(key) => {
            state.loading_comment_media.remove(&key);
            state.failed_comment_media.insert(key);
        }
        AppMessage::ThumbnailFailed { video_id } => {
            state.loading_thumbs.remove(&video_id);
            let entry = state.failed_thumbs.entry(video_id).or_insert(FailedThumbEntry {
                attempts: 0,
                next_retry_at: Instant::now(),
            });
            entry.attempts = entry.attempts.saturating_add(1);
            let delay_secs = match entry.attempts {
                1 => 4,
                2 => 10,
                _ => 30,
            };
            entry.next_retry_at = Instant::now() + Duration::from_secs(delay_secs);
        }
        AppMessage::AuthPopupReady { launcher } => {
            state.login_ui.popup_launcher = Some(launcher.clone());
            state.login_ui.status_banner = Some(format!(
                "Opened Google Sign-In in {launcher} — complete login to connect"
            ));
        }
        AppMessage::AuthOAuthReady {
            url,
            opened_browser,
        } => {
            state.login_ui.oauth_auth_url = Some(url);
            state.login_ui.status_banner = Some(if opened_browser {
                "Opened OAuth 2.0 PKCE in your default browser — waiting for loopback callback..."
                    .into()
            } else {
                "Could not auto-open browser — copy the URL above into any browser to finish OAuth."
                    .into()
            });
        }
        AppMessage::AuthSignedIn(session) => {
            let label = format!("Signed in as {} ({})", session.display_name, session.email);
            state.auth_vault.upsert_session(session);
            persist_auth_vault_and_cookies(state, pool).await;
            state.login_ui.reset_transient();
            state.login_ui.step = LoginStep::Hub;
            state.login_ui.tab = LoginTab::Accounts;
            state.login_ui.cookie_path_input.clear();
            state.login_ui.cookie_input_focused = false;
            state.login_ui.error_banner = None;
            state.login_ui.status_banner = Some(label.clone());
            state.show_toast(format!("{label} · Refreshing YouTube shelves..."));
            reload_feeds_and_music_for_identity_change(state, pool, tx, client).await;
        }
        AppMessage::AuthRefreshed(session) => {
            state.auth_vault.upsert_session(session);
            persist_auth_vault_and_cookies(state, pool).await;
            state.login_ui.status_banner = Some("Google OAuth2 token silently refreshed".into());
        }
        AppMessage::AuthProfilesSynced {
            account_id,
            profiles,
            active_profile_page_id,
            updated,
            manual,
        } => {
            if !updated {
                if manual {
                    let msg = "Could not fetch YouTube brand profiles (check connection or re-import cookies)".to_string();
                    state.login_ui.error_banner = Some(msg.clone());
                    state.show_toast(msg);
                }
            } else {
                let count = profiles.len();
                if let Some(acct) = state
                    .auth_vault
                    .accounts
                    .iter_mut()
                    .find(|a| a.account_id == account_id)
                {
                    acct.profiles = profiles;
                    acct.active_profile_page_id = active_profile_page_id;
                    acct.profiles_checked = true;
                }
                persist_auth_vault_and_cookies(state, pool).await;
                if manual {
                    state.login_ui.error_banner = None;
                    let msg = if count == 0 {
                        "Synced channels — personal channel only (no brand profiles found)".to_string()
                    } else {
                        format!(
                            "Synced {count} YouTube brand profile{} — press [m] or click Switch Profile",
                            if count == 1 { "" } else { "s" }
                        )
                    };
                    state.login_ui.status_banner = Some(msg.clone());
                    state.show_toast(msg);
                }
            }
        }
        AppMessage::AuthFailed(err) => {
            state.login_ui.reset_transient();
            state.login_ui.step = LoginStep::Hub;
            state.login_ui.error_banner = Some(err.clone());
            state.show_toast(format!("✕ Auth error: {err}"));
        }
        AppMessage::DirectStreamPlaybackFailed {
            video,
            start_pos,
            session_id,
        } => {
            let clean = video.clean_id().to_string();
            state.stream_ladder_cache.remove(&video.id);
            state.stream_ladder_cache.remove(&clean);
            if state.active_session_id == session_id {
                state.show_toast("Direct stream rejected — retrying via yt-dlp...");
                start_nonblocking_playback(&video, start_pos, state, pool, tx, client).await;
            }
        }
        AppMessage::WaylandSurfaceCrashFallback {
            video,
            start_pos,
            force_from_start,
            session_id,
            next_tier,
            hard_protocol_error,
        } => {
            // If playback was visibly running for >= 3s and there was no hard Wayland protocol
            // error, treat the exit as a normal user quit rather than re-opening the window.
            let played_smoothly = !hard_protocol_error
                && state.active_playback_pos >= 3.0
                && start_pos.is_none_or(|sp| state.active_playback_pos >= sp + 3.0);
            if state.active_session_id == session_id
                && next_tier > state.wayland_compat_tier
                && !played_smoothly
            {
                let prev_tier = state.wayland_compat_tier;
                state.wayland_compat_tier = next_tier;
                let transition = format!("{}->{}", prev_tier.label(), next_tier.label());
                services::diagnostics::record_playback_fallback(&transition);
                services::diagnostics::log_warn(
                    "MPV",
                    &format!(
                        "Wayland color-surface conflict detected — escalating session tier {} -> {}",
                        prev_tier.label(),
                        next_tier.label()
                    ),
                );
                let toast_msg = match next_tier {
                    api::player::WaylandCompatTier::SafeColorSurface => {
                        "Wayland color-surface conflict — retrying with safe window & colorspace mode"
                    }
                    api::player::WaylandCompatTier::OpenGlFallback => {
                        "Wayland Vulkan surface lost — retrying with OpenGL backend"
                    }
                    api::player::WaylandCompatTier::Standard => {
                        "Wayland color-surface conflict — retrying with safe mode"
                    }
                };
                state.show_toast(toast_msg);
                start_nonblocking_playback_with_live_opts(
                    &video,
                    start_pos,
                    force_from_start,
                    false,
                    false,
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
        }
        AppMessage::PlaybackStarted {
            video_id,
            title,
            session_id,
            sock_path,
            stream_hint,
            is_local,
            player_pid,
        } => {
            if session_id < state.active_session_id {
                return;
            }
            state.reset_live_playback();
            state.live_playback.player_pid = player_pid;
            state.live_playback.is_local_file = is_local;
            state.live_playback.playback_started_at = Some(Instant::now());
            if let Some((h, fps, tbr)) = stream_hint {
                state.live_playback.current_stream_height = h;
                state.live_playback.current_stream_fps = fps;
                state.live_playback.current_stream_tbr_kbps = tbr;
            }
            state.active_playback_video_id = Some(video_id.clone());
            state.active_playback_title = Some(title.clone());
            state.overlay_comments.clear();
            state.overlay_comment_params = None;
            state.overlay_comments_video_id = Some(video_id.clone());
            state.overlay_comments_uploader = state
                .all_known_videos()
                .into_iter()
                .find(|v| v.id == video_id)
                .map(|v| v.display_uploader().to_string());
            state.live_playback.is_live_stream = state
                .all_known_videos()
                .into_iter()
                .find(|v| v.id == video_id)
                .map(|v| v.is_live_stream())
                .unwrap_or(false);
            state.active_session_id = session_id;
            state.active_playback_pos = 0.0;
            state.active_playback_dur = 0.0;
            state.active_playback_synced_at = None;
            state.sponsor_skips_session = 0;
            state.live_playback.audio_eq_bypass = false;
            state.log_studio_event(
                "LAUNCH",
                format!(
                    "Started {} ({} / {})",
                    state.config.player.as_str(),
                    state.config.performance_mode.short_badge(),
                    state.config.shader_mode.short_label()
                ),
            );
            if let Some(ref handle) = state.remote_handle {
                *handle.active_sock.write().await = Some(sock_path);
                let mut rst = handle.state.write().await;
                rst.is_playing = true;
                rst.video_id = video_id;
                rst.title = title;
                let _ = handle
                    .state_tx
                    .send(serde_json::to_string(&*rst).unwrap_or_default());
            }
            sync_mpris_state(state);
        }
        AppMessage::PlaybackCommandReady { session_id, cmd_tx } => {
            if session_id == state.active_session_id {
                state.live_playback.cmd_tx = Some(cmd_tx);
                if state.music.karaoke.session_active
                    && state.music.active_audio_session_id == Some(session_id)
                {
                    karaoke_ops::apply_karaoke_dsp_chain(state);
                }
                if state.music.active_audio_session_id != Some(session_id) {
                    sync_quality_menu_to_player(state);
                    spawn_storyboard_task_if_available(state, tx, client);
                    if let Some(vid) = state.active_playback_video_id.clone() {
                        if state
                            .detail_video
                            .as_ref()
                            .is_some_and(|v| v.clean_id() == vid.trim_start_matches("RD"))
                        {
                            let hl = crate::api::sponsorblock::find_highlight_timestamp(
                                &state.detail_sponsor_segments,
                            );
                            if hl.is_some() {
                                state.send_player_cmd(PlayerCommand::SetHighlightTimestamp(hl));
                            }
                        }
                        let is_live_chat_stream = state.live_playback.is_live_stream
                            || (state.live_chat.active && state.live_chat.is_for_video(&vid));
                        if is_live_chat_stream {
                            if state.live_chat.active && state.live_chat.is_for_video(&vid) {
                                push_overlay_live_chat_state_to_mpv(state);
                            } else {
                                start_live_chat_for_video(
                                    &vid,
                                    state.live_chat.mode,
                                    state,
                                    tx,
                                    client,
                                );
                            }
                        } else {
                            let matching_detail = state
                                .detail_video
                                .as_ref()
                                .is_some_and(|v| v.id == vid)
                                && !state.detail_comments.is_empty();
                            if matching_detail {
                                state.overlay_comments = state.detail_comments.clone();
                                state.overlay_comment_params =
                                    state.detail_create_comment_params.clone();
                                state.overlay_comments_video_id = Some(vid.clone());
                                push_overlay_comments_to_mpv(state, false);
                            } else {
                                spawn_overlay_comments_fetch(vid.clone(), state, pool, tx, client);
                            }
                        }

                        if !state.live_playback.is_local_file && !state.live_playback.is_live_stream
                        {
                            let detail_match = state
                                .detail_video
                                .as_ref()
                                .is_some_and(|v| v.id == vid)
                                && !state.detail_subtitles.is_empty();
                            if detail_match {
                                let subs = state.detail_subtitles.clone();
                                let pref_idx = Some(state.detail_selected_sub_idx);
                                let added =
                                    attach_subtitles_to_mpv(state, &subs, pref_idx, tx, client);
                                if added > 0 {
                                    state.log_studio_event(
                                        "SUBS",
                                        format!("Attached {added} subtitle track(s)"),
                                    );
                                }
                            } else {
                                let clean = vid.trim_start_matches("RD");
                                let cached_subs = state
                                    .stream_ladder_cache
                                    .get(&vid)
                                    .or_else(|| state.stream_ladder_cache.get(clean))
                                    .map(|l| l.subtitles.clone())
                                    .filter(|s| !s.is_empty());
                                if let Some(subs) = cached_subs {
                                    let added =
                                        attach_subtitles_to_mpv(state, &subs, None, tx, client);
                                    if added > 0 {
                                        state.log_studio_event(
                                            "SUBS",
                                            format!("Attached {added} subtitle track(s)"),
                                        );
                                    }
                                } else {
                                    spawn_live_subtitles_fetch(vid, state, tx, false);
                                }
                            }
                        }
                    }
                }
            }
        }
        AppMessage::PlaybackTelemetryUpdated { session_id, event } => {
            if session_id == state.active_session_id {
                let ev_copy = event.clone();
                if matches!(
                    ev_copy,
                    LiveIpcEvent::Paused(true) | LiveIpcEvent::PausedForCache(true)
                ) {
                    state.active_playback_pos = state.effective_playback_pos_secs();
                    state.active_playback_synced_at = None;
                } else if matches!(
                    ev_copy,
                    LiveIpcEvent::Paused(false) | LiveIpcEvent::PausedForCache(false)
                ) {
                    state.active_playback_synced_at = Some(Instant::now());
                }
                state.apply_live_ipc_event(event);
                if matches!(ev_copy, LiveIpcEvent::PausedForCache(true)) {
                    maybe_trigger_auto_abr_downshift(state);
                }
                if matches!(ev_copy, LiveIpcEvent::SubVisible(true)) {
                    ensure_preferred_subtitle_ready_on_show(state, tx, client);
                }
                if matches!(ev_copy, LiveIpcEvent::Tracks { .. })
                    && state.config.dub_preference == crate::config::DubPreference::OriginalOnly
                {
                    let selected_is_dubbed = state
                        .live_playback
                        .audio_tracks
                        .iter()
                        .any(|t| t.selected && t.is_dubbed);
                    if selected_is_dubbed {
                        if let Some(orig_aid) = state.find_audio_track_for_dub(false) {
                            if state.live_playback.active_aid != Some(orig_aid) {
                                state.live_playback.active_aid = Some(orig_aid);
                                state.send_player_cmd(PlayerCommand::SetAudioTrack(orig_aid));
                            }
                        }
                    }
                }
                if let Some(ref handle) = state.remote_handle {
                    let mut rst = handle.state.write().await;
                    match ev_copy {
                        LiveIpcEvent::Paused(p) => rst.is_playing = !p,
                        LiveIpcEvent::Volume(v) => rst.volume = v as i32,
                        LiveIpcEvent::Speed(s) => rst.speed = s,
                        LiveIpcEvent::SubVisible(sv) => rst.sub_active = sv,
                        _ => {}
                    }
                    let _ = handle
                        .state_tx
                        .send(serde_json::to_string(&*rst).unwrap_or_default());
                }
                if matches!(
                    ev_copy,
                    LiveIpcEvent::Paused(_)
                        | LiveIpcEvent::Volume(_)
                        | LiveIpcEvent::Muted(_)
                        | LiveIpcEvent::Speed(_)
                ) {
                    sync_mpris_state(state);
                }
            }
        }
        AppMessage::PlaybackProgressUpdated {
            video_id,
            pos,
            duration,
        } => {
            state.active_playback_pos = pos;
            state.active_playback_dur = duration;
            state.active_playback_synced_at = Some(Instant::now());
            karaoke_ops::check_karaoke_ab_loop(pos, state);
            state.record_telemetry_sample_if_due();
            state.progress_map.insert(video_id.clone(), (pos, duration));
            if let Some(meta) = state.continue_watching_meta.get_mut(video_id.trim_start_matches("RD")) {
                meta.last_pos_secs = pos;
                if duration > 0.0 {
                    meta.duration_secs = duration;
                }
            }
            if let Some(ref handle) = state.remote_handle {
                let mut rst = handle.state.write().await;
                rst.time_pos = pos;
                rst.duration = duration;
                let _ = handle
                    .state_tx
                    .send(serde_json::to_string(&*rst).unwrap_or_default());
            }
            sync_mpris_state(state);
        }
        AppMessage::OverlayCommentsRequested {
            session_id,
            video_id,
            sort_newest,
            force_refresh,
        } => {
            if session_id == state.active_session_id {
                let is_live_playing = state.live_chat.active
                    && state.live_chat.is_for_video(&video_id);
                if is_live_playing {
                    push_overlay_live_chat_state_to_mpv(state);
                } else if state
                    .detail_video
                    .as_ref()
                    .is_some_and(|v| v.clean_id() == video_id.trim_start_matches("RD") && v.is_live_stream())
                {
                    start_live_chat_for_video(&video_id, state.live_chat.mode, state, tx, client);
                } else {
                    state.overlay_comments_sort_newest = sort_newest;
                    if !force_refresh
                        && !sort_newest
                        && !state.overlay_comments.is_empty()
                        && state
                            .overlay_comments_video_id
                            .as_deref()
                            .is_some_and(|v| {
                                v.trim_start_matches("RD") == video_id.trim_start_matches("RD")
                            })
                    {
                        push_overlay_comments_to_mpv(state, sort_newest);
                    } else {
                        spawn_overlay_comments_fetch_opts(
                            video_id,
                            sort_newest,
                            state,
                            pool,
                            tx,
                            client,
                        );
                    }
                }
            }
        }
        AppMessage::OverlayPostComment {
            session_id,
            video_id,
            parent_id,
            text,
        } => {
            if session_id == state.active_session_id {
                if state.live_chat.active && state.live_chat.is_for_video(&video_id) {
                    submit_live_chat_message(&video_id, text, true, state, tx, client);
                } else {
                    handle_overlay_post_comment(&video_id, parent_id, text, state, pool, client)
                        .await;
                }
            }
        }
        AppMessage::OverlayLiveChatToggleMode {
            session_id,
            video_id,
        } => {
            if session_id == state.active_session_id {
                let next_mode = state.live_chat.mode.toggle();
                start_live_chat_for_video(&video_id, next_mode, state, tx, client);
                state.show_toast(format!("Live Chat -> {}", next_mode.label()));
            }
        }
        AppMessage::PlaylistsForVideoLoaded {
            video_id,
            playlists,
            error,
        } => {
            if state
                .playlist_picker
                .video
                .as_ref()
                .is_some_and(|v| v.clean_id() == video_id.trim_start_matches("RD"))
            {
                state.playlist_picker.loading = false;
                if let Some(err) = error {
                    state.playlist_picker.status_msg = Some(err);
                } else {
                    state.playlist_picker.playlists = playlists;
                    state.playlist_picker.cursor = state
                        .playlist_picker
                        .cursor
                        .min(state.playlist_picker.playlists.len().saturating_sub(1));
                }
            }
        }
        AppMessage::PlaylistActionDone {
            ok,
            message,
            reload_for_video,
        } => {
            state.playlist_picker.status_msg = Some(message.clone());
            state.show_toast(message.clone());
            spawn_refresh_user_playlists(state, tx, client);
            if ok {
                // Keep YouTube Music sidebar playlists synced so newly added tracks appear right away
                if state.music.library_page.is_some()
                    || state
                        .categories
                        .get(state.active_category)
                        .is_some_and(|(c, _)| *c == Category::Music)
                {
                    ensure_music_section_loaded(YtmSection::Library, true, state, tx, client);
                }
            }
            if let Some(vid) = reload_for_video {
                if state.overlay == ActiveOverlay::PlaylistPicker {
                    if let Some(v) = state.playlist_picker.video.clone() {
                        if v.clean_id() == vid.trim_start_matches("RD") {
                            open_playlist_picker_for_video(v, state, tx, client);
                            // Preserve feedback (e.g. creation confirmation or sync error) while reloading
                            state.playlist_picker.status_msg = Some(message);
                        }
                    }
                }
            }
        }
        AppMessage::UserPlaylistsLoaded(playlists) => {
            if !playlists.is_empty() {
                let prev_id = state
                    .user_playlists
                    .get(state.active_playlist_idx)
                    .map(|p| p.id.clone());
                state.user_playlists = playlists;
                if let Some(pid) = prev_id {
                    if let Some(pos) = state.user_playlists.iter().position(|p| p.id == pid) {
                        state.active_playlist_idx = pos;
                    } else {
                        state.active_playlist_idx = 0;
                    }
                }
            }
        }
        AppMessage::PlaylistVideosLoaded {
            playlist_id,
            videos,
            error,
        } => {
            let active_pid = state
                .user_playlists
                .get(state.active_playlist_idx)
                .map(|p| p.id.as_str())
                .unwrap_or("WL");
            if active_pid == playlist_id {
                if let Some(err) = error {
                    state.show_toast(format!("Playlist load error: {err}"));
                } else {
                    let count = videos.len();
                    if let Some(idx) = state
                        .categories
                        .iter()
                        .position(|(c, _)| *c == Category::WatchLater)
                    {
                        state.categories[idx].1 = videos;
                        state.category_cursors[idx] = 0;
                        state.grid_scroll_rows[idx] = 0;
                    }
                    let title = state
                        .user_playlists
                        .get(state.active_playlist_idx)
                        .map(|p| p.title.as_str())
                        .unwrap_or("Playlist");
                    state.show_toast(format!("Loaded \"{title}\" ({count} videos)"));
                }
            }
        }
        AppMessage::LiveChatBootstrapped {
            generation,
            video_id,
            bootstrap,
        } => {
            if generation == state.live_chat.generation {
                match bootstrap {
                    Some(boot) if !boot.is_replay => {
                        state.live_chat.apply_bootstrap(&boot);
                        state.live_chat.reconnecting = false;
                        if state
                            .active_playback_video_id
                            .as_deref()
                            .is_some_and(|v| v.trim_start_matches("RD") == video_id.trim_start_matches("RD"))
                        {
                            push_overlay_live_chat_state_to_mpv(state);
                        }
                    }
                    other => {
                        let was_replay = other.as_ref().is_some_and(|b| b.is_replay);
                        if let Some(handle) = state.live_chat.poller_abort.take() {
                            handle.abort();
                        }
                        state.live_chat.active = false;
                        state.live_chat.loading = false;
                        state.live_chat.reconnecting = false;
                        state.live_chat.ended = true;
                        state.live_chat.fallback_to_comments = true;

                        // Reconcile stale `is_live = 1` cached on ended streams so reopening goes straight to VOD comments
                        if was_replay {
                            if let Some(ref mut dv) = state.detail_video {
                                if dv.clean_id() == video_id.trim_start_matches("RD") {
                                    dv.is_live = Some(false);
                                    if dv
                                        .duration_string
                                        .as_deref()
                                        .is_some_and(|s| s.eq_ignore_ascii_case("live"))
                                    {
                                        dv.duration_string = None;
                                    }
                                    let _ = upsert_video(pool, dv, now_unix()).await;
                                }
                            }
                        }

                        // Fall back seamlessly to regular VOD comments in both Detail and mpv overlay
                        state.detail_comments_loading = true;
                        spawn_overlay_comments_fetch(video_id, state, pool, tx, client);
                    }
                }
            }
        }
        AppMessage::LiveChatBatch {
            generation,
            video_id,
            batch,
        } => {
            if generation == state.live_chat.generation {
                let was_loading = state.live_chat.loading;
                let deleted_ids = batch.deleted_ids.clone();
                let deleted_authors = batch.deleted_author_ids.clone();
                let pinned_update = batch.pinned_banner.clone();
                let newly_added = state.live_chat.apply_poll_batch(batch);
                let is_playing = state
                    .active_playback_video_id
                    .as_deref()
                    .is_some_and(|v| v.trim_start_matches("RD") == video_id.trim_start_matches("RD"))
                    && state.music.active_audio_session_id != Some(state.active_session_id);
                if is_playing
                    && (was_loading
                        || !newly_added.is_empty()
                        || !deleted_ids.is_empty()
                        || !deleted_authors.is_empty()
                        || pinned_update.is_some()
                        || state.live_chat.ended)
                {
                    push_overlay_live_chat_batch_to_mpv(
                        state,
                        &newly_added,
                        &deleted_ids,
                        &deleted_authors,
                        pinned_update.as_ref().map(|opt| opt.as_ref()),
                    );
                }
            }
        }
        AppMessage::LiveChatSendResult {
            generation,
            video_id,
            ok,
            status,
            echoed,
        } => {
            if generation == state.live_chat.generation {
                if let Some(msg) = echoed {
                    if state.live_chat.seen_ids.insert(msg.id.clone()) {
                        state.live_chat.messages.push_back(msg);
                    }
                }
                state.show_toast(status.clone());
                let is_playing = state
                    .active_playback_video_id
                    .as_deref()
                    .is_some_and(|v| v.trim_start_matches("RD") == video_id.trim_start_matches("RD"));
                if is_playing {
                    state.send_player_cmd(PlayerCommand::PushOverlayCommentResult {
                        ok,
                        status,
                        parent_id: None,
                        new_comment_json: String::new(),
                    });
                }
            }
        }
        AppMessage::OverlayTranslateComment {
            session_id,
            comment_id,
            text,
        } => {
            if session_id == state.active_session_id {
                if let Some(cmd_tx) = state.live_playback.cmd_tx.clone() {
                    let c = client.clone();
                    let lang = state.detail_translate_lang.clone();
                    tokio::spawn(async move {
                        let translated = match translate_text(&c, &text, &lang).await {
                            Ok((tr, _)) => tr,
                            Err(e) => format!("Translation error: {e}"),
                        };
                        let _ = cmd_tx.send(PlayerCommand::PushOverlayCommentTranslation {
                            comment_id,
                            translated_text: translated,
                        });
                    });
                }
            }
        }
        AppMessage::OverlayRepliesRequested {
            session_id,
            video_id,
            root_id,
            continuation,
        } => {
            if session_id == state.active_session_id {
                let cont_tok = continuation.or_else(|| {
                    state
                        .overlay_comments
                        .iter()
                        .find(|c| c.id == root_id)
                        .and_then(|c| c.replies_continuation.clone())
                });
                if let Some(tok) = cont_tok {
                    let c_rep = client.clone();
                    let sess_rep = state.auth_vault.active_account().cloned();
                    let tx_rep = tx.clone();
                    let rid = root_id.clone();
                    tokio::spawn(async move {
                        if let Ok(page) =
                            fetch_comment_replies(&c_rep, sess_rep.as_ref(), &tok).await
                        {
                            let _ = tx_rep
                                .send(AppMessage::CommentRepliesLoaded {
                                    video_id,
                                    parent_comment_id: rid,
                                    replies: page.comments,
                                    continuation: page.continuation,
                                })
                                .await;
                        }
                    });
                } else {
                    let cached_reps = state
                        .overlay_comments
                        .iter()
                        .find(|c| c.id == root_id)
                        .map(|c| c.replies.clone())
                        .unwrap_or_default();
                    let replies_json = overlay_replies_json_value(
                        &cached_reps,
                        state.overlay_comments_uploader.as_deref(),
                    );
                    state.send_player_cmd(PlayerCommand::PushOverlayCommentReplies {
                        root_id,
                        replies_json,
                        continuation: None,
                    });
                }
            }
        }
        AppMessage::SponsorSkipped {
            category,
            saved_secs,
            ..
        } => {
            state.sponsor_skips_session += 1;
            state.log_studio_event("SKIP", format!("Skipped {} (+{:.0}s)", category, saved_secs));
            state.show_toast(format!("Skipped {} (+{:.0}s)", category, saved_secs));
        }
        AppMessage::VideoAutoCompleted { video_id } => {
            let clean = video_id.trim_start_matches("RD").to_string();
            state.watched_ids.insert(video_id.clone());
            state.watched_ids.insert(clean.clone());
            state.prune_watched_from_recommended();
            refresh_continue_watching_state(state, pool).await;

            // Persistent YouTubeWatchSession inside ipc_monitor handles completion flush for active_account;
            // keep one-shot fallback when only cookies-based sync is active.
            if state.auth_vault.active_account().is_none() {
                let (pos, dur) = if state.active_playback_video_id.as_deref() == Some(video_id.as_str()) {
                    (state.active_playback_pos, state.active_playback_dur)
                } else {
                    state
                        .progress_map
                        .get(&video_id)
                        .or_else(|| state.progress_map.get(&clean))
                        .copied()
                        .unwrap_or((0.0, 0.0))
                };
                let cpath = state.config.cookies_path().ok();
                let c_sync = client.clone();
                tokio::spawn(async move {
                    let _ = report_youtube_watch_progress(
                        &c_sync,
                        None,
                        cpath.as_deref(),
                        &video_id,
                        0.0,
                        pos.max(1.0),
                        (dur > 0.0).then_some(dur),
                        false,
                    )
                    .await;
                });
            }

            state.show_toast("Marked watched (85%) + synced to YouTube");
        }
        AppMessage::PlaybackDone(sess) => {
            refresh_continue_watching_state(state, pool).await;
            if state.music.active_audio_session_id == Some(sess) {
                state.music.active_audio_session_id = None;
            }
            if sess == state.active_session_id {
                let finished_vid = state.active_playback_video_id.take();
                let finished_pos = state.active_playback_pos;
                let finished_dur = state.active_playback_dur;
                state.active_playback_title = None;
                state.active_playback_pos = 0.0;
                state.active_playback_dur = 0.0;
                state.active_playback_synced_at = None;
                state.reset_live_playback();
                maybe_stop_unused_live_chat(state);
                if state.terminal_video.active && state.terminal_video.session_id == sess {
                    state.terminal_video.stop_session();
                }

                // Restore any fullscreen/maximized terminal that yielded so mpv could appear in front
                if let Some((yield_addr, yield_mode)) = state.yielded_fullscreen_window.take() {
                    tokio::spawn(async move {
                        services::pip::restore_yielded_fullscreen(&yield_addr, yield_mode).await;
                    });
                }

                if let Some(vid) = finished_vid {
                    if finished_pos > 3.0 && state.auth_vault.active_account().is_none() {
                        let cpath = state.config.cookies_path().ok();
                        let c_sync = client.clone();
                        tokio::spawn(async move {
                            let _ = report_youtube_watch_progress(
                                &c_sync,
                                None,
                                cpath.as_deref(),
                                &vid,
                                0.0,
                                finished_pos,
                                (finished_dur > 0.0).then_some(finished_dur),
                                false,
                            )
                            .await;
                        });
                    }
                }

                if let Some(ref handle) = state.remote_handle {
                    *handle.active_sock.write().await = None;
                    let mut rst = handle.state.write().await;
                    rst.is_playing = false;
                }
                sync_mpris_state(state);
            }
        }
        AppMessage::PipToggleFromPlayer {
            enabled,
            corner_idx,
        } => {
            state.live_playback.pip_mode = enabled;
            state.live_playback.ontop = enabled;
            state.config.auto_pip = enabled;
            if enabled {
                state.live_playback.fullscreen = false;
                state.config.auto_fullscreen = false;
                if let Some(idx) = corner_idx {
                    state.live_playback.pip_corner_idx =
                        idx % services::pip::PIP_PRESETS.len();
                }
            }
            let _ = state.config.save();
            spawn_linux_pip_task(
                enabled,
                state.live_playback.pip_corner_idx,
                state.live_playback.player_pid,
                false,
                Some(tx.clone()),
            );
            state.show_toast(if enabled {
                "◈ Picture-in-Picture: ON (Floating Corner)"
            } else {
                "◈ Picture-in-Picture: OFF (Standard Window)"
            });
        }
        AppMessage::PipCornerFromPlayer { corner_idx } => {
            let n = services::pip::PIP_PRESETS.len();
            state.live_playback.pip_mode = true;
            state.live_playback.ontop = true;
            state.live_playback.fullscreen = false;
            state.config.auto_pip = true;
            state.config.auto_fullscreen = false;
            state.live_playback.pip_corner_idx = corner_idx % n;
            let _ = state.config.save();
            spawn_linux_pip_task(
                true,
                state.live_playback.pip_corner_idx,
                state.live_playback.player_pid,
                false,
                Some(tx.clone()),
            );
            let label = services::pip::PIP_CORNER_LABELS[state.live_playback.pip_corner_idx % n];
            state.show_toast(format!("◈ PiP Corner: {label}"));
        }
        AppMessage::FullscreenToggleFromPlayer { enabled } => {
            state.live_playback.fullscreen = enabled;
            if enabled {
                state.live_playback.pip_mode = false;
                state.live_playback.ontop = false;
                state.config.auto_pip = false;
                let _ = state.config.save();
            }
            spawn_linux_fullscreen_task(enabled, state.live_playback.player_pid, false, Some(tx.clone()));
            state.show_toast(if enabled {
                "❖ Fullscreen: ON"
            } else {
                "❖ Fullscreen: OFF"
            });
        }
        AppMessage::ReduceResolutionFromPlayer => {
            trigger_manual_reduce_resolution(state, tx);
        }
        AppMessage::SelectQualityFromPlayer { height, target_fps } => {
            trigger_manual_select_quality(state, height, target_fps, tx);
        }
        AppMessage::StoryboardReady {
            video_id,
            file_path,
            width,
            height,
            frame_count,
            interval_secs,
        } => {
            if state.has_live_ipc()
                && !state.live_playback.is_live_stream
                && !state.live_playback.is_local_file
                && state.active_playback_video_id.as_deref() == Some(video_id.as_str())
            {
                let payload = serde_json::json!({
                    "file": file_path,
                    "w": width,
                    "h": height,
                    "count": frame_count,
                    "interval": interval_secs,
                })
                .to_string();
                state.send_player_cmd(PlayerCommand::SetStoryboardOverlay(payload));
            }
        }
        AppMessage::LinuxFullscreenYielded { address, mode } => {
            state.yielded_fullscreen_window = Some((address, mode));
        }
        AppMessage::LinuxPipOutcome(outcome) => {
            if let services::pip::PipApplyOutcome::UnsupportedCompositor(de) = outcome {
                state.show_toast(format!(
                    "◈ PiP positioning isn't supported by {de} Wayland"
                ));
            }
        }
        AppMessage::DownloadProgress {
            video_id,
            percent,
            speed,
        } => {
            if let Some(ref mut job) = state.active_download {
                if job.video_id == video_id {
                    job.percent = percent;
                    job.speed = speed;
                }
            }
        }
        AppMessage::DownloadComplete {
            video_id,
            file_path,
        } => {
            state.offline_paths.insert(video_id.clone(), file_path.clone());
            if let Some(ref mut job) = state.active_download {
                if job.video_id == video_id {
                    job.percent = 100.0;
                    job.done_path = Some(file_path);
                }
            }
            state.show_toast("Offline download complete!");
            start_next_queued_download(state, pool, tx);
        }
        AppMessage::DownloadFailed { video_id, error } => {
            if let Some(ref mut job) = state.active_download {
                if job.video_id == video_id {
                    job.error = Some(error.clone());
                }
            }
            state.show_toast(format!("✕ Download failed: {}", error));
            start_next_queued_download(state, pool, tx);
        }
        AppMessage::UpdateCheckResult(update_opt) => {
            let was_checking = state.is_checking_update;
            state.is_checking_update = false;
            if let Some(info) = update_opt {
                let new_ver = info.latest_version.clone();
                let is_external = info.is_externally_managed();
                let showing_welcome = state.overlay == ActiveOverlay::Update
                    && matches!(
                        state.update_modal_phase,
                        Some(crate::state::UpdateModalPhase::PostUpdateWelcome { .. })
                    );
                if is_external {
                    let hint = info
                        .external_upgrade_hint()
                        .unwrap_or_else(|| format!("Phaenna {new_ver} available! Press [U]"));
                    state.available_update = Some(info.clone());
                    if was_checking || state.overlay == ActiveOverlay::None {
                        state.open_update_modal(info);
                    } else if state.overlay == ActiveOverlay::ModePicker || showing_welcome {
                        state.update_modal_pending = true;
                    }
                    state.show_toast(format!("Phaenna {new_ver} available — {hint}"));
                } else if (state.config.update.auto_install && !was_checking)
                    || services::updater::is_update_in_progress()
                    || state.is_updating
                {
                    state.is_updating = true;
                    state.available_update = Some(info.clone());
                    if !showing_welcome {
                        state.update_modal_phase =
                            Some(crate::state::UpdateModalPhase::Downloading {
                                info: Some(info),
                                progress_pct: state.update_progress,
                                speed: state
                                    .update_status
                                    .clone()
                                    .unwrap_or_else(|| "Downloading update in background...".to_string()),
                            });
                    }
                    state.show_toast(format!("Updating Phaenna to {new_ver} in background..."));
                } else {
                    state.available_update = Some(info.clone());
                    if state.overlay == ActiveOverlay::None || was_checking {
                        state.open_update_modal(info);
                    } else if state.overlay == ActiveOverlay::ModePicker || showing_welcome {
                        state.update_modal_pending = true;
                    }
                    state.show_toast(format!("Update {new_ver} available! Press [U]"));
                }
            } else if was_checking {
                state.show_toast(format!(
                    "Phaenna is up to date (v{} · {})",
                    env!("CARGO_PKG_VERSION"),
                    short_sha(env!("PHAENNA_GIT_SHA"))
                ));
            }
        }
        AppMessage::UpdateProgress(pct, msg) => {
            state.is_updating = true;
            state.update_progress = pct;
            state.update_status = Some(msg.clone());
            let showing_welcome = state.overlay == ActiveOverlay::Update
                && matches!(
                    state.update_modal_phase,
                    Some(crate::state::UpdateModalPhase::PostUpdateWelcome { .. })
                );
            if !showing_welcome {
                state.update_modal_phase = Some(crate::state::UpdateModalPhase::Downloading {
                    info: state.available_update.clone(),
                    progress_pct: pct,
                    speed: msg,
                });
            }
        }
        AppMessage::UpdateSuccess(ver) => {
            state.is_updating = false;
            state.update_progress = 100.0;
            state.update_completed_version = Some(ver.clone());
            let notes = state
                .available_update
                .as_ref()
                .map(|i| {
                    if i.simple_notes.is_empty() {
                        services::updater::default_current_release_notes()
                    } else {
                        i.simple_notes.clone()
                    }
                })
                .unwrap_or_else(services::updater::default_current_release_notes);
            let showing_welcome = state.overlay == ActiveOverlay::Update
                && matches!(
                    state.update_modal_phase,
                    Some(crate::state::UpdateModalPhase::PostUpdateWelcome { .. })
                );
            let was_busy = state.is_busy_for_auto_relaunch();
            if state.config.update.auto_install {
                if was_busy {
                    state.deferred_auto_relaunch = true;
                    state.auto_relaunch_at = None;
                    if !showing_welcome {
                        state.update_modal_phase =
                            Some(crate::state::UpdateModalPhase::RestartRequired {
                                new_version: ver.clone(),
                                simple_notes: notes,
                            });
                    }
                    state.update_status = Some(format!(
                        "Updated to {} — will relaunch automatically when you finish!",
                        ver
                    ));
                    state.show_toast(format!(
                        "◈ Phaenna updated to {}! Will relaunch automatically when you finish (or press [U]).",
                        ver
                    ));
                } else {
                    state.deferred_auto_relaunch = false;
                    state.auto_relaunch_at = Some(Instant::now() + Duration::from_millis(1300));
                    state.update_modal_phase =
                        Some(crate::state::UpdateModalPhase::RestartRequired {
                            new_version: ver.clone(),
                            simple_notes: notes,
                        });
                    state.update_status = Some(format!(
                        "Updated to {} — relaunching Phaenna automatically...",
                        ver
                    ));
                    state.overlay = ActiveOverlay::Update;
                    state.show_toast(format!(
                        "◈ Phaenna updated to {}! Relaunching automatically... ([Esc] to cancel)",
                        ver
                    ));
                }
            } else {
                state.update_modal_phase = Some(crate::state::UpdateModalPhase::RestartRequired {
                    new_version: ver.clone(),
                    simple_notes: notes,
                });
                state.update_status = Some(format!(
                    "Updated to {} — press [Enter] to relaunch!",
                    ver
                ));
                state.overlay = ActiveOverlay::Update;
                state.show_toast(format!(
                    "Phaenna updated to {}! Press [Enter] to relaunch.",
                    ver
                ));
            }
        }
        AppMessage::UpdateFailed(err) => {
            state.is_updating = false;
            state.update_progress = 0.0;
            state.update_status = Some(format!("[!] {}", err));
            state.update_modal_phase = Some(crate::state::UpdateModalPhase::Failed {
                error: err.clone(),
            });
            state.show_toast(format!("Update failed: {err}"));
        }
        AppMessage::CastDevicesDiscovered(devs) => {
            state.is_scanning_cast = false;
            state.cast_devices = devs;
            state.cast_cursor = 0;
        }
        AppMessage::CastStarted(name) => {
            state.show_toast(format!("Casting to {}", name));
        }
        AppMessage::CastFailed(err) => {
            state.show_toast(format!("✕ Cast error: {}", err));
        }
        AppMessage::ShowToast(msg) => {
            state.show_toast(msg);
        }
        AppMessage::ProxyAutoDetectDone { candidates } => {
            state.proxy_modal.is_detecting = false;
            state.proxy_modal.detected_count = candidates.len();
            if let Some(best) = candidates.first() {
                state.proxy_modal.test_generation =
                    state.proxy_modal.test_generation.wrapping_add(1);
                state.proxy_modal.is_testing = false;
                if let Err(e) = state.config.proxy.apply_raw_url(&best.url) {
                    state.proxy_modal.health = crate::state::ProxyHealthStatus::Error(e.clone());
                    state.show_toast(format!("Auto-detect error: {e}"));
                } else {
                    if !best.url.contains('@') {
                        state.config.proxy.username.clear();
                        state.config.proxy.password.clear();
                    }
                    state.config.proxy.enabled = true;
                    state.config.proxy.scope = crate::config::ProxyScope::Both;
                    let _ = state.config.save();
                    state.proxy_modal.last_detected_source = Some(best.label.clone());
                    state.proxy_modal.health = crate::state::ProxyHealthStatus::Connected {
                        latency_ms: best.latency_ms,
                        detail: format!("{} ({})", best.label, best.source),
                    };
                    state.show_toast(format!(
                        "◈ Proxy connected: {} · {}ms (App + mpv)",
                        best.label, best.latency_ms
                    ));
                }
            } else {
                state.proxy_modal.health = crate::state::ProxyHealthStatus::Error(
                    "No active OS or local proxy found — paste a URI [v] or pick a preset [p]"
                        .to_string(),
                );
                state.show_toast("No active local/OS proxy found. Paste a URI [v] or choose a preset [p].");
            }
        }
        AppMessage::ProxyTestDone { generation, result } => {
            if generation != state.proxy_modal.test_generation {
                return;
            }
            state.proxy_modal.is_testing = false;
            if result.ok {
                let ms = result.latency_ms.unwrap_or(0);
                state.proxy_modal.health = crate::state::ProxyHealthStatus::Connected {
                    latency_ms: ms,
                    detail: result.message.clone(),
                };
                if state.overlay == ActiveOverlay::Proxy {
                    state.show_toast(format!("◈ Proxy OK: {}", result.message));
                }
            } else {
                state.proxy_modal.health =
                    crate::state::ProxyHealthStatus::Error(result.message.clone());
                if state.overlay == ActiveOverlay::Proxy {
                    state.show_toast(format!("Proxy test failed: {}", result.message));
                }
            }
        }
        AppMessage::BugReportExported(res) => match res {
            Ok(export) => {
                let opened_browser =
                    services::auth::open_url_in_default_browser(&export.github_issue_url);
                let opened_folder =
                    services::diagnostics::open_bug_report_in_file_manager(&export.report_path);
                let display_path = services::diagnostics::scrub_sensitive_text(
                    &export.report_path.display().to_string(),
                );
                let clip_note = if export.copied_to_clipboard {
                    "summary copied"
                } else {
                    "attach file"
                };
                match (opened_browser, opened_folder) {
                    (true, true) => state.show_toast(format!(
                        "Saved to {display_path} (secrets stripped, {clip_note}) — opened GitHub Issue & Bug Reports folder"
                    )),
                    (true, false) => state.show_toast(format!(
                        "Saved to {display_path} (secrets stripped, {clip_note}) — opened GitHub Issue"
                    )),
                    (false, true) => state.show_toast(format!(
                        "Saved to {display_path} (secrets stripped, {clip_note}) — opened Bug Reports folder"
                    )),
                    (false, false) => state.show_toast(format!(
                        "Saved to {display_path} (secrets stripped, {clip_note}) — open github.com/abdullah-binmadhi/Phaenna/issues/new"
                    )),
                }
            }
            Err(err) => {
                services::diagnostics::log_error("REPORT", &format!("Export failed: {err}"));
                state.show_toast(format!("Failed to export bug report: {err}"));
            }
        },
        AppMessage::MusicPageLoaded {
            section,
            append,
            page,
            title,
        } => {
            if append {
                state.music.loading_more_sections.remove(&section);
            } else {
                state.music.loading = false;
                state.music.loading_label.clear();
                state.music.loading_more_sections.remove(&section);
                state.music.seen_section_continuations.remove(&section);
                state.music.error = None;
            }
            if let Some(t) = title {
                state.music.browse_title = t;
            }
            if section == YtmSection::Liked {
                for tr in &page.tracks {
                    state.music.liked_ids.insert(tr.video_id.clone());
                }
            }
            let dedup = matches!(section, YtmSection::Liked | YtmSection::Search);
            let got_content = !page.tracks.is_empty() || !page.shelves.is_empty();
            let slot = state.music.page_slot_mut(section);
            if append {
                if let Some(existing) = slot.as_mut() {
                    merge_ytm_page_continuation(existing, page, dedup);
                    if !got_content {
                        existing.continuation = None;
                    }
                } else {
                    *slot = Some(page);
                }
            } else {
                *slot = Some(page);
                if state.music.section == section {
                    state.music.cursor = 0;
                    state.music.scroll = 0;
                }
            }
            // Auto-chain Liked Music in the background until all liked songs are loaded (bounded)
            let liked_pages_seen = state
                .music
                .seen_section_continuations
                .get(&YtmSection::Liked)
                .map_or(0, HashSet::len);
            if section == YtmSection::Liked
                && liked_pages_seen < MAX_POPUP_AUTO_PAGES
                && state
                    .music
                    .liked_page
                    .as_ref()
                    .and_then(|p| p.continuation.as_deref())
                    .is_some_and(|c| !c.is_empty())
            {
                spawn_music_section_more(YtmSection::Liked, state, tx, client);
            }
        }
        AppMessage::MusicPageFailed { section, error } => {
            let was_more = state.music.loading_more_sections.remove(&section);
            if !was_more && (state.music.section == section || state.music.loading) {
                state.music.loading = false;
                state.music.loading_label.clear();
                state.music.error = Some(error.clone());
                state.show_toast(format!("✕ Music load failed: {error}"));
            }
        }
        AppMessage::MusicUpNextLoaded { video_id, queue } => {
            let cur_matches = state
                .music
                .current_track()
                .is_some_and(|t| t.video_id == video_id);
            if cur_matches {
                // Backfill missing artist / album metadata on the currently active track from Up Next panel
                if let Some(rich) = queue.tracks.iter().find(|t| t.video_id == video_id) {
                    let q_idx = state.music.queue_index;
                    if let Some(cur) = state.music.queue.get_mut(q_idx) {
                        if cur.artist.trim().is_empty() && !rich.artist.trim().is_empty() {
                            cur.artist = rich.artist.clone();
                        }
                        if cur.artist_browse_id.is_none() {
                            cur.artist_browse_id = rich.artist_browse_id.clone();
                        }
                        if cur.album.is_none() {
                            cur.album = rich.album.clone();
                        }
                        if cur.album_browse_id.is_none() {
                            cur.album_browse_id = rich.album_browse_id.clone();
                        }
                        if cur.duration_secs.is_none() {
                            cur.duration_secs = rich.duration_secs;
                            cur.duration_text = rich.duration_text.clone();
                        }
                    }
                }
                let radio_seed = state.music.radio_seed_pending;
                state.music.radio_seed_pending = false;
                if !queue.tracks.is_empty() && (state.config.music.autoplay_mix || radio_seed) {
                    // Preserve already-built prefix up to queue_index; append unique radio/playlist tracks
                    let mut existing_ids: HashSet<String> =
                        state.music.queue.iter().map(|t| t.video_id.clone()).collect();
                    if state.music.queue.len() <= 1 || radio_seed {
                        for tr in queue.tracks {
                            if !existing_ids.contains(&tr.video_id) {
                                existing_ids.insert(tr.video_id.clone());
                                state.music.queue.push(tr);
                            }
                        }
                    }
                }
                state.music.queue_continuation = queue.continuation;
                state.music.queue_loading_more = false;
                sync_mpris_state(state);
                state.music.lyrics_browse_id = queue.lyrics_browse_id.clone();
                state.music.related_browse_id = queue.related_browse_id;
                let track_meta = state.music.current_track().cloned();
                let need_fetch = !state.music.lyrics.as_ref().is_some_and(|l| l.is_timed);
                if need_fetch && (queue.lyrics_browse_id.is_some() || track_meta.is_some()) {
                    state.music.lyrics_loading = true;
                    let c = client.clone();
                    let sess = state.auth_vault.active_account().cloned();
                    let tx_l = tx.clone();
                    let vid = video_id.clone();
                    let lid_opt = queue.lyrics_browse_id.clone();
                    tokio::spawn(async move {
                        let ytm_lyr = if let Some(ref lid) = lid_opt {
                            fetch_ytm_lyrics(&c, sess.as_ref(), lid).await.ok()
                        } else {
                            None
                        };
                        let resolved = if ytm_lyr.as_ref().is_some_and(|l| l.is_timed) {
                            ytm_lyr
                        } else if let Some(ref tr) = track_meta {
                            if let Some(synced) = fetch_lrclib_synced_lyrics(
                                &c,
                                &tr.title,
                                &tr.artist,
                                tr.album.as_deref(),
                                tr.duration_secs,
                            )
                            .await
                            {
                                Some(synced)
                            } else {
                                ytm_lyr.filter(|l| !l.lines.is_empty())
                            }
                        } else {
                            ytm_lyr.filter(|l| !l.lines.is_empty())
                        };
                        if let Some(lyrics) = resolved {
                            let _ = tx_l
                                .send(AppMessage::MusicLyricsLoaded {
                                    video_id: vid,
                                    lyrics,
                                })
                                .await;
                        } else {
                            // Clear loading flag if neither YTM nor LRCLIB had lyrics
                            let _ = tx_l
                                .send(AppMessage::MusicLyricsLoaded {
                                    video_id: vid,
                                    lyrics: crate::api::ytmusic::YtmLyrics::default(),
                                })
                                .await;
                        }
                    });
                } else {
                    state.music.lyrics_loading = false;
                }
            }
        }
        AppMessage::MusicLyricsLoaded { video_id, lyrics } => {
            let keep_cached = state.music.karaoke.session_active
                && state.music.lyrics.as_ref().is_some_and(|l| l.is_timed)
                && !lyrics.is_timed;
            if state
                .music
                .current_track()
                .is_some_and(|t| t.video_id == video_id)
            {
                if !keep_cached {
                    state.music.lyrics = if lyrics.lines.is_empty() {
                        None
                    } else {
                        Some(lyrics.clone())
                    };
                }
                state.music.lyrics_loading = false;
                state.music.lyrics_manual_scroll = false;
                state.music.lyrics_scroll = 0;
            }
            if !lyrics.lines.is_empty() {
                let status = crate::state::KaraokeLyricsReadiness::from_lyrics(&lyrics);
                for e in &mut state.music.karaoke.items {
                    if e.video_id == video_id {
                        e.lyrics_status = status;
                    }
                }
                let p_cache = pool.clone();
                let v_cache = video_id;
                tokio::spawn(async move {
                    let _ = crate::db::karaoke::upsert_karaoke_lyrics_cache(
                        &p_cache,
                        &v_cache,
                        &lyrics,
                        crate::now_unix(),
                    )
                    .await;
                });
            }
        }
        AppMessage::MusicUpNextMoreLoaded { video_id, queue } => {
            state.music.queue_loading_more = false;
            let cur_matches = state
                .music
                .current_track()
                .is_some_and(|t| t.video_id == video_id);
            if cur_matches {
                let prev_cont = state.music.queue_continuation.clone();
                let mut existing_ids: HashSet<String> =
                    state.music.queue.iter().map(|t| t.video_id.clone()).collect();
                let mut added = 0usize;
                for tr in queue.tracks {
                    if !existing_ids.contains(&tr.video_id) {
                        existing_ids.insert(tr.video_id.clone());
                        state.music.queue.push(tr);
                        added += 1;
                    }
                }
                if added == 0 || queue.continuation == prev_cont {
                    state.music.queue_continuation = None;
                } else {
                    state.music.queue_continuation = queue.continuation;
                }
                if added > 0 {
                    sync_mpris_state(state);
                }
            }
        }
        AppMessage::MusicAlbumPopupLoaded {
            browse_id,
            generation,
            title,
            page,
        } => {
            if state.music.album_popup.browse_id == browse_id
                && state.music.album_popup.load_generation == generation
            {
                state.music.album_popup.loading = false;
                state.music.album_popup.loading_more = false;
                state.music.album_popup.auto_pages_loaded = 0;
                state.music.album_popup.seen_continuations.clear();
                state.music.album_popup.error = None;
                if let Some(ref ht) = page.header_title {
                    if !ht.trim().is_empty() {
                        state.music.album_popup.title = ht.clone();
                    }
                } else if !title.trim().is_empty() {
                    state.music.album_popup.title = title;
                }
                state.music.album_popup.cursor = 0;
                state.music.album_popup.scroll = 0;
                let has_more = page
                    .continuation
                    .as_deref()
                    .is_some_and(|c| !c.is_empty());
                state.music.album_popup.page = Some(page);
                if has_more {
                    spawn_album_popup_more(state, tx, client);
                }
            }
        }
        AppMessage::MusicAlbumPopupMoreLoaded {
            browse_id,
            generation,
            page,
        } => {
            if state.music.album_popup.browse_id == browse_id
                && state.music.album_popup.load_generation == generation
            {
                state.music.album_popup.loading_more = false;
                let prev_len = state
                    .music
                    .album_popup
                    .page
                    .as_ref()
                    .map(|p| p.tracks.len())
                    .unwrap_or(0);
                let got_content = !page.tracks.is_empty() || !page.shelves.is_empty();
                if let Some(existing) = state.music.album_popup.page.as_mut() {
                    merge_ytm_page_continuation(existing, page, false);
                    if !got_content {
                        existing.continuation = None;
                    }
                }
                state.music.album_popup.auto_pages_loaded =
                    state.music.album_popup.auto_pages_loaded.saturating_add(1);

                // If active playback queue was started from this playlist, append newly arrived tracks live
                if state.music.active_queue_browse_id.as_deref() == Some(browse_id.as_str()) {
                    if let Some(p) = state.music.album_popup.page.as_ref() {
                        if p.tracks.len() > prev_len {
                            let full_q = prepare_popup_queue(
                                p,
                                &browse_id,
                                p.header_playlist_id.as_deref(),
                            );
                            if full_q.len() > prev_len {
                                state.music.queue.extend(full_q.into_iter().skip(prev_len));
                            }
                        }
                    }
                }

                let still_has_more = state
                    .music
                    .album_popup
                    .page
                    .as_ref()
                    .and_then(|p| p.continuation.as_deref())
                    .is_some_and(|c| !c.is_empty());
                if still_has_more && state.music.album_popup.auto_pages_loaded < MAX_POPUP_AUTO_PAGES
                {
                    spawn_album_popup_more(state, tx, client);
                }
            }
        }
        AppMessage::MusicAlbumPopupMoreFailed {
            browse_id,
            generation,
            ..
        } => {
            if state.music.album_popup.browse_id == browse_id
                && state.music.album_popup.load_generation == generation
            {
                state.music.album_popup.loading_more = false;
            }
        }
        AppMessage::MusicAlbumPopupFailed {
            browse_id,
            generation,
            error,
        } => {
            if state.music.album_popup.browse_id == browse_id
                && state.music.album_popup.load_generation == generation
            {
                state.music.album_popup.loading = false;
                state.music.album_popup.loading_more = false;
                state.music.album_popup.error = Some(error.clone());
            }
            state.show_toast(format!("✕ Album load failed: {error}"));
        }
        AppMessage::MusicSidebarPlaylistActionReady {
            action,
            title,
            browse_id,
            params,
            page,
        } => {
            let mut q = prepare_popup_queue(&page, &browse_id, page.header_playlist_id.as_deref());
            match action {
                crate::state::MusicContextAction::PlayNow => {
                    if !q.is_empty() {
                        state.music.shuffle = false;
                        // All pages were already fetched by `fetch_ytm_browse_all_pages`,
                        // so do not live-append again if the user opens the same popup later.
                        state.music.active_queue_browse_id = None;
                        state.music.queue = q;
                        state.music.queue_index = 0;
                        play_music_track_at(0, None, false, state, pool, tx, client).await;
                        state.show_toast(format!("Playing '{title}'"));
                    } else {
                        open_music_album_popup(title, browse_id, params, false, state, tx, client);
                    }
                }
                crate::state::MusicContextAction::ShufflePlay => {
                    if !q.is_empty() {
                        use rand::seq::SliceRandom;
                        let mut rng = rand::thread_rng();
                        q.shuffle(&mut rng);
                        state.music.shuffle = true;
                        state.music.active_queue_browse_id = None;
                        state.music.queue = q;
                        state.music.queue_index = 0;
                        play_music_track_at(0, None, false, state, pool, tx, client).await;
                        state.show_toast(format!("Shuffling '{title}'"));
                    }
                }
                crate::state::MusicContextAction::AddToQueue => {
                    let count = q.len();
                    state.music.queue.extend(q);
                    state.show_toast(format!("Added {count} tracks from '{title}' to queue"));
                }
                crate::state::MusicContextAction::SendAllToKaraoke => {
                    if !q.is_empty() {
                        karaoke_ops::send_tracks_to_karaoke(q, state, pool, tx, client).await;
                    } else {
                        state.show_toast("No playable tracks found in playlist");
                    }
                }
                _ => {}
            }
        }
        AppMessage::MusicTrackEof { session_id }
            if session_id == state.active_session_id && state.music.current_track().is_some() =>
        {
            if state.music.karaoke.session_active {
                karaoke_ops::advance_karaoke_on_eof(state, pool, tx, client).await;
            } else if !state.music.note_track_eof(state.active_playback_pos) {
                state.show_toast("✕ Stopped: tracks are failing to play");
            } else if let Some(next_idx) = state.music.next_queue_index(false) {
                play_music_track_at(next_idx, None, false, state, pool, tx, client).await;
                maybe_load_more_up_next(state, tx, client);
            } else {
                maybe_load_more_up_next(state, tx, client);
                state.show_toast("Queue finished");
            }
        }
        AppMessage::MprisCommand(cmd) => {
            use services::mpris::MprisCommand;
            match cmd {
                MprisCommand::Play => {
                    if state.has_live_ipc() {
                        state.live_playback.paused = false;
                        state.active_playback_synced_at = Some(Instant::now());
                        state.send_player_cmd(PlayerCommand::SetPaused(false));
                        sync_mpris_state(state);
                    }
                }
                MprisCommand::Pause => {
                    if state.has_live_ipc() {
                        state.active_playback_pos = state.effective_playback_pos_secs();
                        state.live_playback.paused = true;
                        state.active_playback_synced_at = None;
                        state.send_player_cmd(PlayerCommand::SetPaused(true));
                        sync_mpris_state(state);
                    }
                }
                MprisCommand::PlayPause => {
                    if state.has_live_ipc() {
                        let next_paused = !state.live_playback.paused;
                        if next_paused {
                            state.active_playback_pos = state.effective_playback_pos_secs();
                            state.live_playback.paused = true;
                            state.active_playback_synced_at = None;
                        } else {
                            state.live_playback.paused = false;
                            state.active_playback_synced_at = Some(Instant::now());
                        }
                        state.send_player_cmd(PlayerCommand::SetPaused(next_paused));
                        sync_mpris_state(state);
                    }
                }
                MprisCommand::Stop => {
                    if state.has_live_ipc() {
                        state.send_player_cmd(PlayerCommand::Stop);
                    }
                }
                MprisCommand::Next => {
                    if is_mpris_music_active(state) {
                        if state.music.karaoke.session_active {
                            karaoke_ops::advance_karaoke_on_eof(state, pool, tx, client).await;
                        } else if let Some(next_idx) = state.music.next_queue_index(true) {
                            play_music_track_at(next_idx, None, false, state, pool, tx, client)
                                .await;
                            maybe_load_more_up_next(state, tx, client);
                        }
                    }
                }
                MprisCommand::Previous => {
                    if is_mpris_music_active(state) {
                        if state.music.karaoke.session_active {
                            let cur_pos = state
                                .music
                                .karaoke
                                .active_item_id
                                .and_then(|aid| {
                                    state
                                        .music
                                        .karaoke
                                        .items
                                        .iter()
                                        .position(|e| e.id == aid)
                                })
                                .unwrap_or(state.music.queue_index);
                            if cur_pos > 0 {
                                karaoke_ops::play_karaoke_entry_at(
                                    cur_pos - 1,
                                    state,
                                    pool,
                                    tx,
                                    client,
                                )
                                .await;
                            }
                        } else if let Some(prev_idx) = state.music.prev_queue_index() {
                            play_music_track_at(prev_idx, None, false, state, pool, tx, client)
                                .await;
                        }
                    }
                }
                MprisCommand::Seek(delta) => {
                    if state.has_live_ipc()
                        && !state.live_playback.is_live_stream
                        && delta.is_finite()
                    {
                        state.send_player_cmd(PlayerCommand::SeekRelative(delta));
                    }
                }
                MprisCommand::SetPosition(pos) => {
                    if state.has_live_ipc()
                        && !state.live_playback.is_live_stream
                        && pos.is_finite()
                    {
                        state.send_player_cmd(PlayerCommand::SeekAbsolute(pos.max(0.0)));
                    }
                }
                MprisCommand::SetVolume(vol) => {
                    if state.has_live_ipc() && vol.is_finite() {
                        let vol_pct = (vol.clamp(0.0, 1.5) * 100.0).round() as i64;
                        state.live_playback.volume = vol_pct;
                        if state.live_playback.muted && vol_pct > 0 {
                            state.live_playback.muted = false;
                            state.send_player_cmd(PlayerCommand::ToggleMute);
                        }
                        state.send_player_cmd(PlayerCommand::SetVolume(vol_pct));
                        sync_mpris_state(state);
                    }
                }
            }
        }
        _ => {}
    }
}

fn is_mpris_music_active(state: &AppState) -> bool {
    let Some(ref active_vid) = state.active_playback_video_id else {
        return false;
    };
    state.music.current_track().is_some_and(|t| {
        state.music.active_audio_session_id == Some(state.active_session_id)
            || t.video_id == *active_vid
    })
}

fn sync_mpris_state(state: &AppState) {
    use services::mpris::{MprisMetadata, MprisPlaybackStatus, MprisSnapshot};

    let Some(ref handle) = state.mpris_handle else {
        return;
    };
    let volume = if state.live_playback.muted {
        0.0
    } else {
        (state.live_playback.volume as f64 / 100.0).clamp(0.0, 1.5)
    };
    let rate = state.live_playback.speed.clamp(0.25, 4.0);
    let Some(ref active_vid) = state.active_playback_video_id else {
        handle.update(MprisSnapshot {
            status: MprisPlaybackStatus::Stopped,
            metadata: None,
            position_secs: 0.0,
            volume,
            rate,
        });
        return;
    };

    let is_music_active = is_mpris_music_active(state);

    let metadata = if is_music_active {
        if let Some(track) = state.music.current_track() {
            let dur = if state.active_playback_dur > 0.0 {
                state.active_playback_dur
            } else {
                track.duration_secs.unwrap_or(0) as f64
            };
            let artist = if track.artist.trim().is_empty() {
                "YouTube Music".to_string()
            } else {
                track.artist.clone()
            };
            let (can_next, can_prev) = if state.music.karaoke.session_active {
                let cur_pos = state
                    .music
                    .karaoke
                    .active_item_id
                    .and_then(|aid| state.music.karaoke.items.iter().position(|e| e.id == aid))
                    .unwrap_or(state.music.queue_index);
                let has_next = cur_pos + 1 < state.music.karaoke.items.len()
                    || (state.music.repeat == crate::state::YtmRepeatMode::All
                        && !state.music.karaoke.items.is_empty());
                (has_next, cur_pos > 0)
            } else {
                (
                    state.music.next_queue_index(true).is_some(),
                    state.music.prev_queue_index().is_some(),
                )
            };
            Some(MprisMetadata {
                track_id: track.video_id.clone(),
                title: track.title.clone(),
                artist,
                album: track.album.clone(),
                art_url: Some(track.effective_thumb_url()),
                duration_secs: dur,
                can_go_next: can_next,
                can_go_previous: can_prev,
                is_live: false,
            })
        } else {
            None
        }
    } else {
        let title = state
            .active_playback_title
            .clone()
            .unwrap_or_else(|| active_vid.clone());
        let artist = state
            .overlay_comments_uploader
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "YouTube".to_string());
        let clean_id = active_vid.trim_start_matches("RD");
        let art_url = (!clean_id.is_empty())
            .then(|| format!("https://i.ytimg.com/vi/{clean_id}/hqdefault.jpg"));
        Some(MprisMetadata {
            track_id: active_vid.clone(),
            title,
            artist,
            album: None,
            art_url,
            duration_secs: state.active_playback_dur,
            can_go_next: false,
            can_go_previous: false,
            is_live: state.live_playback.is_live_stream,
        })
    };

    let status = if state.live_playback.paused {
        MprisPlaybackStatus::Paused
    } else {
        MprisPlaybackStatus::Playing
    };

    handle.update(MprisSnapshot {
        status,
        metadata,
        position_secs: state.effective_playback_pos_secs(),
        volume,
        rate,
    });
}

fn spawn_fetch_comment_replies(
    video_id: String,
    parent_comment_id: String,
    token: String,
    session: Option<crate::services::auth::GoogleAccountSession>,
    tx: mpsc::Sender<AppMessage>,
    client: reqwest::Client,
) {
    tokio::spawn(async move {
        match fetch_comment_replies(&client, session.as_ref(), &token).await {
            Ok(page) => {
                let _ = tx
                    .send(AppMessage::CommentRepliesLoaded {
                        video_id,
                        parent_comment_id,
                        replies: page.comments,
                        continuation: page.continuation,
                    })
                    .await;
            }
            Err(_) => {
                let _ = tx
                    .send(AppMessage::CommentRepliesLoaded {
                        video_id,
                        parent_comment_id,
                        replies: Vec::new(),
                        continuation: None,
                    })
                    .await;
            }
        }
    });
}

fn toggle_comment_tree_node(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(video_id) = state.detail_video.as_ref().map(|v| v.id.clone()) else {
        return;
    };
    let flat = state.build_comment_tree();
    let Some(node) = flat.get(state.detail_comment_cursor) else {
        return;
    };
    let sess = state.auth_vault.active_account().cloned();

    if node.depth == 0 {
        let Some(c) = state.detail_comments.get_mut(node.root_idx) else {
            return;
        };
        if c.replies_expanded {
            c.replies_expanded = false;
            return;
        }
        c.replies_expanded = true;
        if c.replies.is_empty() && !c.replies_loading {
            if let Some(tok) = c.replies_continuation.take() {
                c.replies_loading = true;
                let pid = c.id.clone();
                spawn_fetch_comment_replies(video_id, pid, tok, sess, tx.clone(), client.clone());
            }
        }
    } else if node.has_children && !state.detail_comment_collapsed.remove(&node.comment.id) {
        state.detail_comment_collapsed.insert(node.comment.id.clone());
    }
}

fn fold_or_jump_parent(state: &mut AppState) {
    let flat = state.build_comment_tree();
    let Some(node) = flat.get(state.detail_comment_cursor) else {
        return;
    };
    if node.has_children && !node.collapsed {
        if node.depth == 0 {
            if let Some(c) = state.detail_comments.get_mut(node.root_idx) {
                c.replies_expanded = false;
            }
        } else {
            state.detail_comment_collapsed.insert(node.comment.id.clone());
        }
        return;
    }
    if let Some(ref pid) = node.parent_id {
        if let Some(p_idx) = flat.iter().position(|n| n.comment.id == *pid) {
            state.detail_comment_cursor = p_idx;
        }
    }
}

fn begin_reply_to_selected_node(state: &mut AppState) {
    let flat = state.build_comment_tree();
    let Some(node) = flat.get(state.detail_comment_cursor) else {
        state.detail_reply_target = None;
        state.detail_comment_input.clear();
        state.detail_focus_pane = 2;
        state.detail_comment_composing = true;
        return;
    };
    let root_params = state
        .detail_comments
        .get(node.root_idx)
        .and_then(|c| c.create_reply_params.clone());
    let params = node.comment.create_reply_params.clone().or(root_params);
    state.detail_reply_target = Some(ReplyTarget {
        root_id: node.root_id.clone(),
        parent_id: node.comment.id.clone(),
        author: node.comment.author.clone(),
        reply_params: params,
    });
    state.detail_comment_input = if node.comment.author.trim().is_empty() {
        String::new()
    } else {
        format!("{} ", node.comment.author.trim())
    };
    state.detail_focus_pane = 2;
    state.detail_comment_composing = true;
}

fn load_more_selected_comment_replies(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(video_id) = state.detail_video.as_ref().map(|v| v.id.clone()) else {
        return;
    };
    let flat = state.build_comment_tree();
    let root_idx = flat
        .get(state.detail_comment_cursor)
        .map(|n| n.root_idx)
        .unwrap_or(state.detail_comment_cursor);
    let sess = state.auth_vault.active_account().cloned();
    let Some(c) = state.detail_comments.get_mut(root_idx) else {
        return;
    };
    if !c.replies_loading {
        if let Some(tok) = c.replies_continuation.take() {
            c.replies_expanded = true;
            c.replies_loading = true;
            let pid = c.id.clone();
            spawn_fetch_comment_replies(video_id, pid, tok, sess, tx.clone(), client.clone());
        }
    }
}

async fn toggle_video_vote(
    target_vote: VideoVote,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(vid) = state.detail_video.as_ref().map(|v| v.id.clone()) else {
        return;
    };
    let next = if state.detail_video_vote == target_vote {
        VideoVote::None
    } else {
        target_vote
    };
    state.detail_video_vote = next;
    let _ = set_video_vote(pool, &vid, next, now_unix()).await;

    let label = match next {
        VideoVote::Liked => "Liked video",
        VideoVote::Disliked => "Disliked video",
        VideoVote::None => "Removed vote",
    };

    if let Some(sess) = state.auth_vault.active_account().cloned() {
        let c_v = client.clone();
        let tx_v = tx.clone();
        state.show_toast(format!("{label} (syncing to YouTube...)"));
        tokio::spawn(async move {
            let msg = match send_video_vote(&c_v, &sess, &vid, next).await {
                Ok(()) => format!("{label} (synced to YouTube)"),
                Err(e) => format!("{label} (saved locally: {e})"),
            };
            let _ = tx_v.send(AppMessage::ShowToast(msg)).await;
        });
    } else {
        state.show_toast(format!("{label} (saved locally · sign in [L] to sync)"));
    }
}

async fn run_cli_update(cfg: &Config, check_only: bool) -> anyhow::Result<()> {
    let channel = services::updater::detect_install_channel();
    let exe_path = services::updater::current_executable_display_path();
    println!(
        "Phaenna v{} ({})",
        env!("CARGO_PKG_VERSION"),
        short_sha(env!("PHAENNA_GIT_SHA"))
    );
    println!("  Install Channel : {}", channel.label());
    println!("  Executable      : {}", exe_path);

    services::proxy::set_active_runtime_proxies(&cfg.proxy);
    let (client, _, proxy_warn) = services::proxy::build_http_clients(&cfg.proxy);
    if let Some(warn) = proxy_warn {
        eprintln!("  Proxy warning   : {warn}");
    }
    println!("Checking GitHub Releases for updates...");

    let info = match check_for_updates(&client).await {
        Ok(Some(info)) => info,
        Ok(None) => {
            println!("Phaenna is already up to date.");
            return Ok(());
        }
        Err(e) => {
            eprintln!("Update check failed: {e}");
            std::process::exit(1);
        }
    };

    println!(
        "\nUpdate available: {}  ->  {}",
        info.current_version, info.latest_version
    );
    if !info.simple_notes.is_empty() {
        println!("\nWhat's New:");
        for note in info.simple_notes.iter().take(6) {
            println!("  • {note}");
        }
    }

    if info.is_externally_managed() {
        if let Some(hint) = info.external_upgrade_hint() {
            println!("\n{hint}");
        }
        return Ok(());
    }

    if check_only {
        println!("\nRun `phaenna update` to download and install this update.");
        return Ok(());
    }

    println!("\nDownloading {}...", info.asset_name);
    let (tx, mut rx) = mpsc::channel::<AppMessage>(32);
    let progress_task = tokio::spawn(async move {
        let mut last_line = String::new();
        while let Some(msg) = rx.recv().await {
            if let AppMessage::UpdateProgress(pct, status) = msg {
                let line = format!("  [{pct:5.1}%] {status}");
                if line != last_line {
                    println!("{line}");
                    last_line = line;
                }
            }
        }
    });

    let res = services::updater::download_and_install_update(&client, &info, &tx).await;
    drop(tx);
    let _ = progress_task.await;

    match res {
        Ok(()) => {
            println!(
                "\nPhaenna updated to {}! Launch `phaenna` to enjoy the new version.",
                info.latest_version
            );
            Ok(())
        }
        Err(e) => {
            eprintln!("\nUpdate failed: {e}");
            std::process::exit(1);
        }
    }
}

fn spawn_update_check(
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    auto_install: bool,
    check_interval: u64,
    respect_interval: bool,
) {
    let tx_u = tx.clone();
    let pool_u = pool.clone();
    let client_u = client.clone();
    tokio::spawn(async move {
        let now = now_unix();
        let should_check = if respect_interval && check_interval > 0 {
            match last_synced(&pool_u, "update_check").await {
                Ok(Some(last)) => (now - last) >= check_interval as i64,
                _ => true,
            }
        } else {
            true
        };
        if !should_check {
            return;
        }

        match check_for_updates(&client_u).await {
            Ok(update_opt) => {
                let _ = mark_synced(&pool_u, "update_check", now).await;
                if let Some(ref info) = update_opt {
                    if auto_install && !info.is_externally_managed() {
                        spawn_self_update(client_u.clone(), info.clone(), tx_u.clone());
                    }
                }
                let _ = tx_u.send(AppMessage::UpdateCheckResult(update_opt)).await;
            }
            Err(_) => {
                if !respect_interval {
                    let _ = tx_u.send(AppMessage::UpdateCheckResult(None)).await;
                }
            }
        }
    });
}

fn open_detail_for_video(
    video: VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if state.screen == Screen::Detail {
        if let Some(curr) = state.detail_video.take() {
            state.detail_history.push(curr);
        }
    }
    let vid_id = video.id.clone();
    let dur_hint = video.duration;
    let has_cached_desc = video
        .description
        .as_deref()
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    state.queue_thumb_if_needed(&vid_id, &video.best_thumbnail_url());
    state.detail_video = Some(video);
    state.detail_view_mode = DetailViewMode::Overview;
    state.detail_focus_pane = 0;
    state.detail_chapter_cursor = 0;
    state.detail_related_cursor = 0;
    state.detail_scroll = 0;
    state.detail_subtitles.clear();
    state.detail_selected_sub_idx = 0;
    state.detail_sponsor_segments.clear();
    state.detail_dislikes = None;
    state.detail_video_vote = VideoVote::None;
    state.detail_comments.clear();
    state.detail_comment_cursor = 0;
    state.detail_comment_collapsed.clear();
    state.detail_reply_target = None;
    state.detail_comments_loading = true;
    state.detail_metadata_loading = !has_cached_desc;
    state.detail_create_comment_params = None;
    state.detail_comment_composing = false;
    state.detail_comment_input.clear();
    state.detail_comment_hitboxes.clear();
    state.detail_comment_node_hitboxes.clear();
    state.detail_comment_last_click = None;
    state.detail_last_node_click = None;
    state.detail_hitboxes.clear();
    state.detail_translate_editing = false;
    state.detail_translate_input.clear();
    state.detail_comment_translations.clear();
    state.detail_comment_translating.clear();
    state.overlay = ActiveOverlay::None;
    state.screen = Screen::Detail;

    let c_it = client.clone();
    let sess_it = state.auth_vault.active_account().cloned();
    let tx_it = tx.clone();
    let id_it = vid_id.clone();
    tokio::spawn(async move {
        let details =
            fetch_innertube_video_details(&c_it, sess_it.as_ref(), &id_it, dur_hint).await;
        let _ = tx_it
            .send(AppMessage::VideoSynopsisLoaded {
                video_id: id_it,
                details,
            })
            .await;
    });

    let now_ts = now_unix();
    let clean_vid = vid_id.trim_start_matches("RD");
    let cached_ladder = state
        .stream_ladder_cache
        .get(&vid_id)
        .or_else(|| state.stream_ladder_cache.get(clean_vid))
        .filter(|l| l.is_fresh(now_ts))
        .cloned();
    if let Some(ref lad) = cached_ladder {
        if !lad.subtitles.is_empty() {
            state.detail_subtitles = lad.subtitles.clone();
        }
    } else {
        let cookies = state.config.cookies_path().ok();
        let force_ipv4 = state.config.force_ipv4;
        let tx_d = tx.clone();
        let id_d = vid_id.clone();
        tokio::spawn(async move {
            if let Some((full_item, subs, ladder)) =
                fetch_video_details_with_ladder(cookies.as_deref(), &id_d, force_ipv4).await
            {
                let _ = tx_d
                    .send(AppMessage::VideoDetailsLoaded {
                        video_id: id_d,
                        item: full_item,
                        subtitles: subs,
                        ladder,
                    })
                    .await;
            } else {
                let _ = tx_d
                    .send(AppMessage::VideoDetailsFailed { video_id: id_d })
                    .await;
            }
        });
    }

    let c_sb = client.clone();
    let p_sb = pool.clone();
    let tx_sb = tx.clone();
    let id_sb = vid_id.clone();
    tokio::spawn(async move {
        if let Ok(cached) = get_sponsorblock_segments(&p_sb, &id_sb).await {
            if !cached.is_empty() {
                let _ = tx_sb
                    .send(AppMessage::SponsorSegmentsLoaded {
                        video_id: id_sb.clone(),
                        segments: from_db_rows(&cached),
                    })
                    .await;
                return;
            }
        }
        if let Ok(segs) = fetch_sponsor_segments(&c_sb, &id_sb).await {
            let _ = tx_sb
                .send(AppMessage::SponsorSegmentsLoaded {
                    video_id: id_sb,
                    segments: segs,
                })
                .await;
        }
    });

    let p_vote = pool.clone();
    let tx_vote = tx.clone();
    let id_vote = vid_id.clone();
    tokio::spawn(async move {
        if let Ok(vote) = get_video_vote(&p_vote, &id_vote).await {
            let _ = tx_vote
                .send(AppMessage::VideoVoteLoaded {
                    video_id: id_vote,
                    vote,
                })
                .await;
        }
    });

    let c_ryd = client.clone();
    let tx_ryd = tx.clone();
    let id_ryd = vid_id.clone();
    tokio::spawn(async move {
        if let Ok(Some(info)) = fetch_dislikes(&c_ryd, &id_ryd).await {
            let _ = tx_ryd
                .send(AppMessage::DislikesLoaded {
                    video_id: id_ryd,
                    info,
                })
                .await;
        }
    });

    let is_live_detail = state
        .detail_video
        .as_ref()
        .is_some_and(|v| v.is_live_stream());
    if is_live_detail {
        if !(state.live_chat.active && state.live_chat.is_for_video(&vid_id)) {
            start_live_chat_for_video(&vid_id, state.live_chat.mode, state, tx, client);
        }
    } else {
        maybe_stop_unused_live_chat(state);
        spawn_overlay_comments_fetch(vid_id, state, pool, tx, client);
    }
}

fn enqueue_live_chat_media(state: &mut AppState, msgs: &[LiveChatMessage]) {
    for msg in msgs.iter().rev().take(40) {
        for m in msg.media.iter().take(3) {
            if let Some(decoded) = state.comment_media_cache.get(&m.key).cloned() {
                let media_json = serde_json::json!({
                    "key": decoded.key,
                    "w": decoded.overlay_w,
                    "h": decoded.overlay_h,
                    "delay_ms": decoded.frame_delay_ms,
                    "paths": decoded.bgra_paths,
                })
                .to_string();
                state.send_player_cmd(PlayerCommand::PushOverlayCommentMedia { media_json });
            } else {
                state.queue_comment_media(&m.key, &m.url);
            }
        }
    }
}

fn serialize_live_chat_msg_for_overlay(m: &LiveChatMessage) -> serde_json::Value {
    let (paid_amount, member_hdr) = match &m.kind {
        LiveChatItemKind::SuperChat { amount, .. } => (Some(amount.clone()), None),
        LiveChatItemKind::SuperSticker { amount, .. } => (Some(amount.clone()), None),
        LiveChatItemKind::Membership { header } | LiveChatItemKind::MembershipGift { header } => {
            (None, Some(header.clone()))
        }
        LiveChatItemKind::Text => (None, None),
    };
    let media_arr: Vec<serde_json::Value> = m
        .media
        .iter()
        .take(3)
        .map(|cm| {
            serde_json::json!({
                "key": cm.key,
                "label": cm.label,
                "url": cm.url,
                "animated": cm.is_animated,
            })
        })
        .collect();
    serde_json::json!({
        "id": m.id,
        "author": m.author,
        "author_ch": m.author_channel_id,
        "role": m.role.tag(),
        "is_member": m.is_member,
        "creator": m.role == crate::api::innertube::LiveChatAuthorRole::Owner,
        "self_msg": m.is_self,
        "text": m.text,
        "paid_amount": paid_amount,
        "member_hdr": member_hdr,
        "media": media_arr,
    })
}

fn push_overlay_live_chat_state_to_mpv(state: &mut AppState) {
    let recent_msgs: Vec<LiveChatMessage> = state
        .live_chat
        .messages
        .iter()
        .rev()
        .take(40)
        .cloned()
        .collect();
    enqueue_live_chat_media(state, &recent_msgs);
    let signed_in = state
        .auth_vault
        .active_account()
        .is_some_and(|a| a.capabilities().innertube_cookies);
    let can_post = signed_in && state.live_chat.send_params.is_some();
    let pinned = state.live_chat.pinned_banner.as_ref().map(|b| {
        serde_json::json!({
            "id": b.id,
            "author": b.author,
            "role": b.role.tag(),
            "text": b.text,
        })
    });
    let items: Vec<serde_json::Value> = state
        .live_chat
        .messages
        .iter()
        .rev()
        .take(120)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(serialize_live_chat_msg_for_overlay)
        .collect();
    let payload_json = serde_json::json!({
        "mode": state.live_chat.mode.short_label(),
        "loading": state.live_chat.loading,
        "ended": state.live_chat.ended,
        "signed_in": signed_in,
        "can_post": can_post,
        "disabled_reason": state.live_chat.disabled_reason,
        "pinned_banner": pinned,
        "items": items,
    })
    .to_string();
    state.send_player_cmd(PlayerCommand::PushOverlayLiveChatState { payload_json });
}

fn push_overlay_live_chat_batch_to_mpv(
    state: &mut AppState,
    added: &[LiveChatMessage],
    deleted_ids: &[String],
    deleted_authors: &[String],
    pinned_update: Option<Option<&LiveChatPinnedBanner>>,
) {
    enqueue_live_chat_media(state, added);
    let signed_in = state
        .auth_vault
        .active_account()
        .is_some_and(|a| a.capabilities().innertube_cookies);
    let can_post = signed_in && state.live_chat.send_params.is_some();
    let (pin_flag, pin_val) = match pinned_update {
        Some(Some(b)) => (
            Some("set"),
            Some(serde_json::json!({
                "id": b.id,
                "author": b.author,
                "role": b.role.tag(),
                "text": b.text,
            })),
        ),
        Some(None) => (Some("clear"), None),
        None => (None, None),
    };
    let added_json: Vec<serde_json::Value> = added
        .iter()
        .map(serialize_live_chat_msg_for_overlay)
        .collect();
    let payload_json = serde_json::json!({
        "mode": state.live_chat.mode.short_label(),
        "ended": state.live_chat.ended,
        "signed_in": signed_in,
        "can_post": can_post,
        "disabled_reason": state.live_chat.disabled_reason,
        "pinned_update": pin_flag,
        "pinned_banner": pin_val,
        "deleted_ids": deleted_ids,
        "deleted_authors": deleted_authors,
        "added": added_json,
    })
    .to_string();
    state.send_player_cmd(PlayerCommand::PushOverlayLiveChatBatch { payload_json });
}

fn maybe_stop_unused_live_chat(state: &mut AppState) {
    let Some(lc_vid) = state.live_chat.video_id.clone() else {
        return;
    };
    let needed_by_detail = state.screen == Screen::Detail
        && state
            .detail_video
            .as_ref()
            .is_some_and(|v| v.clean_id() == lc_vid && v.is_live_stream());
    let needed_by_playback = state
        .active_playback_video_id
        .as_deref()
        .is_some_and(|v| v.trim_start_matches("RD") == lc_vid);
    if !needed_by_detail && !needed_by_playback {
        state.live_chat.stop();
    }
}

fn start_live_chat_for_video(
    vid_id: &str,
    mode: LiveChatMode,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let clean_vid = vid_id.trim_start_matches("RD").to_string();
    if clean_vid.is_empty() {
        return;
    }
    let generation = state.live_chat.begin_session(&clean_vid, mode);
    if state
        .active_playback_video_id
        .as_deref()
        .is_some_and(|v| v.trim_start_matches("RD") == clean_vid)
    {
        push_overlay_live_chat_state_to_mpv(state);
    }

    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_lc = tx.clone();
    let net_mode = state.config.network_mode;
    let vid_clone = clean_vid.clone();

    let handle = tokio::spawn(async move {
        let boot_opt = bootstrap_live_chat(&c, sess.as_ref(), &vid_clone)
            .await
            .ok()
            .flatten();
        let _ = tx_lc
            .send(AppMessage::LiveChatBootstrapped {
                generation,
                video_id: vid_clone.clone(),
                bootstrap: boot_opt.clone(),
            })
            .await;

        let Some(boot) = boot_opt else {
            return;
        };
        if boot.is_replay {
            return;
        }

        // Always start with `boot.continuation` (from `/next` `lcr.continuations[0]` or popout).
        // After the first poll succeeds, `override_next_tok` switches to the real Top/Live
        // view-selector token returned by `get_live_chat` if `batch.active_mode != Some(mode)`.
        let mut next_tok = Some(boot.continuation);

        let (min_ms, max_ms) = match net_mode {
            crate::config::NetworkMode::Normal => (1_000u64, 10_000u64),
            crate::config::NetworkMode::CongestedWifi => (3_000u64, 12_000u64),
            crate::config::NetworkMode::UltraSaver => (5_000u64, 15_000u64),
        };
        let mut consecutive_errs = 0u32;
        let mut rebootstrap_attempts = 0u32;
        let mut switched_mode_once = false;
        let mut poll_sess = sess;

        while let Some(tok) = next_tok.take() {
            match poll_live_chat(&c, poll_sess.as_ref(), &tok).await {
                Ok(batch) => {
                    consecutive_errs = 0;
                    // On first poll, always deliver messages immediately, then switch to preferred Live/Top token only if needed.
                    let mut override_next_tok: Option<String> = None;
                    if !switched_mode_once {
                        switched_mode_once = true;
                        if batch.active_mode != Some(mode) {
                            let preferred = match mode {
                                LiveChatMode::LiveChat => batch.live_chat_continuation.as_ref(),
                                LiveChatMode::TopChat => batch.top_chat_continuation.as_ref(),
                            };
                            if let Some(pref_tok) = preferred {
                                if pref_tok != &tok {
                                    override_next_tok = Some(pref_tok.clone());
                                }
                            }
                        }
                    }

                    let ended = batch.chat_ended && override_next_tok.is_none();
                    let wait_ms = if override_next_tok.is_some() {
                        400
                    } else {
                        batch.timeout_ms.clamp(min_ms, max_ms)
                    };
                    next_tok = override_next_tok.or_else(|| batch.next_continuation.clone());
                    if tx_lc
                        .send(AppMessage::LiveChatBatch {
                            generation,
                            video_id: vid_clone.clone(),
                            batch,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                    if ended || next_tok.is_none() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
                }
                Err(e) => {
                    let err_str = e.to_string();
                    let is_bad_request = err_str.contains("400") || err_str.contains("invalid argument");
                    let is_auth_err = err_str.contains("401") || err_str.contains("403");

                    // Never retry a dead HTTP 400 token: immediately re-bootstrap a fresh continuation (or detect replay/ended)
                    if is_bad_request || is_auth_err || consecutive_errs >= 1 {
                        if rebootstrap_attempts < 3 {
                            rebootstrap_attempts += 1;
                            if is_auth_err || rebootstrap_attempts >= 2 {
                                poll_sess = None;
                            }
                            let fresh = match bootstrap_live_chat(&c, poll_sess.as_ref(), &vid_clone).await {
                                Ok(Some(b)) => Some(b),
                                _ if poll_sess.is_some() => {
                                    poll_sess = None;
                                    bootstrap_live_chat(&c, None, &vid_clone).await.ok().flatten()
                                }
                                _ => None,
                            };
                            match fresh {
                                Some(b) if !b.is_replay => {
                                    next_tok = Some(b.continuation);
                                    switched_mode_once = false;
                                    let wait = (rebootstrap_attempts as u64 * 1_500).min(5_000);
                                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                                    continue;
                                }
                                other => {
                                    // Stream ended or became a replay — transition cleanly to VOD comments!
                                    let _ = tx_lc
                                        .send(AppMessage::LiveChatBootstrapped {
                                            generation,
                                            video_id: vid_clone.clone(),
                                            bootstrap: other,
                                        })
                                        .await;
                                    break;
                                }
                            }
                        }
                    }

                    consecutive_errs += 1;
                    if consecutive_errs >= 3 {
                        let _ = tx_lc
                            .send(AppMessage::LiveChatBatch {
                                generation,
                                video_id: vid_clone.clone(),
                                batch: crate::api::innertube::LiveChatPollResult {
                                    disabled_reason: Some(format!("Live chat unavailable ({e})")),
                                    chat_ended: true,
                                    ..Default::default()
                                },
                            })
                            .await;
                        break;
                    }
                    next_tok = Some(tok);
                    let backoff = (consecutive_errs as u64 * 2_000).min(8_000);
                    tokio::time::sleep(std::time::Duration::from_millis(backoff)).await;
                }
            }
        }
    });
    state.live_chat.poller_abort = Some(handle.abort_handle());
}

fn submit_live_chat_message(
    vid_id: &str,
    body: String,
    from_overlay: bool,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let trimmed = body.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let Some(sess) = state.auth_vault.active_account().cloned() else {
        let msg = "Sign in ([L] in Phaenna TUI) to send Live Chat messages".to_string();
        state.show_toast(msg.clone());
        if from_overlay {
            state.send_player_cmd(PlayerCommand::PushOverlayCommentResult {
                ok: false,
                status: msg,
                parent_id: None,
                new_comment_json: String::new(),
            });
        }
        return;
    };
    let Some(send_params) = state.live_chat.send_params.clone() else {
        let msg = state
            .live_chat
            .disabled_reason
            .clone()
            .unwrap_or_else(|| "Live chat sending unavailable (waiting for chat sync or restricted)".into());
        state.show_toast(msg.clone());
        if from_overlay {
            state.send_player_cmd(PlayerCommand::PushOverlayCommentResult {
                ok: false,
                status: msg,
                parent_id: None,
                new_comment_json: String::new(),
            });
        }
        return;
    };

    let author = if sess.display_name.trim().is_empty() {
        sess.channel_handle
            .clone()
            .unwrap_or_else(|| sess.email.clone())
    } else {
        sess.display_name.clone()
    };
    let now = now_unix();
    let opt_msg = LiveChatMessage {
        id: format!("optimistic-{now}-{}", rand::random::<u16>()),
        author,
        author_channel_id: sess.channel_id.clone().unwrap_or_default(),
        role: crate::api::innertube::LiveChatAuthorRole::Normal,
        is_member: false,
        is_verified: false,
        is_self: true,
        text: trimmed.clone(),
        kind: LiveChatItemKind::Text,
        media: Vec::new(),
        timestamp_usec: now * 1_000_000,
        timestamp_text: "Just now".to_string(),
    };
    state.live_chat.push_optimistic_self_message(opt_msg.clone());
    if from_overlay
        || state
            .active_playback_video_id
            .as_deref()
            .is_some_and(|v| v.trim_start_matches("RD") == vid_id.trim_start_matches("RD"))
    {
        let new_json = serialize_live_chat_msg_for_overlay(&opt_msg).to_string();
        state.send_player_cmd(PlayerCommand::PushOverlayCommentResult {
            ok: true,
            status: "Sending to Live Chat…".to_string(),
            parent_id: None,
            new_comment_json: new_json,
        });
    }

    let c = client.clone();
    let tx_s = tx.clone();
    let generation = state.live_chat.generation;
    let vid_s = vid_id.trim_start_matches("RD").to_string();
    tokio::spawn(async move {
        let (ok, status, echoed) =
            match send_live_chat_message(&c, &sess, &send_params, &trimmed).await {
                Ok(echo) => (true, "Sent to Live Chat!".to_string(), echo),
                Err(e) => (false, format!("Live Chat send failed: {e}"), None),
            };
        let _ = tx_s
            .send(AppMessage::LiveChatSendResult {
                generation,
                video_id: vid_s,
                ok,
                status,
                echoed,
            })
            .await;
    });
}

fn enqueue_overlay_comments_media(state: &mut AppState, comments: &[VideoComment]) {
    for c in comments.iter().take(35) {
        for m in c.media.iter().chain(c.replies.iter().flat_map(|r| r.media.iter())) {
            if let Some(decoded) = state.comment_media_cache.get(&m.key).cloned() {
                let media_json = serde_json::json!({
                    "key": decoded.key,
                    "w": decoded.overlay_w,
                    "h": decoded.overlay_h,
                    "delay_ms": decoded.frame_delay_ms,
                    "paths": decoded.bgra_paths,
                })
                .to_string();
                state.send_player_cmd(PlayerCommand::PushOverlayCommentMedia { media_json });
            } else {
                state.queue_comment_media(&m.key, &m.url);
            }
        }
    }
}

fn push_overlay_comments_to_mpv(state: &mut AppState, sort_newest: bool) {
    let mut ordered = state.overlay_comments.clone();
    enqueue_overlay_comments_media(state, &ordered);
    if sort_newest {
        ordered.sort_by_key(|c| {
            (
                usize::from(!c.is_self),
                crate::state::comment_age_rank(&c.published_text),
            )
        });
    }
    let sort_label = if sort_newest { "Newest" } else { "Top" };
    let signed_in = state.auth_vault.active_account().is_some();
    let can_post = signed_in && state.overlay_comment_params.is_some();
    let payload_json = build_overlay_chat_payload(
        &ordered,
        state.overlay_comments_uploader.as_deref(),
        sort_label,
        can_post,
        signed_in,
    );
    state.send_player_cmd(PlayerCommand::PushOverlayComments { payload_json });
}

fn spawn_overlay_comments_fetch(
    vid_id: String,
    state: &AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    spawn_overlay_comments_fetch_opts(vid_id, false, state, pool, tx, client);
}

fn spawn_overlay_comments_fetch_opts(
    vid_id: String,
    sort_newest: bool,
    state: &AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let c_cm = client.clone();
    let p_cm = pool.clone();
    let tx_cm = tx.clone();
    let sess_cm = state.auth_vault.active_account().cloned();
    tokio::spawn(async move {
        let mut combined = get_user_video_comments(&p_cm, &vid_id)
            .await
            .unwrap_or_default();
        let mut create_params = None;
        if let Ok(page) =
            api::innertube::fetch_video_comments_with_options(&c_cm, sess_cm.as_ref(), &vid_id, sort_newest, 15)
                .await
        {
            create_params = page.create_comment_params;
            for c in page.comments {
                if !combined.iter().any(|existing| existing.id == c.id) {
                    combined.push(c);
                }
            }
        }
        let _ = tx_cm
            .send(AppMessage::CommentsLoaded {
                video_id: vid_id,
                comments: combined,
                create_params,
            })
            .await;
    });
}

async fn handle_overlay_post_comment(
    vid_id: &str,
    parent_id: Option<String>,
    body: String,
    state: &mut AppState,
    pool: &SqlitePool,
    client: &reqwest::Client,
) {
    let clean_vid = vid_id.trim_start_matches("RD").to_string();
    let Some(sess) = state.auth_vault.active_account().cloned() else {
        state.send_player_cmd(PlayerCommand::PushOverlayCommentResult {
            ok: false,
            status: "Sign in ([L] in Phaenna TUI) to post comments".to_string(),
            parent_id: None,
            new_comment_json: String::new(),
        });
        return;
    };

    let author = if sess.display_name.trim().is_empty() {
        sess.channel_handle
            .clone()
            .unwrap_or_else(|| sess.email.clone())
    } else {
        sess.display_name.clone()
    };
    let now = now_unix();
    let _ = save_user_video_comment(
        pool,
        &clean_vid,
        &author,
        &body,
        now,
        parent_id.as_deref(),
    )
    .await;

    let local_cmt = VideoComment {
        id: format!("local_{now}"),
        author,
        published_text: "Just now".to_string(),
        text: body.clone(),
        like_count_text: "0".to_string(),
        reply_count: 0,
        is_pinned: false,
        is_self: true,
        parent_id: parent_id.clone(),
        ..Default::default()
    };

    let new_comment_json = if let Some(ref pid) = parent_id {
        if let Some(root) = state
            .overlay_comments
            .iter_mut()
            .find(|c| &c.id == pid || c.replies.iter().any(|r| &r.id == pid))
        {
            root.reply_count = root.reply_count.saturating_add(1);
            root.replies.insert(0, local_cmt.clone());
        }
        if state
            .detail_video
            .as_ref()
            .is_some_and(|v| v.id.trim_start_matches("RD") == clean_vid)
        {
            state.insert_comment_reply(pid, pid, local_cmt.clone());
        }
        overlay_comment_json_value(&local_cmt, state.overlay_comments_uploader.as_deref())
            .to_string()
    } else {
        state.overlay_comments.insert(0, local_cmt.clone());
        if state
            .detail_video
            .as_ref()
            .is_some_and(|v| v.id.trim_start_matches("RD") == clean_vid)
        {
            state.detail_comments.insert(0, local_cmt.clone());
        }
        overlay_comment_json_value(&local_cmt, state.overlay_comments_uploader.as_deref())
            .to_string()
    };

    let Some(cmd_tx) = state.live_playback.cmd_tx.clone() else {
        return;
    };

    let c_post = client.clone();
    let params = state
        .overlay_comment_params
        .clone()
        .or_else(|| state.detail_create_comment_params.clone());
    let reply_params = parent_id.as_ref().and_then(|pid| {
        state
            .overlay_comments
            .iter()
            .chain(state.detail_comments.iter())
            .find(|c| &c.id == pid || c.replies.iter().any(|r| &r.id == pid))
            .and_then(|c| c.create_reply_params.clone())
    });

    tokio::spawn(async move {
        let res = if parent_id.is_some() {
            post_comment_reply(&c_post, &sess, &clean_vid, reply_params.as_deref(), &body).await
        } else {
            post_video_comment(&c_post, &sess, &clean_vid, params.as_deref(), &body).await
        };
        let (ok, status) = match res {
            Ok(()) => (true, "✓ Posted live to YouTube!".to_string()),
            Err(e) => (false, format!("Saved locally (YouTube sync failed: {e})")),
        };
        let _ = cmd_tx.send(PlayerCommand::PushOverlayCommentResult {
            ok,
            status,
            parent_id,
            new_comment_json,
        });
    });
}

async fn read_pipe_ring<R: tokio::io::AsyncRead + Unpin>(pipe: Option<R>) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut ring: Vec<u8> = Vec::with_capacity(8192);
    let Some(mut r) = pipe else {
        return ring;
    };
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                ring.extend_from_slice(&buf[..n]);
                if ring.len() > 16384 {
                    let drop_n = ring.len() - 12288;
                    ring.drain(..drop_n);
                }
            }
        }
    }
    ring
}

fn can_use_kitty_shm() -> bool {
    #[cfg(unix)]
    {
        std::env::var_os("SSH_CONNECTION").is_none()
            && std::env::var_os("SSH_TTY").is_none()
            && !is_current_env_konsole()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn compute_pane_matched_kitty_res(pane_px: Option<(u32, u32)>, term_px_w: u32) -> (u32, u32, &'static str) {
    let raw_w = pane_px
        .map(|(pw, _)| pw)
        .filter(|&pw| pw >= 320)
        .unwrap_or_else(|| if term_px_w >= 1600 { 1280 } else { 960 });
    // Snap width up to a multiple of 16 in [640..=1920] and derive exact 16:9 height (multiple of 2)
    // so CPU YUV->RGB scaling never wastes cycles encoding pixels larger than the split pane!
    let w = (((raw_w + 15) / 16) * 16).clamp(640, 1920);
    let h = ((((w * 9) / 16) + 1) & !1).clamp(360, 1080);
    let badge = if h >= 900 {
        "1080p"
    } else if h >= 600 {
        "720p"
    } else {
        "480p"
    };
    (w, h, badge)
}

fn resolve_terminal_box_vo(
    mode: crate::config::VideoDisplayMode,
    picker_is_kitty: bool,
    has_mpv_vo_kitty: bool,
    has_mpv_vo_tct: bool,
    term_px_w: u32,
    pane_px: Option<(u32, u32)>,
    gpu_overlay_supported: bool,
) -> (TerminalBoxVo, &'static str) {
    use crate::config::VideoDisplayMode;
    let use_shm = can_use_kitty_shm();
    let effective_mode = if mode == VideoDisplayMode::GpuSplitOverlay && !gpu_overlay_supported {
        VideoDisplayMode::TerminalBoxAuto
    } else {
        mode
    };
    match effective_mode {
        VideoDisplayMode::NativeWindow => (TerminalBoxVo::Off, ""),
        VideoDisplayMode::GpuSplitOverlay => (TerminalBoxVo::GpuOverlay, "GPU"),
        VideoDisplayMode::TerminalBoxAuto => {
            if picker_is_kitty && has_mpv_vo_kitty {
                let (w, h, fps, badge) = if use_shm {
                    let (pw, ph, b) = compute_pane_matched_kitty_res(pane_px, term_px_w);
                    (pw, ph, 30, b)
                } else {
                    (854, 480, 24, "480p")
                };
                (
                    TerminalBoxVo::Kitty {
                        width: w,
                        height: h,
                        fps,
                        use_shm,
                    },
                    badge,
                )
            } else if has_mpv_vo_tct {
                (
                    TerminalBoxVo::Tct {
                        cols: 100,
                        rows: 28,
                        fps: 20,
                    },
                    "TCT",
                )
            } else {
                (TerminalBoxVo::Off, "")
            }
        }
        VideoDisplayMode::TerminalBoxRetro => {
            if picker_is_kitty && has_mpv_vo_kitty {
                (
                    TerminalBoxVo::Kitty {
                        width: 240,
                        height: 135,
                        fps: 24,
                        use_shm,
                    },
                    "RETRO",
                )
            } else if has_mpv_vo_tct {
                (
                    TerminalBoxVo::Tct {
                        cols: 80,
                        rows: 22,
                        fps: 20,
                    },
                    "RETRO",
                )
            } else {
                (TerminalBoxVo::Off, "")
            }
        }
        VideoDisplayMode::TerminalBoxHalfblock => {
            if has_mpv_vo_tct {
                (
                    TerminalBoxVo::Tct {
                        cols: 100,
                        rows: 28,
                        fps: 20,
                    },
                    "TCT",
                )
            } else {
                (TerminalBoxVo::Off, "")
            }
        }
    }
}

async fn start_terminal_box_playback(
    video: &VideoItem,
    start_override: Option<f64>,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let prev_mode = state.config.video_display_mode;
    if !prev_mode.is_terminal_box() {
        state.config.video_display_mode = crate::config::VideoDisplayMode::TerminalBoxAuto;
    }
    start_nonblocking_playback_with_live_opts(
        video,
        start_override,
        false,
        false,
        false,
        state,
        pool,
        tx,
        client,
    )
    .await;
    state.config.video_display_mode = prev_mode;
}

async fn start_nonblocking_playback(
    video: &VideoItem,
    start_override: Option<f64>,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    start_nonblocking_playback_with_live_opts(
        video,
        start_override,
        false,
        false,
        false,
        state,
        pool,
        tx,
        client,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn start_nonblocking_playback_with_live_opts(
    video: &VideoItem,
    start_override: Option<f64>,
    force_from_start: bool,
    force_audio_radio: bool,
    force_audio_headless: bool,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let is_live = video.is_live_stream();
    state.live_playback.pending_reduce_resolution = false;
    state.live_playback.pending_quality_switch = None;
    state.live_playback.last_swift_buffer_hint_at = None;
    let quality = Quality::ALL
        .get(state.play_quality_idx)
        .copied()
        .unwrap_or(state.config.quality);
    let eff_quality = if force_audio_radio || force_audio_headless {
        Quality::AudioOnly
    } else if state.config.performance_mode.is_swift() {
        let swift_q = match state.live_playback.swift_target_height {
            0..=480 => Quality::P480,
            481..=720 => Quality::P720,
            721..=1080 => Quality::P1080,
            _ => Quality::P1440,
        };
        if let Some(net_cap) = state.config.network_mode.max_height_cap() {
            if net_cap <= 480 {
                Quality::P480
            } else if net_cap <= 720 {
                Quality::P720
            } else if net_cap <= 1080 && swift_q == Quality::P1440 {
                Quality::P1080
            } else {
                swift_q
            }
        } else {
            swift_q
        }
    } else {
        quality
    };
    let session_id = state.active_session_id.wrapping_add(1).max(1);
    let sock_path = ipc_socket_path(video.clean_id(), session_id);
    let start_pos = if is_live {
        None
    } else {
        start_override.or_else(|| {
            state.progress_map.get(&video.id).and_then(|(p, dur)| {
                if *dur > 10.0 && *p >= *dur - 8.0 {
                    None
                } else {
                    Some(*p)
                }
            })
        })
    };
    let local_file = if is_live {
        None
    } else {
        state
            .offline_paths
            .get(&video.id)
            .map(PathBuf::from)
            .filter(|p| p.exists())
    };

    // All available subtitle tracks are attached with language/title metadata via mpv IPC
    // (or via yt-dlp `write-sub` + `sub-langs=all` on the ytdl fallback path) so multi-subtitle
    // videos expose every language instead of a single unnamed `--sub-file` track.
    let sub_url: Option<String> = None;

    let cookies_path = state.config.cookies_path().ok();
    if let Some(ref cpath) = cookies_path {
        let _ = state.auth_vault.sync_isolated_cookie_jar(cpath);
    }

    let eff_master = state.config.effective_mastering();
    let ytdl_format = if force_audio_headless {
        state.config.music.audio_quality.ytdl_format().to_string()
    } else if is_live {
        eff_quality.ytdl_format_for_live_with_network(
            state.config.live_mode,
            state.config.dub_preference,
            &state.config.dub_lang,
            state.config.network_mode,
        )
    } else {
        eff_quality.ytdl_format_for_network_and_fps(
            state.config.dub_preference,
            &state.config.dub_lang,
            state.config.network_mode.effective_multistreams(
                state.config.audio_multistreams,
                state.config.performance_mode,
            ),
            eff_master.codec_priority,
            state.config.network_mode,
            state.config.max_fps_cap,
        )
    };

    let now_ts = now_unix();
    let clean_id = video.clean_id().to_string();
    let fresh_ladder = state
        .stream_ladder_cache
        .get(&video.id)
        .or_else(|| state.stream_ladder_cache.get(&clean_id))
        .filter(|l| l.is_fresh(now_ts))
        .cloned();
    let direct_stream = if !is_live && !force_audio_headless && local_file.is_none() {
        fresh_ladder.as_ref().and_then(|l| {
            l.select_best_pair(
                eff_quality,
                state.config.network_mode,
                eff_master.codec_priority,
                state.config.dub_preference,
                &state.config.dub_lang,
            )
        })
    } else {
        None
    };

    if !is_live
        && !force_audio_headless
        && local_file.is_none()
        && direct_stream.is_none()
    {
        let ck_res = cookies_path.clone();
        let vid_res = video.id.clone();
        let tx_res = tx.clone();
        let ipv4 = state.config.force_ipv4;
        tokio::spawn(async move {
            if let Some(lad) = resolve_stream_ladder(ck_res.as_deref(), &vid_res, ipv4).await {
                let _ = tx_res
                    .send(AppMessage::StreamLadderResolved {
                        video_id: vid_res,
                        ladder: lad,
                    })
                    .await;
            }
        });
    }

    let is_local = local_file.is_some();
    let stream_hint = direct_stream
        .as_ref()
        .map(|d| (d.height, d.fps, d.tbr_kbps));

    let picker_is_kitty = state
        .picker
        .as_ref()
        .is_some_and(|p| p.protocol_type == ProtocolType::Kitty);
    let font_size = state
        .picker
        .as_ref()
        .map(|p| (p.font_size.0.max(6), p.font_size.1.max(12)))
        .unwrap_or((10, 20));
    let (term_cols, term_rows) = crossterm::terminal::size().unwrap_or((160, 48));
    let term_rect = ratatui::layout::Rect::new(0, 0, term_cols, term_rows);
    let term_px_w = (term_cols as u32).saturating_mul(font_size.0 as u32);
    // Estimate the actual video viewport pixel size so Kitty SHM decodes/scales at exact pane sharpness
    let est_pane_px = {
        let mut probe = state.terminal_video.layout;
        if probe == crate::state::TerminalVideoLayout::Floating
            && state.terminal_video.width_pct >= 90
        {
            Some((term_px_w.min(1920), 1080))
        } else {
            let box_w_cells = if probe.is_split() {
                match probe {
                    crate::state::TerminalVideoLayout::SplitRight => {
                        ((term_cols as u32 * state.terminal_video.split_pct as u32) / 100)
                            .saturating_sub(2)
                    }
                    crate::state::TerminalVideoLayout::SplitBottom => {
                        let pane_h = ((term_rows as u32 * state.terminal_video.split_pct as u32)
                            / 100)
                            .saturating_sub(3);
                        let ph_px = pane_h.saturating_mul(font_size.1 as u32);
                        ((ph_px * 16) / 9) / (font_size.0 as u32).max(1)
                    }
                    crate::state::TerminalVideoLayout::Floating => term_cols as u32 / 2,
                }
            } else {
                ((term_cols as u32 * state.terminal_video.width_pct as u32) / 100)
                    .saturating_sub(2)
            };
            let _ = &mut probe;
            let pw = box_w_cells.saturating_mul(font_size.0 as u32);
            let ph = (pw * 9) / 16;
            Some((pw, ph))
        }
    };
    let pip_backend = crate::services::pip::detect_linux_pip_backend();
    let gpu_overlay_supported = matches!(
        pip_backend,
        crate::services::pip::LinuxPipBackend::Hyprland
            | crate::services::pip::LinuxPipBackend::Sway
    );
    if !force_audio_headless
        && !force_audio_radio
        && state.config.video_display_mode == crate::config::VideoDisplayMode::GpuSplitOverlay
        && !gpu_overlay_supported
    {
        let msg = match pip_backend {
            crate::services::pip::LinuxPipBackend::UnsupportedWayland(ref de) => {
                format!("GPU Split Overlay unsupported on {de} -> using Terminal Box")
            }
            _ => "GPU Split Overlay requires Hyprland/Sway -> using Terminal Box".to_string(),
        };
        state.show_toast(msg);
    }
    let deps = cached_dependencies();
    let (terminal_box_vo, terminal_box_badge) = if force_audio_headless || force_audio_radio {
        (TerminalBoxVo::Off, "")
    } else {
        resolve_terminal_box_vo(
            state.config.video_display_mode,
            picker_is_kitty,
            deps.has_mpv_vo_kitty,
            deps.has_mpv_vo_tct,
            term_px_w,
            est_pane_px,
            gpu_overlay_supported,
        )
    };
    let effective_ytdl_format = match terminal_box_vo {
        TerminalBoxVo::Kitty { width, .. } if width <= 260 && eff_quality != Quality::AudioOnly => {
            Quality::P480.ytdl_format_with_dub_and_codec(
                state.config.dub_preference,
                &state.config.dub_lang,
                false,
                eff_master.codec_priority,
            )
        }
        TerminalBoxVo::Kitty { height, .. } if height > 720 && eff_quality != Quality::AudioOnly => {
            // Honor user's quality choice up to 1080p for native 1080p SHM sharpness
            let cap_q = match eff_quality {
                Quality::P360 | Quality::P480 | Quality::P720 | Quality::P1080 => eff_quality,
                _ => Quality::P1080,
            };
            cap_q.ytdl_format_with_dub_and_codec(
                state.config.dub_preference,
                &state.config.dub_lang,
                false,
                eff_master.codec_priority,
            )
        }
        TerminalBoxVo::Kitty { height, .. } if height <= 480 && eff_quality != Quality::AudioOnly => {
            let cap_q = match eff_quality {
                Quality::P360 | Quality::P480 => eff_quality,
                _ => Quality::P480,
            };
            cap_q.ytdl_format_with_dub_and_codec(
                state.config.dub_preference,
                &state.config.dub_lang,
                false,
                eff_master.codec_priority,
            )
        }
        TerminalBoxVo::Kitty { .. } if eff_quality != Quality::AudioOnly => {
            let cap_q = match eff_quality {
                Quality::P360 | Quality::P480 | Quality::P720 => eff_quality,
                _ => Quality::P720,
            };
            cap_q.ytdl_format_with_dub_and_codec(
                state.config.dub_preference,
                &state.config.dub_lang,
                false,
                eff_master.codec_priority,
            )
        }
        TerminalBoxVo::Tct { .. } if eff_quality != Quality::AudioOnly => {
            Quality::P480.ytdl_format_with_dub_and_codec(
                state.config.dub_preference,
                &state.config.dub_lang,
                false,
                eff_master.codec_priority,
            )
        }
        // NativeWindow & GpuSplitOverlay both get full user-selected quality (up to 4K HDR)
        _ => ytdl_format,
    };

    let is_sprout = state.config.ui_mode.is_lite();
    let eff_perf_mode = if is_sprout && state.config.performance_mode == PerformanceMode::Manual {
        PerformanceMode::Balanced
    } else {
        state.config.performance_mode
    };

    let opts = PlayOptions {
        video_id: video.id.clone(),
        title: video.title.clone(),
        local_file,
        quality_format: effective_ytdl_format,
        cookies_path: cookies_path.clone(),
        mark_watched: state
            .auth_vault
            .active_account()
            .and_then(|a| a.active_profile())
            .is_none(),
        terminal_box: terminal_box_vo,
        start_pos,
        ipc_socket: Some(sock_path.clone()),
        subtitles_enabled: state.config.subtitles_enabled,
        sub_lang: Some(state.config.default_sub_lang.clone()),
        sub_url,
        sub_style: state.config.subtitle_style.clone(),
        shader_mode: if state.config.performance_mode.is_swift() {
            VideoShaderMode::Off
        } else {
            state.config.shader_mode
        },
        mastering_profile: VideoMasteringProfile::from_metadata(video.duration, &video.title),
        performance_mode: eff_perf_mode,
        manual_mastering: eff_master,
        motion_mode: state.config.motion_mode,
        dub_preference: state.config.dub_preference,
        dub_lang: state.config.dub_lang.clone(),
        audio_multistreams: state.config.audio_multistreams,
        audio_loudnorm: if force_audio_headless {
            false
        } else {
            state.config.audio_loudnorm
        },
        audio_filter_chain: if force_audio_headless {
            if state.music.karaoke.session_active {
                let k_dsp = KaraokeAudioDsp {
                    vocal_mode: state.music.karaoke.vocal_mode,
                    pitch_semitones: state.music.karaoke.pitch_semitones,
                    speed_pct: state.music.karaoke.speed_pct,
                };
                build_karaoke_audio_filter_chain(&state.config.music, &k_dsp)
            } else {
                build_music_audio_filter_chain(&state.config.music)
            }
        } else {
            build_mpv_audio_filter_chain(
                state.config.active_audio_eq_bands(),
                state.config.audio_eq_preamp_db,
                false,
                state.config.audio_channel_mode,
                state.config.audio_voice_highpass,
                state.config.audio_loudnorm,
            )
        },
        is_live,
        live_mode: state.config.live_mode,
        live_from_start: force_from_start,
        live_auto_catchup: state.config.live_auto_catchup,
        network_mode: state.config.network_mode,
        force_ipv4: state.config.force_ipv4,
        picture: if is_sprout {
            PictureGrade::default()
        } else {
            state.config.picture.active_grade()
        },
        picture_preset: if is_sprout {
            crate::config::PicturePreset::Neutral
        } else {
            state.config.picture.preset
        },
        audio_eq_preset: state.config.audio_eq_preset,
        content_profile: if is_sprout {
            None
        } else {
            state.studio.active_profile.or(state.config.active_content_profile)
        },
        is_sprout,
        direct_stream,
        http_proxy: resolve_mpv_http_proxy_arg(state),
        ytdl_proxy: services::proxy::resolve_mpv_proxy_with_env(&state.config.proxy),
        no_proxy: if state.config.proxy.enabled && state.config.proxy.scope.includes_mpv() {
            let np = state.config.proxy.no_proxy.trim();
            (!np.is_empty()).then(|| np.to_string())
        } else {
            None
        },
        log_file: Config::mpv_last_log_path().ok(),
        debug_logging: state.debug_mode,
        suppress_external_mpv_scripts: state.mpris_handle.is_some()
            && (force_audio_headless || api::player::detect_mpv_mpris_script()),
        wayland_compat_tier: state.wayland_compat_tier,
        gpu_backend: state.config.gpu_backend,
        disable_colorspace_hint: api::player::is_hyprland_session()
            || state.wayland_compat_tier >= api::player::WaylandCompatTier::SafeColorSurface
            || state.config.gpu_backend == crate::config::GpuBackendPreference::SafeWayland,
        auto_fullscreen: if force_audio_headless {
            false
        } else {
            state.config.auto_fullscreen
        },
        auto_pip: if force_audio_headless {
            false
        } else {
            state.config.auto_pip
        },
        audio_headless: force_audio_headless,
        music_replaygain: force_audio_headless
            && state.config.music.normalization == crate::config::MusicNormMode::ReplayGain,
        loading_art_dir: if eff_quality != Quality::AudioOnly && !force_audio_headless {
            crate::services::loading_art::ensure_y2k_portrait_pack()
                .map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        },
        loading_variant_idx: if eff_quality != Quality::AudioOnly && !force_audio_headless {
            crate::services::loading_art::next_loading_variant_index()
        } else {
            0
        },
        loading_channel: video.display_uploader().to_string(),
        loading_quality: match eff_quality {
            Quality::Best => "BEST",
            Quality::P2160 => "4K",
            Quality::P1440 => "1440P",
            Quality::P1080 => "1080P",
            Quality::P720 => "720P",
            Quality::P480 => "480P",
            Quality::P360 => "360P",
            Quality::AudioOnly => "AUDIO",
        }
        .to_string(),
    };

    let is_music_category = state
        .categories
        .get(state.active_category)
        .is_some_and(|(c, _)| *c == Category::Music);
    let is_terminal_box = opts.terminal_box.is_active();
    let track_owned_lifetime =
        force_audio_headless || force_audio_radio || is_music_category || is_terminal_box;
    if track_owned_lifetime || state.terminal_video.active {
        if state.terminal_video.active {
            state.terminal_video.stop_session();
        }
        terminate_owned_player_processes();
    }

    match spawn_player(&opts) {
        Ok(Some(mut child)) => {
            let player_pid = child.id();
            let launched_args = api::player::build_mpv_args(&opts);
            let source_kind = if opts.audio_headless {
                "Audio Headless"
            } else if opts.local_file.is_some() {
                "Local File"
            } else if opts.is_live {
                "YouTube Live"
            } else if video.is_shorts() {
                "YouTube Short"
            } else if opts.direct_stream.is_some() {
                "YouTube VOD (DirectStream)"
            } else {
                "YouTube VOD (ytdl_hook)"
            };
            let caps = services::platform::detect_player_capabilities();
            let dev = services::platform::detect_device_profile();
            let eff_gpu_api = launched_args
                .iter()
                .find_map(|a| a.strip_prefix("--gpu-api="))
                .unwrap_or_else(|| caps.effective_gpu_api(dev));
            let eff_vo = launched_args
                .iter()
                .find_map(|a| a.strip_prefix("--vo="))
                .unwrap_or_else(|| caps.effective_vo());
            let eff_hwdec = launched_args
                .iter()
                .find_map(|a| a.strip_prefix("--hwdec="))
                .unwrap_or("auto");
            services::diagnostics::record_playback_launch(
                session_id,
                source_kind,
                opts.performance_mode.label(),
                eff_vo,
                eff_gpu_api,
                eff_hwdec,
                opts.wayland_compat_tier.label(),
                opts.gpu_backend.label(),
                &launched_args,
            );
            services::diagnostics::log_info(
                "PLAY",
                &format!(
                    "Launched mpv (pid={:?}, source={}, mode={}, vo={}, gpu_api={}, tier={}, audio_headless={}, debug={})",
                    player_pid,
                    source_kind,
                    opts.performance_mode.label(),
                    eff_vo,
                    eff_gpu_api,
                    opts.wayland_compat_tier.label(),
                    opts.audio_headless,
                    opts.debug_logging
                ),
            );
            if track_owned_lifetime {
                if let Some(pid) = player_pid {
                    register_owned_player_process(pid, Some(sock_path.clone()));
                }
            }
            if !opts.audio_headless && !is_terminal_box {
                spawn_linux_front_task(
                    opts.auto_pip,
                    opts.auto_fullscreen,
                    state.live_playback.pip_corner_idx,
                    player_pid,
                    Some(tx.clone()),
                );
            }
            let tx_watch = tx.clone();
            let stdout_pipe = child.stdout.take();
            let stderr_pipe = child.stderr.take();
            let watch_pid = player_pid;

            // In Terminal Box / GPU Split Overlay mode, initialize the isolated session FIRST
            // so a closing previous session can NEVER poison or prematurely close this video box.
            let watch_stdout = if opts.terminal_box.is_gpu_overlay() {
                state.active_session_id = session_id;
                state.terminal_video.start_gpu_overlay_session(
                    session_id,
                    video.clone(),
                    player_pid,
                    terminal_box_badge.to_string(),
                );
                // Immediately compute initial viewport & snap borderless GPU mpv into it on map
                let init_box = state
                    .terminal_video
                    .compute_split_areas(term_rect)
                    .map(|(_, _, vid)| vid)
                    .or_else(|| state.terminal_video.compute_rect(term_rect, font_size));
                if let Some(br) = init_box {
                    let inner_vp = ratatui::layout::Rect::new(
                        br.x.saturating_add(1),
                        br.y.saturating_add(1),
                        br.width.saturating_sub(2),
                        br.height.saturating_sub(3),
                    );
                    let init_vp = if state.terminal_video.layout.is_split() {
                        crate::ui::components::cover::fit_centered_rect(inner_vp, 16, 9, font_size)
                    } else {
                        inner_vp
                    };
                    state.terminal_video.last_overlay_rect = Some(init_vp);
                    state.terminal_video.last_overlay_visible = Some(true);
                    state.terminal_video.last_overlay_sync = Some(Instant::now());
                    let handle = tokio::spawn(async move {
                        let _ = crate::services::pip::sync_gpu_overlay_window(
                            player_pid,
                            term_rect,
                            Some(init_vp),
                            true,
                        )
                        .await;
                    });
                    state.terminal_video.replace_overlay_sync(handle.abort_handle());
                }
                stdout_pipe
            } else if opts.terminal_box.is_piped_terminal() {
                state.active_session_id = session_id;
                let fresh_slot = state.terminal_video.start_session(
                    session_id,
                    video.clone(),
                    opts.terminal_box.is_kitty(),
                    terminal_box_badge.to_string(),
                );
                if let Some(out_stream) = stdout_pipe {
                    let (tct_cols, tct_rows) = match opts.terminal_box {
                        TerminalBoxVo::Tct { cols, rows, .. } => (cols, rows),
                        _ => (100, 28),
                    };
                    let abort = spawn_terminal_video_reader(
                        out_stream,
                        opts.terminal_box.is_kitty(),
                        tct_cols,
                        tct_rows,
                        fresh_slot,
                    );
                    state.terminal_video.attach_reader(abort);
                }
                None
            } else {
                stdout_pipe
            };

            // Commit session ownership and enqueue `PlaybackStarted` BEFORE spawning `tx_watch`
            // or awaiting SQLite history writes, so an instant mpv crash (<100ms) can never race
            // ahead of `PlaybackStarted` and have its fallback dropped or clobbered.
            state.active_session_id = session_id;
            if force_audio_headless {
                state.music.active_audio_session_id = Some(session_id);
            } else {
                state.music.active_audio_session_id = None;
            }
            let _ = tx
                .send(AppMessage::PlaybackStarted {
                    video_id: video.id.clone(),
                    title: video.title.clone(),
                    session_id,
                    sock_path: sock_path.clone(),
                    stream_hint,
                    is_local,
                    player_pid,
                })
                .await;

            let is_wayland_session = cfg!(target_os = "linux")
                && (std::env::var_os("WAYLAND_DISPLAY").is_some()
                    || std::env::var("XDG_SESSION_TYPE")
                        .is_ok_and(|v| v.eq_ignore_ascii_case("wayland")));
            let used_direct_stream = opts.direct_stream.is_some();
            let current_wayland_tier = opts.wayland_compat_tier;
            let next_wayland_tier = if is_wayland_session
                && !opts.audio_headless
                && !opts.terminal_box.is_piped_terminal()
            {
                current_wayland_tier.next_fallback_for(opts.gpu_backend)
            } else {
                None
            };
            let watch_log_file = opts.log_file.clone();
            let retry_video = video.clone();
            let retry_start = start_pos;
            let retry_force_from_start = force_from_start;
            let launch_started = std::time::Instant::now();
            tokio::spawn(async move {
                let (out_ring, err_ring) =
                    tokio::join!(read_pipe_ring(watch_stdout), read_pipe_ring(stderr_pipe));
                if let Ok(status) = child.wait().await {
                    let elapsed_ms = launch_started.elapsed().as_millis() as u64;
                    if let Some(pid) = watch_pid {
                        unregister_owned_player_process(pid);
                    }
                    let mut combined = String::new();
                    if !out_ring.is_empty() {
                        combined.push_str(&String::from_utf8_lossy(&out_ring));
                    }
                    if !err_ring.is_empty() {
                        if !combined.is_empty() && !combined.ends_with('\n') {
                            combined.push('\n');
                        }
                        combined.push_str(&String::from_utf8_lossy(&err_ring));
                    }
                    // On early exits (< 15s), also inspect mpv-last.log so libplacebo/Vulkan
                    // errors logged to file are never missed by crash classification or recovery.
                    if elapsed_ms < 15_000 {
                        if let Some(ref lp) = watch_log_file {
                            let tail = services::diagnostics::read_log_tail(lp, 60);
                            if !tail.is_empty() {
                                if !combined.is_empty() && !combined.ends_with('\n') {
                                    combined.push('\n');
                                }
                                combined.push_str(&tail.join("\n"));
                            }
                        }
                    }
                    services::diagnostics::record_playback_exit(
                        session_id,
                        status.code(),
                        elapsed_ms,
                        &combined,
                    );
                    let exit_reason = services::diagnostics::extract_mpv_exit_reason(&combined)
                        .unwrap_or_else(|| "none".to_string());
                    services::diagnostics::log_info(
                        "MPV",
                        &format!(
                            "mpv exited (code={:?}, lifetime={:.2}s, tier={}, reason={})",
                            status.code(),
                            elapsed_ms as f64 / 1000.0,
                            current_wayland_tier.label(),
                            exit_reason
                        ),
                    );
                    if let Some(next_tier) = next_wayland_tier {
                        if elapsed_ms < 15_000
                            && api::player::is_wayland_color_surface_crash_with_elapsed(
                                &combined,
                                Some(elapsed_ms),
                            )
                        {
                            let hard_protocol_error =
                                api::player::is_hard_wayland_protocol_error(&combined);
                            let _ = tx_watch
                                .send(AppMessage::WaylandSurfaceCrashFallback {
                                    video: retry_video,
                                    start_pos: retry_start,
                                    force_from_start: retry_force_from_start,
                                    session_id,
                                    next_tier,
                                    hard_protocol_error,
                                })
                                .await;
                            return;
                        }
                    }
                    if used_direct_stream && status.code() == Some(2) && elapsed_ms < 12_000 {
                        let _ = tx_watch
                            .send(AppMessage::DirectStreamPlaybackFailed {
                                video: retry_video,
                                start_pos: retry_start,
                                session_id,
                            })
                            .await;
                    } else if let Some(msg) = classify_player_crash_stderr(&combined, status.code()) {
                        services::diagnostics::log_error("MPV", &msg);
                        let _ = tx_watch.send(AppMessage::ShowToast(msg)).await;
                    }
                }
            });
            let ts = now_unix();
            let _ = touch_watch_history(pool, Some(video), &video.id, ts).await;
            state.mark_video_watched(video);
            if video.is_live_stream() {
                if state.live_chat.active && state.live_chat.is_for_video(&video.id) {
                    push_overlay_live_chat_state_to_mpv(state);
                } else {
                    start_live_chat_for_video(&video.id, state.live_chat.mode, state, tx, client);
                }
            } else {
                maybe_stop_unused_live_chat(state);
            }

            if let Some((_, hist_list)) = state
                .categories
                .iter()
                .find(|(c, _)| *c == Category::History)
            {
                let _ = batch_upsert_feed(pool, HISTORY, hist_list, ts).await;
            }
            let rec_len = if let Some((_, rec_list)) = state
                .categories
                .iter()
                .find(|(c, _)| *c == Category::Recommended)
            {
                let _ = batch_upsert_feed(pool, RECOMMENDED, rec_list, ts).await;
                rec_list.len()
            } else {
                usize::MAX
            };
            if rec_len < 12 && !state.is_fetching_more && !state.config.network_mode.is_congested() {
                maybe_trigger_infinite_scroll_for(
                    Category::Recommended,
                    state,
                    pool,
                    tx,
                    client,
                    false,
                );
            }

            let sess_sync = state.auth_vault.active_account().cloned();
            if sess_sync.is_none() {
                let vid_sync = video.id.clone();
                let dur_sync = video.duration.map(|d| d as f64);
                let start_sync = start_pos.unwrap_or(0.0);
                let c_sync = client.clone();
                let cpath_sync = cookies_path.clone();
                tokio::spawn(async move {
                    let _ = report_youtube_watch_progress(
                        &c_sync,
                        None,
                        cpath_sync.as_deref(),
                        &vid_sync,
                        start_sync,
                        start_sync,
                        dur_sync,
                        true,
                    )
                    .await;
                });
            }

            if force_audio_headless {
                state.show_toast(format!("▸ Playing: {}", video.title));
            } else if force_audio_radio {
                state.show_toast("Live Radio (Audio-Only)");
            }

            {
                let has_detail_sb = !is_live
                    && !state.detail_sponsor_segments.is_empty()
                    && state
                        .detail_video
                        .as_ref()
                        .map(|v| v.id == video.id)
                        .unwrap_or(false);
                let sb_segs = if has_detail_sb {
                    filter_segments_for_config(
                        &state.detail_sponsor_segments,
                        &state.config,
                        Some(video.display_uploader()),
                    )
                } else {
                    Vec::new()
                };
                let sponsorblock_fetch = if !has_detail_sb
                    && !is_live
                    && !force_audio_headless
                    && state.config.sponsorblock_mode != SponsorBlockMode::Off
                    && !state.config.is_channel_whitelisted(video.display_uploader())
                {
                    Some((
                        client.clone(),
                        state.config.sponsorblock_mode,
                        state.config.skip_outro,
                    ))
                } else {
                    None
                };

                spawn_mpv_ipc_monitor(IpcMonitorConfig {
                    session_id,
                    video_id: video.id.clone(),
                    channel_id: video.channel_id.clone(),
                    channel_name: video.display_uploader().to_string(),
                    duration_hint_secs: video.duration.unwrap_or(0) as f64,
                    initial_pos_secs: start_pos.unwrap_or(0.0),
                    is_live,
                    sock_path,
                    pool: pool.clone(),
                    tx: tx.clone(),
                    skip_segments: sb_segs,
                    sponsorblock_fetch,
                    sponsor_osd_toast: state.config.sponsorblock_osd_toast,
                    youtube_tracking: sess_sync.map(|s| (client.clone(), s)),
                    mpv_pid: player_pid,
                });
            }
        }
        Ok(None) => {}
        Err(e) => {
            state.show_toast(format!("[!] {}", e));
        }
    }
}

/// Fetch one top-level YouTube Music section (`Home`, `Library`, `Liked`, `Charts`, or `Search`).
fn ensure_music_section_loaded(
    section: YtmSection,
    force: bool,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if section == YtmSection::Browse || section == YtmSection::Karaoke {
        return;
    }
    if !force && state.music.page_slot_mut(section).is_some() {
        return;
    }
    if section == YtmSection::Search && state.music.search_query.trim().is_empty() {
        return;
    }

    state.music.loading = true;
    state.music.loading_label = section.label().to_string();
    state.music.error = None;

    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_m = tx.clone();
    let query = state.music.search_query.clone();
    let filter = state.music.search_filter;

    tokio::spawn(async move {
        let res = match section {
            YtmSection::Home => fetch_ytm_home(&c, sess.as_ref(), None).await,
            YtmSection::Library => {
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_library_landing", None, None).await
            }
            YtmSection::Liked => {
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_liked_videos", None, None).await
            }
            YtmSection::Charts => {
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_charts", None, None).await
            }
            YtmSection::Search => fetch_ytm_search(&c, sess.as_ref(), &query, filter, None).await,
            YtmSection::Browse | YtmSection::Karaoke => return,
        };
        match res {
            Ok(page) => {
                let _ = tx_m
                    .send(AppMessage::MusicPageLoaded {
                        section,
                        append: false,
                        page,
                        title: None,
                    })
                    .await;
            }
            Err(e) => {
                let _ = tx_m
                    .send(AppMessage::MusicPageFailed {
                        section,
                        error: e.to_string(),
                    })
                    .await;
            }
        }
    });
}

fn ensure_music_tab_loaded(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    ensure_music_section_loaded(state.music.section, false, state, tx, client);
    if state.music.library_page.is_none()
        && state.music.section != YtmSection::Library
        && state.auth_vault.active_account().is_some()
    {
        let c = client.clone();
        let sess = state.auth_vault.active_account().cloned();
        let tx_m = tx.clone();
        tokio::spawn(async move {
            if let Ok(page) =
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_library_landing", None, None).await
            {
                let _ = tx_m
                    .send(AppMessage::MusicPageLoaded {
                        section: YtmSection::Library,
                        append: false,
                        page,
                        title: None,
                    })
                    .await;
            }
        });
    }
}

/// Generous runaway safety ceiling (~50,000 tracks) so every real YouTube Music playlist
/// (up to YouTube's 5,000-track limit and beyond) loads completely without an artificial cap.
const MAX_POPUP_AUTO_PAGES: usize = 500;

fn spawn_album_popup_more(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) -> bool {
    if state.music.album_popup.loading || state.music.album_popup.loading_more {
        return false;
    }
    let Some(tok) = state
        .music
        .album_popup
        .page
        .as_ref()
        .and_then(|p| p.continuation.clone())
        .filter(|t| !t.is_empty())
    else {
        return false;
    };
    if !state.music.album_popup.seen_continuations.insert(tok.clone()) {
        if let Some(p) = state.music.album_popup.page.as_mut() {
            p.continuation = None;
        }
        return false;
    }
    state.music.album_popup.loading_more = true;
    let browse_id = state.music.album_popup.browse_id.clone();
    let generation = state.music.album_popup.load_generation;
    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_m = tx.clone();
    tokio::spawn(async move {
        match fetch_ytm_browse(&c, sess.as_ref(), &browse_id, None, Some(&tok)).await {
            Ok(page) => {
                let _ = tx_m
                    .send(AppMessage::MusicAlbumPopupMoreLoaded {
                        browse_id,
                        generation,
                        page,
                    })
                    .await;
            }
            Err(e) => {
                let _ = tx_m
                    .send(AppMessage::MusicAlbumPopupMoreFailed {
                        browse_id,
                        generation,
                        error: e.to_string(),
                    })
                    .await;
            }
        }
    });
    true
}

fn maybe_load_more_album_popup(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if state.music.album_popup.loading || state.music.album_popup.loading_more {
        return;
    }
    let Some(p) = state.music.album_popup.page.as_ref() else {
        return;
    };
    if !p.continuation.as_deref().is_some_and(|c| !c.is_empty()) {
        return;
    }
    let total = ui::music::popup_nav_rows_filtered(
        p,
        state.music.album_popup.section_filter,
        80,
        &state.music.album_popup.filter_query,
    )
    .1;
    if total > 0 && state.music.album_popup.cursor + 15 >= total {
        spawn_album_popup_more(state, tx, client);
    }
}

fn spawn_music_section_more(
    section: YtmSection,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if section == YtmSection::Browse || section == YtmSection::Karaoke {
        return;
    }
    if state.music.loading_more_sections.contains(&section) {
        return;
    }
    let Some(tok) = state
        .music
        .page_slot_mut(section)
        .as_ref()
        .and_then(|p| p.continuation.clone())
        .filter(|t| !t.is_empty())
    else {
        return;
    };
    let seen = state
        .music
        .seen_section_continuations
        .entry(section)
        .or_default();
    if !seen.insert(tok.clone()) {
        if let Some(p) = state.music.page_slot_mut(section).as_mut() {
            p.continuation = None;
        }
        return;
    }
    state.music.loading_more_sections.insert(section);

    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_m = tx.clone();
    let query = state.music.search_query.clone();
    let filter = state.music.search_filter;
    tokio::spawn(async move {
        let res = match section {
            YtmSection::Home => fetch_ytm_home(&c, sess.as_ref(), Some(&tok)).await,
            YtmSection::Library => {
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_library_landing", None, Some(&tok))
                    .await
            }
            YtmSection::Liked => {
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_liked_videos", None, Some(&tok)).await
            }
            YtmSection::Charts => {
                fetch_ytm_browse(&c, sess.as_ref(), "FEmusic_charts", None, Some(&tok)).await
            }
            YtmSection::Search => {
                fetch_ytm_search(&c, sess.as_ref(), &query, filter, Some(&tok)).await
            }
            YtmSection::Browse | YtmSection::Karaoke => return,
        };
        match res {
            Ok(page) => {
                let _ = tx_m
                    .send(AppMessage::MusicPageLoaded {
                        section,
                        append: true,
                        page,
                        title: None,
                    })
                    .await;
            }
            Err(e) => {
                let _ = tx_m
                    .send(AppMessage::MusicPageFailed {
                        section,
                        error: e.to_string(),
                    })
                    .await;
            }
        }
    });
}

fn maybe_load_more_music_section(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let sec = state.music.section;
    if matches!(sec, YtmSection::Browse | YtmSection::Karaoke) {
        return;
    }
    let total = state.music.selectable_items().len();
    if total > 0 && state.music.cursor + 12 >= total {
        spawn_music_section_more(sec, state, tx, client);
    }
}

fn maybe_load_more_up_next(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if !state.config.music.autoplay_mix || state.music.queue_loading_more {
        return;
    }
    if state.music.queue.is_empty() || state.music.queue_index + 3 < state.music.queue.len() {
        return;
    }
    let Some(tok) = state
        .music
        .queue_continuation
        .clone()
        .filter(|t| !t.is_empty())
    else {
        return;
    };
    let Some(cur) = state.music.current_track().cloned() else {
        return;
    };
    state.music.queue_loading_more = true;
    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_u = tx.clone();
    let vid = cur.video_id;
    let pl_id = cur.playlist_id;
    tokio::spawn(async move {
        let q = match fetch_ytm_up_next(&c, sess.as_ref(), &vid, pl_id.as_deref(), Some(&tok)).await
        {
            Ok(q) => q,
            Err(_) => crate::api::ytmusic::YtmUpNextQueue::default(),
        };
        let _ = tx_u
            .send(AppMessage::MusicUpNextMoreLoaded {
                video_id: vid,
                queue: q,
            })
            .await;
    });
}

fn open_music_album_popup(
    title: String,
    browse_id: String,
    params: Option<String>,
    push_history: bool,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if push_history {
        if let Some(prev_page) = state.music.album_popup.page.clone() {
            state
                .music
                .album_popup
                .history
                .push(crate::state::YtmPopupHistoryEntry {
                    title: state.music.album_popup.title.clone(),
                    browse_id: state.music.album_popup.browse_id.clone(),
                    params: state.music.album_popup.params.clone(),
                    page: prev_page,
                    section_filter: state.music.album_popup.section_filter,
                    cursor: state.music.album_popup.cursor,
                    scroll: state.music.album_popup.scroll,
                    filter_query: state.music.album_popup.filter_query.clone(),
                });
        }
    } else {
        state.music.album_popup.history.clear();
    }

    state.music.album_popup.load_generation =
        state.music.album_popup.load_generation.wrapping_add(1);
    let generation = state.music.album_popup.load_generation;
    state.music.album_popup.title = title.clone();
    state.music.album_popup.browse_id = browse_id.clone();
    state.music.album_popup.params = params.clone();
    state.music.album_popup.page = None;
    state.music.album_popup.loading = true;
    state.music.album_popup.loading_more = false;
    state.music.album_popup.auto_pages_loaded = 0;
    state.music.album_popup.seen_continuations.clear();
    state.music.album_popup.error = None;
    state.music.album_popup.cursor = 0;
    state.music.album_popup.scroll = 0;
    state.music.album_popup.last_click = None;
    state.music.album_popup.section_filter = YtmArtistSectionTab::All;
    state.music.album_popup.filter_query.clear();
    state.music.album_popup.filter_editing = false;
    state.music.last_opened_collection = Some((title.clone(), browse_id.clone(), params.clone()));
    state.overlay = ActiveOverlay::MusicAlbum;
    state.kitty_flush_needed = true;

    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_m = tx.clone();
    tokio::spawn(async move {
        match fetch_ytm_browse(&c, sess.as_ref(), &browse_id, params.as_deref(), None).await {
            Ok(page) => {
                let _ = tx_m
                    .send(AppMessage::MusicAlbumPopupLoaded {
                        browse_id,
                        generation,
                        title,
                        page,
                    })
                    .await;
            }
            Err(e) => {
                let _ = tx_m
                    .send(AppMessage::MusicAlbumPopupFailed {
                        browse_id,
                        generation,
                        error: e.to_string(),
                    })
                    .await;
            }
        }
    });
}

fn prepare_popup_queue(
    page: &YtmPage,
    popup_browse_id: &str,
    pid_override: Option<&str>,
) -> Vec<YtmTrack> {
    let mut q = page.tracks.to_vec();
    let fallback_artist = if page.is_artist_profile {
        page.header_title.as_deref()
    } else {
        page.header_artist.as_deref()
    };
    let album_bid = (!page.is_artist_profile && popup_browse_id.starts_with("MPREb"))
        .then(|| popup_browse_id.to_string());
    let album_title = if album_bid.is_some()
        || (!page.is_artist_profile
            && (page.header_year.is_some()
                || page.header_subtitle.as_deref().is_some_and(|s| {
                    let low = s.to_ascii_lowercase();
                    low.starts_with("album") || low.starts_with("ep") || low.starts_with("single")
                })))
    {
        page.header_title.clone()
    } else {
        None
    };

    for tr in &mut q {
        if tr.playlist_id.is_none() {
            if let Some(pid) = pid_override {
                tr.playlist_id = Some(pid.to_string());
            }
        }
        if tr.artist.trim().is_empty() {
            if let Some(art) = fallback_artist {
                tr.artist = art.to_string();
            }
        }
        if tr.artist_browse_id.is_none() {
            tr.artist_browse_id = page.header_artist_browse_id.clone();
        }
        if tr.album.is_none() {
            tr.album = album_title.clone();
        }
        if tr.album_browse_id.is_none() {
            tr.album_browse_id = album_bid.clone();
        }
    }
    q
}

fn music_grid_cols(state: &AppState) -> usize {
    let total_w = crossterm::terminal::size().map(|(w, _)| w).unwrap_or(120);
    let dims = ui::music::music_layout_dims(total_w, state.music.right_drawer_open);
    ui::music::spotify_grid_cols(dims.stage_w.saturating_sub(2), state.config.music.grid_size)
}

fn go_back_music(state: &mut AppState) {
    if let Some((prev_sec, prev_title, prev_page)) = state.music.browse_stack.pop() {
        state.music.section = prev_sec;
        if prev_sec == YtmSection::Browse {
            state.music.browse_title = prev_title;
            state.music.browse_page = Some(prev_page);
        } else {
            *state.music.page_slot_mut(prev_sec) = Some(prev_page);
        }
        state.music.cursor = 0;
        state.music.scroll = 0;
        state.music.error = None;
    } else if state.music.section == YtmSection::Browse {
        state.music.section = YtmSection::Home;
        state.music.cursor = 0;
        state.music.scroll = 0;
    }
}

fn submit_music_search(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if state.music.search_query.trim().is_empty() {
        return;
    }
    state.music.section = YtmSection::Search;
    state.music.search_page = None;
    state.music.cursor = 0;
    state.music.scroll = 0;
    ensure_music_section_loaded(YtmSection::Search, true, state, tx, client);
}

fn shelf_item_to_video_item(tr: &YtmTrack) -> VideoItem {
    VideoItem {
        id: tr.video_id.clone(),
        title: if tr.artist.is_empty() {
            tr.title.clone()
        } else {
            format!("{} — {}", tr.title, tr.artist)
        },
        uploader: (!tr.artist.is_empty()).then(|| tr.artist.clone()),
        channel_id: tr.artist_browse_id.clone(),
        duration: tr.duration_secs,
        ..Default::default()
    }
}

async fn play_music_track_at(
    queue_idx: usize,
    start_pos_override: Option<f64>,
    fetch_mix: bool,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    play_music_track_at_inner(
        queue_idx,
        start_pos_override,
        fetch_mix,
        false,
        state,
        pool,
        tx,
        client,
    )
    .await;
}

pub(crate) async fn play_music_track_for_karaoke(
    queue_idx: usize,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    play_music_track_at_inner(queue_idx, None, false, true, state, pool, tx, client).await;
}

#[allow(clippy::too_many_arguments)]
async fn play_music_track_at_inner(
    queue_idx: usize,
    start_pos_override: Option<f64>,
    fetch_mix: bool,
    from_karaoke: bool,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(track) = state.music.queue.get(queue_idx).cloned() else {
        return;
    };
    if !from_karaoke {
        state.music.karaoke.session_active = false;
        state.music.karaoke.fullscreen = false;
        state.music.karaoke.active_item_id = None;
        state.music.karaoke.tap_sync_active = false;
        state.music.karaoke.intermission_next_idx = None;
        state.music.karaoke.intermission_deadline = None;
        state.music.karaoke.intermission_paused = false;
    }
    state.music.queue_index = queue_idx;
    state.music.queue_cursor = queue_idx;
    state.music.preview_item = None;
    state.music.up_next_manual_scroll = false;
    state.music.up_next_scroll = 0;
    state.music.lyrics_manual_scroll = false;
    state.music.lyrics_scroll = 0;
    state.music.lyrics = None;
    state.music.lyrics_browse_id = None;
    state.music.lyrics_loading = false;
    state.kitty_flush_needed = true;
    state.live_playback.paused = false;
    state.live_playback.is_live_stream = false;

    // Strictly honor the user's [ Audio ] / [ Video ] mode toggle: even music videos (OMV/UGC)
    // in playlists play windowless audio-only when [ Audio ] (`video_mode == false`) is selected.
    let is_video = state.music.video_mode && !from_karaoke;
    let want_headless = !is_video;
    let can_gapless_ipc = want_headless
        && state.config.music.gapless_audio
        && start_pos_override.is_none()
        && state.has_live_ipc()
        && state.music.active_audio_session_id == Some(state.active_session_id);

    if can_gapless_ipc {
        let title_str = if track.artist.is_empty() {
            track.title.clone()
        } else {
            format!("{} — {}", track.title, track.artist)
        };
        let url = youtube_watch_url(&track.video_id);
        let sent = state.send_player_cmd(PlayerCommand::SwitchAudioTrack {
            url,
            title: title_str.clone(),
            video_id: track.video_id.clone(),
            ytdl_format: Some(state.config.music.audio_quality.ytdl_format().to_string()),
        });
        if sent {
            state.active_playback_video_id = Some(track.video_id.clone());
            state.active_playback_title = Some(title_str);
            state.active_playback_pos = 0.0;
            state.active_playback_dur = track.duration_secs.unwrap_or(0) as f64;
            state.active_playback_synced_at = None;
            state.live_playback.paused = false;
            state.live_playback.is_live_stream = false;
            let vid_item = shelf_item_to_video_item(&track);
            let _ = touch_watch_history(pool, Some(&vid_item), &vid_item.id, now_unix()).await;
            if !from_karaoke {
                apply_music_audio_filter_chain(state);
            }
            sync_mpris_state(state);
            state.show_toast(format!("▸ Now Playing: {}", track.title));
        } else {
            let vid_item = shelf_item_to_video_item(&track);
            start_nonblocking_playback_with_live_opts(
                &vid_item,
                Some(start_pos_override.unwrap_or(0.0)),
                true,
                false,
                want_headless,
                state,
                pool,
                tx,
                client,
            )
            .await;
            state.live_playback.paused = false;
        }
    } else {
        if state.has_live_ipc() {
            state.send_player_cmd(PlayerCommand::Stop);
        }
        if state.terminal_video.active {
            state.terminal_video.stop_session();
        }
        terminate_owned_player_processes();
        let vid_item = shelf_item_to_video_item(&track);
        start_nonblocking_playback_with_live_opts(
            &vid_item,
            Some(start_pos_override.unwrap_or(0.0)),
            start_pos_override.is_none(),
            false,
            want_headless,
            state,
            pool,
            tx,
            client,
        )
        .await;
        state.live_playback.paused = false;
    }

    // Fetch Up Next mix / Lyrics metadata for the newly started track
    let c = client.clone();
    let sess = state.auth_vault.active_account().cloned();
    let tx_u = tx.clone();
    let vid = track.video_id.clone();
    let pl_id = if fetch_mix && state.config.music.autoplay_mix {
        track.playlist_id.clone()
    } else {
        None
    };
    tokio::spawn(async move {
        if let Ok(q) = fetch_ytm_up_next(&c, sess.as_ref(), &vid, pl_id.as_deref(), None).await {
            let _ = tx_u
                .send(AppMessage::MusicUpNextLoaded {
                    video_id: vid,
                    queue: q,
                })
                .await;
        }
    });
}

async fn activate_music_item(
    idx: usize,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let items = state.music.selectable_items();
    let Some(item) = items.get(idx).cloned() else {
        return;
    };
    state.music.cursor = idx;
    state.music.preview_item = None;

    let is_collection = matches!(
        item.kind,
        YtmItemKind::Album | YtmItemKind::Playlist | YtmItemKind::Artist
    ) && item.browse_id.is_some();

    if is_collection {
        if let Some(browse_id) = item.browse_id.clone() {
            open_music_album_popup(
                item.title.clone(),
                browse_id,
                item.params.clone(),
                false,
                state,
                tx,
                client,
            );
        }
        return;
    }

    if let Some(ref _vid) = item.video_id {
        // If current page has multiple direct tracks (Album / Liked / Playlist), queue all of them!
        let tracks_on_page: Vec<YtmTrack> = state
            .music
            .current_page()
            .filter(|p| !p.tracks.is_empty())
            .map(|p| prepare_popup_queue(p, "", p.header_playlist_id.as_deref()))
            .unwrap_or_default();

        if let Some(pos) = tracks_on_page
            .iter()
            .position(|t| Some(&t.video_id) == item.video_id.as_ref())
        {
            state.music.queue = tracks_on_page;
            play_music_track_at(pos, None, false, state, pool, tx, client).await;
        } else if let Some(tr) = item.to_track() {
            state.music.queue = vec![tr];
            play_music_track_at(0, None, true, state, pool, tx, client).await;
        }
    } else if let Some(browse_id) = item.browse_id.clone() {
        open_music_album_popup(
            item.title.clone(),
            browse_id,
            item.params.clone(),
            false,
            state,
            tx,
            client,
        );
    }
}

fn toggle_music_track_like(vid: String, state: &mut AppState, client: &reqwest::Client) {
    let like_now = !state.music.liked_ids.contains(&vid);
    if like_now {
        state.music.liked_ids.insert(vid.clone());
        state.show_toast("♥ Added to Liked Music");
    } else {
        state.music.liked_ids.remove(&vid);
        state.show_toast("♡ Removed from Liked Music");
    }
    if let Some(sess) = state.auth_vault.active_account().cloned() {
        let c = client.clone();
        tokio::spawn(async move {
            let _ = submit_ytm_like(&c, &sess, &vid, like_now).await;
        });
    }
}

fn toggle_music_like(state: &mut AppState, client: &reqwest::Client) {
    let vid = state
        .music
        .current_track()
        .map(|t| t.video_id.clone())
        .or_else(|| {
            state
                .music
                .selectable_items()
                .get(state.music.cursor)
                .and_then(|i| i.video_id.clone())
        });
    let Some(vid) = vid else {
        state.show_toast("Select or play a song first");
        return;
    };
    toggle_music_track_like(vid, state, client);
}

fn apply_music_settings_action(row: usize, dir: i8, state: &mut AppState) {
    let mut audio_dirty = false;
    let msg: String = match row {
        0 => {
            state.config.music.audio_quality = state.config.music.audio_quality.next();
            if state.music.active_audio_session_id == Some(state.active_session_id)
                && state.has_live_ipc()
            {
                state.send_player_cmd(PlayerCommand::SetYtdlFormat(
                    state.config.music.audio_quality.ytdl_format().to_string(),
                ));
            }
            format!(
                "Music Quality (next track): {}",
                state.config.music.audio_quality.label()
            )
        }
        1 => {
            state.config.music.normalization = state.config.music.normalization.next();
            audio_dirty = true;
            if state.music.active_audio_session_id == Some(state.active_session_id)
                && state.has_live_ipc()
            {
                state.send_player_cmd(PlayerCommand::SetReplayGain(
                    state.config.music.normalization == crate::config::MusicNormMode::ReplayGain,
                ));
            }
            format!(
                "Normalization: {}",
                state.config.music.normalization.label()
            )
        }
        2 => {
            state.config.music.anti_clip_limiter = !state.config.music.anti_clip_limiter;
            audio_dirty = true;
            if state.config.music.anti_clip_limiter {
                "Anti-Clipping Limiter: ON (-2 dB + Peak Limiter)".to_string()
            } else {
                "Anti-Clipping Limiter: OFF (Raw Gain)".to_string()
            }
        }
        3 => {
            state.config.music.active_saved_eq = None;
            state.config.music.eq_bypass = false;
            state.config.music.eq_preset = state.config.music.eq_preset.next();
            audio_dirty = true;
            format!("Music EQ: {}", state.config.music.eq_preset.label())
        }
        4 => {
            if dir < 0 {
                state.config.music.preamp_db = (state.config.music.preamp_db - 1).clamp(-12, 6);
            } else if dir > 0 {
                state.config.music.preamp_db = (state.config.music.preamp_db + 1).clamp(-12, 6);
            } else {
                state.config.music.preamp_db = match state.config.music.preamp_db {
                    0 => -2,
                    -2 => -4,
                    -4 => -6,
                    _ => 0,
                };
            }
            audio_dirty = true;
            format!("Music Preamp Trim: {:+} dB", state.config.music.preamp_db)
        }
        5 => {
            state.config.music.channel_mode = state.config.music.channel_mode.next();
            audio_dirty = true;
            format!(
                "Spatial Stage: {}",
                state.config.music.channel_mode.label()
            )
        }
        6 => {
            state.config.music.show_right_drawer = !state.config.music.show_right_drawer;
            state.music.right_drawer_open = state.config.music.show_right_drawer;
            state.kitty_flush_needed = true;
            if state.music.right_drawer_open {
                "Right Now Playing Drawer: Expanded".to_string()
            } else {
                "Right Now Playing Drawer: Collapsed".to_string()
            }
        }
        7 => {
            state.config.music.default_video_mode = !state.config.music.default_video_mode;
            state.music.video_mode = state.config.music.default_video_mode;
            if state.music.video_mode {
                "Default Mode: Music Video Window".to_string()
            } else {
                "Default Mode: Windowless Background Audio".to_string()
            }
        }
        8 => {
            state.config.music.gapless_audio = !state.config.music.gapless_audio;
            if state.config.music.gapless_audio {
                "Gapless Single-Player: ON".to_string()
            } else {
                "Gapless Single-Player: OFF".to_string()
            }
        }
        _ => {
            state.config.music.autoplay_mix = !state.config.music.autoplay_mix;
            if state.config.music.autoplay_mix {
                "Autoplay Mix Radio: ON".to_string()
            } else {
                "Autoplay Mix Radio: OFF".to_string()
            }
        }
    };
    let _ = state.config.save();
    if audio_dirty {
        apply_music_audio_filter_chain(state);
    }
    state.show_toast(msg);
}

fn commit_music_eq_save_name(state: &mut AppState) {
    let raw = state.music.eq.save_input.trim().to_string();
    let name = if raw.is_empty() {
        format!("Custom {}", state.config.music.saved_eq_presets.len() + 1)
    } else {
        raw
    };
    let bands = state.config.music.active_eq_bands();
    let preamp_db = state.config.music.preamp_db;
    if let Some(existing) = state
        .config
        .music
        .saved_eq_presets
        .iter_mut()
        .find(|p| p.name.eq_ignore_ascii_case(&name))
    {
        existing.bands = bands;
        existing.preamp_db = preamp_db;
    } else {
        state.config.music.saved_eq_presets.push(SavedMusicEqPreset {
            name: name.clone(),
            bands,
            preamp_db,
        });
    }
    state.config.music.active_saved_eq = Some(name.clone());
    state.config.music.eq_preset = AudioEqPreset::Custom;
    state.config.music.eq_bypass = false;
    state.music.eq.save_editing = false;
    state.music.eq.save_input.clear();
    let _ = state.config.save();
    apply_music_audio_filter_chain(state);
    state.show_toast(format!("◈ Saved Music EQ: {name}"));
}

fn eq_dropdown_rows(state: &AppState) -> Vec<Option<MusicEqHit>> {
    let mut out = Vec::with_capacity(28);
    out.push(None);
    for &p in &crate::config::AudioEqPreset::AUDIOPHILE_PRESETS {
        out.push(Some(MusicEqHit::SelectDropdownPreset(p)));
    }
    if !state.config.music.saved_eq_presets.is_empty() {
        out.push(None);
        for i in 0..state.config.music.saved_eq_presets.len() {
            out.push(Some(MusicEqHit::SelectSavedPreset(i)));
        }
    }
    out.push(Some(MusicEqHit::StartSavePrompt));
    out
}

fn move_eq_dropdown_cursor(delta: isize, state: &mut AppState) {
    let rows = eq_dropdown_rows(state);
    if rows.is_empty() {
        return;
    }
    let mut idx = state.music.eq.dropdown_cursor.min(rows.len() - 1) as isize;
    for _ in 0..rows.len() {
        idx = (idx + delta).rem_euclid(rows.len() as isize);
        if rows[idx as usize].is_some() {
            state.music.eq.dropdown_cursor = idx as usize;
            return;
        }
    }
}

fn apply_music_eq_hit(hit: MusicEqHit, state: &mut AppState) {
    let ensure_editable_custom = |m: &mut crate::config::MusicSettingsConfig| {
        if m.active_saved_eq.is_some() || m.eq_preset != AudioEqPreset::Custom {
            m.custom_eq_bands = m.active_eq_bands();
            m.active_saved_eq = None;
            m.eq_preset = AudioEqPreset::Custom;
        }
        m.eq_bypass = false;
    };

    let mut dirty_audio = true;
    match hit {
        MusicEqHit::Close => {
            state.music.eq.save_editing = false;
            state.music.eq.dropdown_open = false;
            state.overlay = ActiveOverlay::None;
            state.kitty_flush_needed = true;
            dirty_audio = false;
        }
        MusicEqHit::ToggleDropdown => {
            state.music.eq.dropdown_open = !state.music.eq.dropdown_open;
            if state.music.eq.dropdown_open {
                let rows = eq_dropdown_rows(state);
                let active_pos = if let Some(ref sname) = state.config.music.active_saved_eq {
                    state
                        .config
                        .music
                        .saved_eq_presets
                        .iter()
                        .position(|p| p.name.eq_ignore_ascii_case(sname))
                        .and_then(|s_idx| {
                            rows.iter()
                                .position(|r| matches!(r, Some(MusicEqHit::SelectSavedPreset(i)) if *i == s_idx))
                        })
                } else {
                    let cur = state.config.music.eq_preset;
                    rows.iter()
                        .position(|r| matches!(r, Some(MusicEqHit::SelectDropdownPreset(p)) if *p == cur))
                };
                state.music.eq.dropdown_cursor = active_pos.unwrap_or(1);
            }
            dirty_audio = false;
        }
        MusicEqHit::SelectDropdownPreset(p) => {
            state.config.music.active_saved_eq = None;
            state.config.music.eq_preset = p;
            state.config.music.eq_bypass = false;
            state.music.eq.dropdown_open = false;
            state.show_toast(format!("Music EQ: {}", p.label()));
        }
        MusicEqHit::SelectSavedPreset(idx) => {
            if let Some(saved) = state.config.music.saved_eq_presets.get(idx).cloned() {
                state.config.music.custom_eq_bands = saved.bands;
                state.config.music.preamp_db = saved.preamp_db.clamp(-12, 6);
                state.config.music.active_saved_eq = Some(saved.name.clone());
                state.config.music.eq_preset = AudioEqPreset::Custom;
                state.config.music.eq_bypass = false;
                state.music.eq.dropdown_open = false;
                state.show_toast(format!("◈ Loaded EQ: {}", saved.name));
            } else {
                dirty_audio = false;
            }
        }
        MusicEqHit::DeleteSavedPreset(idx) => {
            if idx < state.config.music.saved_eq_presets.len() {
                let removed = state.config.music.saved_eq_presets.remove(idx);
                if state
                    .config
                    .music
                    .active_saved_eq
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&removed.name))
                {
                    state.config.music.active_saved_eq = None;
                }
                state.show_toast(format!("Removed saved EQ: {}", removed.name));
            } else {
                dirty_audio = false;
            }
        }
        MusicEqHit::StartSavePrompt => {
            state.music.eq.dropdown_open = false;
            state.music.eq.save_editing = true;
            state.music.eq.save_input = state
                .config
                .music
                .active_saved_eq
                .clone()
                .unwrap_or_default();
            dirty_audio = false;
        }
        MusicEqHit::OverwriteCustom => {
            let bands = state.config.music.active_eq_bands();
            let preamp = state.config.music.preamp_db;
            state.config.music.custom_eq_bands = bands;
            if let Some(ref active_name) = state.config.music.active_saved_eq {
                if let Some(existing) = state
                    .config
                    .music
                    .saved_eq_presets
                    .iter_mut()
                    .find(|p| p.name.eq_ignore_ascii_case(active_name))
                {
                    existing.bands = bands;
                    existing.preamp_db = preamp;
                    state.show_toast(format!("◈ Updated EQ: {active_name}"));
                }
            } else {
                state.config.music.eq_preset = AudioEqPreset::Custom;
                state.show_toast("◈ Saved Custom 10-Band EQ");
            }
        }
        MusicEqHit::CancelSavePrompt => {
            state.music.eq.save_editing = false;
            state.music.eq.save_input.clear();
            dirty_audio = false;
        }
        MusicEqHit::ToggleBypass => {
            state.music.eq.dropdown_open = false;
            state.config.music.eq_bypass = !state.config.music.eq_bypass;
            state.show_toast(if state.config.music.eq_bypass {
                "Music EQ Bypassed (Raw Output)"
            } else {
                "Music EQ Enabled"
            });
        }
        MusicEqHit::ResetFlat => {
            state.music.eq.dropdown_open = false;
            state.config.music.active_saved_eq = None;
            state.config.music.eq_preset = AudioEqPreset::Flat;
            state.config.music.custom_eq_bands = [0; 10];
            state.config.music.preamp_db = 0;
            state.config.music.eq_bypass = false;
            state.show_toast("Music EQ Reset to Flat (0 dB)");
        }
        MusicEqHit::PreampDelta(d) => {
            state.config.music.preamp_db = if d == 0 {
                0
            } else {
                (state.config.music.preamp_db + d).clamp(-12, 6)
            };
        }
        MusicEqHit::SelectBand(idx) => {
            state.music.eq.band_cursor = idx.min(9);
            dirty_audio = false;
        }
        MusicEqHit::BandDelta(idx, d) => {
            let b = idx.min(9);
            ensure_editable_custom(&mut state.config.music);
            state.music.eq.band_cursor = b;
            state.config.music.custom_eq_bands[b] =
                (state.config.music.custom_eq_bands[b] + d).clamp(-12, 12);
        }
        MusicEqHit::SetBandGain(idx, gain) => {
            let b = idx.min(9);
            ensure_editable_custom(&mut state.config.music);
            state.music.eq.band_cursor = b;
            state.config.music.custom_eq_bands[b] = gain.clamp(-12, 12);
        }
    }

    if dirty_audio {
        let _ = state.config.save();
        apply_music_audio_filter_chain(state);
    }
}

fn selected_popup_track_or_item(state: &AppState) -> (Option<YtmTrack>, Option<YtmShelfItem>) {
    let Some(p) = state.music.album_popup.page.as_ref() else {
        return (None, None);
    };
    let target = ui::music::popup_target_for_cursor_filtered(
        p,
        state.music.album_popup.section_filter,
        state.music.album_popup.cursor,
        &state.music.album_popup.filter_query,
    );
    match target {
        Some((YtmAlbumPopupHit::PlayTrack(t_idx), _)) => (p.tracks.get(t_idx).cloned(), None),
        Some((YtmAlbumPopupHit::OpenItem(i_idx), _)) => {
            let it = p
                .shelves
                .iter()
                .flat_map(|s| s.items.iter())
                .nth(i_idx)
                .cloned();
            let tr = it.as_ref().and_then(|x| x.to_track());
            (tr, it)
        }
        _ => (None, None),
    }
}

async fn activate_album_popup_cursor(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let target = state.music.album_popup.page.as_ref().and_then(|p| {
        ui::music::popup_target_for_cursor_filtered(
            p,
            state.music.album_popup.section_filter,
            state.music.album_popup.cursor,
            &state.music.album_popup.filter_query,
        )
    });
    match target {
        Some((YtmAlbumPopupHit::PlayTrack(t_idx), _)) => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let q = prepare_popup_queue(
                    p,
                    &state.music.album_popup.browse_id,
                    p.header_playlist_id.as_deref(),
                );
                if t_idx < q.len() {
                    state.music.active_queue_browse_id =
                        Some(state.music.album_popup.browse_id.clone());
                    state.music.queue = q;
                    play_music_track_at(t_idx, None, false, state, pool, tx, client).await;
                }
            }
        }
        Some((YtmAlbumPopupHit::OpenItem(i_idx), _)) => {
            let item = state.music.album_popup.page.as_ref().and_then(|p| {
                p.shelves
                    .iter()
                    .flat_map(|s| s.items.iter())
                    .nth(i_idx)
                    .cloned()
            });
            if let Some(it) = item {
                let is_collection = matches!(
                    it.kind,
                    YtmItemKind::Album | YtmItemKind::Playlist | YtmItemKind::Artist
                ) && it.browse_id.is_some();
                if is_collection {
                    if let Some(bid) = it.browse_id {
                        open_music_album_popup(it.title, bid, it.params, true, state, tx, client);
                    }
                } else if let Some(tr) = it.to_track() {
                    state.music.queue = vec![tr];
                    play_music_track_at(0, None, true, state, pool, tx, client).await;
                } else if let Some(bid) = it.browse_id {
                    open_music_album_popup(it.title, bid, it.params, true, state, tx, client);
                }
            }
        }
        _ => {}
    }
}

async fn apply_album_popup_hit(
    hit: YtmAlbumPopupHit,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match hit {
        YtmAlbumPopupHit::Close => {
            state.music.album_popup.load_generation =
                state.music.album_popup.load_generation.wrapping_add(1);
            state.music.album_popup.loading_more = false;
            state.music.album_popup.filter_editing = false;
            state.overlay = ActiveOverlay::None;
            state.kitty_flush_needed = true;
        }
        YtmAlbumPopupHit::Back => {
            state.music.album_popup.last_click = None;
            state.music.album_popup.filter_editing = false;
            state.music.album_popup.load_generation =
                state.music.album_popup.load_generation.wrapping_add(1);
            state.music.album_popup.loading_more = false;
            if let Some(prev) = state.music.album_popup.history.pop() {
                state.music.album_popup.title = prev.title;
                state.music.album_popup.browse_id = prev.browse_id;
                state.music.album_popup.params = prev.params;
                let has_more = prev
                    .page
                    .continuation
                    .as_deref()
                    .is_some_and(|c| !c.is_empty());
                state.music.album_popup.page = Some(prev.page);
                state.music.album_popup.loading = false;
                state.music.album_popup.auto_pages_loaded = 0;
                state.music.album_popup.seen_continuations.clear();
                state.music.album_popup.error = None;
                state.music.album_popup.cursor = prev.cursor;
                state.music.album_popup.scroll = prev.scroll;
                state.music.album_popup.section_filter = prev.section_filter;
                state.music.album_popup.filter_query = prev.filter_query;
                if has_more {
                    spawn_album_popup_more(state, tx, client);
                }
            } else {
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
            }
        }
        YtmAlbumPopupHit::ToggleDrawer => {
            state.music.album_popup.drawer_open = !state.music.album_popup.drawer_open;
            state.kitty_flush_needed = true;
        }
        YtmAlbumPopupHit::PlayAll => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let q = prepare_popup_queue(
                    p,
                    &state.music.album_popup.browse_id,
                    p.header_playlist_id.as_deref(),
                );
                if !q.is_empty() {
                    state.music.shuffle = false;
                    state.music.active_queue_browse_id =
                        Some(state.music.album_popup.browse_id.clone());
                    state.music.queue = q;
                    play_music_track_at(0, None, false, state, pool, tx, client).await;
                }
            }
        }
        YtmAlbumPopupHit::ShuffleAll => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let q = prepare_popup_queue(
                    p,
                    &state.music.album_popup.browse_id,
                    p.header_playlist_id.as_deref(),
                );
                if !q.is_empty() {
                    let start = (now_unix() as usize) % q.len();
                    state.music.shuffle = true;
                    state.music.active_queue_browse_id =
                        Some(state.music.album_popup.browse_id.clone());
                    state.music.queue = q;
                    play_music_track_at(start, None, false, state, pool, tx, client).await;
                    state.show_toast("[~] Shuffling tracks");
                }
            }
        }
        YtmAlbumPopupHit::StartRadio => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let rpid = p
                    .header_radio_playlist_id
                    .as_deref()
                    .or(p.header_playlist_id.as_deref());
                let q = prepare_popup_queue(p, &state.music.album_popup.browse_id, rpid);
                if !q.is_empty() {
                    state.music.radio_seed_pending = true;
                    state.music.active_queue_browse_id = None;
                    state.music.queue = q;
                    play_music_track_at(0, None, true, state, pool, tx, client).await;
                    state.show_toast("((·)) Starting Artist Radio");
                }
            }
        }
        YtmAlbumPopupHit::SelectArtistTab(tab) => {
            state.music.album_popup.section_filter = tab;
            state.music.album_popup.cursor = 0;
            state.music.album_popup.scroll = 0;
            state.music.album_popup.last_click = None;
        }
        YtmAlbumPopupHit::ExpandShelf(s_idx) => {
            let target = state
                .music
                .album_popup
                .page
                .as_ref()
                .and_then(|p| p.shelves.get(s_idx))
                .and_then(|s| {
                    s.more_browse_id
                        .as_ref()
                        .map(|bid| (s.title.clone(), bid.clone(), s.more_params.clone()))
                });
            if let Some((t, bid, mp)) = target {
                open_music_album_popup(t, bid, mp, true, state, tx, client);
            }
        }
        YtmAlbumPopupHit::OpenArtist => {
            if let Some(aid) = state
                .music
                .album_popup
                .page
                .as_ref()
                .and_then(|p| p.header_artist_browse_id.clone())
            {
                let name = state
                    .music
                    .album_popup
                    .page
                    .as_ref()
                    .and_then(|p| p.header_artist.clone())
                    .unwrap_or_else(|| "Artist".to_string());
                open_music_album_popup(name, aid, None, true, state, tx, client);
            }
        }
        YtmAlbumPopupHit::SelectRow(sel_idx) => {
            let now = Instant::now();
            let dbl_click = state.music.album_popup.last_click.is_some_and(|(prev, ts)| {
                prev == sel_idx && now.duration_since(ts) < Duration::from_millis(550)
            });
            state.music.album_popup.cursor = sel_idx;
            state.kitty_flush_needed = true;
            if dbl_click {
                state.music.album_popup.last_click = None;
                activate_album_popup_cursor(state, pool, tx, client).await;
            } else {
                state.music.album_popup.last_click = Some((sel_idx, now));
            }
        }
        YtmAlbumPopupHit::PreviewPlay => {
            activate_album_popup_cursor(state, pool, tx, client).await;
        }
        YtmAlbumPopupHit::PreviewOpenAlbum => {
            let (tr_opt, it_opt) = selected_popup_track_or_item(state);
            if let Some((name, aid)) = tr_opt
                .and_then(|t| {
                    t.album_browse_id
                        .map(|id| (t.album.unwrap_or(t.title), id))
                })
                .or_else(|| it_opt.and_then(|it| it.browse_id.map(|id| (it.title, id))))
            {
                open_music_album_popup(name, aid, None, true, state, tx, client);
            }
        }
        YtmAlbumPopupHit::PreviewQueue => {
            let (mut tr_opt, _) = selected_popup_track_or_item(state);
            if let Some(ref mut tr) = tr_opt {
                if tr.playlist_id.is_none() {
                    tr.playlist_id = state
                        .music
                        .album_popup
                        .page
                        .as_ref()
                        .and_then(|p| p.header_playlist_id.clone());
                }
                let title = tr.title.clone();
                if state.music.queue.is_empty() {
                    state.music.queue.push(tr.clone());
                } else {
                    let ins = (state.music.queue_index + 1).min(state.music.queue.len());
                    state.music.queue.insert(ins, tr.clone());
                }
                state.show_toast(format!("+Q Queued next: {title}"));
            }
        }
        YtmAlbumPopupHit::PreviewLike => {
            let (tr_opt, it_opt) = selected_popup_track_or_item(state);
            if let Some(vid) = tr_opt
                .map(|t| t.video_id)
                .or_else(|| it_opt.and_then(|it| it.video_id))
            {
                toggle_music_track_like(vid, state, client);
            }
        }
        YtmAlbumPopupHit::PlayTrack(t_idx) => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let q = prepare_popup_queue(
                    p,
                    &state.music.album_popup.browse_id,
                    p.header_playlist_id.as_deref(),
                );
                if t_idx < q.len() {
                    state.music.queue = q;
                    play_music_track_at(t_idx, None, false, state, pool, tx, client).await;
                }
            }
        }
        YtmAlbumPopupHit::QueueTrack(t_idx) => {
            if let Some(mut tr) = state
                .music
                .album_popup
                .page
                .as_ref()
                .and_then(|p| {
                    let pid = p.header_playlist_id.clone();
                    p.tracks.get(t_idx).cloned().map(|mut t| {
                        if t.playlist_id.is_none() {
                            t.playlist_id = pid;
                        }
                        t
                    })
                })
            {
                if tr.playlist_id.is_none() {
                    tr.playlist_id = state
                        .music
                        .album_popup
                        .page
                        .as_ref()
                        .and_then(|p| p.header_playlist_id.clone());
                }
                let title = tr.title.clone();
                if state.music.queue.is_empty() {
                    state.music.queue.push(tr);
                } else {
                    let ins = (state.music.queue_index + 1).min(state.music.queue.len());
                    state.music.queue.insert(ins, tr);
                }
                state.show_toast(format!("+Q Queued next: {title}"));
            }
        }
        YtmAlbumPopupHit::LikeTrack(t_idx) => {
            if let Some(vid) = state
                .music
                .album_popup
                .page
                .as_ref()
                .and_then(|p| p.tracks.get(t_idx).map(|t| t.video_id.clone()))
            {
                toggle_music_track_like(vid, state, client);
            }
        }
        YtmAlbumPopupHit::OpenItem(i_idx) => {
            let item = state
                .music
                .album_popup
                .page
                .as_ref()
                .and_then(|p| {
                    p.shelves
                        .iter()
                        .flat_map(|s| s.items.iter())
                        .nth(i_idx)
                        .cloned()
                });
            if let Some(it) = item {
                let is_collection = matches!(
                    it.kind,
                    YtmItemKind::Album | YtmItemKind::Playlist | YtmItemKind::Artist
                ) && it.browse_id.is_some();
                if is_collection {
                    if let Some(bid) = it.browse_id {
                        open_music_album_popup(it.title, bid, it.params, true, state, tx, client);
                    }
                } else if let Some(tr) = it.to_track() {
                    state.music.queue = vec![tr];
                    play_music_track_at(0, None, true, state, pool, tx, client).await;
                } else if let Some(bid) = it.browse_id {
                    open_music_album_popup(it.title, bid, it.params, true, state, tx, client);
                }
            }
        }
        YtmAlbumPopupHit::KaraokeTrack(t_idx) => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let q = prepare_popup_queue(
                    p,
                    &state.music.album_popup.browse_id,
                    p.header_playlist_id.as_deref(),
                );
                if let Some(tr) = q.get(t_idx).cloned() {
                    karaoke_ops::send_tracks_to_karaoke(vec![tr], state, pool, tx, client).await;
                }
            }
        }
        YtmAlbumPopupHit::PreviewKaraoke => {
            let (tr_opt, it_opt) = selected_popup_track_or_item(state);
            let tracks: Vec<YtmTrack> = if let Some(mut tr) = tr_opt {
                if let Some(p) = state.music.album_popup.page.as_ref() {
                    let enriched = prepare_popup_queue(
                        p,
                        &state.music.album_popup.browse_id,
                        p.header_playlist_id.as_deref(),
                    );
                    if let Some(found) = enriched.into_iter().find(|t| t.video_id == tr.video_id) {
                        tr = found;
                    }
                }
                vec![tr]
            } else if let Some(tr) = it_opt.and_then(|it| it.to_track()) {
                vec![tr]
            } else {
                Vec::new()
            };
            karaoke_ops::send_tracks_to_karaoke(tracks, state, pool, tx, client).await;
        }
        YtmAlbumPopupHit::SendAllToKaraoke => {
            if let Some(p) = state.music.album_popup.page.as_ref() {
                let q = prepare_popup_queue(
                    p,
                    &state.music.album_popup.browse_id,
                    p.header_playlist_id.as_deref(),
                );
                karaoke_ops::send_tracks_to_karaoke(q, state, pool, tx, client).await;
            }
        }
    }
}

async fn handle_music_mouse_event(
    mouse: MouseEvent,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) -> bool {
    match mouse.kind {
        MouseEventKind::Moved => {
            if state.music.section == YtmSection::Karaoke {
                let next_hover = state
                    .music
                    .karaoke
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| {
                        r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    })
                    .map(|(_, h)| *h);
                if state.music.karaoke.hovered_hit != next_hover {
                    state.music.karaoke.hovered_hit = next_hover;
                    return true;
                }
            } else {
                let next_m_hover = state
                    .music
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, h)| {
                        matches!(h, MusicHit::SelectItem(_))
                            && r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    })
                    .and_then(|(_, h)| match h {
                        MusicHit::SelectItem(i) => Some(*i),
                        _ => None,
                    });
                if state.music.hovered_index != next_m_hover {
                    state.music.hovered_index = next_m_hover;
                    return true;
                }
            }
            return false;
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if state.music.section == YtmSection::Karaoke {
                if let Some((_, k_hit)) = state
                    .music
                    .karaoke
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| {
                        r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    })
                    .copied()
                {
                    karaoke_ops::handle_karaoke_hit(k_hit, state, pool, tx, client).await;
                    return true;
                }
            }
            if let Some((rect, hit)) = state
                .music
                .hitboxes
                .iter()
                .rev()
                .find(|(r, _)| {
                    r.width > 0
                        && r.height > 0
                        && mouse.column >= r.x
                        && mouse.column < r.x + r.width
                        && mouse.row >= r.y
                        && mouse.row < r.y + r.height
                })
                .copied()
            {
                match hit {
                    MusicHit::SelectSection(sec) => {
                        state.music.search_editing = sec == YtmSection::Search
                            && state.music.search_query.trim().is_empty();
                        if sec != YtmSection::Karaoke {
                            state.music.karaoke.fullscreen = false;
                        }
                        state.music.section = sec;
                        state.music.browse_stack.clear();
                        state.music.cursor = 0;
                        state.music.scroll = 0;
                        if sec == YtmSection::Karaoke {
                            karaoke_ops::reload_active_karaoke_playlist(state, pool, tx, client)
                                .await;
                        } else {
                            ensure_music_section_loaded(sec, false, state, tx, client);
                        }
                    }
                    MusicHit::OpenSidebarPlaylist(idx) => {
                        let now = Instant::now();
                        let dbl_click = state.music.sidebar_last_click.is_some_and(|(prev, ts)| {
                            prev == idx && now.duration_since(ts) < Duration::from_millis(550)
                        });
                        if dbl_click {
                            state.music.sidebar_last_click = None;
                            let lib_item = state.music.library_page.as_ref().and_then(|p| {
                                p.shelves
                                    .iter()
                                    .flat_map(|s| s.items.iter())
                                    .nth(idx)
                                    .cloned()
                            });
                            if let Some(it) = lib_item {
                                if let Some(bid) = it.browse_id {
                                    open_music_album_popup(
                                        it.title,
                                        bid,
                                        it.params,
                                        false,
                                        state,
                                        tx,
                                        client,
                                    );
                                } else if let Some(tr) = it.to_track() {
                                    state.music.queue = vec![tr];
                                    play_music_track_at(0, None, true, state, pool, tx, client)
                                        .await;
                                }
                            }
                        } else {
                            state.music.sidebar_last_click = Some((idx, now));
                            state.show_toast("Double-click playlist to open (keeps audio playing)");
                        }
                    }
                    MusicHit::GoBack => {
                        go_back_music(state);
                    }
                    MusicHit::FocusSearch => {
                        state.music.section = YtmSection::Search;
                        state.music.search_editing = true;
                    }
                    MusicHit::SelectSearchFilter(f) => {
                        state.music.search_filter = f;
                        if !state.music.search_query.trim().is_empty() {
                            submit_music_search(state, tx, client);
                        }
                    }
                    MusicHit::SelectItem(idx) => {
                        state.music.search_editing = false;
                        let now = Instant::now();
                        let dbl_click = state.music.last_click.is_some_and(|(prev, ts)| {
                            prev == idx && now.duration_since(ts) < Duration::from_millis(550)
                        });
                        if dbl_click {
                            state.music.cursor = idx;
                            state.music.last_click = None;
                            state.music.preview_item = None;
                            activate_music_item(idx, state, pool, tx, client).await;
                        } else {
                            state.music.cursor = idx;
                            state.music.last_click = Some((idx, now));
                            state.music.preview_item =
                                state.music.selectable_items().get(idx).cloned();
                            if state.music.right_drawer_open
                                && state.music.preview_item.is_some()
                            {
                                state.music.right_tab = YtmRightPaneTab::Info;
                            }
                            state.kitty_flush_needed = true;
                        }
                    }
                    MusicHit::PreviewPlay => {
                        state.music.preview_item = None;
                        state.kitty_flush_needed = true;
                        activate_music_item(state.music.cursor, state, pool, tx, client).await;
                    }
                    MusicHit::TogglePreviewLike => {
                        if let Some(vid) = state
                            .music
                            .preview_item
                            .as_ref()
                            .and_then(|p| p.video_id.clone())
                        {
                            toggle_music_track_like(vid, state, client);
                        }
                    }
                    MusicHit::ShowNowPlaying => {
                        state.music.preview_item = None;
                        state.kitty_flush_needed = true;
                    }
                    MusicHit::SendPreviewToKaraoke => {
                        let tr_opt = state
                            .music
                            .preview_item
                            .as_ref()
                            .and_then(|p| p.to_track())
                            .or_else(|| {
                                state
                                    .music
                                    .selectable_items()
                                    .get(state.music.cursor)
                                    .and_then(|it| it.to_track())
                            });
                        karaoke_ops::send_tracks_to_karaoke(
                            tr_opt.into_iter().collect(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    MusicHit::SendCurrentToKaraoke => {
                        let tr_opt = state.music.current_track().cloned();
                        karaoke_ops::send_tracks_to_karaoke(
                            tr_opt.into_iter().collect(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    MusicHit::TogglePlayPause => {
                        if state.has_live_ipc() {
                            state.live_playback.paused = !state.live_playback.paused;
                            state.send_player_cmd(PlayerCommand::TogglePause);
                        } else if state.music.current_track().is_some() {
                            play_music_track_at(
                                state.music.queue_index,
                                None,
                                false,
                                state,
                                pool,
                                tx,
                                client,
                            )
                            .await;
                        } else {
                            activate_music_item(state.music.cursor, state, pool, tx, client).await;
                        }
                    }
                    MusicHit::NextTrack => {
                        if let Some(next_idx) = state.music.next_queue_index(true) {
                            play_music_track_at(next_idx, None, false, state, pool, tx, client)
                                .await;
                            maybe_load_more_up_next(state, tx, client);
                        }
                    }
                    MusicHit::PrevTrack => {
                        if let Some(prev_idx) = state.music.prev_queue_index() {
                            play_music_track_at(prev_idx, None, false, state, pool, tx, client)
                                .await;
                        }
                    }
                    MusicHit::ToggleShuffle => {
                        state.music.shuffle = !state.music.shuffle;
                        state.show_toast(if state.music.shuffle {
                            "Shuffle ON"
                        } else {
                            "Shuffle OFF"
                        });
                    }
                    MusicHit::CycleRepeat => {
                        state.music.repeat = state.music.repeat.next();
                        state.show_toast(format!("Repeat: {}", state.music.repeat.label()));
                    }
                    MusicHit::ToggleVideoMode => {
                        state.music.video_mode = !state.music.video_mode;
                        let resume = if state.has_live_ipc() && state.active_playback_pos > 2.0 {
                            Some(state.active_playback_pos)
                        } else {
                            None
                        };
                        state.show_toast(if state.music.video_mode {
                            "Music Video mode ON"
                        } else {
                            "Windowless Audio mode ON"
                        });
                        let music_track_playing = state.music.current_track().is_some_and(|tr| {
                            state.active_playback_video_id.as_deref() == Some(tr.video_id.as_str())
                        });
                        if music_track_playing {
                            play_music_track_at(
                                state.music.queue_index,
                                resume,
                                false,
                                state,
                                pool,
                                tx,
                                client,
                            )
                            .await;
                        }
                    }
                    MusicHit::ToggleLike => {
                        toggle_music_like(state, client);
                    }
                    MusicHit::ToggleRightDrawer => {
                        state.music.right_drawer_open = !state.music.right_drawer_open;
                        state.kitty_flush_needed = true;
                    }
                    MusicHit::CycleGridSize => {
                        state.config.music.grid_size = state.config.music.grid_size.next();
                        let _ = state.config.save();
                        state.music.scroll = 0;
                        state.kitty_flush_needed = true;
                    }
                    MusicHit::OpenMusicSettings => {
                        state.music.settings_cursor = 0;
                        state.overlay = ActiveOverlay::MusicSettings;
                        state.kitty_flush_needed = true;
                    }
                    MusicHit::OpenMusicEq => {
                        state.music.eq.save_editing = false;
                        state.music.eq.dropdown_open = false;
                        state.overlay = ActiveOverlay::MusicEq;
                        state.kitty_flush_needed = true;
                    }
                    MusicHit::OpenCurrentAlbum => {
                        let target = state
                            .music
                            .current_track()
                            .and_then(|t| {
                                t.album_browse_id.clone().map(|id| {
                                    let name = t.album.clone().unwrap_or_else(|| t.title.clone());
                                    (name, id, None)
                                })
                            })
                            .or_else(|| state.music.last_opened_collection.clone());
                        if let Some((alb_title, bid, params)) = target {
                            open_music_album_popup(alb_title, bid, params, false, state, tx, client);
                        }
                    }
                    MusicHit::VolumeDelta(delta) => {
                        state.live_playback.volume =
                            (state.live_playback.volume + delta).clamp(0, 100);
                        if state.has_live_ipc() {
                            state.send_player_cmd(PlayerCommand::SetVolume(
                                state.live_playback.volume,
                            ));
                        }
                    }
                    MusicHit::VolumeBar => {
                        if rect.width > 0 {
                            let rel = (mouse.column.saturating_sub(rect.x)) as f64
                                / (rect.width.saturating_sub(1).max(1)) as f64;
                            let target_vol = (rel * 100.0).round().clamp(0.0, 100.0) as i64;
                            state.live_playback.volume = target_vol;
                            if state.live_playback.muted && target_vol > 0 {
                                state.live_playback.muted = false;
                                if state.has_live_ipc() {
                                    state.send_player_cmd(PlayerCommand::ToggleMute);
                                }
                            }
                            if state.has_live_ipc() {
                                state.send_player_cmd(PlayerCommand::SetVolume(target_vol));
                            }
                        }
                    }
                    MusicHit::ToggleMute => {
                        state.live_playback.muted = !state.live_playback.muted;
                        if state.has_live_ipc() {
                            state.send_player_cmd(PlayerCommand::ToggleMute);
                        }
                    }
                    MusicHit::SelectRightTab(tab) => {
                        if state.music.right_tab != tab || !state.music.right_drawer_open {
                            state.kitty_flush_needed = true;
                        }
                        state.music.right_tab = tab;
                        state.music.right_drawer_open = true;
                    }
                    MusicHit::SelectQueueTrack(q_idx) => {
                        play_music_track_at(q_idx, None, false, state, pool, tx, client).await;
                    }
                    MusicHit::ResumeLiveLyrics => {
                        state.music.lyrics_manual_scroll = false;
                    }
                    MusicHit::ResumeLiveQueue => {
                        state.music.up_next_manual_scroll = false;
                    }
                    MusicHit::SeekLyricMs(ms) => {
                        let target = (ms as f64) / 1000.0;
                        state.music.lyrics_manual_scroll = false;
                        if state.has_live_ipc() {
                            state.active_playback_pos = target;
                            state.active_playback_synced_at = Some(Instant::now());
                            state.send_player_cmd(PlayerCommand::SeekAbsolute(target));
                        } else if state.music.current_track().is_some() {
                            play_music_track_at(
                                state.music.queue_index,
                                Some(target),
                                false,
                                state,
                                pool,
                                tx,
                                client,
                            )
                            .await;
                        }
                    }
                    MusicHit::SeekBar => {
                        if state.has_live_ipc() && rect.width > 1 {
                            let rel = (mouse.column.saturating_sub(rect.x)) as f64
                                / (rect.width.saturating_sub(1)) as f64;
                            let dur = state.active_playback_dur.max(
                                state
                                    .music
                                    .current_track()
                                    .and_then(|t| t.duration_secs)
                                    .unwrap_or(0) as f64,
                            );
                            if dur > 0.0 {
                                let target = (rel.clamp(0.0, 1.0) * dur).clamp(0.0, dur);
                                state.active_playback_pos = target;
                                state.active_playback_synced_at = Some(Instant::now());
                                state.send_player_cmd(PlayerCommand::SeekAbsolute(target));
                            }
                        }
                    }
                }
                return true;
            }
            false
        }
        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
            let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
            let step_scroll = |cur: usize, max: usize| -> usize {
                if down {
                    (cur + 2).min(max)
                } else {
                    cur.saturating_sub(2)
                }
            };
            let in_rect = |r: ratatui::layout::Rect| {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if in_rect(state.music.sidebar_rect) {
                let max_scroll = state
                    .music
                    .sidebar_total
                    .saturating_sub(state.music.sidebar_visible_rows);
                state.music.sidebar_scroll = step_scroll(state.music.sidebar_scroll, max_scroll);
                return true;
            }
            if in_rect(state.music.right_drawer_rect) {
                match state.music.right_tab {
                    YtmRightPaneTab::UpNext => {
                        state.music.up_next_scroll = step_scroll(
                            state.music.up_next_scroll,
                            state.music.up_next_max_scroll,
                        );
                        state.music.up_next_manual_scroll = true;
                    }
                    YtmRightPaneTab::Lyrics => {
                        state.music.lyrics_scroll = step_scroll(
                            state.music.lyrics_scroll,
                            state.music.lyrics_max_scroll,
                        );
                        state.music.lyrics_manual_scroll = true;
                    }
                    YtmRightPaneTab::Info => {}
                }
                return true;
            }
            if state.music.section == YtmSection::Karaoke {
                if in_rect(state.music.karaoke.setlist_rect) {
                    let total_k = state.music.karaoke.items.len();
                    if down && total_k > 0 {
                        state.music.karaoke.cursor = (state.music.karaoke.cursor + 1).min(total_k - 1);
                    } else {
                        state.music.karaoke.cursor = state.music.karaoke.cursor.saturating_sub(1);
                    }
                    return true;
                }
                if in_rect(state.music.karaoke.stage_rect) {
                    state.music.karaoke.lyrics_scroll = step_scroll(
                        state.music.karaoke.lyrics_scroll,
                        state.music.karaoke.lyrics_max_scroll,
                    );
                    state.music.karaoke.lyrics_manual_scroll = true;
                    return true;
                }
            }
            let total = state.music.selectable_items().len();
            if down {
                if total > 0 {
                    state.music.cursor = (state.music.cursor + 3).min(total - 1);
                    maybe_load_more_music_section(state, tx, client);
                }
            } else {
                state.music.cursor = state.music.cursor.saturating_sub(3);
            }
            true
        }
        _ => false,
    }
}

async fn handle_music_key_event(
    code: KeyCode,
    modifiers: KeyModifiers,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) -> bool {
    if state.music.section == YtmSection::Karaoke {
        return karaoke_ops::handle_karaoke_key(code, modifiers, state, pool, tx, client).await;
    }

    if state.music.search_editing {
        match code {
            KeyCode::Esc => state.music.search_editing = false,
            KeyCode::Enter => {
                state.music.search_editing = false;
                submit_music_search(state, tx, client);
            }
            KeyCode::Tab => {
                state.music.search_filter = state.music.search_filter.next();
                if !state.music.search_query.trim().is_empty() {
                    submit_music_search(state, tx, client);
                }
            }
            KeyCode::Backspace => {
                state.music.search_query.pop();
            }
            KeyCode::Char(c) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                state.music.search_query.push(c);
            }
            _ => {}
        }
        return false;
    }

    let items_len = state.music.selectable_items().len();
    match code {
        KeyCode::Char('q') => open_confirm_quit(state),
        KeyCode::Char('?') => state.overlay = ActiveOverlay::Help,
        KeyCode::Char('s') | KeyCode::Char(',') => {
            state.music.settings_cursor = 0;
            state.overlay = ActiveOverlay::MusicSettings;
            state.kitty_flush_needed = true;
        }
        KeyCode::Char('e') => {
            state.music.eq.save_editing = false;
            state.music.eq.dropdown_open = false;
            state.overlay = ActiveOverlay::MusicEq;
            state.kitty_flush_needed = true;
        }
        KeyCode::Char('d') => {
            state.music.right_drawer_open = !state.music.right_drawer_open;
            state.kitty_flush_needed = true;
        }
        KeyCode::Char('m') => {
            state.live_playback.muted = !state.live_playback.muted;
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::ToggleMute);
            }
        }
        KeyCode::Char('L') => {
            open_login_modal(state);
        }
        KeyCode::Char('p') => state.overlay = ActiveOverlay::PlayOptions,
        KeyCode::Char('T') => {
            state.config.theme_index = (state.config.theme_index + 1) % ui::theme::THEMES.len();
            let _ = state.config.save();
            state.show_toast(format!("Theme: {}", state.base_theme().name));
        }
        KeyCode::Char(d @ '1'..='7') => {
            let idx = (d as usize) - ('1' as usize);
            state.active_category = idx.min(state.categories.len() - 1);
            if state.categories[state.active_category].0 == Category::Music {
                ensure_music_tab_loaded(state, tx, client);
            }
        }
        KeyCode::Tab => {
            state.active_category = (state.active_category + 1) % state.categories.len();
            if state.categories[state.active_category].0 == Category::Music {
                ensure_music_tab_loaded(state, tx, client);
            }
        }
        KeyCode::BackTab => {
            state.active_category =
                (state.active_category + state.categories.len() - 1) % state.categories.len();
            if state.categories[state.active_category].0 == Category::Music {
                ensure_music_tab_loaded(state, tx, client);
            }
        }
        KeyCode::Char('/') => {
            state.music.section = YtmSection::Search;
            state.music.search_editing = true;
        }
        KeyCode::Char('r') => {
            ensure_music_section_loaded(state.music.section, true, state, tx, client);
        }
        KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('h') => {
            go_back_music(state);
        }
        KeyCode::Left => {
            let is_grid = state
                .music
                .current_page()
                .is_some_and(|p| p.tracks.is_empty() && !p.shelves.is_empty());
            if is_grid && state.music.cursor > 0 {
                state.music.cursor -= 1;
            } else {
                go_back_music(state);
            }
        }
        KeyCode::Char('j') | KeyCode::Down => {
            if items_len > 0 {
                let is_grid = state
                    .music
                    .current_page()
                    .is_some_and(|p| p.tracks.is_empty() && !p.shelves.is_empty());
                let step = if is_grid { music_grid_cols(state) } else { 1 };
                state.music.cursor = (state.music.cursor + step).min(items_len - 1);
                maybe_load_more_music_section(state, tx, client);
            }
        }
        KeyCode::Char('k') | KeyCode::Up => {
            let is_grid = state
                .music
                .current_page()
                .is_some_and(|p| p.tracks.is_empty() && !p.shelves.is_empty());
            let step = if is_grid { music_grid_cols(state) } else { 1 };
            state.music.cursor = state.music.cursor.saturating_sub(step);
        }
        KeyCode::PageDown => {
            if items_len > 0 {
                state.music.cursor = (state.music.cursor + 10).min(items_len - 1);
                maybe_load_more_music_section(state, tx, client);
            }
        }
        KeyCode::PageUp => {
            state.music.cursor = state.music.cursor.saturating_sub(10);
        }
        KeyCode::Home | KeyCode::Char('g') => state.music.cursor = 0,
        KeyCode::End | KeyCode::Char('G') => {
            if items_len > 0 {
                state.music.cursor = items_len - 1;
                maybe_load_more_music_section(state, tx, client);
            }
        }
        KeyCode::Enter => {
            activate_music_item(state.music.cursor, state, pool, tx, client).await;
        }
        KeyCode::Char(' ') => {
            if state.has_live_ipc() {
                state.live_playback.paused = !state.live_playback.paused;
                state.send_player_cmd(PlayerCommand::TogglePause);
            } else {
                activate_music_item(state.music.cursor, state, pool, tx, client).await;
            }
        }
        KeyCode::Char('>') | KeyCode::Char('N') => {
            if let Some(next_idx) = state.music.next_queue_index(true) {
                play_music_track_at(next_idx, None, false, state, pool, tx, client).await;
                maybe_load_more_up_next(state, tx, client);
            }
        }
        KeyCode::Char('<') | KeyCode::Char('B') => {
            if let Some(prev_idx) = state.music.prev_queue_index() {
                play_music_track_at(prev_idx, None, false, state, pool, tx, client).await;
            }
        }
        KeyCode::Right => {
            let is_grid = state
                .music
                .current_page()
                .is_some_and(|p| p.tracks.is_empty() && !p.shelves.is_empty());
            if is_grid {
                if items_len > 0 {
                    state.music.cursor = (state.music.cursor + 1).min(items_len - 1);
                }
            } else if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::SeekRelative(10.0));
            }
        }
        KeyCode::Char(']') => {
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::SeekRelative(10.0));
            }
        }
        KeyCode::Char('[') => {
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::SeekRelative(-10.0));
            }
        }
        KeyCode::Char('+') | KeyCode::Char('=') => {
            state.live_playback.volume = (state.live_playback.volume + 5).clamp(0, 100);
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
            }
        }
        KeyCode::Char('-') | KeyCode::Char('_') => {
            state.live_playback.volume = (state.live_playback.volume - 5).clamp(0, 100);
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
            }
        }
        KeyCode::Char('z') => {
            state.music.shuffle = !state.music.shuffle;
            state.show_toast(if state.music.shuffle {
                "Shuffle ON"
            } else {
                "Shuffle OFF"
            });
        }
        KeyCode::Char('R') => {
            state.music.repeat = state.music.repeat.next();
            state.show_toast(format!("Repeat: {}", state.music.repeat.label()));
        }
        KeyCode::Char('v') => {
            state.music.video_mode = !state.music.video_mode;
            let resume = if state.has_live_ipc() && state.active_playback_pos > 2.0 {
                Some(state.active_playback_pos)
            } else {
                None
            };
            state.show_toast(if state.music.video_mode {
                "Music Video mode ON"
            } else {
                "Windowless Audio mode ON"
            });
            let music_track_playing = state.music.current_track().is_some_and(|tr| {
                state.active_playback_video_id.as_deref() == Some(tr.video_id.as_str())
            });
            if music_track_playing {
                play_music_track_at(
                    state.music.queue_index,
                    resume,
                    false,
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
        }
        KeyCode::Char('u') | KeyCode::Char('y') | KeyCode::Char('i') => {
            let target = match code {
                KeyCode::Char('u') => YtmRightPaneTab::UpNext,
                KeyCode::Char('i') => YtmRightPaneTab::Info,
                _ => match state.music.right_tab {
                    YtmRightPaneTab::Lyrics => YtmRightPaneTab::UpNext,
                    YtmRightPaneTab::UpNext | YtmRightPaneTab::Info => YtmRightPaneTab::Lyrics,
                },
            };
            if state.music.right_tab != target || !state.music.right_drawer_open {
                state.kitty_flush_needed = true;
            }
            state.music.right_tab = target;
            state.music.right_drawer_open = true;
        }
        KeyCode::Char('l') => {
            toggle_music_like(state, client);
        }
        KeyCode::Char('K') => {
            let tr_opt = state
                .music
                .preview_item
                .as_ref()
                .and_then(|p| p.to_track())
                .or_else(|| {
                    state
                        .music
                        .selectable_items()
                        .get(state.music.cursor)
                        .and_then(|it| it.to_track())
                })
                .or_else(|| state.music.current_track().cloned());
            karaoke_ops::send_tracks_to_karaoke(
                tr_opt.into_iter().collect(),
                state,
                pool,
                tx,
                client,
            )
            .await;
        }
        KeyCode::Char('D') => {
            let tr_opt = state
                .music
                .preview_item
                .as_ref()
                .and_then(|p| p.to_track())
                .or_else(|| {
                    state
                        .music
                        .selectable_items()
                        .get(state.music.cursor)
                        .and_then(|it| it.to_track())
                })
                .or_else(|| state.music.current_track().cloned());
            if let Some(tr) = tr_opt {
                open_music_download_modal(&tr, state);
            } else {
                state.show_toast("Select a song first, then press [D] to download.");
            }
        }
        _ => {}
    }
    false
}

fn spawn_linux_front_task(
    auto_pip: bool,
    auto_fullscreen: bool,
    corner_idx: usize,
    player_pid: Option<u32>,
    tx: Option<tokio::sync::mpsc::Sender<AppMessage>>,
) {
    #[cfg(target_os = "linux")]
    {
        tokio::spawn(async move {
            let (outcome, yielded) = services::pip::bring_player_to_front(
                player_pid,
                corner_idx,
                auto_pip,
                auto_fullscreen,
            )
            .await;
            if let Some(sender) = tx {
                if let Some((address, mode)) = yielded {
                    let _ = sender
                        .send(AppMessage::LinuxFullscreenYielded { address, mode })
                        .await;
                }
                let _ = sender.send(AppMessage::LinuxPipOutcome(outcome)).await;
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (auto_pip, auto_fullscreen, corner_idx, player_pid, tx);
    }
}

fn spawn_linux_pip_task(
    enabled: bool,
    corner_idx: usize,
    player_pid: Option<u32>,
    wait_for_map: bool,
    tx: Option<tokio::sync::mpsc::Sender<AppMessage>>,
) {
    #[cfg(target_os = "linux")]
    {
        tokio::spawn(async move {
            let outcome =
                services::pip::apply_linux_pip(enabled, corner_idx, player_pid, wait_for_map)
                    .await;
            if let Some(sender) = tx {
                let _ = sender.send(AppMessage::LinuxPipOutcome(outcome)).await;
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (enabled, corner_idx, player_pid, wait_for_map, tx);
    }
}

fn spawn_linux_fullscreen_task(
    enable: bool,
    player_pid: Option<u32>,
    wait_for_map: bool,
    tx: Option<tokio::sync::mpsc::Sender<AppMessage>>,
) {
    #[cfg(target_os = "linux")]
    {
        tokio::spawn(async move {
            let outcome =
                services::pip::apply_linux_fullscreen(enable, player_pid, wait_for_map).await;
            if let Some(sender) = tx {
                let _ = sender.send(AppMessage::LinuxPipOutcome(outcome)).await;
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (enable, player_pid, wait_for_map, tx);
    }
}

fn toggle_live_fullscreen_action(
    state: &mut AppState,
    tx: &tokio::sync::mpsc::Sender<AppMessage>,
) {
    let next = !state.live_playback.fullscreen;
    state.live_playback.fullscreen = next;
    if next {
        state.live_playback.pip_mode = false;
        state.live_playback.ontop = false;
        state.config.auto_pip = false;
        let _ = state.config.save();
    }
    state.send_player_cmd(PlayerCommand::SetFullscreen(next));
    spawn_linux_fullscreen_task(
        next,
        state.live_playback.player_pid,
        !state.has_live_ipc(),
        Some(tx.clone()),
    );
}

fn toggle_live_pip_action(state: &mut AppState, tx: &tokio::sync::mpsc::Sender<AppMessage>) {
    let next = !state.live_playback.pip_mode;
    state.live_playback.pip_mode = next;
    state.live_playback.ontop = next;
    state.config.auto_pip = next;
    if next {
        state.live_playback.fullscreen = false;
        state.config.auto_fullscreen = false;
    }
    let _ = state.config.save();
    state.send_player_cmd(PlayerCommand::SetPipMode(next));
    spawn_linux_pip_task(
        next,
        state.live_playback.pip_corner_idx,
        state.live_playback.player_pid,
        false,
        Some(tx.clone()),
    );
}

fn cycle_live_pip_corner_action(
    state: &mut AppState,
    tx: &tokio::sync::mpsc::Sender<AppMessage>,
) {
    let n = services::pip::PIP_PRESETS.len();
    if !state.live_playback.pip_mode {
        state.live_playback.pip_mode = true;
        state.live_playback.ontop = true;
        state.live_playback.fullscreen = false;
        state.config.auto_pip = true;
        state.config.auto_fullscreen = false;
    } else {
        state.live_playback.pip_corner_idx = (state.live_playback.pip_corner_idx + 1) % n;
    }
    let _ = state.config.save();
    let idx = state.live_playback.pip_corner_idx;
    state.send_player_cmd(PlayerCommand::ApplyPipCorner(idx));
    spawn_linux_pip_task(
        true,
        idx,
        state.live_playback.player_pid,
        false,
        Some(tx.clone()),
    );
}

async fn refresh_continue_watching_state(state: &mut AppState, pool: &SqlitePool) {
    if let Ok(cw) = get_continue_watching(pool).await {
        if let Some(idx) = state
            .categories
            .iter()
            .position(|(c, _)| *c == Category::ContinueWatching)
        {
            let new_len = cw.len();
            state.categories[idx].1 = cw;
            if state.category_cursors[idx] >= new_len {
                state.category_cursors[idx] = new_len.saturating_sub(1);
            }
        }
    }
    if let Ok(meta) = get_continue_watching_meta_map(pool).await {
        state.continue_watching_meta = meta;
    }
}

async fn pin_video_to_continue_watching(
    video: &VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
) {
    let _ = pin_to_continue_watching(pool, video, now_unix()).await;
    refresh_continue_watching_state(state, pool).await;
    let count = state
        .categories
        .iter()
        .find(|(c, _)| *c == Category::ContinueWatching)
        .map(|(_, v)| v.len())
        .unwrap_or(0);
    let short_title: String = video.title.chars().take(36).collect();
    state.show_toast(format!(
        "Added \"{short_title}\" to Continue Watching ({count})"
    ));
}

async fn remove_video_from_continue_watching(
    video: &VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
) {
    let _ = remove_continue_watching(pool, &video.id).await;
    refresh_continue_watching_state(state, pool).await;
    let short_title: String = video.title.chars().take(36).collect();
    state.show_toast(format!("Removed \"{short_title}\" from Continue Watching"));
}

fn maybe_trigger_infinite_scroll(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    force: bool,
) {
    let cat = state.categories[state.active_category].0;
    maybe_trigger_infinite_scroll_for(cat, state, pool, tx, client, force);
}

fn set_shorts_source(
    src: ShortsSource,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    state.shorts_source = src;
    state.sync_active_shorts_list();
    let is_empty = match src {
        ShortsSource::Suggested => state.shorts_suggested.is_empty(),
        ShortsSource::Subscribed => state.shorts_subscribed.is_empty(),
    };
    state.show_toast(format!("Shorts: {}", src.label()));
    if is_empty {
        maybe_trigger_infinite_scroll_for(Category::Shorts, state, pool, tx, client, true);
    }
}

fn maybe_trigger_infinite_scroll_for(
    cat: Category,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    force: bool,
) {
    let Some(url) = cat.url() else {
        return;
    };
    let key = state.active_feed_key_for(cat).to_string();
    if state.is_fetching_more {
        return;
    }
    if !force {
        if state.exhausted_feeds.contains(&key) {
            return;
        }
        if let Some(ts) = state.last_pagination_at {
            if ts.elapsed() < Duration::from_millis(400) {
                return;
            }
        }
    }

    let current_len = state
        .categories
        .iter()
        .find(|(c, _)| *c == cat)
        .map(|(_, l)| l.len())
        .unwrap_or(0);
    state.is_fetching_more = true;
    state.last_pagination_at = Some(Instant::now());

    let id_gen_arc = state.identity_gen.clone();
    let expected_gen = id_gen_arc.load(std::sync::atomic::Ordering::Acquire);

    // Dedicated Shorts pagination path (Suggested via InnerTube / Subscribed across channels)
    if key == SHORTS_SUGGESTED {
        let client_clone = client.clone();
        let tx_m = tx.clone();
        let sess_opt = state.auth_vault.active_account().cloned();
        let tok_opt = state.feed_continuations.get(&key).cloned();
        let ck = if sess_opt.is_some() {
            state.config.cookies_path().ok()
        } else {
            None
        };
        let gen_ref = id_gen_arc.clone();
        tokio::spawn(async move {
            let mut items = Vec::new();
            let mut next_cont = tok_opt;
            for _ in 0..2 {
                if let Ok(page) =
                    fetch_suggested_shorts(&client_clone, sess_opt.as_ref(), next_cont.as_deref())
                        .await
                {
                    let mut seen: HashSet<String> = items.iter().map(|v: &VideoItem| v.id.clone()).collect();
                    for v in page.videos {
                        if seen.insert(v.id.clone()) {
                            items.push(v);
                        }
                    }
                    next_cont = page.continuation;
                    if items.len() >= 8 || next_cont.is_none() {
                        break;
                    }
                } else {
                    break;
                }
            }
            if items.is_empty() && next_cont.is_none() {
                let raw = search_youtube(ck.as_deref(), "#shorts", 18).await;
                items = filter_short_items(raw);
            }
            if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            let _ = tx_m
                .send(AppMessage::MoreFeedLoaded {
                    feed_key: key,
                    items,
                    continuation: next_cont,
                })
                .await;
        });
        return;
    }

    if key == SHORTS_SUBSCRIBED {
        if !state.auth_vault.is_authenticated() {
            let _ = tx.try_send(AppMessage::MoreFeedLoaded {
                feed_key: key,
                items: Vec::new(),
                continuation: None,
            });
            return;
        }
        let client_clone = client.clone();
        let tx_m = tx.clone();
        let p_inf = pool.clone();
        let sess_opt = state.auth_vault.active_account().cloned();
        let gen_ref = id_gen_arc.clone();
        tokio::spawn(async move {
            let items =
                fetch_subscribed_shorts_merged(&p_inf, &client_clone, sess_opt.as_ref(), Vec::new(), 20)
                    .await;
            if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            let _ = tx_m
                .send(AppMessage::MoreFeedLoaded {
                    feed_key: key,
                    items,
                    continuation: None,
                })
                .await;
        });
        return;
    }

    // Fast path: signed-in InnerTube shelf (with yt-dlp fallback on error or empty initial page)
    if let (Some(session), Some(browse_id)) = (
        state.auth_vault.active_account().cloned(),
        browse_id_for_feed_key(&key),
    ) {
        let tok_opt = state.feed_continuations.get(&key).cloned();
        let client_clone = client.clone();
        let tx_m = tx.clone();
        let p_inf = pool.clone();
        let cookies = state.config.cookies_path().ok();
        let fallback_url = url.to_string();
        let fallback_start = current_len + 1;
        let fallback_end = fallback_start + 23;
        let gen_ref = id_gen_arc.clone();
        tokio::spawn(async move {
            let had_continuation = tok_opt.is_some();
            match fetch_innertube_shelf(&client_clone, &session, browse_id, tok_opt.as_deref())
                .await
            {
                Ok(page)
                    if !page.videos.is_empty()
                        || page.continuation.is_some()
                        || had_continuation =>
                {
                    if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                        return;
                    }
                    let _ = sync_youtube_watched_items(
                        &p_inf,
                        &page.videos,
                        &page.watched_progress,
                        key == HISTORY,
                        now_unix(),
                    )
                    .await;
                    let _ = tx_m
                        .send(AppMessage::MoreFeedLoaded {
                            feed_key: key,
                            items: page.videos,
                            continuation: page.continuation,
                        })
                        .await;
                }
                _ => {
                    if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                        return;
                    }
                    fetch_feed_range_stream(
                        cookies.as_deref(),
                        fallback_url,
                        key,
                        fallback_start,
                        fallback_end,
                        tx_m,
                    )
                    .await;
                }
            }
        });
        return;
    }

    // Guest Mode public Home Feed pagination (no cookies / no account context)
    if !state.auth_vault.is_authenticated() && key == RECOMMENDED {
        let tok_opt = state.feed_continuations.get(&key).cloned();
        let client_clone = client.clone();
        let tx_m = tx.clone();
        let gen_ref = id_gen_arc.clone();
        tokio::spawn(async move {
            let res = fetch_public_guest_home_feed(&client_clone, tok_opt.as_deref()).await;
            if gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            match res {
                Ok(page) => {
                    let _ = tx_m
                        .send(AppMessage::MoreFeedLoaded {
                            feed_key: key,
                            items: page.videos,
                            continuation: page.continuation,
                        })
                        .await;
                }
                Err(_) => {
                    let _ = tx_m
                        .send(AppMessage::MoreFeedLoaded {
                            feed_key: key,
                            items: Vec::new(),
                            continuation: None,
                        })
                        .await;
                }
            }
        });
        return;
    }

    // Account-only feeds cannot be paginated in Guest Mode
    if !state.auth_vault.is_authenticated() {
        let _ = tx.try_send(AppMessage::MoreFeedLoaded {
            feed_key: key,
            items: Vec::new(),
            continuation: None,
        });
        return;
    }

    // Fallback path: yt-dlp playlist slice (with approximate_date enabled)
    let start = current_len + 1;
    let end = start + 23;
    let cookies = state.config.cookies_path().ok();
    let tx_m = tx.clone();
    let u = url.to_string();
    tokio::spawn(async move {
        fetch_feed_range_stream(cookies.as_deref(), u, key, start, end, tx_m).await;
    });
}

fn scroll_down_grid_and_prefetch(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    cols: usize,
    rows_step: usize,
    list_len: usize,
) {
    if list_len == 0 {
        maybe_trigger_infinite_scroll(state, pool, tx, client, false);
        return;
    }
    let cols = cols.max(1);
    let step = cols * rows_step.max(1);
    let c = &mut state.category_cursors[state.active_category];
    if *c + step < list_len {
        *c += step;
    } else {
        // Allow stepping down onto the incomplete final row cleanly instead of switching tabs.
        let cur_row = *c / cols;
        let last_row = (list_len - 1) / cols;
        if cur_row < last_row {
            *c = list_len - 1;
        }
    }

    let cur_row = state.category_cursors[state.active_category] / cols;
    let total_rows = list_len.div_ceil(cols);
    if cur_row + 2 >= total_rows {
        maybe_trigger_infinite_scroll(state, pool, tx, client, false);
    }
}

async fn toggle_watch_later(
    video: &VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
    client: &reqwest::Client,
) {
    let active_session = state.auth_vault.active_account().cloned();
    if state.watch_later_sources.contains_key(&video.id) {
        let _ = remove_from_watch_later(pool, &video.id).await;
        state.watch_later_sources.remove(&video.id);
        if let Some(sess) = active_session {
            let c_clone = client.clone();
            let vid = video.id.clone();
            tokio::spawn(async move {
                let _ = innertube_edit_watch_later(&c_clone, &sess, &vid, false).await;
            });
            state.show_toast("Removed from Watch Later (Local + YouTube)");
        } else {
            state.show_toast("Removed from Watch Later");
        }
    } else {
        let src = if active_session.is_some() {
            WatchLaterSource::Both
        } else {
            WatchLaterSource::Local
        };
        let _ = add_to_watch_later(pool, video, src, now_unix()).await;
        state.watch_later_sources.insert(video.id.clone(), src);
        if let Some(sess) = active_session {
            let c_clone = client.clone();
            let vid = video.id.clone();
            tokio::spawn(async move {
                let _ = innertube_edit_watch_later(&c_clone, &sess, &vid, true).await;
            });
            state.show_toast("Added to Watch Later (Synced to YouTube)");
        } else {
            state.show_toast("Added to Watch Later");
        }
    }
    if let Ok(wl_items) = get_feed_videos(pool, WATCH_LATER).await {
        if let Some((_, list)) = state
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::WatchLater)
        {
            *list = wl_items;
        }
    }
}

async fn open_analytics(state: &mut AppState, pool: &SqlitePool) {
    state.sync_calendar_tz(pool).await;
    if let Ok(a) = compute_user_analytics_with_options(
        pool,
        state.analysis_range,
        state.analysis_include_yt_sync,
        state.config.analysis.daily_budget_mins,
    )
    .await
    {
        state.analytics = a;
        state.analytics_loaded = true;
    }
    state.overlay = ActiveOverlay::Analytics;
}

fn open_selected_analysis_row(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match state.analysis_tab {
        AnalysisTab::Overview | AnalysisTab::Channels => {
            let sorted =
                sort_channels_by(&state.analytics.top_channels, state.analysis_channel_sort);
            if let Some(ch) = sorted.get(state.analysis_cursor) {
                let stub = VideoItem {
                    id: String::new(),
                    title: ch.channel_name.clone(),
                    uploader: Some(ch.channel_name.clone()),
                    channel_id: ch.channel_id.clone(),
                    ..VideoItem::default()
                };
                open_channel_for_video(&stub, state, tx, client);
            }
        }
        AnalysisTab::Habits => {
            if let Some(item) = state.analytics.recent_watch_log.get(state.analysis_cursor).cloned() {
                let stub = VideoItem {
                    id: item.video_id.clone(),
                    title: item.title,
                    uploader: Some(item.channel_name),
                    channel_id: item.channel_id,
                    duration: (item.video_duration_secs > 0.0)
                        .then_some(item.video_duration_secs.round() as u64),
                    webpage_url: Some(youtube_watch_url(&item.video_id)),
                    ..VideoItem::default()
                };
                state.overlay = ActiveOverlay::None;
                open_detail_for_video(stub, state, pool, tx, client);
            }
        }
    }
}

async fn apply_help_hit(hit: HelpHit, state: &mut AppState, pool: &SqlitePool) {
    match hit {
        HelpHit::SelectCategory(cat) => {
            state.help_category = cat;
            state.help_scroll = 0;
        }
        HelpHit::Close => state.overlay = ActiveOverlay::None,
        HelpHit::OpenSettings => {
            state.settings_query.clear();
            state.settings_cursor = 0;
            state.overlay = ActiveOverlay::Settings;
        }
        HelpHit::OpenSearch => open_search_overlay(state, pool).await,
        HelpHit::OpenStudio => state.overlay = ActiveOverlay::PlayOptions,
        HelpHit::OpenAnalytics => open_analytics(state, pool).await,
        HelpHit::OpenCalendar => {
            state.sync_calendar_tz(pool).await;
            state.overlay = ActiveOverlay::Calendar;
        }
        HelpHit::OpenLogin => {
            open_login_modal(state);
        }
        HelpHit::CycleTheme => {
            state.config.theme_index = (state.config.theme_index + 1) % ui::theme::THEMES.len();
            let _ = state.config.save();
            state.show_toast(format!("Theme: {}", state.base_theme().name));
        }
    }
}

async fn apply_analysis_hit(
    hit: AnalysisHit,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match hit {
        AnalysisHit::SelectTab(tab) => {
            state.analysis_tab = tab;
            state.analysis_cursor = 0;
        }
        AnalysisHit::SelectRange(range) => {
            state.analysis_range = range;
            state.analysis_cursor = 0;
            open_analytics(state, pool).await;
        }
        AnalysisHit::ToggleYtSync => {
            state.analysis_include_yt_sync = !state.analysis_include_yt_sync;
            state.analysis_cursor = 0;
            open_analytics(state, pool).await;
        }
        AnalysisHit::CycleChannelSort => {
            state.analysis_channel_sort = state.analysis_channel_sort.next();
            state.analysis_cursor = 0;
        }
        AnalysisHit::BudgetDelta(delta) => {
            let cur = state.config.analysis.daily_budget_mins as i32;
            state.config.analysis.daily_budget_mins = (cur + delta).clamp(15, 480) as u32;
            let _ = state.config.save();
            open_analytics(state, pool).await;
        }
        AnalysisHit::SelectChannel(idx) | AnalysisHit::SelectSession(idx) => {
            if state.analysis_cursor == idx {
                open_selected_analysis_row(state, pool, tx, client);
            } else {
                state.analysis_cursor = idx;
            }
        }
        AnalysisHit::SelectResume(idx) => {
            if let Some(item) = state.analytics.resume_items.get(idx).cloned() {
                let stub = VideoItem {
                    id: item.video_id.clone(),
                    title: item.title,
                    uploader: (!item.channel_name.is_empty()).then_some(item.channel_name),
                    channel_id: item.channel_id,
                    duration: (item.duration_secs > 0.0).then_some(item.duration_secs.round() as u64),
                    webpage_url: Some(youtube_watch_url(&item.video_id)),
                    ..VideoItem::default()
                };
                state.overlay = ActiveOverlay::None;
                open_detail_for_video(stub, state, pool, tx, client);
            }
        }
    }
}

fn spawn_translate_comment(
    comment_id: String,
    text: String,
    target_lang: String,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if state.detail_comment_translating.contains(&comment_id) {
        return;
    }
    state.detail_comment_translating.insert(comment_id.clone());
    let c_tr = client.clone();
    let tx_tr = tx.clone();
    tokio::spawn(async move {
        let msg = match translate_text(&c_tr, &text, &target_lang).await {
            Ok((translated, src)) => AppMessage::CommentTranslated {
                comment_id,
                target_lang,
                source_lang: src,
                translated_text: Some(translated),
                error: None,
            },
            Err(e) => AppMessage::CommentTranslated {
                comment_id,
                target_lang,
                source_lang: None,
                translated_text: None,
                error: Some(e.to_string()),
            },
        };
        let _ = tx_tr.send(msg).await;
    });
}

fn toggle_translate_comment_node(
    flat_idx: usize,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let flat = state.build_comment_tree();
    let Some(node) = flat.get(flat_idx) else {
        return;
    };
    let cid = node.comment.id.clone();
    let target = state.detail_translate_lang.clone();
    if let Some(existing) = state.detail_comment_translations.get(&cid) {
        if existing.target_lang.eq_ignore_ascii_case(&target) {
            state.detail_comment_translations.remove(&cid);
            return;
        }
    }
    let body = node.comment.text.clone();
    spawn_translate_comment(cid, body, target, state, tx, client);
}

fn translate_focused_thread(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let flat = state.build_comment_tree();
    let Some(cur_node) = flat.get(state.detail_comment_cursor) else {
        return;
    };
    let root_id = cur_node.root_id.clone();
    let target = state.detail_translate_lang.clone();
    let nodes: Vec<(String, String)> = flat
        .into_iter()
        .filter(|n| n.root_id == root_id)
        .map(|n| (n.comment.id, n.comment.text))
        .collect();
    for (cid, body) in nodes {
        spawn_translate_comment(cid, body, target.clone(), state, tx, client);
    }
    state.show_toast(format!(
        "Translating thread to {}...",
        crate::api::translate::lang_badge(&state.detail_translate_lang)
    ));
}

fn open_music_download_modal(track: &crate::api::ytmusic::YtmTrack, state: &mut AppState) {
    state.download_modal.step = crate::state::DownloadModalStep::Configure;
    state.download_modal.kind = crate::state::DownloadMediaKind::Music;
    state.download_modal.video_id = track.video_id.clone();
    state.download_modal.title = track.title.clone();
    state.download_modal.channel_name = if track.artist.trim().is_empty() {
        "YouTube Music".to_string()
    } else {
        track.artist.clone()
    };
    state.download_modal.cursor = 0;
    state.download_modal_tab = 0;
    state.overlay = ActiveOverlay::Download;
    state.kitty_flush_needed = true;
}

fn spawn_refresh_user_playlists(
    state: &AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(sess) = state.auth_vault.active_account().cloned() else {
        return;
    };
    if !sess.capabilities().innertube_cookies {
        return;
    }
    let c = client.clone();
    let tx_p = tx.clone();
    tokio::spawn(async move {
        if let Ok(list) = crate::api::innertube::fetch_user_playlists_catalog(&c, &sess).await {
            let _ = tx_p.send(AppMessage::UserPlaylistsLoaded(list)).await;
        }
    });
}

fn select_watch_later_playlist(
    idx: usize,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(pl) = state.user_playlists.get(idx).cloned() else {
        return;
    };
    state.active_playlist_idx = idx;
    let Some(sess) = state.auth_vault.active_account().cloned() else {
        state.show_toast("Sign in with YouTube cookies ([L]) to browse playlists");
        return;
    };
    state.show_toast(format!("Loading playlist \"{}\"...", pl.title));
    let c = client.clone();
    let tx_p = tx.clone();
    let pid = pl.id.clone();
    tokio::spawn(async move {
        match crate::api::innertube::fetch_playlist_videos(&c, &sess, &pid).await {
            Ok(videos) => {
                let _ = tx_p
                    .send(AppMessage::PlaylistVideosLoaded {
                        playlist_id: pid,
                        videos,
                        error: None,
                    })
                    .await;
            }
            Err(e) => {
                let _ = tx_p
                    .send(AppMessage::PlaylistVideosLoaded {
                        playlist_id: pid,
                        videos: Vec::new(),
                        error: Some(e.to_string()),
                    })
                    .await;
            }
        }
    });
}

fn move_watch_later_item(video_id: &str, direction: isize, state: &mut AppState) -> bool {
    let Some(cat_idx) = state
        .categories
        .iter()
        .position(|(c, _)| *c == Category::WatchLater)
    else {
        return false;
    };
    let list = &mut state.categories[cat_idx].1;
    let clean = video_id.trim_start_matches("RD");
    let Some(pos) = list.iter().position(|v| v.clean_id() == clean) else {
        return false;
    };
    let target = (pos as isize + direction).clamp(0, list.len().saturating_sub(1) as isize) as usize;
    if target == pos {
        return false;
    }
    list.swap(pos, target);
    state.category_cursors[cat_idx] = target;
    true
}

fn delete_active_user_playlist(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let idx = state.active_playlist_idx;
    let Some(pl) = state.user_playlists.get(idx).cloned() else {
        return;
    };
    if pl.id == "WL" || pl.id == "LL" {
        state.show_toast("Watch Later cannot be deleted");
        return;
    }
    let Some(sess) = state.auth_vault.active_account().cloned() else {
        state.show_toast("Sign in with YouTube cookies ([L]) to delete playlists");
        return;
    };
    state.user_playlists.remove(idx);
    state.active_playlist_idx = 0;
    select_watch_later_playlist(0, state, tx, client);
    let c = client.clone();
    let tx_p = tx.clone();
    let pid = pl.id.clone();
    let ptitle = pl.title.clone();
    state.show_toast(format!("Deleting playlist \"{ptitle}\"..."));
    tokio::spawn(async move {
        let (ok, msg) = match crate::api::innertube::delete_youtube_playlist(&c, &sess, &pid).await
        {
            Ok(()) => (true, format!("Deleted playlist \"{ptitle}\"")),
            Err(e) => (false, format!("Delete playlist failed: {e}")),
        };
        let _ = tx_p
            .send(AppMessage::PlaylistActionDone {
                ok,
                message: msg,
                reload_for_video: None,
            })
            .await;
    });
}

fn remove_video_from_active_playlist(
    video: &VideoItem,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let clean = video.clean_id().to_string();
    let pl = state.user_playlists.get(state.active_playlist_idx).cloned();
    let pid = pl.as_ref().map(|p| p.id.clone()).unwrap_or_else(|| "WL".to_string());
    let ptitle = pl
        .as_ref()
        .map(|p| p.title.clone())
        .unwrap_or_else(|| "Watch Later".to_string());

    if let Some(cat_idx) = state
        .categories
        .iter()
        .position(|(c, _)| *c == Category::WatchLater)
    {
        state.categories[cat_idx]
            .1
            .retain(|v| v.clean_id() != clean);
        let new_len = state.categories[cat_idx].1.len();
        if new_len > 0 {
            state.category_cursors[cat_idx] = state.category_cursors[cat_idx].min(new_len - 1);
        } else {
            state.category_cursors[cat_idx] = 0;
        }
    }

    if let Some(sess) = state.auth_vault.active_account().cloned() {
        let c = client.clone();
        let tx_p = tx.clone();
        let vtitle = video.title.clone();
        state.show_toast(format!("Removing \"{vtitle}\" from {ptitle}..."));
        tokio::spawn(async move {
            let (ok, msg) = match crate::api::innertube::edit_youtube_playlist(
                &c, &sess, &pid, &clean, false,
            )
            .await
            {
                Ok(()) => (true, format!("Removed from {ptitle}")),
                Err(e) => (false, format!("Remove failed: {e}")),
            };
            let _ = tx_p
                .send(AppMessage::PlaylistActionDone {
                    ok,
                    message: msg,
                    reload_for_video: None,
                })
                .await;
        });
    } else {
        state.show_toast(format!("Removed locally from {ptitle}"));
    }
}

fn open_playlist_picker_for_video(
    video: VideoItem,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let return_overlay = if state.overlay == ActiveOverlay::PlaylistPicker {
        state.playlist_picker.return_overlay
    } else if state.overlay == ActiveOverlay::MusicAlbum {
        Some(ActiveOverlay::MusicAlbum)
    } else {
        None
    };
    let vid_id = video.clean_id().to_string();
    state.playlist_picker = crate::state::PlaylistPickerState {
        video: Some(video),
        playlists: Vec::new(),
        loading: true,
        cursor: 0,
        creating_new: false,
        new_name_input: String::new(),
        new_privacy_idx: 0,
        status_msg: None,
        row_hitboxes: Vec::new(),
        new_btn_hitbox: None,
        return_overlay,
    };
    state.overlay = ActiveOverlay::PlaylistPicker;
    state.kitty_flush_needed = true;

    let Some(sess) = state.auth_vault.active_account().cloned() else {
        state.playlist_picker.loading = false;
        state.playlist_picker.status_msg =
            Some("Sign in with YouTube cookies ([L]) so playlists sync to your phone.".into());
        return;
    };
    if !sess.capabilities().innertube_cookies {
        state.playlist_picker.loading = false;
        state.playlist_picker.status_msg =
            Some("Import YouTube cookies ([L]) so playlists sync to YouTube & your phone.".into());
        return;
    }
    let c = client.clone();
    let tx_p = tx.clone();
    tokio::spawn(async move {
        match crate::api::innertube::fetch_playlists_for_video(&c, &sess, &vid_id).await {
            Ok(playlists) => {
                let _ = tx_p
                    .send(AppMessage::PlaylistsForVideoLoaded {
                        video_id: vid_id,
                        playlists,
                        error: None,
                    })
                    .await;
            }
            Err(e) => {
                let _ = tx_p
                    .send(AppMessage::PlaylistsForVideoLoaded {
                        video_id: vid_id,
                        playlists: Vec::new(),
                        error: Some(format!("Could not load playlists: {e}")),
                    })
                    .await;
            }
        }
    });
}

fn toggle_playlist_picker_item(
    idx: usize,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if let (Some(pl), Some(vid), Some(sess)) = (
        state.playlist_picker.playlists.get_mut(idx),
        state
            .playlist_picker
            .video
            .as_ref()
            .map(|v| v.clean_id().to_string()),
        state.auth_vault.active_account().cloned(),
    ) {
        let add = !pl.contains_video;
        pl.contains_video = add;
        let pid = pl.id.clone();
        let ptitle = pl.title.clone();
        let c = client.clone();
        let tx_p = tx.clone();
        state.playlist_picker.status_msg = Some(if add {
            format!("Syncing to \"{ptitle}\" on YouTube...")
        } else {
            format!("Removing from \"{ptitle}\" on YouTube...")
        });
        tokio::spawn(async move {
            let (ok, msg) = match crate::api::innertube::edit_youtube_playlist(
                &c, &sess, &pid, &vid, add,
            )
            .await
            {
                Ok(()) => (
                    true,
                    if add {
                        format!("✓ Added to \"{ptitle}\" (synced to YouTube)")
                    } else {
                        format!("Removed from \"{ptitle}\" (synced to YouTube)")
                    },
                ),
                Err(e) => (false, format!("Playlist sync failed: {e}")),
            };
            let _ = tx_p
                .send(AppMessage::PlaylistActionDone {
                    ok,
                    message: msg,
                    reload_for_video: if ok { None } else { Some(vid) },
                })
                .await;
        });
    }
}

fn spawn_offline_download(video: &VideoItem, state: &mut AppState, _pool: &SqlitePool, _tx: &mpsc::Sender<AppMessage>) {
    state.download_modal.step = crate::state::DownloadModalStep::Configure;
    state.download_modal.kind = crate::state::DownloadMediaKind::Video;
    state.download_modal.video_id = video.id.clone();
    state.download_modal.title = video.title.clone();
    state.download_modal.channel_name = video.display_uploader().to_string();
    state.download_modal.video_quality_idx = state.play_quality_idx.min(Quality::ALL.len() - 1);
    state.download_modal.cursor = 0;
    state.download_modal_tab = 0;
    state.overlay = ActiveOverlay::Download;
    state.kitty_flush_needed = true;
}

fn launch_configured_download(state: &mut AppState, pool: &SqlitePool, tx: &mpsc::Sender<AppMessage>) {
    let dm = state.download_modal.clone();
    if dm.video_id.is_empty() {
        return;
    }
    let is_music = dm.kind == crate::state::DownloadMediaKind::Music;
    let quality = Quality::ALL
        .get(dm.video_quality_idx)
        .copied()
        .unwrap_or(state.config.quality);
    let eff_master = state.config.effective_mastering();
    let quality_format = quality.ytdl_format_for_network(
        state.config.dub_preference,
        &state.config.dub_lang,
        false,
        eff_master.codec_priority,
        state.config.network_mode,
    );
    let concurrent_fragments = if state.has_live_ipc() { 1 } else { 4 };
    let rate_limit = if state.has_live_ipc() {
        Some("500K".to_string())
    } else {
        None
    };
    let container_ext = if is_music {
        dm.music_format.ext().to_string()
    } else {
        dm.video_format.ext().to_string()
    };
    let audio_bitrate = if is_music {
        Some(dm.music_bitrate.yt_dlp_quality().to_string())
    } else {
        None
    };
    let task = DownloadTask {
        video_id: dm.video_id.clone(),
        title: dm.title.clone(),
        channel_name: dm.channel_name,
        quality_format,
        is_music,
        container_ext,
        audio_bitrate,
        embed_subtitles: dm.embed_subtitles,
        embed_chapters: dm.embed_chapters,
        embed_metadata: dm.embed_metadata,
        cookies_path: state.config.cookies_path().ok(),
        force_ipv4: state.config.force_ipv4,
        concurrent_fragments,
        rate_limit,
        proxy_url: services::proxy::resolve_ytdlp_proxy_with_env(&state.config.proxy),
    };
    let busy = state
        .active_download
        .as_ref()
        .is_some_and(|j| j.done_path.is_none() && j.error.is_none());
    state.download_modal_tab = 0;
    state.download_modal.step = crate::state::DownloadModalStep::Progress;
    state.overlay = ActiveOverlay::Download;
    if busy {
        state.download_queue.push_back(task);
        let pos = state.download_queue.len();
        state.show_toast(format!("[WAIT] Queued download (#{pos}): {}", dm.title));
    } else {
        state.active_download = Some(DownloadJobState {
            video_id: dm.video_id,
            title: dm.title,
            percent: 0.0,
            speed: String::new(),
            done_path: None,
            error: None,
        });
        spawn_download_task(task, pool.clone(), tx.clone());
    }
}

fn start_next_queued_download(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
) {
    if let Some(next_task) = state.download_queue.pop_front() {
        state.active_download = Some(DownloadJobState {
            video_id: next_task.video_id.clone(),
            title: next_task.title.clone(),
            percent: 0.0,
            speed: String::new(),
            done_path: None,
            error: None,
        });
        state.show_toast(format!("[DL] Starting queued download: {}", next_task.title));
        spawn_download_task(next_task, pool.clone(), tx.clone());
    }
}

async fn apply_settings_dropdown_pick(
    action: HubActionId,
    pick_idx: usize,
    state: &mut AppState,
) {
    use crate::config::{
        GridCardSize, NetworkMode, PerformanceMode, Quality, SponsorBlockMode, UiMode,
        VideoShaderMode,
    };
    state.settings_dropdown = None;
    match action {
        HubActionId::UiModeSwitch => {
            state.config.ui_mode = if pick_idx == 0 { UiMode::Lite } else { UiMode::Pro };
            state.config.ui_mode_chosen = true;
            state.settings_cursor = 0;
            let _ = state.config.save();
            sync_ui_mode_to_live_player(state);
            state.kitty_flush_needed = true;
            state.show_toast(format!("Interface Mode: {}", state.config.ui_mode.label()));
        }
        HubActionId::PerformanceMode => {
            let modes = [
                PerformanceMode::Swift,
                PerformanceMode::Efficient,
                PerformanceMode::Balanced,
                PerformanceMode::Quality,
                PerformanceMode::Manual,
            ];
            if let Some(&m) = modes.get(pick_idx) {
                apply_performance_mode(state, m);
            }
        }
        HubActionId::QualityPreset => {
            if let Some(&q) = Quality::ALL.get(pick_idx) {
                state.config.quality = q;
                state.play_quality_idx = pick_idx;
                let _ = state.config.save();
                state.show_toast(format!("Default Resolution: {}", q.label()));
            }
        }
        HubActionId::SponsorBlockMode => {
            let modes = [
                SponsorBlockMode::AutoSkipAll,
                SponsorBlockMode::SponsorOnly,
                SponsorBlockMode::ShowChaptersOnly,
                SponsorBlockMode::Custom,
                SponsorBlockMode::Off,
            ];
            if let Some(&m) = modes.get(pick_idx) {
                state.config.sponsorblock_mode = m;
                let _ = state.config.save();
                sync_live_sponsorblock_segments(state);
                state.show_toast(format!("SponsorBlock: {}", m.label()));
            }
        }
        HubActionId::ThemePalette => {
            let len = ui::theme::THEMES.len();
            if len > 0 {
                state.config.theme_index = pick_idx % len;
                let _ = state.config.save();
                state.show_toast(format!("Theme: {}", state.base_theme().name));
            }
        }
        HubActionId::GridCardSize => {
            let sizes = [GridCardSize::CinemaLarge, GridCardSize::AdaptiveLarge];
            if let Some(&sz) = sizes.get(pick_idx) {
                state.config.grid_card_size = sz;
                let _ = state.config.save();
                state.show_toast(format!("Video Grid Size: {}", sz.label()));
            }
        }
        HubActionId::ThumbnailStyle => {
            let styles = crate::config::ThumbnailStyle::all();
            if let Some(&st) = styles.get(pick_idx) {
                state.config.thumbnail_style = st;
                let _ = state.config.save();
                state.kitty_flush_needed = true;
                state.show_toast(format!("Thumbnail Style: {}", st.label()));
            }
        }
        HubActionId::GpuBackend => {
            if let Some(&pref) = crate::config::GpuBackendPreference::ALL.get(pick_idx) {
                state.config.gpu_backend = pref;
                state.wayland_compat_tier = api::player::WaylandCompatTier::Standard;
                let _ = state.config.save();
                services::diagnostics::log_info(
                    "SETTINGS",
                    &format!("GPU API preference set to {}", pref.label()),
                );
                state.show_toast(format!(
                    "Video Backend (GPU API): {} (applies on next video)",
                    pref.label()
                ));
            }
        }
        HubActionId::ArabicShaping => {
            if let Some(&mode) = crate::config::ArabicTextShaping::ALL.get(pick_idx) {
                state.config.arabic_text_shaping = mode;
                let _ = state.config.save();
                ui::bidi::set_native_terminal_shaping(
                    mode == crate::config::ArabicTextShaping::NativeTerminal,
                );
                state.kitty_flush_needed = true;
                state.show_toast(format!("Arabic & RTL Shaping: {}", mode.label()));
            }
        }
        HubActionId::TerminalGraphics => {
            let protos = crate::config::TerminalGraphicsProtocol::all();
            if let Some(&proto) = protos.get(pick_idx) {
                state.config.terminal_graphics_protocol = proto;
                let _ = state.config.save();
                apply_terminal_graphics_protocol(state);
                state.kitty_flush_needed = true;
                state.show_toast(format!("Terminal Graphics: {}", proto.label()));
            }
        }
        HubActionId::ModalProportion => {
            let modes = crate::config::ModalProportion::all();
            if let Some(&prop) = modes.get(pick_idx) {
                state.config.modal_proportion = prop;
                let _ = state.config.save();
                state.kitty_flush_needed = true;
                state.show_toast(format!(
                    "Popup & Studio Size: {} ({})",
                    prop.label(),
                    prop.description()
                ));
            }
        }
        HubActionId::VideoDisplayMode => {
            let modes = crate::config::VideoDisplayMode::all();
            if let Some(&m) = modes.get(pick_idx) {
                state.config.video_display_mode = m;
                let _ = state.config.save();
                state.show_toast(format!("Video Display Mode: {}", m.label()));
            }
        }
        HubActionId::AutoUpdateMode => {
            match pick_idx {
                0 => {
                    state.config.update.check_on_startup = false;
                    state.config.update.auto_install = false;
                    state.show_toast("Automatic Updates: Off");
                }
                1 => {
                    state.config.update.check_on_startup = true;
                    state.config.update.auto_install = false;
                    state.show_toast("Automatic Updates: Notify Me");
                }
                _ => {
                    state.config.update.check_on_startup = true;
                    state.config.update.auto_install = true;
                    state.show_toast("Automatic Updates: Auto-Install");
                }
            }
            let _ = state.config.save();
        }
        HubActionId::NetworkMode => {
            let modes = [
                NetworkMode::Normal,
                NetworkMode::CongestedWifi,
                NetworkMode::UltraSaver,
            ];
            if let Some(&m) = modes.get(pick_idx) {
                state.config.network_mode = m;
                let _ = state.config.save();
                state.show_toast(format!("Network Mode: {}", m.label()));
            }
        }
        HubActionId::VideoShaders => {
            let modes = [
                VideoShaderMode::Reference4K,
                VideoShaderMode::NeuralCinema,
                VideoShaderMode::Anime4K,
                VideoShaderMode::Balanced,
                VideoShaderMode::Off,
            ];
            if let Some(&m) = modes.get(pick_idx) {
                apply_shader_mode(state, m);
            }
        }
        _ => {}
    }
}

async fn execute_hub_action(
    id: HubActionId,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match id {
        HubActionId::UiModeSwitch => {
            state.config.ui_mode = state.config.ui_mode.toggle();
            state.config.ui_mode_chosen = true;
            state.settings_cursor = 0;
            let _ = state.config.save();
            sync_ui_mode_to_live_player(state);
            state.kitty_flush_needed = true;
            state.show_toast(format!(
                "Interface Mode: {} (switch anytime in Settings)",
                state.config.ui_mode.label()
            ));
        }
        HubActionId::QualityPreset => {
            state.config.quality = state.config.quality.next();
            state.play_quality_idx = Quality::ALL
                .iter()
                .position(|&q| q == state.config.quality)
                .unwrap_or(0);
            let _ = state.config.save();
        }
        HubActionId::AutoFullscreen => {
            state.config.auto_fullscreen = !state.config.auto_fullscreen;
            if state.config.auto_fullscreen && state.config.auto_pip {
                state.config.auto_pip = false;
            }
            let _ = state.config.save();
            if state.has_live_ipc() {
                let on = state.config.auto_fullscreen;
                state.live_playback.fullscreen = on;
                if on {
                    state.live_playback.pip_mode = false;
                    state.live_playback.ontop = false;
                }
                state.send_player_cmd(PlayerCommand::SetFullscreen(on));
                spawn_linux_fullscreen_task(
                    on,
                    state.live_playback.player_pid,
                    false,
                    Some(tx.clone()),
                );
            }
            let flag = if state.config.auto_fullscreen { "ON" } else { "OFF" };
            state.show_toast(format!("Auto-Fullscreen on Launch: {flag}"));
        }
        HubActionId::PipMode => {
            if state.has_live_ipc() {
                toggle_live_pip_action(state, tx);
                let flag = if state.live_playback.pip_mode { "ON" } else { "OFF" };
                state.show_toast(format!("Floating Picture-in-Picture: {flag}"));
            } else {
                state.config.auto_pip = !state.config.auto_pip;
                if state.config.auto_pip && state.config.auto_fullscreen {
                    state.config.auto_fullscreen = false;
                }
                let _ = state.config.save();
                let flag = if state.config.auto_pip { "ON" } else { "OFF" };
                state.show_toast(format!("Auto-PiP on Launch: {flag}"));
            }
        }
        HubActionId::NetworkMode => {
            cycle_network_mode(state);
        }
        HubActionId::ProxyConfig => {
            state.proxy_modal.editing = false;
            state.proxy_modal.edit_buf.clear();
            state.proxy_modal.tab = if state.is_lite_mode() {
                crate::state::ProxyModalTab::Quick
            } else {
                crate::state::ProxyModalTab::Manual
            };
            state.overlay = ActiveOverlay::Proxy;
            state.kitty_flush_needed = true;
        }
        HubActionId::ForceIpv4 => {
            state.config.force_ipv4 = !state.config.force_ipv4;
            let _ = state.config.save();
            state.show_toast(if state.config.force_ipv4 {
                "Force IPv4 Routing: ON"
            } else {
                "Force IPv4 Routing: OFF"
            });
        }
        HubActionId::AutoAbrDownshift => {
            state.config.auto_abr_downshift = !state.config.auto_abr_downshift;
            let _ = state.config.save();
            state.show_toast(if state.config.auto_abr_downshift {
                "Auto-ABR Stall Downshift: ON"
            } else {
                "Auto-ABR Stall Downshift: OFF"
            });
        }
        HubActionId::SponsorBlockMode => {
            state.config.sponsorblock_mode = state.config.sponsorblock_mode.next();
            let _ = state.config.save();
        }
        HubActionId::VideoShaders => {
            let next = state.config.shader_mode.next();
            apply_shader_mode(state, next);
        }
        HubActionId::PerformanceMode => {
            let next = state.config.performance_mode.next();
            apply_performance_mode(state, next);
        }
        HubActionId::DynamicGovernor => {
            apply_manual_toggle(state, ManualToggle::GovernorMode);
        }
        HubActionId::OrganicGrain => {
            apply_manual_toggle(state, ManualToggle::OrganicGrain);
        }
        HubActionId::InstallShaderPack => {
            spawn_shader_pack_download(state, tx, client, true);
        }
        HubActionId::SubtitlesEnabled => {
            state.config.subtitles_enabled = !state.config.subtitles_enabled;
            let _ = state.config.save();
            sync_live_hud_presets(state);
        }
        HubActionId::OsMediaControls => {
            state.config.os_media_controls = !state.config.os_media_controls;
            let _ = state.config.save();
            if let Some(old) = state.mpris_handle.take() {
                old.shutdown().await;
            }
            if state.config.os_media_controls {
                state.mpris_handle = services::mpris::MprisHandle::start(tx.clone()).await;
                sync_mpris_state(state);
                if state.mpris_handle.is_some() {
                    state.show_toast("OS Media Controls (MPRIS): ON");
                } else {
                    state.show_toast("OS Media Controls: ON (no D-Bus session detected)");
                }
            } else {
                state.show_toast("OS Media Controls (MPRIS): OFF");
            }
        }
        HubActionId::SubtitlePreset => {
            state.config.subtitle_style.cycle_preset();
            let _ = state.config.save();
        }
        HubActionId::SubtitleCollisionGuard => {
            state.config.subtitle_style.collision_avoidance =
                !state.config.subtitle_style.collision_avoidance;
            let _ = state.config.save();
        }
        HubActionId::AmbilightBorders => {
            state.config.ambilight_enabled = !state.config.ambilight_enabled;
            let _ = state.config.save();
        }
        HubActionId::SponsorCatSponsor
        | HubActionId::SponsorCatIntro
        | HubActionId::SponsorCatOutro
        | HubActionId::SponsorCatSelfPromo
        | HubActionId::SponsorCatInteraction
        | HubActionId::SponsorCatFiller => {
            let (cat, label) = match id {
                HubActionId::SponsorCatSponsor => ("sponsor", "Sponsor"),
                HubActionId::SponsorCatIntro => ("intro", "Intro / Intermission"),
                HubActionId::SponsorCatOutro => ("outro", "Outro / Endcards"),
                HubActionId::SponsorCatSelfPromo => ("selfpromo", "Self-Promotion"),
                HubActionId::SponsorCatInteraction => ("interaction", "Interaction Reminder"),
                _ => ("filler", "Filler / Tangent"),
            };
            state.config.sponsorblock_mode = crate::config::SponsorBlockMode::Custom;
            let next = state.config.sponsor_rules.cycle_category(cat);
            if cat == "outro" {
                state.config.skip_outro = next == crate::config::SponsorCategoryPolicy::AutoSkip;
            }
            let _ = state.config.save();
            state.show_toast(format!("SponsorBlock {label}: {} (Custom mode)", next.label()));
        }
        HubActionId::ShowMembersOnlyVideos => {
            state.config.show_members_only_videos = !state.config.show_members_only_videos;
            let _ = state.config.save();
            if let Some(rec_idx) = state
                .categories
                .iter()
                .position(|(c, _)| *c == Category::Recommended)
            {
                let vis_len = state.categories[rec_idx]
                    .1
                    .iter()
                    .filter(|v| {
                        !v.is_shorts()
                            && !state.is_video_watched(&v.id)
                            && (state.config.show_members_only_videos || !v.is_members_only)
                    })
                    .count();
                if state.category_cursors[rec_idx] >= vis_len {
                    state.category_cursors[rec_idx] = vis_len.saturating_sub(1);
                }
                if state.grid_scroll_rows[rec_idx] >= vis_len {
                    state.grid_scroll_rows[rec_idx] = 0;
                }
                if !state.config.show_members_only_videos && vis_len < 12 && !state.is_fetching_more
                {
                    maybe_trigger_infinite_scroll_for(
                        Category::Recommended,
                        state,
                        pool,
                        tx,
                        client,
                        false,
                    );
                }
            }
            state.kitty_flush_needed = true;
            state.show_toast(if state.config.show_members_only_videos {
                "Home Feed: Members-only videos shown ([MEMBERS])"
            } else {
                "Home Feed: Members-only videos hidden"
            });
        }
        HubActionId::GridCardSize => {
            state.config.grid_card_size = state.config.grid_card_size.next();
            let _ = state.config.save();
            state.show_toast(format!(
                "Browse Grid Size: {}",
                state.config.grid_card_size.label()
            ));
        }
        HubActionId::ThumbnailStyle => {
            state.config.thumbnail_style = state.config.thumbnail_style.next();
            let _ = state.config.save();
            state.kitty_flush_needed = true;
            state.show_toast(format!(
                "Thumbnail Style: {}",
                state.config.thumbnail_style.label()
            ));
        }
        HubActionId::GpuBackend => {
            state.config.gpu_backend = state.config.gpu_backend.next();
            state.wayland_compat_tier = api::player::WaylandCompatTier::Standard;
            let _ = state.config.save();
            services::diagnostics::log_info(
                "SETTINGS",
                &format!("GPU API preference set to {}", state.config.gpu_backend.label()),
            );
            state.show_toast(format!(
                "Video Backend (GPU API): {} (applies on next video)",
                state.config.gpu_backend.label()
            ));
        }
        HubActionId::ArabicShaping => {
            state.config.arabic_text_shaping = state.config.arabic_text_shaping.next();
            let _ = state.config.save();
            ui::bidi::set_native_terminal_shaping(
                state.config.arabic_text_shaping == crate::config::ArabicTextShaping::NativeTerminal,
            );
            state.kitty_flush_needed = true;
            state.show_toast(format!(
                "Arabic & RTL Shaping: {}",
                state.config.arabic_text_shaping.label()
            ));
        }
        HubActionId::TerminalGraphics => {
            state.config.terminal_graphics_protocol =
                state.config.terminal_graphics_protocol.next();
            let _ = state.config.save();
            apply_terminal_graphics_protocol(state);
            state.kitty_flush_needed = true;
            state.show_toast(format!(
                "Terminal Graphics: {}",
                state.config.terminal_graphics_protocol.label()
            ));
        }
        HubActionId::ModalProportion => {
            state.config.modal_proportion = state.config.modal_proportion.next();
            let _ = state.config.save();
            state.kitty_flush_needed = true;
            state.show_toast(format!(
                "Popup & Studio Size: {}",
                state.config.modal_proportion.label()
            ));
        }
        HubActionId::VideoDisplayMode => {
            state.config.video_display_mode = state.config.video_display_mode.next();
            let _ = state.config.save();
            state.show_toast(format!(
                "Video Display Mode: {}",
                state.config.video_display_mode.label()
            ));
        }
        HubActionId::ThemePalette => {
            state.config.theme_index = (state.config.theme_index + 1) % ui::theme::THEMES.len();
            let _ = state.config.save();
        }
        HubActionId::RemoteQrModal => {
            state.overlay = ActiveOverlay::Remote;
        }
        HubActionId::CastScan => {
            state.overlay = ActiveOverlay::Cast;
            state.is_scanning_cast = true;
            let tx_c = tx.clone();
            let t_ms = state.config.cast.scan_timeout_ms;
            tokio::spawn(async move {
                let devs = discover_devices(t_ms).await;
                let _ = tx_c.send(AppMessage::CastDevicesDiscovered(devs)).await;
            });
        }
        HubActionId::GoogleAccountHub => {
            open_login_modal(state);
        }
        HubActionId::UploadRadar => {
            state.sync_calendar_tz(pool).await;
            state.overlay = ActiveOverlay::Calendar;
        }
        HubActionId::AnalysisDashboard => {
            open_analytics(state, pool).await;
        }
        HubActionId::CheckUpdates => {
            if state.is_updating || state.update_completed_version.is_some() {
                state.overlay = ActiveOverlay::Update;
                state.kitty_flush_needed = true;
            } else if let Some(info) = state.available_update.clone() {
                state.open_update_modal(info);
            } else {
                state.overlay = ActiveOverlay::Update;
            }
            if !state.is_checking_update && !state.is_updating && state.update_completed_version.is_none() {
                state.is_checking_update = true;
                spawn_update_check(pool, tx, client, false, 0, false);
            }
        }
        HubActionId::WhatsNewNotes => {
            let (ver_label, notes) = if let Some(ref u) = state.available_update {
                let n = if u.simple_notes.is_empty() {
                    services::updater::default_current_release_notes()
                } else {
                    u.simple_notes.clone()
                };
                (u.latest_version.clone(), n)
            } else {
                (
                    services::updater::current_display_version_label(),
                    services::updater::default_current_release_notes(),
                )
            };
            state.open_post_update_welcome(ver_label, notes);
        }
        HubActionId::ReportIssue => {
            spawn_bug_report_export(state, tx);
        }
        HubActionId::AutoUpdateMode => {
            if !state.config.update.check_on_startup {
                state.config.update.check_on_startup = true;
                state.config.update.auto_install = false;
                state.show_toast("Auto-Update: Check on Startup");
            } else if !state.config.update.auto_install {
                state.config.update.auto_install = true;
                state.show_toast("Auto-Update: Silent Auto-Install");
            } else {
                state.config.update.check_on_startup = false;
                state.config.update.auto_install = false;
                state.show_toast("Auto-Update: Disabled");
            }
            let _ = state.config.save();
        }
    }
}

fn spawn_bug_report_export(state: &mut AppState, tx: &mpsc::Sender<AppMessage>) {
    let runtime_summary = format!(
        "Mode: {} · Quality: {:?} · Decode: {:?} · GPU API: {} · Wayland Tier: {} · SponsorBlock: {:?} · Proxy: {} · Debug: {}",
        state.config.performance_mode.label(),
        state.config.quality,
        state.config.effective_mastering().hwdec,
        state.config.gpu_backend.label(),
        state.wayland_compat_tier.label(),
        state.config.sponsorblock_mode,
        if state.config.proxy.enabled { "ON" } else { "OFF" },
        if state.debug_mode { "ON" } else { "OFF" },
    );
    state.show_toast("Generating privacy-scrubbed bug report...");
    let tx_out = tx.clone();
    tokio::spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            services::diagnostics::export_bug_report(Some(&runtime_summary))
        })
        .await
        .map_err(|e| format!("Report task failed: {e}"))
        .and_then(|inner| inner.map_err(|e| e.to_string()));
        let _ = tx_out.send(AppMessage::BugReportExported(res)).await;
    });
}

async fn toggle_dub_live_or_config(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    state.config.dub_preference = state.config.dub_preference.toggle();
    let want_dub = state.config.dub_preference.is_dub_on();
    let _ = state.config.save();

    if state.has_live_ipc() {
        if let Some(aid) = state.find_audio_track_for_dub(want_dub) {
            state.send_player_cmd(PlayerCommand::SetAudioTrack(aid));
            state.show_toast(if want_dub {
                format!("Switched live to Dubbed Audio (track #{aid})")
            } else {
                format!("Switched live to Original Audio (track #{aid})")
            });
        } else {
            // Single audio stream loaded; seamlessly reload at current timestamp with updated dub filter
            relaunch_live_video_from_pos(state, pool, tx, client).await;
            state.show_toast(format!("Audio Dub: {} (reloading at timestamp)", state.config.dub_preference.label()));
        }
    } else {
        state.show_toast(format!("Audio Dub: {}", state.config.dub_preference.label()));
    }
}

fn active_or_selected_video(state: &AppState) -> Option<VideoItem> {
    if let Some(ref vid_id) = state.active_playback_video_id {
        state
            .all_known_videos()
            .into_iter()
            .find(|v| v.id == *vid_id)
            .or_else(|| state.active_selected_video())
    } else {
        state.active_selected_video()
    }
}

fn cycle_live_mode(state: &mut AppState) {
    state.config.live_mode = state.config.live_mode.next();
    let _ = state.config.save();
    let msg = if state.live_playback.is_live_stream && state.has_live_ipc() {
        format!(
            "Live Profile: {} (press Enter to apply)",
            state.config.live_mode.label()
        )
    } else {
        format!("Live Profile: {}", state.config.live_mode.label())
    };
    state.show_toast(msg);
}

fn cycle_network_mode(state: &mut AppState) {
    let next = state.config.network_mode.next();
    state.config.network_mode = next;
    let _ = state.config.save();

    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::SetNetworkMode(next));
        if next.is_congested()
            && !state.live_playback.is_live_stream
            && !state.live_playback.is_local_file
        {
            if let Some(ref vid) = state.active_playback_video_id {
                let clean = vid.trim_start_matches("RD");
                let now_ts = now_unix();
                if let Some(ladder) = state
                    .stream_ladder_cache
                    .get(vid)
                    .or_else(|| state.stream_ladder_cache.get(clean))
                    .filter(|l| l.is_fresh(now_ts))
                    .cloned()
                {
                    let eff_q = Quality::ALL
                        .get(state.play_quality_idx)
                        .copied()
                        .unwrap_or(state.config.quality);
                    let eff_master = state.config.effective_mastering();
                    if let Some(pair) = ladder.select_best_pair(
                        eff_q,
                        next,
                        eff_master.codec_priority,
                        state.config.dub_preference,
                        &state.config.dub_lang,
                    ) {
                        let cap_h = next.max_height_cap().unwrap_or(720);
                        let should_switch = state.live_playback.current_stream_height == 0
                            || state.live_playback.current_stream_height > cap_h
                            || (state.live_playback.current_stream_fps > 40.0 && pair.fps <= 30.5);
                        if should_switch && state.active_playback_pos > 1.0 {
                            let h = pair.height;
                            let fps = pair.fps;
                            let tbr = pair.tbr_kbps;
                            state.live_playback.current_stream_height = h;
                            state.live_playback.current_stream_fps = fps;
                            state.live_playback.current_stream_tbr_kbps = tbr;
                            state.live_playback.last_abr_switch_at = Some(Instant::now());
                            state.live_playback.recent_stall_times.clear();
                            state.send_player_cmd(PlayerCommand::HotSwitchStream {
                                primary_url: pair.primary_url,
                                audio_url: pair.audio_url,
                                user_agent: pair.user_agent,
                                resume_pos: state.active_playback_pos,
                                osd_message: format!("{} -> {h}p{fps:.0}", next.short_badge()),
                            });
                            state.show_toast(format!(
                                "Network: {} (switched live to {h}p{fps:.0})",
                                next.label()
                            ));
                            return;
                        }
                    }
                }
            }
        }
        state.show_toast(format!("Live Network: {}", next.label()));
    } else {
        state.show_toast(format!("Network Profile: {}", next.label()));
    }
}

fn maybe_trigger_auto_abr_downshift(state: &mut AppState) {
    if state.live_playback.is_live_stream || state.live_playback.is_local_file {
        return;
    }
    let startup_ok = state
        .live_playback
        .playback_started_at
        .map(|t| t.elapsed() >= Duration::from_secs(6))
        .unwrap_or(false);
    if !startup_ok {
        return;
    }

    let now = Instant::now();
    state.live_playback.stall_count = state.live_playback.stall_count.saturating_add(1);
    state.live_playback.recent_stall_times.push(now);
    state
        .live_playback
        .recent_stall_times
        .retain(|t| now.duration_since(*t) <= Duration::from_secs(60));

    if !state.config.auto_abr_downshift || state.active_playback_pos <= 2.0 {
        return;
    }
    let cooldown_ok = state
        .live_playback
        .last_abr_switch_at
        .map(|t| t.elapsed() >= Duration::from_secs(25))
        .unwrap_or(true);
    if !cooldown_ok {
        return;
    }

    let speed_kbps = (state.live_playback.cache_speed_bps * 8) / 1000;
    let slow_speed = state.live_playback.cache_speed_bps > 0
        && state.live_playback.current_stream_tbr_kbps > 0.0
        && (speed_kbps as f64) < state.live_playback.current_stream_tbr_kbps * 0.6;
    let multi_stall = state.live_playback.recent_stall_times.len() >= 2;
    if !(multi_stall || slow_speed) {
        return;
    }

    if state.config.performance_mode.is_swift() {
        let hint_ok = state
            .live_playback
            .last_swift_buffer_hint_at
            .map(|t| t.elapsed() >= Duration::from_secs(20))
            .unwrap_or(true);
        let can_reduce = state.live_playback.current_stream_height == 0
            || state.live_playback.current_stream_height > 720;
        if hint_ok && can_reduce {
            state.live_playback.last_swift_buffer_hint_at = Some(now);
            state.show_toast("Buffering — click [Reduce Resolution] to step down");
        }
        return;
    }

    let Some(ref vid) = state.active_playback_video_id else {
        return;
    };
    let clean_id = vid.trim_start_matches("RD");
    let now_ts = now_unix();
    let Some(ladder) = state
        .stream_ladder_cache
        .get(vid)
        .or_else(|| state.stream_ladder_cache.get(clean_id))
        .filter(|l| l.is_fresh(now_ts))
        .cloned()
    else {
        if multi_stall && !state.config.network_mode.is_congested() {
            state.show_toast(
                "Buffering on Wi-Fi — press [W] or [p]->[w] for Congested Wi-Fi mode",
            );
        }
        return;
    };

    let eff_q = Quality::ALL
        .get(state.play_quality_idx)
        .copied()
        .unwrap_or(state.config.quality);
    let cur_h = if state.live_playback.current_stream_height > 0 {
        state.live_playback.current_stream_height
    } else {
        eff_q.max_height_or_default(state.config.network_mode.max_height_cap().unwrap_or(2160))
    };
    let cur_fps = if state.live_playback.current_stream_fps > 0.0 {
        state.live_playback.current_stream_fps
    } else {
        state
            .config
            .network_mode
            .max_fps_cap()
            .map(|f| f as f32)
            .unwrap_or(60.0)
    };
    let cur_tbr = state.live_playback.current_stream_tbr_kbps;
    let eff_master = state.config.effective_mastering();

    if let Some(next_pair) = ladder.select_lower_tier(
        cur_h,
        cur_fps,
        cur_tbr,
        eff_master.codec_priority,
        state.config.dub_preference,
        &state.config.dub_lang,
    ) {
        let h = next_pair.height;
        let fps = next_pair.fps;
        let tbr = next_pair.tbr_kbps;
        let osd = format!("Auto-ABR: {h}p{fps:.0} (~{tbr:.0} kbps)");
        state.live_playback.current_stream_height = h;
        state.live_playback.current_stream_fps = fps;
        state.live_playback.current_stream_tbr_kbps = tbr;
        state.live_playback.last_abr_switch_at = Some(now);
        state.live_playback.recent_stall_times.clear();
        state.log_studio_event("ABR", format!("Downshifted to {h}p{fps:.0} (~{tbr:.0} kbps)"));
        state.send_player_cmd(PlayerCommand::HotSwitchStream {
            primary_url: next_pair.primary_url,
            audio_url: next_pair.audio_url,
            user_agent: next_pair.user_agent,
            resume_pos: state.active_playback_pos,
            osd_message: osd,
        });
        state.show_toast(format!(
            "Auto-ABR: stepped down to {h}p{fps:.0} (~{tbr:.0} kbps) for smooth Wi-Fi"
        ));
    } else if multi_stall && !state.config.network_mode.is_congested() {
        state.show_toast(
            "Buffering on Wi-Fi — press [W] or [p]->[w] for Congested Wi-Fi mode",
        );
    }
}

async fn relaunch_with_live_opts(
    video: &VideoItem,
    force_from_start: bool,
    force_audio_radio: bool,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::Stop);
    }
    start_nonblocking_playback_with_live_opts(
        video,
        None,
        force_from_start,
        force_audio_radio,
        false,
        state,
        pool,
        tx,
        client,
    )
    .await;
}

async fn relaunch_live_video_from_pos(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let target_vid = active_or_selected_video(state);
    let is_live = target_vid
        .as_ref()
        .map(|v| v.is_live_stream())
        .unwrap_or(false);
    let resume_at = if !is_live && state.active_playback_pos > 2.0 {
        Some(state.active_playback_pos)
    } else {
        None
    };
    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::Stop);
    }
    if let Some(v) = target_vid {
        start_nonblocking_playback(&v, resume_at, state, pool, tx, client).await;
    }
}

fn active_mastering_profile(state: &AppState) -> VideoMasteringProfile {
    state
        .active_selected_video()
        .map(|v| VideoMasteringProfile::from_metadata(v.duration, &v.title))
        .unwrap_or(VideoMasteringProfile::StandardHd)
}

/// Silent non-blocking startup/post-update sync for the unified ArtCNN-C4F16 + SSimDownscaler pack.
/// Skips automatically when shaders are Off (e.g. Raspberry Pi) or both files are already cached.
fn spawn_auto_shader_pack_sync(cfg: &Config, client: &reqwest::Client) {
    if cfg.shader_mode == VideoShaderMode::Off || shader_pack_installed() {
        return;
    }
    let c_s = client.clone();
    tokio::spawn(async move {
        let _ = download_shader_pack(&c_s, false).await;
    });
}

fn spawn_shader_pack_download(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    force: bool,
) {
    state.show_toast("Syncing Shader Pack (ArtCNN-C4F16 FP16 + SSimDownscaler)...");
    let c_s = client.clone();
    let tx_s = tx.clone();
    tokio::spawn(async move {
        let msg = match download_shader_pack(&c_s, force).await {
            Ok(_) => "Shader Pack installed (ArtCNN-C4F16 + SSimDownscaler)".to_string(),
            Err(e) => format!("Shader pack sync failed: {}", e),
        };
        let _ = tx_s.send(AppMessage::ShowToast(msg)).await;
    });
}

fn is_fused_sharp_active(state: &AppState) -> bool {
    state.config.shader_mode != VideoShaderMode::Off
        && matches!(
            state.config.effective_mastering().glsl_stage,
            crate::config::GlslStageMode::Guided444
                | crate::config::GlslStageMode::FullMastering
        )
        && crate::services::platform::detect_player_capabilities().has_shader_opts
}

fn send_picture_grade_live(state: &AppState, grade: PictureGrade) {
    if is_fused_sharp_active(state) {
        let mut no_native_sharp = grade.clamped();
        let sharp = no_native_sharp.sharpness;
        no_native_sharp.sharpness = 0;
        state.send_player_cmd(PlayerCommand::ApplyPictureGrade(no_native_sharp));
        state.send_player_cmd(PlayerCommand::SetFusedSharpness(sharp));
    } else {
        state.send_player_cmd(PlayerCommand::SetFusedSharpness(0));
        state.send_player_cmd(PlayerCommand::ApplyPictureGrade(grade));
    }
}

/// Re-synchronize Picture EQ sharpness cleanly whenever shaders or performance modes change live,
/// preventing double-sharpening (native + fused RCAS) or dropped sharpness when turning shaders Off.
fn resync_picture_eq_for_pipeline_change(state: &AppState) {
    if !state.has_live_ipc() || state.config.ui_mode.is_lite() {
        return;
    }
    let grade = if state.live_playback.picture_bypass {
        PictureGrade::default()
    } else {
        state.config.picture.active_grade()
    };
    send_picture_grade_live(state, grade);
}

fn send_picture_sharpness_live(state: &AppState, sharpness: i64) {
    if is_fused_sharp_active(state) {
        state.send_player_cmd(PlayerCommand::SetFusedSharpness(sharpness));
    } else {
        state.send_player_cmd(PlayerCommand::SetSharpness(sharpness));
    }
}

fn sync_ui_mode_to_live_player(state: &AppState) {
    if !state.has_live_ipc() {
        return;
    }
    if state.config.ui_mode.is_lite() {
        // Sprout mode does not expose Picture EQ — clear any hidden Savage grade immediately.
        send_picture_grade_live(state, PictureGrade::default());
    } else {
        let grade = if state.live_playback.picture_bypass {
            PictureGrade::default()
        } else {
            state.config.picture.active_grade()
        };
        send_picture_grade_live(state, grade);
    }
    sync_live_hud_presets(state);
}

fn sync_live_hud_presets(state: &AppState) {
    if !state.has_live_ipc() {
        return;
    }
    let is_sprout = state.config.ui_mode.is_lite();
    let eff = state.config.effective_mastering();
    let audio_preset_eff = if state.live_playback.audio_eq_bypass {
        AudioEqPreset::Flat
    } else {
        state.config.audio_eq_preset
    };
    let mut lbls = crate::api::player::build_hud_preset_labels(
        if is_sprout {
            crate::config::PicturePreset::Neutral
        } else {
            state.config.picture.preset
        },
        audio_preset_eff,
        state.config.audio_loudnorm,
        state.config.shader_mode,
        state.config.performance_mode,
        if is_sprout {
            None
        } else {
            state.studio.active_profile.or(state.config.active_content_profile)
        },
        eff,
        is_sprout,
        state.config.subtitles_enabled,
        Some(state.config.default_sub_lang.as_str()),
    );
    if state.live_playback.audio_eq_bypass {
        lbls.audio_preset = if state.config.audio_loudnorm {
            "Bypassed · Night Audio".to_string()
        } else {
            "Bypassed / Flat".to_string()
        };
    }
    state.send_player_cmd(PlayerCommand::SyncHudPresets {
        pic_preset: lbls.pic_preset,
        audio_preset: lbls.audio_preset,
        shader_preset: lbls.shader_preset,
        perf_badge: lbls.perf_badge,
        mode_lbl: lbls.mode_lbl,
        profile_lbl: lbls.profile_lbl,
        scaler_lbl: lbls.scaler_lbl,
        deband_lbl: lbls.deband_lbl,
        pic_bypass: !is_sprout && state.live_playback.picture_bypass,
        ui_mode: lbls.ui_mode,
        sub_lbl: lbls.sub_lbl,
        decode_lbl: lbls.decode_lbl,
    });
}

/// Select a paired Picture EQ preset and immediately synchronize all 6 live UI sliders
/// + clear A/B bypass (while leaving `custom_grade` safely intact for switching back to Custom).
fn apply_paired_picture_preset(state: &mut AppState, preset: PicturePreset) {
    state.config.picture.preset = preset;
    let grade = state.config.picture.active_grade();
    state.live_playback.brightness = grade.brightness;
    state.live_playback.contrast = grade.contrast;
    state.live_playback.saturation = grade.saturation;
    state.live_playback.gamma = grade.gamma;
    state.live_playback.hue = grade.hue;
    state.live_playback.sharpness = grade.sharpness;
    state.live_playback.picture_bypass = false;
}

fn swift_lock_toast(state: &mut AppState) {
    state.show_toast("Locked by Swift mode — switch Mode to customize");
}

fn sync_quality_menu_to_player(state: &AppState) {
    if !state.has_live_ipc()
        || state.live_playback.is_live_stream
        || state.live_playback.is_local_file
    {
        return;
    }
    let Some(ref vid) = state.active_playback_video_id else {
        return;
    };
    let clean_id = vid.trim_start_matches("RD");
    let now_ts = now_unix();
    let Some(ladder) = state
        .stream_ladder_cache
        .get(vid)
        .or_else(|| state.stream_ladder_cache.get(clean_id))
        .filter(|l| l.is_fresh(now_ts))
    else {
        return;
    };
    let (min_h, max_h) = if state.config.performance_mode.is_swift()
        && !matches!(
            state.config.network_mode,
            crate::config::NetworkMode::UltraSaver
        )
    {
        (480, 2160)
    } else {
        (360, 2160)
    };
    let tiers: Vec<serde_json::Value> = ladder
        .available_quality_tiers(min_h, max_h)
        .into_iter()
        .map(|(h, f60, f30)| serde_json::json!({ "h": h, "f60": f60, "f30": f30 }))
        .collect();
    if let Ok(payload) = serde_json::to_string(&tiers) {
        state.send_player_cmd(PlayerCommand::SetQualityMenuOptions(payload));
    }
}

fn spawn_storyboard_task_if_available(
    state: &AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if !state.has_live_ipc()
        || state.live_playback.is_live_stream
        || state.live_playback.is_local_file
    {
        return;
    }
    let Some(vid) = state.active_playback_video_id.clone() else {
        return;
    };
    let clean_id = vid.trim_start_matches("RD");
    let now_ts = now_unix();
    let Some(sb) = state
        .stream_ladder_cache
        .get(&vid)
        .or_else(|| state.stream_ladder_cache.get(clean_id))
        .filter(|l| l.is_fresh(now_ts))
        .and_then(|l| l.storyboard.clone())
    else {
        return;
    };
    let tx_sb = tx.clone();
    let client_sb = client.clone();
    tokio::spawn(async move {
        if let Some(prep) = crate::api::ytdlp::prepare_storyboard_bgra(&client_sb, &vid, &sb).await {
            let _ = tx_sb
                .send(AppMessage::StoryboardReady {
                    video_id: vid,
                    file_path: prep.file_path.to_string_lossy().into_owned(),
                    width: prep.width,
                    height: prep.height,
                    frame_count: prep.frame_count,
                    interval_secs: prep.interval_secs,
                })
                .await;
        }
    });
}

fn trigger_manual_select_quality(
    state: &mut AppState,
    height: u16,
    target_fps: u16,
    tx: &mpsc::Sender<AppMessage>,
) {
    if !state.has_live_ipc()
        || state.live_playback.is_live_stream
        || state.live_playback.is_local_file
    {
        state.show_toast("Quality switching is only available for streaming videos");
        return;
    }
    let Some(vid) = state.active_playback_video_id.clone() else {
        state.show_toast("No active video stream");
        return;
    };
    let clean_id = vid.trim_start_matches("RD");
    let now_ts = now_unix();
    let Some(ladder) = state
        .stream_ladder_cache
        .get(&vid)
        .or_else(|| state.stream_ladder_cache.get(clean_id))
        .filter(|l| l.is_fresh(now_ts))
        .cloned()
    else {
        state.live_playback.pending_quality_switch = Some((height, target_fps));
        let ck_res = state.config.cookies_path().ok();
        let ipv4 = state.config.force_ipv4;
        let tx_res = tx.clone();
        tokio::spawn(async move {
            if let Some(lad) = resolve_stream_ladder(ck_res.as_deref(), &vid, ipv4).await {
                let _ = tx_res
                    .send(AppMessage::StreamLadderResolved {
                        video_id: vid,
                        ladder: lad,
                    })
                    .await;
            }
        });
        state.show_toast(format!("Fetching {height}p stream..."));
        return;
    };

    let eff_master = state.config.effective_mastering();
    if let Some(pair) = ladder.select_exact_quality(
        height,
        target_fps,
        eff_master.codec_priority,
        state.config.dub_preference,
        &state.config.dub_lang,
    ) {
        let h = pair.height;
        let fps = pair.fps;
        let tbr = pair.tbr_kbps;
        state.live_playback.current_stream_height = h;
        state.live_playback.current_stream_fps = fps;
        state.live_playback.current_stream_tbr_kbps = tbr;
        state.live_playback.swift_target_height = h;
        state.live_playback.recent_stall_times.clear();
        state.live_playback.pending_quality_switch = None;
        state.log_studio_event("RES", format!("Switched quality to {h}p{fps:.0}"));
        state.send_player_cmd(PlayerCommand::HotSwitchStream {
            primary_url: pair.primary_url,
            audio_url: pair.audio_url,
            user_agent: pair.user_agent,
            resume_pos: state.active_playback_pos,
            osd_message: format!("Quality -> {h}p{fps:.0}"),
        });
        state.show_toast(format!("Switched quality to {h}p{fps:.0}"));
    } else {
        state.show_toast(format!("No {height}p stream available"));
    }
}

fn trigger_manual_reduce_resolution(state: &mut AppState, tx: &mpsc::Sender<AppMessage>) {
    let min_h: u16 = if state.config.performance_mode.is_swift()
        && !matches!(
            state.config.network_mode,
            crate::config::NetworkMode::UltraSaver
        )
    {
        720
    } else {
        360
    };

    if !state.has_live_ipc() {
        let cur = state.live_playback.swift_target_height;
        let next = if cur > 1080 {
            1080
        } else if cur > 720 {
            720
        } else {
            cur
        };
        if next == cur || cur <= min_h {
            state.show_toast("Already at 720p floor — switch Mode to go lower");
        } else {
            state.live_playback.swift_target_height = next;
            state.show_toast(format!("Swift target reduced to {next}p"));
        }
        return;
    }

    if state.live_playback.is_live_stream || state.live_playback.is_local_file {
        state.show_toast("Reduce Resolution is only available for streaming videos");
        return;
    }

    let eff_q = Quality::ALL
        .get(state.play_quality_idx)
        .copied()
        .unwrap_or(state.config.quality);
    let cur_h = if state.live_playback.current_stream_height > 0 {
        state.live_playback.current_stream_height
    } else if state.config.performance_mode.is_swift() {
        state.live_playback.swift_target_height
    } else {
        eff_q.max_height_or_default(state.config.network_mode.max_height_cap().unwrap_or(2160))
    };

    if cur_h <= min_h {
        state.show_toast(format!(
            "Already at {min_h}p floor — switch Mode to go lower"
        ));
        return;
    }

    let Some(vid) = state.active_playback_video_id.clone() else {
        state.show_toast("No active video stream to reduce");
        return;
    };
    let clean_id = vid.trim_start_matches("RD");
    let now_ts = now_unix();
    let Some(ladder) = state
        .stream_ladder_cache
        .get(&vid)
        .or_else(|| state.stream_ladder_cache.get(clean_id))
        .filter(|l| l.is_fresh(now_ts))
        .cloned()
    else {
        state.live_playback.pending_reduce_resolution = true;
        let ck_res = state.config.cookies_path().ok();
        let ipv4 = state.config.force_ipv4;
        let tx_res = tx.clone();
        tokio::spawn(async move {
            if let Some(lad) = resolve_stream_ladder(ck_res.as_deref(), &vid, ipv4).await {
                let _ = tx_res
                    .send(AppMessage::StreamLadderResolved {
                        video_id: vid,
                        ladder: lad,
                    })
                    .await;
            }
        });
        state.show_toast("Fetching lower resolution tier...");
        return;
    };

    let eff_master = state.config.effective_mastering();
    if let Some(next_pair) = ladder.select_lower_resolution(
        cur_h,
        min_h,
        eff_master.codec_priority,
        state.config.dub_preference,
        &state.config.dub_lang,
    ) {
        let h = next_pair.height;
        let fps = next_pair.fps;
        let tbr = next_pair.tbr_kbps;
        state.live_playback.current_stream_height = h;
        state.live_playback.current_stream_fps = fps;
        state.live_playback.current_stream_tbr_kbps = tbr;
        state.live_playback.swift_target_height = h;
        state.live_playback.recent_stall_times.clear();
        state.live_playback.pending_reduce_resolution = false;
        state.log_studio_event("RES", format!("Reduced resolution to {h}p{fps:.0}"));
        state.send_player_cmd(PlayerCommand::HotSwitchStream {
            primary_url: next_pair.primary_url,
            audio_url: next_pair.audio_url,
            user_agent: next_pair.user_agent,
            resume_pos: state.active_playback_pos,
            osd_message: format!("Reduced -> {h}p{fps:.0}"),
        });
        state.show_toast(format!("Reduced resolution to {h}p{fps:.0}"));
    } else {
        state.show_toast(format!("No lower resolution available (at {cur_h}p)"));
    }
}

fn apply_shader_mode(state: &mut AppState, mode: VideoShaderMode) {
    if state.config.performance_mode.is_swift() {
        swift_lock_toast(state);
        return;
    }
    state.config.shader_mode = mode;
    state.studio.active_profile = None;
    state.config.active_content_profile = None;
    // Always visibly select the paired zero-cost Picture EQ preset so the user sees it active
    // in Picture Equalizer (including live slider positions). Custom sliders stay safely
    // preserved in `custom_grade`, and users can switch back to `Custom` or `Neutral` anytime.
    let rec_pic = mode.recommended_picture_preset();
    apply_paired_picture_preset(state, rec_pic);
    let _ = state.config.save();
    let pic_suffix = format!(" · Picture: {}", rec_pic.short_label());
    if state.has_live_ipc() {
        let prof = active_mastering_profile(state);
        if state.config.performance_mode == PerformanceMode::Manual {
            state.send_player_cmd(PlayerCommand::ApplyManualMastering(
                state.config.manual_mastering,
                mode,
                prof,
            ));
        } else {
            state.send_player_cmd(PlayerCommand::SetShaderMode(
                mode,
                prof,
                state.config.performance_mode,
            ));
        }
        resync_picture_eq_for_pipeline_change(state);
        sync_live_hud_presets(state);
        state.show_toast(format!("Live 4K Shader: {}{}", mode.short_label(), pic_suffix));
    } else {
        state.show_toast(format!("4K Shader: {}{}", mode.short_label(), pic_suffix));
    }
    state.log_studio_event(
        "SHADER",
        format!("Shader -> {}{}", mode.short_label(), pic_suffix),
    );
}

fn apply_performance_mode(state: &mut AppState, mode: PerformanceMode) {
    let was_swift = state.config.performance_mode.is_swift();
    state.config.performance_mode = mode;
    state.studio.active_profile = None;
    state.config.active_content_profile = None;
    if mode.is_swift() {
        state.studio.profile_dropdown_open = false;
        state.studio.hwdec_dropdown_open = false;
        state.live_playback.swift_target_height = 1440;
    } else if was_swift {
        state.play_quality_idx = Quality::ALL
            .iter()
            .position(|&q| q == state.config.quality)
            .unwrap_or(0);
    }
    let _ = state.config.save();
    if state.has_live_ipc() {
        let prof = active_mastering_profile(state);
        if mode == PerformanceMode::Manual {
            state.send_player_cmd(PlayerCommand::ApplyManualMastering(
                state.config.manual_mastering,
                state.config.shader_mode,
                prof,
            ));
        } else if mode.is_swift() {
            state.send_player_cmd(PlayerCommand::SetPerformanceMode(
                mode,
                VideoShaderMode::Off,
                prof,
            ));
            state.send_player_cmd(PlayerCommand::SetShaderMode(
                VideoShaderMode::Off,
                prof,
                mode,
            ));
        } else {
            state.send_player_cmd(PlayerCommand::SetPerformanceMode(
                mode,
                state.config.shader_mode,
                prof,
            ));
            if was_swift {
                state.send_player_cmd(PlayerCommand::SetShaderMode(
                    state.config.shader_mode,
                    prof,
                    mode,
                ));
            }
        }
        resync_picture_eq_for_pipeline_change(state);
        sync_live_hud_presets(state);
        sync_quality_menu_to_player(state);
        state.show_toast(format!("Live Mode: {} ({})", mode.label(), mode.summary()));
    } else {
        state.show_toast(format!("Performance Mode: {} ({})", mode.label(), mode.summary()));
    }
    state.log_studio_event("MODE", format!("Engine Mode -> {}", mode.label()));
}

fn seed_manual_from(state: &mut AppState, preset: PerformanceMode) {
    if state.config.performance_mode.is_swift() {
        swift_lock_toast(state);
        return;
    }
    let saved_hwdec = state.config.manual_mastering.hwdec;
    state.config.manual_mastering = ManualMasteringConfig::from_preset(preset);
    state.config.manual_mastering.hwdec = saved_hwdec;
    state.config.performance_mode = PerformanceMode::Manual;
    let _ = state.config.save();
    if state.has_live_ipc() {
        let prof = active_mastering_profile(state);
        state.send_player_cmd(PlayerCommand::ApplyManualMastering(
            state.config.manual_mastering,
            state.config.shader_mode,
            prof,
        ));
        resync_picture_eq_for_pipeline_change(state);
        sync_live_hud_presets(state);
    }
    state.show_toast(format!(
        "Manual Mode seeded from {} (live GPU settings updated)",
        preset.label()
    ));
}

fn apply_manual_toggle(state: &mut AppState, toggle: ManualToggle) {
    if state.config.performance_mode.is_swift() {
        swift_lock_toast(state);
        return;
    }
    if toggle == ManualToggle::Motion {
        let next = state.config.motion_mode.next();
        apply_motion_mode(state, next);
        return;
    }

    if state.config.performance_mode != PerformanceMode::Manual {
        state.config.manual_mastering =
            ManualMasteringConfig::from_preset(state.config.performance_mode);
        state.config.performance_mode = PerformanceMode::Manual;
    }

    let m = &mut state.config.manual_mastering;
    // Keep overkill / low-benefit internals locked to their optimal cool defaults
    // (preserve user's chosen Decoding Recipe `m.hwdec`).
    m.hdr_compute_peak = false;
    m.gpu_scaler = crate::config::GpuScalerMode::Spline36;
    m.codec_priority = crate::config::CodecPriority::AutoSilicon;
    let desc = match toggle {
        ManualToggle::SuperRes => {
            m.super_res = match m.super_res {
                crate::config::SuperResMode::Off => crate::config::SuperResMode::Auto1080p,
                _ => crate::config::SuperResMode::Off,
            };
            format!("1080p Upscaling: {}", m.super_res.label())
        }
        ManualToggle::GovernorMode => {
            m.governor_mode = m.governor_mode.next();
            format!("Auto Cool Guard: {}", m.governor_mode.label())
        }
        ManualToggle::OrganicGrain => {
            m.organic_grain = match m.organic_grain {
                crate::config::OrganicGrainTier::Off => crate::config::OrganicGrainTier::Subtle,
                _ => crate::config::OrganicGrainTier::Off,
            };
            format!("Film Texture: {}", m.organic_grain.label())
        }
        ManualToggle::CodecPriority => {
            m.codec_priority = m.codec_priority.next();
            format!("Codec Priority: {}", m.codec_priority.label())
        }
        ManualToggle::Hwdec => {
            m.hwdec = m.hwdec.next();
            format!("Hardware Decode: {}", m.hwdec.label())
        }
        ManualToggle::HdrComputePeak => {
            m.hdr_compute_peak = !m.hdr_compute_peak;
            format!(
                "HDR Peak Compute: {}",
                if m.hdr_compute_peak { "ON (Dynamic)" } else { "OFF (Static Cool)" }
            )
        }
        ManualToggle::ToneMap => {
            m.tone_map = m.tone_map.next();
            format!("HDR Tone Mapping: {}", m.tone_map.label())
        }
        ManualToggle::GlslStage => {
            m.glsl_stage = m.glsl_stage.next();
            m.deband = match m.glsl_stage {
                crate::config::GlslStageMode::Off | crate::config::GlslStageMode::LightCas => {
                    crate::config::DebandTier::Off
                }
                crate::config::GlslStageMode::Guided444
                | crate::config::GlslStageMode::FullMastering => {
                    crate::config::DebandTier::OnePassCool
                }
            };
            format!("Color & Banding: {}", m.glsl_stage.label())
        }
        ManualToggle::Deband => {
            m.deband = match m.deband {
                crate::config::DebandTier::Off => crate::config::DebandTier::OnePassCool,
                _ => crate::config::DebandTier::Off,
            };
            format!("Anti-Banding: {}", m.deband.label())
        }
        ManualToggle::GpuScaler => {
            m.gpu_scaler = crate::config::GpuScalerMode::Spline36;
            "Scaler: Spline36 (Optimal)".to_string()
        }
        ManualToggle::DemuxerCache => {
            m.demuxer_cache = m.demuxer_cache.next();
            format!("Video Buffer: {}", m.demuxer_cache.label())
        }
        ManualToggle::Motion => unreachable!(),
    };
    state.studio.active_profile = None;
    state.config.active_content_profile = None;
    let _ = state.config.save();

    if state.has_live_ipc() {
        let prof = active_mastering_profile(state);
        state.send_player_cmd(PlayerCommand::ApplyManualMastering(
            state.config.manual_mastering,
            state.config.shader_mode,
            prof,
        ));
        resync_picture_eq_for_pipeline_change(state);
        sync_live_hud_presets(state);
        if toggle == ManualToggle::CodecPriority {
            state.show_toast(format!("Manual | {desc} (press Enter to reload codec)"));
        } else {
            state.show_toast(format!("Manual Live | {desc}"));
        }
    } else {
        state.show_toast(format!("Manual Mode | {desc}"));
    }
}

fn apply_motion_mode(state: &mut AppState, mode: MotionMode) {
    state.config.motion_mode = mode;
    let _ = state.config.save();
    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::SetMotionMode(mode));
        state.show_toast(format!("Live Motion: {}", mode.label()));
    } else {
        state.show_toast(format!("Motion Mode: {}", mode.label()));
    }
}

fn apply_audio_filter_chain(state: &mut AppState) {
    let chain = build_mpv_audio_filter_chain(
        state.config.active_audio_eq_bands(),
        state.config.audio_eq_preamp_db,
        state.live_playback.audio_eq_bypass,
        state.config.audio_channel_mode,
        state.config.audio_voice_highpass,
        state.config.audio_loudnorm,
    );
    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::SetAudioFilterChain(chain.unwrap_or_default()));
        sync_live_hud_presets(state);
    }
}

/// Apply dedicated YouTube Music DSP chain (`preamp` + EQ + normalization + `alimiter`) live to headless mpv.
fn apply_music_audio_filter_chain(state: &mut AppState) {
    if state.music.karaoke.session_active {
        karaoke_ops::apply_karaoke_dsp_chain(state);
        return;
    }
    let chain = build_music_audio_filter_chain(&state.config.music);
    if state.has_live_ipc()
        && state.music.active_audio_session_id == Some(state.active_session_id)
    {
        state.send_player_cmd(PlayerCommand::SetAudioFilterChain(chain.unwrap_or_default()));
    }
}

fn sync_live_sponsorblock_segments(state: &AppState) {
    if !state.has_live_ipc() {
        return;
    }
    let channel_name = state
        .active_selected_video()
        .map(|v| v.display_uploader().to_string());
    let filtered = filter_segments_for_config(
        &state.detail_sponsor_segments,
        &state.config,
        channel_name.as_deref(),
    );
    state.send_player_cmd(PlayerCommand::UpdateSkipSegments(filtered));
}

fn apply_live_subtitle_style(state: &AppState) {
    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::ApplySubtitleStyle(
            state.config.subtitle_style.clone(),
        ));
    }
}

fn find_live_mpv_sub_track_for_lang(state: &AppState, lang: &str) -> Option<i64> {
    let norm = crate::api::translate::normalize_target_lang(lang).to_ascii_lowercase();
    let short_norm = crate::api::subtitles::normalize_sub_lang_code(lang).to_ascii_lowercase();
    for want_auto in [false, true] {
        if let Some(sid) = state
            .live_playback
            .sub_tracks
            .iter()
            .find(|t| {
                let is_auto = t
                    .title
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase().contains("auto"))
                    .unwrap_or(false);
                if is_auto != want_auto {
                    return false;
                }
                t.lang
                    .as_deref()
                    .map(|l| {
                        let low = l.to_ascii_lowercase();
                        low == norm
                            || low == short_norm
                            || low.starts_with(&format!("{norm}-"))
                            || low.starts_with(&format!("{short_norm}-"))
                            || crate::api::subtitles::normalize_sub_lang_code(&low)
                                .eq_ignore_ascii_case(&short_norm)
                    })
                    .unwrap_or(false)
            })
            .map(|t| t.id)
        {
            return Some(sid);
        }
    }
    None
}

fn attach_subtitles_to_mpv(
    state: &mut AppState,
    tracks: &[crate::api::subtitles::SubtitleTrack],
    preferred_idx_override: Option<usize>,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) -> usize {
    if !tracks.is_empty() {
        state.live_playback.available_yt_subtitles = tracks.to_vec();
    }
    if !state.has_live_ipc() || tracks.is_empty() {
        return 0;
    }

    let preferred_code = preferred_idx_override
        .and_then(|i| tracks.get(i))
        .map(|t| t.code.clone())
        .unwrap_or_else(|| {
            let cfg_lang = state.config.default_sub_lang.trim();
            if cfg_lang.is_empty() {
                "en".to_string()
            } else {
                cfg_lang.to_string()
            }
        });
    let pref_norm = crate::api::translate::normalize_target_lang(&preferred_code).to_ascii_lowercase();
    let should_select = state.config.subtitles_enabled;
    let mut added = 0usize;
    let mut preferred_matched_native = false;

    // Only attach creator-uploaded manual tracks eagerly (no `&tlang=` rate-limit burst!).
    // Attach the preferred language (English by default) FIRST so mpv never auto-selects
    // an earlier alphabetical track (such as `ar`) before the preferred track is added.
    let mut manual_tracks: Vec<&crate::api::subtitles::SubtitleTrack> =
        tracks.iter().filter(|t| !t.is_auto).collect();
    manual_tracks.sort_by_key(|t| {
        let code_low = t.code.to_ascii_lowercase();
        let is_pref = code_low == pref_norm
            || code_low.starts_with(&format!("{pref_norm}-"))
            || crate::api::subtitles::normalize_sub_lang_code(&code_low)
                .eq_ignore_ascii_case(crate::api::subtitles::normalize_sub_lang_code(&pref_norm));
        !is_pref
    });
    for track in manual_tracks {
        let Some(url) = track.url.as_deref() else {
            continue;
        };
        if url.trim().is_empty() {
            continue;
        }
        let code_low = track.code.to_ascii_lowercase();
        let is_preferred = code_low == pref_norm
            || code_low.starts_with(&format!("{pref_norm}-"))
            || crate::api::subtitles::normalize_sub_lang_code(&code_low)
                .eq_ignore_ascii_case(crate::api::subtitles::normalize_sub_lang_code(&pref_norm));
        if is_preferred {
            preferred_matched_native = true;
        }
        let key = format!("{code_low}::false");
        if state.live_playback.loaded_sub_keys.contains(&key) {
            continue;
        }
        let already_in_mpv = state.live_playback.sub_tracks.iter().any(|existing| {
            existing
                .lang
                .as_deref()
                .map(|l| l.eq_ignore_ascii_case(&code_low))
                .unwrap_or(false)
        });
        if already_in_mpv {
            state.live_playback.loaded_sub_keys.insert(key);
            continue;
        }
        state.send_player_cmd(PlayerCommand::AddSubtitleTrack {
            url: url.to_string(),
            title: track.display_label(),
            lang: track.code.clone(),
            select: should_select && is_preferred,
        });
        state.live_playback.loaded_sub_keys.insert(key);
        added += 1;
    }

    // If the user's preferred language wasn't a manual track, resolve it on-demand
    // (direct fetch -> local VTT translation fallback if YouTube returns HTTP 429).
    if should_select && !preferred_matched_native {
        if let Some(sid) = find_live_mpv_sub_track_for_lang(state, &preferred_code) {
            state.live_playback.active_sid = Some(sid);
            state.live_playback.sub_visible = true;
            state.send_player_cmd(PlayerCommand::SetSubTrack(sid));
        } else if let Some(vid) = state.active_playback_video_id.clone() {
            let file_key = format!("file::{pref_norm}");
            if !state.live_playback.loaded_sub_keys.contains(&file_key) {
                spawn_on_demand_subtitle_load(
                    vid,
                    tracks.to_vec(),
                    preferred_code,
                    state,
                    tx,
                    client,
                );
            }
        }
    }

    added
}

fn spawn_on_demand_subtitle_load(
    video_id: String,
    mut tracks: Vec<crate::api::subtitles::SubtitleTrack>,
    target_lang: String,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let label = crate::api::subtitles::subtitle_language_name(&target_lang);
    state.live_playback.sub_loading_lang = Some(label.clone());
    let cookies_path = state.config.cookies_path().ok();
    let force_ipv4 = state.config.force_ipv4;
    let c = client.clone();
    let tx_sub = tx.clone();

    tokio::spawn(async move {
        if tracks.is_empty() {
            tracks = fetch_video_subtitles(cookies_path.as_deref(), &video_id, force_ipv4).await;
        }
        match crate::api::subtitles::prepare_subtitle_track_for_lang(
            &c,
            &video_id,
            &tracks,
            &target_lang,
        )
        .await
        {
            Ok(file) => {
                let _ = tx_sub
                    .send(AppMessage::LiveSubtitleFileReady { video_id, file })
                    .await;
            }
            Err(err) => {
                let _ = tx_sub
                    .send(AppMessage::LiveSubtitleLoadFailed {
                        video_id,
                        lang_label: label,
                        error: err.to_string(),
                    })
                    .await;
            }
        }
    });
}

fn ensure_preferred_subtitle_ready_on_show(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if !state.has_live_ipc()
        || state.live_playback.is_local_file
        || state.live_playback.is_live_stream
    {
        return;
    }
    let cfg_lang = state.config.default_sub_lang.trim();
    let target_raw = if cfg_lang.is_empty() { "en" } else { cfg_lang };
    let norm = crate::api::translate::normalize_target_lang(target_raw);

    if let Some(sid) = find_live_mpv_sub_track_for_lang(state, &norm) {
        if state.live_playback.active_sid != Some(sid) {
            state.live_playback.active_sid = Some(sid);
            state.send_player_cmd(PlayerCommand::SetSubTrack(sid));
        }
        return;
    }

    if state.live_playback.sub_loading_lang.is_some() {
        return;
    }
    if let Some(vid) = state.active_playback_video_id.clone() {
        let tracks = if !state.live_playback.available_yt_subtitles.is_empty() {
            state.live_playback.available_yt_subtitles.clone()
        } else if state
            .detail_video
            .as_ref()
            .is_some_and(|v| v.id == vid)
            && !state.detail_subtitles.is_empty()
        {
            state.detail_subtitles.clone()
        } else {
            let clean = vid.trim_start_matches("RD");
            state
                .stream_ladder_cache
                .get(&vid)
                .or_else(|| state.stream_ladder_cache.get(clean))
                .map(|l| l.subtitles.clone())
                .unwrap_or_default()
        };
        spawn_on_demand_subtitle_load(vid, tracks, norm, state, tx, client);
    }
}

fn select_subtitle_language_live(
    lang: &str,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let norm = crate::api::translate::normalize_target_lang(lang);
    let label = crate::api::subtitles::subtitle_language_name(&norm);
    state.config.default_sub_lang = norm.clone();
    let _ = state.config.save();

    if state.has_live_ipc() {
        if let Some(sid) = find_live_mpv_sub_track_for_lang(state, &norm) {
            state.live_playback.active_sid = Some(sid);
            state.live_playback.sub_visible = true;
            state.send_player_cmd(PlayerCommand::SetSubTrack(sid));
            state.send_player_cmd(PlayerCommand::SetSubVisible(true));
            state.show_toast(format!("Subtitles: {label}"));
        } else if !state.live_playback.is_local_file {
            if let Some(vid) = state.active_playback_video_id.clone() {
                let tracks = if !state.live_playback.available_yt_subtitles.is_empty() {
                    state.live_playback.available_yt_subtitles.clone()
                } else if state
                    .detail_video
                    .as_ref()
                    .is_some_and(|v| v.id == vid)
                    && !state.detail_subtitles.is_empty()
                {
                    state.detail_subtitles.clone()
                } else {
                    let clean = vid.trim_start_matches("RD");
                    state
                        .stream_ladder_cache
                        .get(&vid)
                        .or_else(|| state.stream_ladder_cache.get(clean))
                        .map(|l| l.subtitles.clone())
                        .unwrap_or_default()
                };
                state.show_toast(format!("Loading {label} subtitles..."));
                spawn_on_demand_subtitle_load(vid, tracks, norm, state, tx, client);
            } else {
                state.show_toast(format!("Default Sub Lang: {label}"));
            }
        } else {
            state.show_toast(format!("Default Sub Lang: {label}"));
        }
    } else {
        state.show_toast(format!("Default Sub Lang: {label}"));
    }
}

fn spawn_live_subtitles_fetch(
    video_id: String,
    state: &AppState,
    tx: &mpsc::Sender<AppMessage>,
    is_reload: bool,
) {
    let cookies_path = state.config.cookies_path().ok();
    let force_ipv4 = state.config.force_ipv4;
    let tx_sub = tx.clone();
    tokio::spawn(async move {
        let subtitles =
            fetch_video_subtitles(cookies_path.as_deref(), &video_id, force_ipv4).await;
        let _ = tx_sub
            .send(AppMessage::LiveSubtitlesLoaded {
                video_id,
                subtitles,
                is_reload,
            })
            .await;
    });
}

fn apply_network_mode_exact(state: &mut AppState, next: crate::config::NetworkMode) {
    state.config.network_mode = next;
    let _ = state.config.save();
    if state.has_live_ipc() {
        state.send_player_cmd(PlayerCommand::SetNetworkMode(next));
    }
    state.show_toast(format!("Network Profile: {}", next.label()));
}

fn apply_content_profile(state: &mut AppState, profile: ContentProfile) {
    if state.config.performance_mode.is_swift() {
        swift_lock_toast(state);
        return;
    }
    use crate::config::{
        CodecPriority, DebandTier, DemuxerCachePreset, DynamicGovernorMode, GlslStageMode,
        GpuScalerMode, OrganicGrainTier, SuperResMode, ToneMapMode,
    };
    let saved_hwdec = state.config.manual_mastering.hwdec;
    state.studio.profile_dropdown_open = false;
    state.studio.hwdec_dropdown_open = false;
    state.studio.hwdec_guide_open = false;
    state.studio.active_profile = Some(profile);
    state.config.active_content_profile = Some(profile);
    match profile {
        ContentProfile::Cinema24p => {
            state.config.performance_mode = PerformanceMode::Quality;
            state.config.shader_mode = VideoShaderMode::NeuralCinema;
            state.config.motion_mode = MotionMode::Cadence;
        }
        ContentProfile::Sports60p => {
            state.config.performance_mode = PerformanceMode::Manual;
            state.config.shader_mode = VideoShaderMode::Balanced;
            state.config.motion_mode = MotionMode::Smooth120Hz;
            state.config.manual_mastering = ManualMasteringConfig {
                super_res: SuperResMode::Off,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: saved_hwdec,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::Guided444,
                deband: DebandTier::Off,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Small48M,
                organic_grain: OrganicGrainTier::Off,
                governor_mode: DynamicGovernorMode::Auto,
            };
        }
        ContentProfile::Anime2x => {
            state.config.performance_mode = PerformanceMode::Manual;
            state.config.shader_mode = VideoShaderMode::Anime4K;
            state.config.motion_mode = MotionMode::Off;
            state.config.manual_mastering = ManualMasteringConfig {
                super_res: SuperResMode::Auto1080p,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: saved_hwdec,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::FullMastering,
                deband: DebandTier::OnePassCool,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Medium160M,
                organic_grain: OrganicGrainTier::Off,
                governor_mode: DynamicGovernorMode::Auto,
            };
        }
        ContentProfile::CrispCode => {
            state.config.performance_mode = PerformanceMode::Manual;
            state.config.shader_mode = VideoShaderMode::Balanced;
            state.config.motion_mode = MotionMode::Off;
            state.config.manual_mastering = ManualMasteringConfig {
                super_res: SuperResMode::Off,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: saved_hwdec,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::LightCas,
                deband: DebandTier::Off,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Small48M,
                organic_grain: OrganicGrainTier::Off,
                governor_mode: DynamicGovernorMode::CoolGuard,
            };
        }
        ContentProfile::GamingFast => {
            state.config.performance_mode = PerformanceMode::Manual;
            state.config.shader_mode = VideoShaderMode::Reference4K;
            state.config.motion_mode = MotionMode::Cadence;
            state.config.manual_mastering = ManualMasteringConfig {
                super_res: SuperResMode::Off,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: saved_hwdec,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::Guided444,
                deband: DebandTier::Off,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Small48M,
                organic_grain: OrganicGrainTier::Off,
                governor_mode: DynamicGovernorMode::Auto,
            };
        }
        ContentProfile::PodcastChill => {
            state.config.performance_mode = PerformanceMode::Efficient;
            state.config.shader_mode = VideoShaderMode::Off;
            state.config.motion_mode = MotionMode::Off;
        }
        ContentProfile::HdrShowcase => {
            state.config.performance_mode = PerformanceMode::Manual;
            state.config.shader_mode = VideoShaderMode::NeuralCinema;
            state.config.motion_mode = MotionMode::Cadence;
            state.config.manual_mastering = ManualMasteringConfig {
                super_res: SuperResMode::Auto1080p,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: saved_hwdec,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Bt2446a,
                glsl_stage: GlslStageMode::FullMastering,
                deband: DebandTier::OnePassCool,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Medium160M,
                organic_grain: OrganicGrainTier::Subtle,
                governor_mode: DynamicGovernorMode::Auto,
            };
        }
        ContentProfile::CoolBattery => {
            state.config.performance_mode = PerformanceMode::Efficient;
            state.config.shader_mode = VideoShaderMode::Off;
            state.config.motion_mode = MotionMode::Off;
        }
    }
    // Always visibly select the paired zero-cost Picture EQ preset so Picture Equalizer
    // (preset badge + all 6 live sliders) reflects the active profile immediately.
    // Saved `custom_grade` sliders remain intact so users can switch back anytime.
    let rec_pic = profile.recommended_picture_preset();
    apply_paired_picture_preset(state, rec_pic);
    let _ = state.config.save();
    if state.has_live_ipc() {
        let prof = active_mastering_profile(state);
        if state.config.performance_mode == PerformanceMode::Manual {
            state.send_player_cmd(PlayerCommand::ApplyManualMastering(
                state.config.manual_mastering,
                state.config.shader_mode,
                prof,
            ));
        } else {
            state.send_player_cmd(PlayerCommand::SetPerformanceMode(
                state.config.performance_mode,
                state.config.shader_mode,
                prof,
            ));
        }
        state.send_player_cmd(PlayerCommand::SetMotionMode(state.config.motion_mode));
        resync_picture_eq_for_pipeline_change(state);
        sync_live_hud_presets(state);
    }
    let pic_suffix = format!(" · Picture: {}", rec_pic.short_label());
    state.log_studio_event(
        "MODE",
        format!("Profile -> {}{}", profile.short_label(), pic_suffix),
    );
    state.show_toast(format!("Content Profile: {}{}", profile.label(), pic_suffix));
}

fn apply_hwdec_recipe(state: &mut AppState, mode: crate::config::HwdecMode) {
    if state.config.performance_mode.is_swift() {
        swift_lock_toast(state);
        return;
    }
    state.studio.hwdec_dropdown_open = false;
    state.studio.hwdec_guide_open = false;
    state.config.manual_mastering.hwdec = mode;
    let _ = state.config.save();
    let live = state.has_live_ipc();
    if live {
        state.send_player_cmd(PlayerCommand::SetDecodeRecipe(mode));
        sync_live_hud_presets(state);
    }
    state.log_studio_event("DECODE", format!("Recipe -> {}", mode.label()));
    if live && mode == crate::config::HwdecMode::CpuSmoothQueue {
        state.show_toast("Decode: Smooth CPU Queue (pre-load buffer starts on next video)");
    } else {
        state.show_toast(format!("Decode Recipe: {}", mode.label()));
    }
}

async fn apply_play_options_hit(
    hit: PlayOptionsHit,
    click_col: u16,
    hit_rect: ratatui::layout::Rect,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match hit {
        PlayOptionsHit::SelectPage(page) => {
            state.studio.page = page;
            state.studio.pane_focus = 0;
            state.studio.picture_dropdown_open = false;
            state.studio.eq_dropdown_open = false;
            state.studio.profile_dropdown_open = false;
            state.studio.hwdec_dropdown_open = false;
            state.studio.hwdec_guide_open = false;
            state.studio.sub_lang_dropdown_open = false;
        }
        PlayOptionsHit::FocusPane(pane) => {
            state.studio.pane_focus = pane.min(1);
        }
        PlayOptionsHit::FocusSection(sec) => {
            state.studio.page = match sec {
                0 => StudioPage::MasteringGpu,
                1 => StudioPage::AudioSync,
                2 => StudioPage::CaptionsSkip,
                3 | 4 => StudioPage::MasteringGpu,
                _ => StudioPage::Deck,
            };
        }
        PlayOptionsHit::SelectQuality(i) => {
            if state.config.performance_mode.is_swift() {
                swift_lock_toast(state);
            } else if let Some(q) = Quality::ALL.get(i).copied() {
                state.play_quality_idx = i;
                state.config.quality = q;
                let _ = state.config.save();
            }
        }
        PlayOptionsHit::SelectPlayer(pl) => {
            state.config.player = pl;
            let _ = state.config.save();
        }
        PlayOptionsHit::CycleCodecPriority => {
            if state.config.performance_mode.is_swift() {
                swift_lock_toast(state);
                return;
            }
            if state.config.performance_mode != PerformanceMode::Manual {
                state.config.manual_mastering =
                    ManualMasteringConfig::from_preset(state.config.performance_mode);
                state.config.performance_mode = PerformanceMode::Manual;
            }
            state.config.manual_mastering.codec_priority =
                state.config.manual_mastering.codec_priority.next();
            let lbl = state.config.manual_mastering.codec_priority.label();
            let _ = state.config.save();
            state.show_toast(format!("Codec Priority: {lbl}"));
        }
        PlayOptionsHit::SetCodecPriority(cp) => {
            if state.config.performance_mode.is_swift() {
                swift_lock_toast(state);
                return;
            }
            if state.config.performance_mode != PerformanceMode::Manual {
                state.config.manual_mastering =
                    ManualMasteringConfig::from_preset(state.config.performance_mode);
                state.config.performance_mode = PerformanceMode::Manual;
            }
            state.config.manual_mastering.codec_priority = cp;
            let _ = state.config.save();
            state.show_toast(format!("Codec Priority: {}", cp.label()));
        }
        PlayOptionsHit::SetMaxFpsCap(cap) => {
            state.config.max_fps_cap = cap;
            let _ = state.config.save();
            let msg = cap
                .map(|f| format!("FPS Cap: <= {f}fps (battery saver)"))
                .unwrap_or_else(|| "FPS Cap: Auto (Native 60/120fps)".to_string());
            state.show_toast(msg);
        }
        PlayOptionsHit::RefreshStreamLadder => {
            if let Some(vid) = state
                .active_playback_video_id
                .clone()
                .or_else(|| state.active_selected_video().map(|v| v.id))
            {
                let ck = state.config.cookies_path().ok();
                let ipv4 = state.config.force_ipv4;
                let tx_res = tx.clone();
                state.show_toast("Probing live stream bitrate ladder via yt-dlp...");
                tokio::spawn(async move {
                    if let Some(lad) = resolve_stream_ladder(ck.as_deref(), &vid, ipv4).await {
                        let _ = tx_res
                            .send(AppMessage::StreamLadderResolved {
                                video_id: vid,
                                ladder: lad,
                            })
                            .await;
                    }
                });
            }
        }
        PlayOptionsHit::SetNetworkMode(nm) => {
            apply_network_mode_exact(state, nm);
        }
        PlayOptionsHit::ToggleDub => {
            toggle_dub_live_or_config(state, pool, tx, client).await;
        }
        PlayOptionsHit::CycleDubLang => {
            state.config.dub_lang = next_dub_lang(&state.config.dub_lang);
            let _ = state.config.save();
            if state.has_live_ipc() && state.config.dub_preference.is_dub_on() {
                if let Some(aid) = state.find_audio_track_for_dub(true) {
                    state.send_player_cmd(PlayerCommand::SetAudioTrack(aid));
                }
            }
        }
        PlayOptionsHit::SelectDubLang(code) => {
            state.config.dub_lang = code;
            let _ = state.config.save();
            if state.has_live_ipc() && state.config.dub_preference.is_dub_on() {
                if let Some(aid) = state.find_audio_track_for_dub(true) {
                    state.send_player_cmd(PlayerCommand::SetAudioTrack(aid));
                }
            }
        }
        PlayOptionsHit::ToggleMultistreams => {
            state.config.audio_multistreams = !state.config.audio_multistreams;
            let _ = state.config.save();
        }
        PlayOptionsHit::ToggleLoudnorm => {
            state.config.audio_loudnorm = !state.config.audio_loudnorm;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
        }
        PlayOptionsHit::SelectAudioEq(eq) => {
            state.studio.eq_dropdown_open = false;
            state.config.audio_eq_preset = eq;
            state.live_playback.audio_eq_bypass = false;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.log_studio_event("MODE", format!("Audio EQ -> {}", eq.short_label()));
            state.show_toast(format!("Audio EQ: {}", eq.label()));
        }
        PlayOptionsHit::CycleAudioEq => {
            let next = state.config.audio_eq_preset.next();
            state.config.audio_eq_preset = next;
            state.live_playback.audio_eq_bypass = false;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.log_studio_event("MODE", format!("Audio EQ -> {}", next.short_label()));
            state.show_toast(format!("Audio EQ: {}", next.label()));
        }
        PlayOptionsHit::AudioEqBandDelta(idx, delta) => {
            if idx < 10 {
                if state.config.audio_eq_preset != AudioEqPreset::Custom {
                    state.config.audio_eq_custom_bands = state.config.active_audio_eq_bands();
                    state.config.audio_eq_preset = AudioEqPreset::Custom;
                }
                let next_db = (state.config.audio_eq_custom_bands[idx] + delta).clamp(-12, 12);
                state.config.audio_eq_custom_bands[idx] = next_db;
                state.live_playback.audio_eq_bypass = false;
                state.studio.audio_eq_band_cursor = idx;
                let _ = state.config.save();
                apply_audio_filter_chain(state);
                state.show_toast(format!("EQ {} -> {:+}dB", EQ_BAND_LABELS[idx], next_db));
            }
        }
        PlayOptionsHit::SetAudioEqBand(idx, val_db) => {
            if idx < 10 {
                if state.config.audio_eq_preset != AudioEqPreset::Custom {
                    state.config.audio_eq_custom_bands = state.config.active_audio_eq_bands();
                    state.config.audio_eq_preset = AudioEqPreset::Custom;
                }
                let next_db = val_db.clamp(-12, 12);
                state.config.audio_eq_custom_bands[idx] = next_db;
                state.live_playback.audio_eq_bypass = false;
                state.studio.audio_eq_band_cursor = idx;
                let _ = state.config.save();
                apply_audio_filter_chain(state);
            }
        }
        PlayOptionsHit::AudioEqPreampDelta(delta) => {
            state.config.audio_eq_preamp_db = if delta == 0 {
                0
            } else {
                (state.config.audio_eq_preamp_db + delta).clamp(-12, 6)
            };
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.show_toast(format!(
                "EQ Preamp: {:+}dB",
                state.config.audio_eq_preamp_db
            ));
        }
        PlayOptionsHit::ToggleAudioEqBypass => {
            state.live_playback.audio_eq_bypass = !state.live_playback.audio_eq_bypass;
            apply_audio_filter_chain(state);
            if state.live_playback.audio_eq_bypass {
                state.log_studio_event("MODE", "10-Band EQ Bypassed (Flat 0dB)");
                state.show_toast("10-Band EQ Bypassed (Flat 0dB)");
            } else {
                state.log_studio_event("MODE", "10-Band EQ Active");
                state.show_toast(format!(
                    "10-Band EQ Active ({})",
                    state.config.audio_eq_preset.short_label()
                ));
            }
        }
        PlayOptionsHit::SaveCustomAudioEq => {
            state.config.audio_eq_custom_bands = state.config.active_audio_eq_bands();
            state.config.audio_eq_preset = AudioEqPreset::Custom;
            state.live_playback.audio_eq_bypass = false;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.log_studio_event("MODE", "Saved Custom 10-Band EQ Curve");
            state.show_toast("Saved current curve as Custom EQ");
        }
        PlayOptionsHit::ResetAudioEq => {
            state.config.audio_eq_preset = AudioEqPreset::Flat;
            state.config.audio_eq_custom_bands = [0; 10];
            state.config.audio_eq_preamp_db = 0;
            state.live_playback.audio_eq_bypass = false;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.log_studio_event("MODE", "Reset 10-Band EQ to Flat (0dB)");
            state.show_toast("Reset 10-Band EQ to Flat (0dB)");
        }
        PlayOptionsHit::SelectAudioSpatial(mode) => {
            state.config.audio_channel_mode = mode;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.log_studio_event("MODE", format!("Spatial -> {}", mode.label()));
            state.show_toast(format!("Spatial DSP: {}", mode.label()));
        }
        PlayOptionsHit::ToggleAudioChannelMode => {
            state.config.audio_channel_mode = state.config.audio_channel_mode.next();
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.show_toast(format!(
                "Spatial DSP: {}",
                state.config.audio_channel_mode.label()
            ));
        }
        PlayOptionsHit::ToggleAudioHighpass => {
            state.config.audio_voice_highpass = !state.config.audio_voice_highpass;
            let _ = state.config.save();
            apply_audio_filter_chain(state);
            state.show_toast(format!(
                "Voice 80Hz Highpass: {}",
                if state.config.audio_voice_highpass {
                    "ON"
                } else {
                    "OFF"
                }
            ));
        }
        PlayOptionsHit::AudioDelayDelta(delta_ms) => {
            state.live_playback.audio_delay_ms =
                (state.live_playback.audio_delay_ms + delta_ms).clamp(-5000, 5000);
            state.send_player_cmd(PlayerCommand::SetAudioDelay(
                state.live_playback.audio_delay_ms as f64 / 1000.0,
            ));
        }
        PlayOptionsHit::SetAudioDelay(ms) => {
            state.live_playback.audio_delay_ms = ms.clamp(-5000, 5000);
            state.send_player_cmd(PlayerCommand::SetAudioDelay(
                state.live_playback.audio_delay_ms as f64 / 1000.0,
            ));
        }
        PlayOptionsHit::SetAudioDelayRatio => {
            if hit_rect.width > 1 {
                let rel = (click_col.saturating_sub(hit_rect.x) as f64
                    / hit_rect.width.saturating_sub(1).max(1) as f64)
                    .clamp(0.0, 1.0);
                let raw = ((rel * 2.0 - 1.0) * 500.0).round() as i32;
                let snapped = ((raw as f64 / 25.0).round() as i32 * 25).clamp(-500, 500);
                state.live_playback.audio_delay_ms = snapped;
                state.send_player_cmd(PlayerCommand::SetAudioDelay(snapped as f64 / 1000.0));
            }
        }
        PlayOptionsHit::SelectAudioTrack(aid) => {
            state.live_playback.active_aid = Some(aid);
            state.send_player_cmd(PlayerCommand::SetAudioTrack(aid));
            if let Some(tr) = state.live_playback.audio_tracks.iter().find(|t| t.id == aid) {
                state.config.dub_preference = if tr.is_dubbed {
                    crate::config::DubPreference::PreferDubbed
                } else {
                    crate::config::DubPreference::OriginalOnly
                };
                let _ = state.config.save();
            }
        }
        PlayOptionsHit::ToggleSubtitles => {
            if state.has_live_ipc() {
                state.live_playback.sub_visible = !state.live_playback.sub_visible;
                state.config.subtitles_enabled = state.live_playback.sub_visible;
                state.send_player_cmd(PlayerCommand::SetSubVisible(state.live_playback.sub_visible));
                if state.live_playback.sub_visible {
                    ensure_preferred_subtitle_ready_on_show(state, tx, client);
                }
                sync_live_hud_presets(state);
            } else {
                state.config.subtitles_enabled = !state.config.subtitles_enabled;
            }
            let _ = state.config.save();
        }
        PlayOptionsHit::CycleSubStyle => {
            state.config.subtitle_style.cycle_preset();
            let _ = state.config.save();
            apply_live_subtitle_style(state);
        }
        PlayOptionsHit::SelectSubPreset(preset) => {
            let keep_col = state.config.subtitle_style.collision_avoidance;
            state.config.subtitle_style = SubtitleStyleConfig::from_preset(preset);
            state.config.subtitle_style.collision_avoidance = keep_col;
            let _ = state.config.save();
            apply_live_subtitle_style(state);
        }
        PlayOptionsHit::ToggleSubCollision => {
            state.config.subtitle_style.collision_avoidance =
                !state.config.subtitle_style.collision_avoidance;
            let _ = state.config.save();
        }
        PlayOptionsHit::SetDefaultSubLang(lang) => {
            select_subtitle_language_live(lang, state, tx, client);
        }
        PlayOptionsHit::ToggleSubLangDropdown => {
            state.studio.sub_lang_dropdown_open = !state.studio.sub_lang_dropdown_open;
            if state.studio.sub_lang_dropdown_open {
                state.studio.sub_lang_query.clear();
                state.studio.sub_lang_cursor = 0;
                state.studio.sub_lang_scroll = 0;
            }
        }
        PlayOptionsHit::CloseSubLangDropdown => {
            state.studio.sub_lang_dropdown_open = false;
            state.studio.sub_lang_query.clear();
        }
        PlayOptionsHit::ToggleEqDropdown => {
            state.studio.eq_dropdown_open = !state.studio.eq_dropdown_open;
            if state.studio.eq_dropdown_open {
                state.studio.sub_lang_dropdown_open = false;
                state.studio.eq_dropdown_cursor = crate::config::AudioEqPreset::PRESETS_12
                    .iter()
                    .position(|&p| p == state.config.audio_eq_preset)
                    .unwrap_or(0);
            }
        }
        PlayOptionsHit::CloseEqDropdown => {
            state.studio.eq_dropdown_open = false;
        }
        PlayOptionsHit::ToggleProfileDropdown => {
            if state.config.performance_mode.is_swift() {
                swift_lock_toast(state);
                return;
            }
            state.studio.profile_dropdown_open = !state.studio.profile_dropdown_open;
            if state.studio.profile_dropdown_open {
                state.studio.hwdec_dropdown_open = false;
                state.studio.hwdec_guide_open = false;
                state.studio.profile_dropdown_cursor = state
                    .studio
                    .active_profile
                    .and_then(|p| ContentProfile::ALL.iter().position(|&x| x == p))
                    .unwrap_or(0);
            }
        }
        PlayOptionsHit::CloseProfileDropdown => {
            state.studio.profile_dropdown_open = false;
        }
        PlayOptionsHit::ToggleHwdecDropdown => {
            if state.config.performance_mode.is_swift() {
                swift_lock_toast(state);
                return;
            }
            state.studio.hwdec_dropdown_open = !state.studio.hwdec_dropdown_open;
            if state.studio.hwdec_dropdown_open {
                state.studio.profile_dropdown_open = false;
                state.studio.hwdec_guide_open = false;
                let cur = state.config.effective_mastering().hwdec;
                state.studio.hwdec_dropdown_cursor = crate::config::HwdecMode::ALL
                    .iter()
                    .position(|&m| m == cur)
                    .unwrap_or(0);
            }
        }
        PlayOptionsHit::SetGpuBackend(pref) => {
            state.config.gpu_backend = pref;
            state.wayland_compat_tier = api::player::WaylandCompatTier::Standard;
            let _ = state.config.save();
            services::diagnostics::log_info(
                "STUDIO",
                &format!("GPU API preference set to {}", pref.label()),
            );
            state.show_toast(format!(
                "GPU API: {} (applies on next video launch)",
                pref.label()
            ));
        }
        PlayOptionsHit::CloseHwdecDropdown => {
            state.studio.hwdec_dropdown_open = false;
        }
        PlayOptionsHit::ApplyHwdecMode(mode) => {
            apply_hwdec_recipe(state, mode);
        }
        PlayOptionsHit::ToggleHwdecGuide => {
            state.studio.hwdec_guide_open = !state.studio.hwdec_guide_open;
            if state.studio.hwdec_guide_open {
                state.studio.hwdec_dropdown_open = false;
                state.studio.profile_dropdown_open = false;
            }
        }
        PlayOptionsHit::CloseHwdecGuide => {
            state.studio.hwdec_guide_open = false;
        }
        PlayOptionsHit::TogglePictureDropdown => {
            state.studio.picture_dropdown_open = !state.studio.picture_dropdown_open;
            if state.studio.picture_dropdown_open {
                state.studio.eq_dropdown_open = false;
                state.studio.profile_dropdown_open = false;
                state.studio.sub_lang_dropdown_open = false;
                state.studio.picture_dropdown_cursor = PicturePreset::ALL
                    .iter()
                    .position(|&p| p == state.config.picture.preset)
                    .unwrap_or(0);
            }
        }
        PlayOptionsHit::ClosePictureDropdown => {
            state.studio.picture_dropdown_open = false;
        }
        PlayOptionsHit::PickSubLang(code) => {
            state.studio.sub_lang_dropdown_open = false;
            state.studio.sub_lang_query.clear();
            select_subtitle_language_live(&code, state, tx, client);
        }
        PlayOptionsHit::SubLangDropdownNoop => {}
        PlayOptionsHit::SetSubFont(font) => {
            state.config.subtitle_style.font_family = font.to_string();
            state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
            let _ = state.config.save();
            apply_live_subtitle_style(state);
            state.show_toast(format!("Subtitle Font: {font}"));
        }
        PlayOptionsHit::SubFontSizeDelta(delta) => {
            if delta != 0 {
                let cur = state.config.subtitle_style.font_size as i32;
                state.config.subtitle_style.font_size = (cur + delta).clamp(24, 76) as u32;
                state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
                let _ = state.config.save();
                apply_live_subtitle_style(state);
            }
        }
        PlayOptionsHit::SubBorderDelta(delta) => {
            if delta.abs() > 0.01 {
                let next = (state.config.subtitle_style.border_size + delta).clamp(0.4, 5.0);
                state.config.subtitle_style.border_size = (next * 10.0).round() / 10.0;
                state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
                let _ = state.config.save();
                apply_live_subtitle_style(state);
            }
        }
        PlayOptionsHit::SubMarginYDelta(delta) => {
            if delta != 0 {
                let cur = state.config.subtitle_style.margin_y as i32;
                state.config.subtitle_style.margin_y = (cur + delta).clamp(12, 96) as u32;
                state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
                let _ = state.config.save();
                apply_live_subtitle_style(state);
            }
        }
        PlayOptionsHit::SubShadowDelta(delta) => {
            if delta.abs() > 0.01 {
                let next = (state.config.subtitle_style.shadow_offset + delta).clamp(0.0, 4.0);
                state.config.subtitle_style.shadow_offset = (next * 10.0).round() / 10.0;
                state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
                let _ = state.config.save();
                apply_live_subtitle_style(state);
            }
        }
        PlayOptionsHit::SetSubBackdrop(op) => {
            state.config.subtitle_style.backdrop_opacity = op.clamp(0.0, 1.0);
            state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
            let _ = state.config.save();
            apply_live_subtitle_style(state);
        }
        PlayOptionsHit::SetSubColor(hex) => {
            state.config.subtitle_style.primary_color = hex.to_string();
            state.config.subtitle_style.preset = crate::services::substyler::SubtitlePreset::Custom;
            let _ = state.config.save();
            apply_live_subtitle_style(state);
        }
        PlayOptionsHit::ReloadSubtitles => {
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::ReloadSubtitles);
                if !state.live_playback.is_local_file {
                    if let Some(vid) = state.active_playback_video_id.clone() {
                        spawn_live_subtitles_fetch(vid, state, tx, true);
                        state.log_studio_event(
                            "SUBS",
                            "Fetching & reloading subtitle tracks from YouTube",
                        );
                        state.show_toast("Reloading subtitle tracks...");
                    } else {
                        state.show_toast("Reloading subtitle tracks...");
                    }
                } else {
                    state.log_studio_event("SUBS", "Rescanned local external subtitle files");
                    state.show_toast("Reloading local subtitle files...");
                }
            } else {
                state.show_toast("Launch playback first to reload live subtitle tracks");
            }
        }
        PlayOptionsHit::SetCaptionsTab(tab) => {
            state.studio.captions_tab = Some(tab);
        }
        PlayOptionsHit::SubDelayDelta(delta_ms) => {
            state.live_playback.sub_delay_ms =
                (state.live_playback.sub_delay_ms + delta_ms).clamp(-10000, 10000);
            state.send_player_cmd(PlayerCommand::SetSubDelay(
                state.live_playback.sub_delay_ms as f64 / 1000.0,
            ));
        }
        PlayOptionsHit::SetSubDelay(ms) => {
            state.live_playback.sub_delay_ms = ms.clamp(-10000, 10000);
            state.send_player_cmd(PlayerCommand::SetSubDelay(
                state.live_playback.sub_delay_ms as f64 / 1000.0,
            ));
        }
        PlayOptionsHit::SelectSubTrack(sid) => {
            state.live_playback.active_sid = Some(sid);
            state.live_playback.sub_visible = true;
            state.send_player_cmd(PlayerCommand::SetSubTrack(sid));
        }
        PlayOptionsHit::ScrollSubTracks(delta) => {
            let total = state.live_playback.sub_tracks.len();
            if total > 0 {
                state.studio.sub_track_scroll = if delta > 0 {
                    (state.studio.sub_track_scroll + delta as usize).min(total - 1)
                } else {
                    state.studio.sub_track_scroll.saturating_sub((-delta) as usize)
                };
            }
        }
        PlayOptionsHit::SelectSponsorBlock(mode) => {
            state.config.sponsorblock_mode = mode;
            let _ = state.config.save();
            sync_live_sponsorblock_segments(state);
            state.log_studio_event("SHIELD", format!("AdBlock Shield -> {}", mode.label()));
            state.show_toast(format!("Shield Mode: {}", mode.label()));
        }
        PlayOptionsHit::ToggleSkipOutro => {
            state.config.skip_outro = !state.config.skip_outro;
            let _ = state.config.save();
            sync_live_sponsorblock_segments(state);
        }
        PlayOptionsHit::ReScanSponsorBlock => {
            let target_vid = state
                .active_playback_video_id
                .clone()
                .or_else(|| state.active_selected_video().map(|v| v.id));
            if let Some(vid) = target_vid {
                let c = client.clone();
                let tx_s = tx.clone();
                state.show_toast("Scanning SponsorBlock database...");
                state.log_studio_event("SHIELD", format!("Re-scanning SponsorBlock for {vid}"));
                tokio::spawn(async move {
                    match fetch_sponsor_segments(&c, &vid).await {
                        Ok(segments) => {
                            let _ = tx_s
                                .send(AppMessage::SponsorSegmentsLoaded {
                                    video_id: vid,
                                    segments,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx_s
                                .send(AppMessage::ShowToast(format!(
                                    "SponsorBlock scan failed: {err}"
                                )))
                                .await;
                        }
                    }
                });
            } else {
                state.show_toast("Select or play a video to scan SponsorBlock");
            }
        }
        PlayOptionsHit::UndoLastSponsorSkip => {
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::UndoLastSkip);
                state.log_studio_event("SHIELD", "Requested undo of last SponsorBlock skip");
            } else {
                state.show_toast("Launch playback first to undo last skip");
            }
        }
        PlayOptionsHit::SkipActiveSponsorNow => {
            let pos = state.active_playback_pos;
            let target = state
                .detail_sponsor_segments
                .iter()
                .find(|s| pos >= s.start_time && pos < s.end_time)
                .or_else(|| {
                    state
                        .detail_sponsor_segments
                        .iter()
                        .find(|s| s.start_time > pos)
                });
            if let Some(seg) = target.cloned() {
                if state.has_live_ipc() {
                    let saved = (seg.end_time - pos.max(seg.start_time)).max(0.0);
                    let cat_lbl = crate::api::sponsorblock::category_label(&seg.category);
                    state.active_playback_pos = seg.end_time;
                    state.send_player_cmd(PlayerCommand::SeekAbsolute(seg.end_time));
                    state.sponsor_skips_session += 1;
                    state.log_studio_event(
                        "SKIP",
                        format!("Manual skip {} (+{:.0}s)", cat_lbl, saved),
                    );
                    state.show_toast(format!("Skipped {} (+{:.0}s)", cat_lbl, saved));
                } else {
                    state.show_toast("Launch playback first to skip segment");
                }
            } else {
                state.show_toast("No active or upcoming segment to skip");
            }
        }
        PlayOptionsHit::ToggleWhitelistChannel => {
            if let Some(ch) = state
                .active_selected_video()
                .map(|v| v.display_uploader().trim().to_string())
                .filter(|s| !s.is_empty())
            {
                if let Some(pos) = state
                    .config
                    .sponsorblock_whitelist
                    .iter()
                    .position(|existing| existing.eq_ignore_ascii_case(&ch))
                {
                    state.config.sponsorblock_whitelist.remove(pos);
                    state.show_toast(format!("Removed '{ch}' from AdBlock whitelist"));
                    state.log_studio_event("SHIELD", format!("Un-whitelisted channel {ch}"));
                } else {
                    state.config.sponsorblock_whitelist.push(ch.clone());
                    state.show_toast(format!(
                        "Whitelisted channel '{ch}' (SponsorBlock paused)"
                    ));
                    state.log_studio_event("SHIELD", format!("Whitelisted channel {ch}"));
                }
                let _ = state.config.save();
                sync_live_sponsorblock_segments(state);
            } else {
                state.show_toast("No channel metadata for current selection");
            }
        }
        PlayOptionsHit::RemoveWhitelistChannel(ch) => {
            state
                .config
                .sponsorblock_whitelist
                .retain(|existing| !existing.eq_ignore_ascii_case(&ch));
            let _ = state.config.save();
            sync_live_sponsorblock_segments(state);
            state.show_toast(format!("Removed '{ch}' from whitelist"));
        }
        PlayOptionsHit::CycleSponsorCategory(cat) => {
            if state.config.sponsorblock_mode != SponsorBlockMode::Custom {
                let cur_mode = state.config.sponsorblock_mode;
                let cur_outro = state.config.skip_outro;
                for k in [
                    "sponsor",
                    "selfpromo",
                    "interaction",
                    "intro",
                    "outro",
                    "preview",
                    "filler",
                    "music_offtopic",
                ] {
                    let pol = state
                        .config
                        .sponsor_rules
                        .effective_policy(cur_mode, cur_outro, k);
                    state.config.sponsor_rules.set_policy(k, pol);
                }
                state.config.sponsorblock_mode = SponsorBlockMode::Custom;
            }
            let next_pol = state.config.sponsor_rules.cycle_category(cat);
            if cat == "outro" {
                state.config.skip_outro = next_pol == SponsorCategoryPolicy::AutoSkip;
            }
            let _ = state.config.save();
            sync_live_sponsorblock_segments(state);
            state.show_toast(format!(
                "{} -> {}",
                crate::api::sponsorblock::category_label(cat),
                next_pol.badge()
            ));
        }
        PlayOptionsHit::SetSponsorMinSecs(secs) => {
            state.config.sponsorblock_min_secs = secs.min(10);
            let _ = state.config.save();
            sync_live_sponsorblock_segments(state);
            state.show_toast(format!(
                "Min SponsorBlock duration: {}s",
                state.config.sponsorblock_min_secs
            ));
        }
        PlayOptionsHit::ToggleSponsorOsdToast => {
            state.config.sponsorblock_osd_toast = !state.config.sponsorblock_osd_toast;
            let _ = state.config.save();
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::SetSponsorOsdToast(
                    state.config.sponsorblock_osd_toast,
                ));
            }
            state.show_toast(format!(
                "Skip OSD Toast: {}",
                if state.config.sponsorblock_osd_toast {
                    "ON"
                } else {
                    "OFF"
                }
            ));
        }
        PlayOptionsHit::JumpSponsorSegment(start_secs) => {
            if state.has_live_ipc() {
                state.active_playback_pos = start_secs.max(0.0);
                state.send_player_cmd(PlayerCommand::SeekAbsolute(start_secs.max(0.0)));
                state.show_toast(format!("Jumped to segment at {:.0}s", start_secs));
            } else {
                state.show_toast("Launch playback first to seek to SponsorBlock segment");
            }
        }
        PlayOptionsHit::ScrollSponsorSegments(delta) => {
            let chaps_len = state
                .active_selected_video()
                .map(|v| v.effective_chapters().len())
                .unwrap_or(0);
            let use_chapters = state.studio.captions_tab == Some(CaptionsTab::Chapters)
                || (state.studio.captions_tab.is_none()
                    && state.detail_sponsor_segments.is_empty()
                    && chaps_len > 0);
            if use_chapters && chaps_len > 0 {
                state.studio.chapter_cursor = if delta > 0 {
                    (state.studio.chapter_cursor + delta as usize).min(chaps_len - 1)
                } else {
                    state.studio.chapter_cursor.saturating_sub((-delta) as usize)
                };
                state.studio.chapter_scroll = state.studio.chapter_cursor.saturating_sub(4);
            } else {
                let total = state.detail_sponsor_segments.len();
                if total > 0 {
                    state.studio.sponsor_cursor = if delta > 0 {
                        (state.studio.sponsor_cursor + delta as usize).min(total - 1)
                    } else {
                        state.studio.sponsor_cursor.saturating_sub((-delta) as usize)
                    };
                    state.studio.sponsor_scroll = state.studio.sponsor_cursor.saturating_sub(4);
                }
            }
        }
        PlayOptionsHit::SelectShader(mode) => {
            apply_shader_mode(state, mode);
        }
        PlayOptionsHit::SetPerformanceMode(mode) => {
            apply_performance_mode(state, mode);
        }
        PlayOptionsHit::ReduceResolution => {
            trigger_manual_reduce_resolution(state, tx);
        }
        PlayOptionsHit::ApplyContentProfile(profile) => {
            apply_content_profile(state, profile);
        }
        PlayOptionsHit::ToggleManual(toggle) => {
            apply_manual_toggle(state, toggle);
        }
        PlayOptionsHit::SeedManualFrom(preset) => {
            seed_manual_from(state, preset);
        }
        PlayOptionsHit::DownloadShaderPack => {
            spawn_shader_pack_download(state, tx, client, true);
        }
        PlayOptionsHit::ScrollAudioTracks(delta) => {
            let total = state.live_playback.audio_tracks.len();
            if total > 0 {
                let next = if delta > 0 {
                    let cur = state.live_playback.audio_track_scroll + (delta as usize);
                    if cur + 1 >= total { 0 } else { cur }
                } else {
                    state.live_playback.audio_track_scroll.saturating_sub((-delta) as usize)
                };
                state.live_playback.audio_track_scroll = next;
            }
        }
        PlayOptionsHit::ScrollEventLog(delta) => {
            let total = state.live_playback.telemetry_history.events.len();
            if total > 0 {
                state.studio.event_log_scroll = if delta > 0 {
                    (state.studio.event_log_scroll + delta as usize).min(total - 1)
                } else {
                    state.studio.event_log_scroll.saturating_sub((-delta) as usize)
                };
            }
        }
        PlayOptionsHit::TogglePause => {
            state.live_playback.paused = !state.live_playback.paused;
            state.send_player_cmd(PlayerCommand::TogglePause);
        }
        PlayOptionsHit::SeekDelta(delta) => {
            state.send_player_cmd(PlayerCommand::SeekRelative(delta));
        }
        PlayOptionsHit::SeekRatio(_) => {
            let dur = if state.active_playback_dur > 0.0 {
                state.active_playback_dur
            } else {
                state
                    .active_selected_video()
                    .and_then(|v| v.duration)
                    .unwrap_or(0) as f64
            };
            if dur > 0.0 && hit_rect.width > 4 {
                let bar_span = if hit_rect.width > 16 {
                    hit_rect.width.saturating_sub(14).max(1) as f64
                } else {
                    hit_rect.width.max(1) as f64
                };
                let rel = (click_col.saturating_sub(hit_rect.x + 1) as f64 / bar_span).clamp(0.0, 0.99);
                let target = dur * rel;
                state.active_playback_pos = target;
                state.send_player_cmd(PlayerCommand::SeekAbsolute(target));
            }
        }
        PlayOptionsHit::ChapterStep(step) => {
            state.send_player_cmd(PlayerCommand::ChapterStep(step));
        }
        PlayOptionsHit::FrameStep(dir) => {
            state.live_playback.paused = true;
            if dir < 0 {
                state.send_player_cmd(PlayerCommand::FrameBackStep);
            } else {
                state.send_player_cmd(PlayerCommand::FrameStep);
            }
        }
        PlayOptionsHit::SetSpeed(spd) => {
            let clamped = (spd.clamp(0.25, 4.0) * 100.0).round() / 100.0;
            state.live_playback.speed = clamped;
            state.send_player_cmd(PlayerCommand::SetSpeed(clamped));
        }
        PlayOptionsHit::SpeedDelta(delta) => {
            let next = ((state.live_playback.speed + delta).clamp(0.25, 4.0) * 100.0).round() / 100.0;
            state.live_playback.speed = next;
            state.send_player_cmd(PlayerCommand::SetSpeed(next));
        }
        PlayOptionsHit::TogglePitchCorrection => {
            state.live_playback.pitch_correction = !state.live_playback.pitch_correction;
            state.send_player_cmd(PlayerCommand::SetPitchCorrection(
                state.live_playback.pitch_correction,
            ));
            state.show_toast(format!(
                "Pitch Lock: {}",
                if state.live_playback.pitch_correction {
                    "ON (Natural Voice)"
                } else {
                    "OFF (Raw Tempo)"
                }
            ));
        }
        PlayOptionsHit::VolumeDelta(delta) => {
            state.live_playback.volume = (state.live_playback.volume + delta).clamp(0, 150);
            state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
        }
        PlayOptionsHit::SetVolume(vol) => {
            state.live_playback.volume = vol.clamp(0, 150);
            state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
        }
        PlayOptionsHit::SetVolumeRatio => {
            if hit_rect.width > 2 {
                let span = hit_rect.width.saturating_sub(2).max(1) as f64;
                let rel = (click_col.saturating_sub(hit_rect.x + 1) as f64 / span).clamp(0.0, 1.0);
                let vol = ((rel * 150.0 / 5.0).round() as i64 * 5).clamp(0, 150);
                state.live_playback.volume = vol;
                state.send_player_cmd(PlayerCommand::SetVolume(vol));
            }
        }
        PlayOptionsHit::ToggleMute => {
            state.live_playback.muted = !state.live_playback.muted;
            state.send_player_cmd(PlayerCommand::ToggleMute);
        }
        PlayOptionsHit::MarkAbLoopA => {
            let pos = state.active_playback_pos.max(0.0);
            state.live_playback.ab_loop_a = Some(pos);
            state.send_player_cmd(PlayerCommand::SetAbLoopPoint {
                is_b: false,
                pos_secs: Some(pos),
            });
            state.show_toast(format!("A-B Loop A set @ {:.1}s", pos));
        }
        PlayOptionsHit::MarkAbLoopB => {
            let pos = state.active_playback_pos.max(0.0);
            state.live_playback.ab_loop_b = Some(pos);
            state.send_player_cmd(PlayerCommand::SetAbLoopPoint {
                is_b: true,
                pos_secs: Some(pos),
            });
            state.show_toast(format!("A-B Loop B set @ {:.1}s", pos));
        }
        PlayOptionsHit::ClearAbLoop => {
            state.live_playback.ab_loop_a = None;
            state.live_playback.ab_loop_b = None;
            state.send_player_cmd(PlayerCommand::ClearAbLoop);
            state.show_toast("Cleared A-B Clip Loop");
        }
        PlayOptionsHit::TakeScreenshot => {
            if state.send_player_cmd(PlayerCommand::TakeScreenshot) {
                state.log_studio_event("SHOT", "Captured PNG screenshot via mpv");
                state.show_toast("Captured frame PNG screenshot via mpv");
            } else {
                state.show_toast("Launch mpv playback first to capture screenshot");
            }
        }
        PlayOptionsHit::SetSleepTimer(mode) => {
            state.live_playback.sleep_timer_mode = mode;
            state.live_playback.sleep_timer_deadline = mode
                .duration_secs()
                .map(|s| Instant::now() + Duration::from_secs(s));
            if mode == SleepTimerMode::EndOfVideo && state.live_playback.loop_video {
                state.live_playback.loop_video = false;
                state.send_player_cmd(PlayerCommand::SetLoop(false));
            }
            let msg = match mode {
                SleepTimerMode::Off => "Sleep Timer cleared".to_string(),
                SleepTimerMode::EndOfVideo => "Sleep Timer: Stop at End of Video".to_string(),
                _ => format!("Sleep Timer armed: {}", mode.label()),
            };
            state.show_toast(msg);
        }
        PlayOptionsHit::CycleSleepTimer => {
            let next = state.live_playback.sleep_timer_mode.next();
            state.live_playback.sleep_timer_mode = next;
            state.live_playback.sleep_timer_deadline = next
                .duration_secs()
                .map(|s| Instant::now() + Duration::from_secs(s));
            if next == SleepTimerMode::EndOfVideo && state.live_playback.loop_video {
                state.live_playback.loop_video = false;
                state.send_player_cmd(PlayerCommand::SetLoop(false));
            }
            state.show_toast(format!("Sleep Timer: {}", next.label()));
        }
        PlayOptionsHit::ToggleFullscreen => {
            toggle_live_fullscreen_action(state, tx);
        }
        PlayOptionsHit::TogglePipMode => {
            toggle_live_pip_action(state, tx);
        }
        PlayOptionsHit::CyclePipCorner => {
            cycle_live_pip_corner_action(state, tx);
        }
        PlayOptionsHit::ToggleAutoFullscreen => {
            state.config.auto_fullscreen = !state.config.auto_fullscreen;
            if state.config.auto_fullscreen && state.config.auto_pip {
                state.config.auto_pip = false;
            }
            let _ = state.config.save();
            let flag = if state.config.auto_fullscreen { "ON" } else { "OFF" };
            state.show_toast(format!("Auto-Fullscreen on Launch: {flag}"));
        }
        PlayOptionsHit::ToggleInfoHud => {
            state.send_player_cmd(PlayerCommand::ToggleInfoHud);
        }
        PlayOptionsHit::PictureDelta(prop, delta) => {
            let was_bypassed = state.live_playback.picture_bypass;
            state.live_playback.picture_bypass = false;
            match prop {
                "brightness" => {
                    state.live_playback.brightness =
                        (state.live_playback.brightness + delta).clamp(-50, 50);
                }
                "contrast" => {
                    state.live_playback.contrast =
                        (state.live_playback.contrast + delta).clamp(-50, 50);
                }
                "saturation" => {
                    state.live_playback.saturation =
                        (state.live_playback.saturation + delta).clamp(-100, 50);
                }
                "gamma" => {
                    state.live_playback.gamma =
                        (state.live_playback.gamma + delta).clamp(-50, 50);
                }
                "hue" => {
                    state.live_playback.hue = (state.live_playback.hue + delta).clamp(-50, 50);
                }
                "sharpen" => {
                    state.live_playback.sharpness =
                        (state.live_playback.sharpness + delta).clamp(-50, 50);
                }
                _ => {}
            }
            let grade = PictureGrade {
                brightness: state.live_playback.brightness,
                contrast: state.live_playback.contrast,
                saturation: state.live_playback.saturation,
                gamma: state.live_playback.gamma,
                hue: state.live_playback.hue,
                sharpness: state.live_playback.sharpness,
            };
            state.config.picture.preset = PicturePreset::Custom;
            state.config.picture.custom_grade = grade;
            let _ = state.config.save();
            if was_bypassed {
                send_picture_grade_live(state, grade);
            } else if prop == "sharpen" {
                send_picture_sharpness_live(state, grade.sharpness);
            } else {
                let val = match prop {
                    "brightness" => grade.brightness,
                    "contrast" => grade.contrast,
                    "saturation" => grade.saturation,
                    "gamma" => grade.gamma,
                    "hue" => grade.hue,
                    _ => 0,
                };
                state.send_player_cmd(PlayerCommand::SetPictureProp { prop, value: val });
            }
        }
        PlayOptionsHit::SetPictureRatio(prop) => {
            if hit_rect.width > 1 {
                let was_bypassed = state.live_playback.picture_bypass;
                state.live_playback.picture_bypass = false;
                let rel = (click_col.saturating_sub(hit_rect.x) as f64
                    / hit_rect.width.saturating_sub(1).max(1) as f64)
                    .clamp(0.0, 1.0);
                let (min_v, max_v) = if prop == "saturation" {
                    (-100.0, 50.0)
                } else {
                    (-50.0, 50.0)
                };
                let raw = min_v + rel * (max_v - min_v);
                let val = ((raw / 5.0).round() as i64 * 5).clamp(min_v as i64, max_v as i64);
                match prop {
                    "brightness" => state.live_playback.brightness = val,
                    "contrast" => state.live_playback.contrast = val,
                    "saturation" => state.live_playback.saturation = val,
                    "gamma" => state.live_playback.gamma = val,
                    "hue" => state.live_playback.hue = val,
                    "sharpen" => state.live_playback.sharpness = val,
                    _ => {}
                }
                let grade = PictureGrade {
                    brightness: state.live_playback.brightness,
                    contrast: state.live_playback.contrast,
                    saturation: state.live_playback.saturation,
                    gamma: state.live_playback.gamma,
                    hue: state.live_playback.hue,
                    sharpness: state.live_playback.sharpness,
                };
                state.config.picture.preset = PicturePreset::Custom;
                state.config.picture.custom_grade = grade;
                let _ = state.config.save();
                if was_bypassed {
                    send_picture_grade_live(state, grade);
                } else if prop == "sharpen" {
                    send_picture_sharpness_live(state, val);
                } else {
                    state.send_player_cmd(PlayerCommand::SetPictureProp { prop, value: val });
                }
            }
        }
        PlayOptionsHit::SelectPicturePreset(preset) => {
            state.studio.picture_dropdown_open = false;
            state.config.picture.preset = preset;
            let grade = state.config.picture.active_grade();
            state.live_playback.brightness = grade.brightness;
            state.live_playback.contrast = grade.contrast;
            state.live_playback.saturation = grade.saturation;
            state.live_playback.gamma = grade.gamma;
            state.live_playback.hue = grade.hue;
            state.live_playback.sharpness = grade.sharpness;
            state.live_playback.picture_bypass = false;
            let _ = state.config.save();
            send_picture_grade_live(state, grade);
            sync_live_hud_presets(state);
            state.log_studio_event("GRADE", format!("Picture Grade -> {}", preset.label()));
            state.show_toast(format!("Picture Grade: {}", preset.label()));
        }
        PlayOptionsHit::SaveCustomPicturePreset => {
            let grade = PictureGrade {
                brightness: state.live_playback.brightness,
                contrast: state.live_playback.contrast,
                saturation: state.live_playback.saturation,
                gamma: state.live_playback.gamma,
                hue: state.live_playback.hue,
                sharpness: state.live_playback.sharpness,
            }
            .clamped();
            state.config.picture.preset = PicturePreset::Custom;
            state.config.picture.custom_grade = grade;
            let _ = state.config.save();
            sync_live_hud_presets(state);
            state.show_toast("Saved current sliders to Custom Picture Preset");
        }
        PlayOptionsHit::TogglePictureBypass => {
            state.live_playback.picture_bypass = !state.live_playback.picture_bypass;
            if state.live_playback.picture_bypass {
                state.send_player_cmd(PlayerCommand::ResetPicture);
                if is_fused_sharp_active(state) {
                    state.send_player_cmd(PlayerCommand::SetFusedSharpness(0));
                }
                state.show_toast("Picture EQ: BYPASSED (Raw 1:1 compare)");
            } else {
                let grade = PictureGrade {
                    brightness: state.live_playback.brightness,
                    contrast: state.live_playback.contrast,
                    saturation: state.live_playback.saturation,
                    gamma: state.live_playback.gamma,
                    hue: state.live_playback.hue,
                    sharpness: state.live_playback.sharpness,
                };
                send_picture_grade_live(state, grade);
                state.show_toast("Picture EQ: Active Grade Restored");
            }
            sync_live_hud_presets(state);
        }
        PlayOptionsHit::ResetPicture => {
            state.live_playback.brightness = 0;
            state.live_playback.contrast = 0;
            state.live_playback.saturation = 0;
            state.live_playback.gamma = 0;
            state.live_playback.hue = 0;
            state.live_playback.sharpness = 0;
            state.live_playback.picture_bypass = false;
            state.config.picture.preset = PicturePreset::Neutral;
            let _ = state.config.save();
            state.send_player_cmd(PlayerCommand::ResetPicture);
            if is_fused_sharp_active(state) {
                state.send_player_cmd(PlayerCommand::SetFusedSharpness(0));
            }
            sync_live_hud_presets(state);
            state.show_toast("Picture EQ reset to Neutral");
        }
        PlayOptionsHit::ZoomDelta(delta) => {
            let cur_scale = 2.0_f64.powf(state.live_playback.video_zoom);
            let next_scale = (cur_scale + delta).clamp(0.50, 2.50);
            let next_zoom = (next_scale.log2() * 100.0).round() / 100.0;
            state.live_playback.video_zoom = next_zoom;
            state.send_player_cmd(PlayerCommand::SetVideoZoom(next_zoom));
        }
        PlayOptionsHit::SetAspectOverride(aspect) => {
            state.live_playback.aspect_override = aspect.to_string();
            state.send_player_cmd(PlayerCommand::SetAspectOverride(aspect));
        }
        PlayOptionsHit::TogglePanscan => {
            state.live_playback.panscan = if state.live_playback.panscan > 0.25 {
                0.0
            } else {
                1.0
            };
            state.send_player_cmd(PlayerCommand::SetPanscan(state.live_playback.panscan));
        }
        PlayOptionsHit::CycleRotate => {
            state.live_playback.video_rotate = (state.live_playback.video_rotate + 90) % 360;
            state.send_player_cmd(PlayerCommand::SetVideoRotate(
                state.live_playback.video_rotate,
            ));
        }
        PlayOptionsHit::ToggleMirrorX => {
            state.live_playback.mirror_x = !state.live_playback.mirror_x;
            state.send_player_cmd(PlayerCommand::SetMirrorX(state.live_playback.mirror_x));
        }
        PlayOptionsHit::ResetGeometry => {
            state.live_playback.video_zoom = 0.0;
            state.live_playback.panscan = 0.0;
            state.live_playback.aspect_override = "-1".to_string();
            state.live_playback.video_rotate = 0;
            state.live_playback.mirror_x = false;
            state.send_player_cmd(PlayerCommand::ResetGeometry);
            state.show_toast("Reset framing & geometry to native");
        }
        PlayOptionsHit::ToggleOnTop => {
            state.live_playback.ontop = !state.live_playback.ontop;
            state.send_player_cmd(PlayerCommand::SetOnTop(state.live_playback.ontop));
        }
        PlayOptionsHit::ToggleLoop => {
            state.live_playback.loop_video = !state.live_playback.loop_video;
            state.send_player_cmd(PlayerCommand::SetLoop(state.live_playback.loop_video));
        }
        PlayOptionsHit::LaunchOrRelaunch => {
            state.overlay = ActiveOverlay::None;
            if state.has_live_ipc() {
                relaunch_live_video_from_pos(state, pool, tx, client).await;
            } else if let Some(v) = state.active_selected_video() {
                start_nonblocking_playback(&v, None, state, pool, tx, client).await;
            }
        }
        PlayOptionsHit::CycleLiveMode => {
            cycle_live_mode(state);
        }
        PlayOptionsHit::SetLiveMode(mode) => {
            state.config.live_mode = mode;
            let _ = state.config.save();
            state.show_toast(format!("Live Profile: {}", mode.label()));
        }
        PlayOptionsHit::SetEventLogFilter(f) => {
            state.studio.event_log_filter = f;
            state.studio.event_log_scroll = 0;
        }
        PlayOptionsHit::ClearEventLog => {
            state.live_playback.telemetry_history.events.clear();
            state.studio.event_log_scroll = 0;
            state.show_toast("Cleared session event log");
        }
        PlayOptionsHit::ReportIssue => {
            spawn_bug_report_export(state, tx);
        }
        PlayOptionsHit::CycleNetworkMode => {
            cycle_network_mode(state);
        }
        PlayOptionsHit::ToggleForceIpv4 => {
            state.config.force_ipv4 = !state.config.force_ipv4;
            let _ = state.config.save();
            state.show_toast(format!(
                "Force IPv4: {} (applies on next stream launch)",
                if state.config.force_ipv4 { "ON" } else { "OFF" }
            ));
        }
        PlayOptionsHit::ToggleAutoAbr => {
            state.config.auto_abr_downshift = !state.config.auto_abr_downshift;
            let _ = state.config.save();
            state.show_toast(format!(
                "Auto-ABR Downshift: {}",
                if state.config.auto_abr_downshift { "ON" } else { "OFF" }
            ));
        }
        PlayOptionsHit::ToggleLiveCatchup => {
            state.config.live_auto_catchup = !state.config.live_auto_catchup;
            let _ = state.config.save();
            state.show_toast(format!(
                "Live Edge Auto-Catchup: {}",
                if state.config.live_auto_catchup {
                    "ON"
                } else {
                    "OFF"
                }
            ));
        }
        PlayOptionsHit::JumpToLiveEdge => {
            if state.send_player_cmd(PlayerCommand::JumpToLiveEdge) {
                state.show_toast("Jumping to Live Edge...");
            } else {
                state.show_toast("Start mpv live playback first");
            }
        }
        PlayOptionsHit::PlayLiveFromStart => {
            state.overlay = ActiveOverlay::None;
            if let Some(v) = active_or_selected_video(state) {
                relaunch_with_live_opts(&v, true, false, state, pool, tx, client).await;
            }
        }
        PlayOptionsHit::LaunchAudioRadio => {
            state.overlay = ActiveOverlay::None;
            if let Some(v) = active_or_selected_video(state) {
                relaunch_with_live_opts(&v, false, true, state, pool, tx, client).await;
            }
        }
        PlayOptionsHit::StopPlayer => {
            state.send_player_cmd(PlayerCommand::Stop);
            state.overlay = ActiveOverlay::None;
            state.show_toast("Stopped playback");
        }
    }
}

async fn apply_now_playing_hit(
    hit: NowPlayingHit,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match hit {
        NowPlayingHit::TogglePause => {
            state.live_playback.paused = !state.live_playback.paused;
            state.send_player_cmd(PlayerCommand::TogglePause);
        }
        NowPlayingHit::SeekBack => {
            state.send_player_cmd(PlayerCommand::SeekRelative(-10.0));
        }
        NowPlayingHit::SeekFwd => {
            state.send_player_cmd(PlayerCommand::SeekRelative(10.0));
        }
        NowPlayingHit::JumpToLiveEdge => {
            if state.send_player_cmd(PlayerCommand::JumpToLiveEdge) {
                state.show_toast("Jumping to Live Edge...");
            }
        }
        NowPlayingHit::ToggleDub => {
            toggle_dub_live_or_config(state, pool, tx, client).await;
        }
        NowPlayingHit::SpeedStep(dir) => {
            let next = (state.live_playback.speed + (dir as f64) * 0.25).clamp(0.5, 2.5);
            state.live_playback.speed = next;
            state.send_player_cmd(PlayerCommand::SetSpeed(next));
        }
        NowPlayingHit::VolumeDelta(delta) => {
            state.live_playback.volume = (state.live_playback.volume + delta).clamp(0, 150);
            state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
        }
        NowPlayingHit::ToggleMute => {
            state.live_playback.muted = !state.live_playback.muted;
            state.send_player_cmd(PlayerCommand::ToggleMute);
        }
        NowPlayingHit::CycleShader => {
            let next = state.config.shader_mode.next();
            apply_shader_mode(state, next);
        }
        NowPlayingHit::CyclePerfMode => {
            let next = state.config.performance_mode.next();
            apply_performance_mode(state, next);
        }
        NowPlayingHit::CycleMotion => {
            let next = state.config.motion_mode.next();
            apply_motion_mode(state, next);
        }
        NowPlayingHit::CycleLiveMode => {
            cycle_live_mode(state);
        }
        NowPlayingHit::CycleNetworkMode => {
            cycle_network_mode(state);
        }
        NowPlayingHit::ReduceResolution => {
            trigger_manual_reduce_resolution(state, tx);
        }
        NowPlayingHit::OpenStudio => {
            state.overlay = ActiveOverlay::PlayOptions;
        }
        NowPlayingHit::StopPlayer => {
            state.send_player_cmd(PlayerCommand::Stop);
            state.show_toast("Stopped playback");
        }
    }
}

async fn open_search_overlay(state: &mut AppState, pool: &SqlitePool) {
    state.abort_search_tasks();
    state.overlay = ActiveOverlay::Search;
    state.search_query.clear();
    state.search_results.clear();
    state.search_shorts.clear();
    state.search_channels.clear();
    state.search_did_you_mean = None;
    state.search_estimated_results = None;
    state.search_latency_ms = None;
    state.search_last_executed_query.clear();
    state.search_suggestions.clear();
    state.search_continuation = None;
    state.search_pending_local = false;
    state.search_pending_suggest = false;
    state.search_pending_remote = false;
    state.is_searching_remote = false;
    state.search_last_typed = None;
    state.search_focus = SearchFocus::Query;
    state.return_to_search = false;
    state.kitty_flush_needed = true;
    state.search_local_results = get_all_cached_videos(pool, 24).await.unwrap_or_default();
    state.search_cursor = 0;
}

async fn trigger_search_update(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    remote_now: bool,
) {
    if !remote_now {
        state.schedule_debounced_search();
        return;
    }

    state.abort_search_tasks();
    state.search_generation = state.search_generation.wrapping_add(1);
    state.search_continuation = None;
    state.search_cursor = 0;
    state.search_pending_local = false;
    state.search_pending_suggest = false;
    state.search_pending_remote = false;
    state.search_local_task = Some(spawn_local_search(
        pool,
        state.search_query.clone(),
        state.search_generation,
        tx,
    ));

    let q = state.search_query.trim().to_string();
    if q.is_empty() {
        state.search_results.clear();
        state.search_shorts.clear();
        state.search_channels.clear();
        state.search_did_you_mean = None;
        state.search_estimated_results = None;
        state.search_latency_ms = None;
        state.search_last_executed_query.clear();
        state.search_suggestions.clear();
        state.is_searching_remote = false;
        state.kitty_flush_needed = true;
        return;
    }

    state.search_last_executed_query = q.clone();
    if matches!(state.search_scope, SearchScope::All | SearchScope::LiveYt) {
        state.search_suggest_task = Some(spawn_search_suggestions(
            client,
            q.clone(),
            state.search_generation,
            tx,
        ));
        state.push_search_history(&q);
        state.is_searching_remote = true;
        state.search_remote_task = Some(spawn_remote_search(
            client,
            state.auth_vault.active_account().cloned(),
            &state.config,
            q,
            state.search_params_token(),
            state.search_generation,
            tx,
        ));
    } else {
        state.search_suggestions.clear();
        state.is_searching_remote = false;
    }
}

async fn apply_search_hit(
    hit: SearchHit,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match hit {
        SearchHit::ApplySuggestion(s) => {
            state.search_query = s;
            trigger_search_update(state, pool, tx, client, true).await;
        }
        SearchHit::SetScope(sc) => {
            if state.search_scope != sc {
                state.search_scope = sc;
                state.search_cursor = 0;
                state.kitty_flush_needed = true;
                if matches!(sc, SearchScope::All | SearchScope::LiveYt)
                    && !state.search_query.trim().is_empty()
                    && state.search_results.is_empty()
                {
                    trigger_search_update(state, pool, tx, client, true).await;
                }
            }
        }
        SearchHit::SetType(tf) => {
            if state.search_type_filter != tf {
                let server_changed =
                    matches!(state.search_type_filter, SearchTypeFilter::Videos | SearchTypeFilter::Live)
                        || matches!(tf, SearchTypeFilter::Videos | SearchTypeFilter::Live);
                state.search_type_filter = tf;
                state.search_cursor = 0;
                state.kitty_flush_needed = true;
                if server_changed && !state.search_query.trim().is_empty() {
                    trigger_search_update(state, pool, tx, client, true).await;
                }
            }
        }
        SearchHit::SetDate(df) => {
            if state.search_date_filter != df {
                state.search_date_filter = df;
                state.search_cursor = 0;
                state.kitty_flush_needed = true;
                if !state.search_query.trim().is_empty() {
                    trigger_search_update(state, pool, tx, client, true).await;
                }
            }
        }
        SearchHit::SetDuration(df) => {
            if state.search_duration_filter != df {
                state.search_duration_filter = df;
                state.search_cursor = 0;
                state.kitty_flush_needed = true;
                if !state.search_query.trim().is_empty() {
                    trigger_search_update(state, pool, tx, client, true).await;
                }
            }
        }
        SearchHit::SetSort(so) => {
            if state.search_sort_order != so {
                let server_changed =
                    matches!(so, SearchSortOrder::Newest | SearchSortOrder::Views)
                        || matches!(
                            state.search_sort_order,
                            SearchSortOrder::Newest | SearchSortOrder::Views
                        );
                state.search_sort_order = so;
                state.search_cursor = 0;
                state.kitty_flush_needed = true;
                if server_changed && !state.search_query.trim().is_empty() {
                    trigger_search_update(state, pool, tx, client, true).await;
                }
            }
        }
        SearchHit::ToggleHideWatched => {
            state.search_hide_watched = !state.search_hide_watched;
            state.search_cursor = 0;
            state.kitty_flush_needed = true;
        }
        SearchHit::ToggleHd4k => {
            state.search_hd_4k_only = !state.search_hd_4k_only;
            state.search_cursor = 0;
            state.kitty_flush_needed = true;
            if !state.search_query.trim().is_empty() {
                trigger_search_update(state, pool, tx, client, true).await;
            }
        }
        SearchHit::ToggleViewMode => {
            state.search_view_mode = state.search_view_mode.toggle();
            state.kitty_flush_needed = true;
        }
        SearchHit::SetViewMode(mode) => {
            if state.search_view_mode != mode {
                state.search_view_mode = mode;
                state.kitty_flush_needed = true;
            }
        }
        SearchHit::SelectRow(idx) => {
            let total = state.combined_search_items().len();
            if idx < total {
                let now = Instant::now();
                let is_double = state
                    .search_last_click
                    .map(|(prev_idx, ts)| {
                        prev_idx == idx && now.duration_since(ts) <= Duration::from_millis(450)
                    })
                    .unwrap_or(false);
                state.search_cursor = idx;
                state.search_focus = SearchFocus::Results;
                state.search_last_click = Some((idx, now));
                if is_double {
                    if let Some(v) = state.combined_search_items().get(idx).cloned() {
                        state.return_to_search = true;
                        state.kitty_flush_needed = true;
                        open_detail_for_video(v, state, pool, tx, client);
                    }
                }
            }
        }
        SearchHit::ActionPlay => {
            if let Some(v) = state.combined_search_items().get(state.search_cursor).cloned() {
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
                start_nonblocking_playback(&v, None, state, pool, tx, client).await;
            }
        }
        SearchHit::ActionDetail => {
            if let Some(v) = state.combined_search_items().get(state.search_cursor).cloned() {
                state.return_to_search = true;
                state.kitty_flush_needed = true;
                open_detail_for_video(v, state, pool, tx, client);
            }
        }
        SearchHit::ActionPinCw => {
            if let Some(v) = state.combined_search_items().get(state.search_cursor).cloned() {
                pin_video_to_continue_watching(&v, state, pool).await;
            }
        }
        SearchHit::ActionWatchLater => {
            if let Some(v) = state.combined_search_items().get(state.search_cursor).cloned() {
                toggle_watch_later(&v, state, pool, client).await;
            }
        }
        SearchHit::ActionChannel => {
            if let Some(v) = state.combined_search_items().get(state.search_cursor).cloned() {
                state.return_to_search = true;
                state.kitty_flush_needed = true;
                open_channel_for_video(&v, state, tx, client);
            }
        }
        SearchHit::OpenSpotlightChannel(idx) => {
            if let Some(ch) = state.search_channels.get(idx).cloned() {
                let stub = VideoItem {
                    id: ch.channel_id.clone(),
                    title: ch.title.clone(),
                    uploader: Some(ch.title.clone()),
                    channel: Some(ch.title),
                    channel_id: Some(ch.channel_id),
                    ..Default::default()
                };
                state.return_to_search = true;
                state.kitty_flush_needed = true;
                open_channel_for_video(&stub, state, tx, client);
            }
        }
        SearchHit::FilterByChannel(handle_or_name) => {
            let clean = handle_or_name.trim().trim_start_matches('@');
            let tok = clean.split_whitespace().next().unwrap_or(clean);
            if !tok.is_empty() {
                let cur = state.search_query.trim();
                let op = format!("@{tok}");
                if !cur.to_ascii_lowercase().contains(&op.to_ascii_lowercase()) {
                    state.search_query = if cur.is_empty() {
                        op
                    } else {
                        format!("{cur} {op}")
                    };
                }
                trigger_search_update(state, pool, tx, client, true).await;
            }
        }
        SearchHit::RetryThumbs => {
            state.retry_failed_thumbs();
            state.kitty_flush_needed = true;
            state.show_toast("Retrying failed thumbnails...");
        }
        SearchHit::ExecuteQueryNow => {
            if !state.search_query.trim().is_empty() {
                trigger_search_update(state, pool, tx, client, true).await;
                state.search_focus = SearchFocus::Results;
            }
        }
        SearchHit::FocusQuery => {
            state.search_focus = SearchFocus::Query;
        }
        SearchHit::DirectJumpDetail(vid) => {
            let stub = VideoItem {
                id: vid.clone(),
                title: format!("YouTube Video ({vid})"),
                webpage_url: Some(format!("https://www.youtube.com/watch?v={vid}")),
                ..Default::default()
            };
            state.return_to_search = true;
            state.kitty_flush_needed = true;
            open_detail_for_video(stub, state, pool, tx, client);
        }
        SearchHit::DirectJumpPlay(vid) => {
            let stub = VideoItem {
                id: vid.clone(),
                title: format!("YouTube Video ({vid})"),
                webpage_url: Some(format!("https://www.youtube.com/watch?v={vid}")),
                ..Default::default()
            };
            state.overlay = ActiveOverlay::None;
            state.kitty_flush_needed = true;
            start_nonblocking_playback(&stub, None, state, pool, tx, client).await;
        }
        SearchHit::CloseSearch => {
            state.overlay = ActiveOverlay::None;
            state.kitty_flush_needed = true;
        }
        SearchHit::LoadMore => {
            if let Some(cont) = state.search_continuation.clone() {
                if !state.is_searching_remote {
                    state.is_searching_remote = true;
                    spawn_more_search_results(
                        client,
                        state.auth_vault.active_account().cloned(),
                        state.search_query.trim().to_string(),
                        state.search_params_token(),
                        cont,
                        state.search_generation,
                        tx,
                    );
                }
            }
        }
    }
}

async fn toggle_channel_subscription(
    channel_id: Option<String>,
    channel_name: String,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let cid = channel_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let key = cid
        .clone()
        .unwrap_or_else(|| format!("name:{}", channel_name.trim().to_ascii_lowercase()));
    if key == "name:" {
        return;
    }
    let currently_subbed = state.is_channel_subscribed(cid.as_deref(), &channel_name);
    let next_sub = !currently_subbed;
    if next_sub {
        state.subscribed_channel_ids.insert(key.clone());
    } else {
        state.subscribed_channel_ids.remove(&key);
        if let Some(ref c) = cid {
            state.subscribed_channel_ids.remove(c);
        }
    }
    let _ = crate::db::user::set_channel_subscribed(pool, &key, &channel_name, next_sub, now_unix()).await;

    let label = if channel_name.trim().is_empty() {
        "channel".to_string()
    } else {
        channel_name.trim().to_string()
    };
    state.show_toast(if next_sub {
        format!("Subscribed to {label}")
    } else {
        format!("Unsubscribed from {label}")
    });

    if let (Some(real_cid), Some(sess)) = (cid, state.auth_vault.active_account().cloned()) {
        let c = client.clone();
        let tx_s = tx.clone();
        tokio::spawn(async move {
            if let Err(e) =
                crate::api::innertube::set_youtube_subscription(&c, &sess, &real_cid, next_sub).await
            {
                let _ = tx_s
                    .send(AppMessage::ShowToast(format!("Saved locally (YouTube sync: {e})")))
                    .await;
            }
        });
    }
}

/// True when `video` carries a real channel ID or non-synthetic uploader/channel name.
/// Prevents muting the synthetic `"Unknown"` fallback on Shorts/items missing channel metadata.
fn video_has_identifiable_channel(video: &VideoItem) -> bool {
    if video
        .channel_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
    {
        return true;
    }
    let raw_name = video
        .uploader
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            video
                .channel
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    raw_name.is_some_and(|n| !n.eq_ignore_ascii_case("unknown"))
}

async fn apply_not_interested_feedback(
    video: &VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
    client: &reqwest::Client,
) -> (Option<String>, Option<String>, bool) {
    let _ = crate::db::user::dismiss_video(pool, &video.id, now_unix()).await;
    let newly_raw = state
        .dismissed_video_ids
        .insert(video.id.clone())
        .then(|| video.id.clone());
    let clean = video.clean_id().to_string();
    let newly_clean = state
        .dismissed_video_ids
        .insert(clean.clone())
        .then_some(clean);
    let synced = if let (Some(tok), Some(sess)) = (
        video.not_interested_token.clone(),
        state.auth_vault.active_account().cloned(),
    ) {
        let c_fb = client.clone();
        tokio::spawn(async move {
            let _ = send_innertube_feedback(&c_fb, &sess, &tok).await;
        });
        true
    } else {
        false
    };
    (newly_raw, newly_clean, synced)
}

/// Persists channel mute when the video has an identifiable channel and dispatches InnerTube
/// feedback when available. Returns `(newly_muted_keys_added, synced_to_youtube)`.
async fn apply_dont_recommend_channel_feedback(
    video: &VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
    client: &reqwest::Client,
) -> (Vec<String>, bool) {
    let mut added_keys = Vec::new();
    if video_has_identifiable_channel(video) {
        let ch_name = video.display_uploader().to_string();
        if let Ok(key) = crate::db::user::mute_channel(
            pool,
            video.channel_id.as_deref(),
            &ch_name,
            now_unix(),
        )
        .await
        {
            if key != "name:" && state.muted_channel_keys.insert(key.clone()) {
                added_keys.push(key);
            }
        }
        let name_key = crate::db::user::normalize_channel_mute_key(None, &ch_name);
        if name_key != "name:"
            && !ch_name.eq_ignore_ascii_case("unknown")
            && state.muted_channel_keys.insert(name_key.clone())
            && !added_keys.contains(&name_key)
        {
            added_keys.push(name_key);
        }
    }
    let synced = if let (Some(tok), Some(sess)) = (
        video.dont_recommend_channel_token.clone(),
        state.auth_vault.active_account().cloned(),
    ) {
        let c_fb = client.clone();
        tokio::spawn(async move {
            let _ = send_innertube_feedback(&c_fb, &sess, &tok).await;
        });
        true
    } else {
        false
    };
    (added_keys, synced)
}

fn capture_hide_undo_snapshot(
    state: &AppState,
    newly_dismissed_video_id: Option<String>,
    newly_dismissed_clean_id: Option<String>,
    muted_keys: Vec<String>,
    channel_label: Option<String>,
) -> crate::state::FeedHideUndoEntry {
    let will_hide = |v: &VideoItem| -> bool {
        if state.dismissed_video_ids.contains(&v.id)
            || state.dismissed_video_ids.contains(v.clean_id())
        {
            return true;
        }
        let k1 = crate::db::user::normalize_channel_mute_key(
            v.channel_id.as_deref(),
            v.display_uploader(),
        );
        let k2 = crate::db::user::normalize_channel_mute_key(None, v.display_uploader());
        state.muted_channel_keys.contains(&k1)
            || (k2 != "name:" && state.muted_channel_keys.contains(&k2))
    };

    let mut removed_from_categories = Vec::new();
    for (cat_idx, (cat, items)) in state.categories.iter().enumerate() {
        if *cat == Category::Music {
            continue;
        }
        for (pos, item) in items.iter().enumerate() {
            if will_hide(item) {
                removed_from_categories.push((cat_idx, pos, item.clone()));
            }
        }
    }
    let removed_from_shorts_suggested = state
        .shorts_suggested
        .iter()
        .enumerate()
        .filter(|(_, item)| will_hide(item))
        .map(|(pos, item)| (pos, item.clone()))
        .collect();
    let removed_from_shorts_subscribed = state
        .shorts_subscribed
        .iter()
        .enumerate()
        .filter(|(_, item)| will_hide(item))
        .map(|(pos, item)| (pos, item.clone()))
        .collect();

    crate::state::FeedHideUndoEntry {
        newly_dismissed_video_id,
        newly_dismissed_clean_id,
        muted_channel_keys: muted_keys,
        channel_label,
        removed_from_categories,
        removed_from_shorts_suggested,
        removed_from_shorts_subscribed,
        prev_active_category: state.active_category,
        prev_cursor: state
            .category_cursors
            .get(state.active_category)
            .copied()
            .unwrap_or(0),
    }
}

async fn apply_video_feedback_action(
    video: &VideoItem,
    include_channel: bool,
    state: &mut AppState,
    pool: &SqlitePool,
    client: &reqwest::Client,
) {
    let ch_identifiable = video_has_identifiable_channel(video);
    let ch_name = video.display_uploader().to_string();
    let (newly_raw, newly_clean, synced_vid) =
        apply_not_interested_feedback(video, state, pool, client).await;
    let (muted_keys, synced_ch) = if include_channel {
        apply_dont_recommend_channel_feedback(video, state, pool, client).await
    } else {
        (Vec::new(), false)
    };
    let synced = synced_vid || synced_ch;
    let sync_tag = if synced {
        "synced to YouTube"
    } else {
        "saved locally"
    };

    let channel_label = if include_channel && !muted_keys.is_empty() {
        Some(ch_name.clone())
    } else {
        None
    };
    let undo_entry = capture_hide_undo_snapshot(
        state,
        newly_raw,
        newly_clean,
        muted_keys,
        channel_label,
    );
    state.feed_hide_undo_stack.push(undo_entry);
    if state.feed_hide_undo_stack.len() > 20 {
        state.feed_hide_undo_stack.remove(0);
    }

    let short_ch = if ch_name.chars().count() > 26 {
        format!("{}…", ch_name.chars().take(25).collect::<String>())
    } else {
        ch_name.clone()
    };
    state.purge_hidden_videos();
    state.kitty_flush_needed = true;
    if include_channel {
        if ch_identifiable {
            state.show_toast(format!(
                "Muted {short_ch} ({sync_tag}) · [u] Undo"
            ));
        } else {
            state.show_toast(format!(
                "Hidden video · channel unknown ({sync_tag}) · [u] Undo"
            ));
        }
    } else {
        state.show_toast(format!(
            "Hidden from feed ({sync_tag}) · [u] Undo"
        ));
    }
}

async fn apply_video_feedback_shortcut(
    include_channel: bool,
    state: &mut AppState,
    pool: &SqlitePool,
    client: &reqwest::Client,
) {
    let Some(video) = state.current_home_video() else {
        return;
    };
    apply_video_feedback_action(&video, include_channel, state, pool, client).await;
}

async fn undo_last_feed_hide(state: &mut AppState, pool: &SqlitePool) -> bool {
    let Some(entry) = state.feed_hide_undo_stack.pop() else {
        state.show_toast("Nothing to undo");
        return false;
    };

    if let Some(ref vid) = entry.newly_dismissed_video_id {
        let _ = crate::db::user::undismiss_video(pool, vid).await;
        state.dismissed_video_ids.remove(vid);
    }
    if let Some(ref clean) = entry.newly_dismissed_clean_id {
        let _ = crate::db::user::undismiss_video(pool, clean).await;
        state.dismissed_video_ids.remove(clean);
    }

    for key in &entry.muted_channel_keys {
        let _ = crate::db::user::unmute_channel_key(pool, key).await;
        state.muted_channel_keys.remove(key);
    }

    for (cat_idx, orig_pos, item) in entry.removed_from_categories {
        if let Some((_, list)) = state.categories.get_mut(cat_idx) {
            if !list.iter().any(|v| v.id == item.id) {
                let insert_at = orig_pos.min(list.len());
                list.insert(insert_at, item);
            }
        }
    }
    for (orig_pos, item) in entry.removed_from_shorts_suggested {
        if !state.shorts_suggested.iter().any(|v| v.id == item.id) {
            let insert_at = orig_pos.min(state.shorts_suggested.len());
            state.shorts_suggested.insert(insert_at, item);
        }
    }
    for (orig_pos, item) in entry.removed_from_shorts_subscribed {
        if !state.shorts_subscribed.iter().any(|v| v.id == item.id) {
            let insert_at = orig_pos.min(state.shorts_subscribed.len());
            state.shorts_subscribed.insert(insert_at, item);
        }
    }
    state.sync_active_shorts_list();
    if entry.prev_active_category == state.active_category {
        let filtered_len = state.current_filtered_videos().len();
        if filtered_len > 0 {
            state.category_cursors[state.active_category] =
                entry.prev_cursor.min(filtered_len - 1);
        }
    }
    state.kitty_flush_needed = true;
    if let Some(ch) = entry.channel_label {
        let short_ch = if ch.chars().count() > 26 {
            format!("{}…", ch.chars().take(25).collect::<String>())
        } else {
            ch
        };
        state.show_toast(format!("Restored video & unmuted {short_ch}"));
    } else {
        state.show_toast("Restored video to feed");
    }
    true
}

async fn execute_context_menu_action(
    action: crate::state::ContextMenuAction,
    video: VideoItem,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    use crate::state::ContextMenuAction;
    match action {
        ContextMenuAction::PlayNow => {
            start_nonblocking_playback(&video, None, state, pool, tx, client).await;
        }
        ContextMenuAction::OpenDetail => {
            open_detail_for_video(video, state, pool, tx, client);
        }
        ContextMenuAction::ToggleContinueWatching => {
            if state.is_in_continue_watching(&video.id) {
                let _ = remove_continue_watching(pool, &video.id).await;
                if let Some((_, list)) = state
                    .categories
                    .iter_mut()
                    .find(|(c, _)| *c == Category::ContinueWatching)
                {
                    list.retain(|v| v.id != video.id);
                }
                state.continue_watching_meta.remove(video.clean_id());
                state.show_toast("Removed from Continue Watching");
            } else {
                pin_video_to_continue_watching(&video, state, pool).await;
            }
        }
        ContextMenuAction::ToggleWatchLater => {
            toggle_watch_later(&video, state, pool, client).await;
        }
        ContextMenuAction::AddToPlaylist => {
            open_playlist_picker_for_video(video, state, tx, client);
        }
        ContextMenuAction::OpenChannel => {
            open_channel_for_video(&video, state, tx, client);
        }
        ContextMenuAction::ToggleSubscribe => {
            toggle_channel_subscription(
                video.channel_id.clone(),
                video.display_uploader().to_string(),
                state,
                pool,
                tx,
                client,
            )
            .await;
        }
        ContextMenuAction::NotInterested => {
            apply_video_feedback_action(&video, false, state, pool, client).await;
        }
        ContextMenuAction::DontRecommendChannel => {
            apply_video_feedback_action(&video, true, state, pool, client).await;
        }
    }
}

async fn execute_music_context_action(
    action: crate::state::MusicContextAction,
    target: crate::state::MusicContextTarget,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    use crate::state::{KaraokeHit, MusicContextAction, MusicContextTarget};
    match (action, target) {
        (MusicContextAction::PlayNow, MusicContextTarget::ShelfItem(idx, _)) => {
            activate_music_item(idx, state, pool, tx, client).await;
        }
        (MusicContextAction::OpenItem, MusicContextTarget::ShelfItem(idx, it)) => {
            if let Some(bid) = it.browse_id.clone() {
                open_music_album_popup(it.title, bid, it.params, false, state, tx, client);
            } else {
                activate_music_item(idx, state, pool, tx, client).await;
            }
        }
        (MusicContextAction::PlayNext, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(tr) = it.to_track() {
                let insert_pos = (state.music.queue_index + 1).min(state.music.queue.len());
                state.music.queue.insert(insert_pos, tr.clone());
                state.show_toast(format!("Playing next: {}", tr.title));
            }
        }
        (MusicContextAction::StartRadio, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(tr) = it.to_track() {
                state.music.queue = vec![tr];
                state.music.queue_index = 0;
                play_music_track_at(0, None, true, state, pool, tx, client).await;
                state.show_toast("Started Radio Mix");
            }
        }
        (MusicContextAction::AddToKaraoke, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(tr) = it.to_track() {
                karaoke_ops::send_tracks_to_karaoke(vec![tr], state, pool, tx, client).await;
            }
        }
        (MusicContextAction::SendAllToKaraoke, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(tr) = it.to_track() {
                karaoke_ops::send_tracks_to_karaoke(vec![tr], state, pool, tx, client).await;
            } else if let Some(bid) = it.browse_id.clone() {
                open_music_album_popup(it.title, bid, it.params, false, state, tx, client);
                state.show_toast("Opened collection — click [Send All to Karaoke] inside");
            }
        }
        (MusicContextAction::ToggleLike, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(vid) = it.video_id {
                toggle_music_track_like(vid, state, client);
            }
        }
        (MusicContextAction::OpenAlbum, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(bid) = it.browse_id {
                open_music_album_popup(it.title, bid, it.params, false, state, tx, client);
            }
        }
        (MusicContextAction::AddToPlaylist, MusicContextTarget::ShelfItem(_, it)) => {
            if let Some(vid) = it.video_id.clone() {
                let v = VideoItem {
                    id: vid,
                    title: it.title.clone(),
                    uploader: (!it.subtitle.is_empty()).then(|| it.subtitle.clone()),
                    ..Default::default()
                };
                open_playlist_picker_for_video(v, state, tx, client);
            }
        }
        (MusicContextAction::PlayNow, MusicContextTarget::UpNextTrack(idx, _)) => {
            if idx < state.music.queue.len() {
                play_music_track_at(idx, None, false, state, pool, tx, client).await;
            }
        }
        (MusicContextAction::AddToKaraoke, MusicContextTarget::UpNextTrack(_, tr)) => {
            karaoke_ops::send_tracks_to_karaoke(vec![tr], state, pool, tx, client).await;
        }
        (MusicContextAction::AddToPlaylist, MusicContextTarget::UpNextTrack(_, tr)) => {
            let v = VideoItem {
                id: tr.video_id.clone(),
                title: tr.title.clone(),
                uploader: (!tr.artist.is_empty()).then(|| tr.artist.clone()),
                duration: tr.duration_secs,
                ..Default::default()
            };
            open_playlist_picker_for_video(v, state, tx, client);
        }
        (MusicContextAction::ToggleLike, MusicContextTarget::UpNextTrack(_, tr)) => {
            toggle_music_track_like(tr.video_id, state, client);
        }
        (MusicContextAction::RemoveFromUpNext, MusicContextTarget::UpNextTrack(idx, _)) => {
            if idx < state.music.queue.len() {
                let removed = state.music.queue.remove(idx);
                if state.music.queue_index >= state.music.queue.len() && !state.music.queue.is_empty() {
                    state.music.queue_index = state.music.queue.len() - 1;
                }
                state.show_toast(format!("Removed '{}' from Up Next", removed.title));
            }
        }
        (MusicContextAction::SingNow, MusicContextTarget::KaraokeTrack(idx, _)) => {
            karaoke_ops::play_karaoke_entry_at(idx, state, pool, tx, client).await;
        }
        (MusicContextAction::AddToPlaylist, MusicContextTarget::KaraokeTrack(_, entry)) => {
            let v = VideoItem {
                id: entry.video_id.clone(),
                title: entry.title.clone(),
                uploader: (!entry.artist.is_empty()).then(|| entry.artist.clone()),
                duration: entry.duration_secs,
                ..Default::default()
            };
            open_playlist_picker_for_video(v, state, tx, client);
        }
        (MusicContextAction::KaraokeMoveUp, MusicContextTarget::KaraokeTrack(idx, _)) => {
            karaoke_ops::handle_karaoke_hit(KaraokeHit::MoveItemUp(idx), state, pool, tx, client).await;
        }
        (MusicContextAction::KaraokeMoveDown, MusicContextTarget::KaraokeTrack(idx, _)) => {
            karaoke_ops::handle_karaoke_hit(KaraokeHit::MoveItemDown(idx), state, pool, tx, client).await;
        }
        (MusicContextAction::RemoveFromKaraoke, MusicContextTarget::KaraokeTrack(idx, _)) => {
            karaoke_ops::handle_karaoke_hit(KaraokeHit::RemoveItem(idx), state, pool, tx, client).await;
        }
        // Album / Playlist Popup Track right-click actions
        (MusicContextAction::PlayNow, MusicContextTarget::AlbumPopupTrack(t_idx, _)) => {
            apply_album_popup_hit(YtmAlbumPopupHit::PlayTrack(t_idx), state, pool, tx, client).await;
        }
        (MusicContextAction::PlayNext, MusicContextTarget::AlbumPopupTrack(_, tr)) => {
            let insert_pos = (state.music.queue_index + 1).min(state.music.queue.len());
            state.music.queue.insert(insert_pos, tr.clone());
            state.show_toast(format!("Playing next: {}", tr.title));
        }
        (MusicContextAction::AddToQueue, MusicContextTarget::AlbumPopupTrack(_, tr)) => {
            state.music.queue.push(tr.clone());
            state.show_toast(format!("Added '{}' to queue", tr.title));
        }
        (MusicContextAction::StartRadio, MusicContextTarget::AlbumPopupTrack(_, tr)) => {
            state.music.queue = vec![tr];
            state.music.queue_index = 0;
            play_music_track_at(0, None, true, state, pool, tx, client).await;
            state.show_toast("Started Radio Mix");
        }
        (MusicContextAction::AddToKaraoke, MusicContextTarget::AlbumPopupTrack(_, tr)) => {
            karaoke_ops::send_tracks_to_karaoke(vec![tr], state, pool, tx, client).await;
        }
        (MusicContextAction::AddToPlaylist, MusicContextTarget::AlbumPopupTrack(_, tr)) => {
            let v = VideoItem {
                id: tr.video_id.clone(),
                title: tr.title.clone(),
                uploader: (!tr.artist.is_empty()).then(|| tr.artist.clone()),
                duration: tr.duration_secs,
                ..Default::default()
            };
            open_playlist_picker_for_video(v, state, tx, client);
        }
        (MusicContextAction::ToggleLike, MusicContextTarget::AlbumPopupTrack(_, tr)) => {
            toggle_music_track_like(tr.video_id, state, client);
        }
        (MusicContextAction::RemoveFromPlaylist, MusicContextTarget::AlbumPopupTrack(t_idx, tr)) => {
            let pl_id = state.music.album_popup.browse_id.clone();
            if let Some(ref mut page) = state.music.album_popup.page {
                if t_idx < page.tracks.len() {
                    page.tracks.remove(t_idx);
                }
            }
            if let Some(sess) = state.auth_vault.active_account().cloned() {
                let c = client.clone();
                let vid = tr.video_id.clone();
                tokio::spawn(async move {
                    let _ = api::ytmusic::remove_from_ytm_playlist(&c, &sess, &pl_id, &vid).await;
                });
                state.show_toast(format!("Removed '{}' from playlist", tr.title));
            } else {
                state.show_toast("Sign in [L] to edit YouTube Music playlists");
            }
        }
        // Left Sidebar Playlist / Album right-click actions
        (MusicContextAction::OpenItem, MusicContextTarget::SidebarPlaylist(_, it)) => {
            if let Some(bid) = it.browse_id {
                open_music_album_popup(it.title, bid, it.params, false, state, tx, client);
            }
        }
        (
            action @ (MusicContextAction::PlayNow
            | MusicContextAction::ShufflePlay
            | MusicContextAction::AddToQueue
            | MusicContextAction::SendAllToKaraoke),
            MusicContextTarget::SidebarPlaylist(_, it),
        ) => {
            if let Some(bid) = it.browse_id.clone() {
                state.show_toast(format!("Loading '{}'…", it.title));
                let c = client.clone();
                let sess = state.auth_vault.active_account().cloned();
                let tx_m = tx.clone();
                let title = it.title.clone();
                let params = it.params.clone();
                tokio::spawn(async move {
                    match fetch_ytm_browse_all_pages(
                        &c,
                        sess.as_ref(),
                        &bid,
                        params.as_deref(),
                        MAX_POPUP_AUTO_PAGES,
                    )
                    .await
                    {
                        Ok(page) => {
                            let _ = tx_m
                                .send(AppMessage::MusicSidebarPlaylistActionReady {
                                    action,
                                    title,
                                    browse_id: bid,
                                    params,
                                    page,
                                })
                                .await;
                        }
                        Err(e) => {
                            let _ = tx_m
                                .send(AppMessage::ShowToast(format!(
                                    "✕ Failed to load '{title}': {e}"
                                )))
                                .await;
                        }
                    }
                });
            }
        }
        (MusicContextAction::CreatePlaylist, _) => {
            if state.auth_vault.active_account().is_none() {
                state.show_toast("Sign in [L] to create YouTube Music playlists");
            } else {
                state.playlist_prompt = Some(crate::state::PlaylistPromptState {
                    kind: crate::state::PlaylistPromptKind::Create,
                    input: String::new(),
                    privacy_idx: 0,
                });
            }
        }
        (MusicContextAction::RenamePlaylist, MusicContextTarget::SidebarPlaylist(_, it)) => {
            if state.auth_vault.active_account().is_none() {
                state.show_toast("Sign in [L] to rename playlists");
            } else if let Some(pid) = it.browse_id.or(it.playlist_id) {
                state.playlist_prompt = Some(crate::state::PlaylistPromptState {
                    kind: crate::state::PlaylistPromptKind::Rename { playlist_id: pid },
                    input: it.title,
                    privacy_idx: 0,
                });
            }
        }
        (MusicContextAction::DeletePlaylist, MusicContextTarget::SidebarPlaylist(idx, it)) => {
            if let Some(sess) = state.auth_vault.active_account().cloned() {
                if let Some(pid) = it.browse_id.clone().or_else(|| it.playlist_id.clone()) {
                    // Optimistically remove from local sidebar library_page
                    if let Some(ref mut lib) = state.music.library_page {
                        let mut seen = 0usize;
                        for shelf in &mut lib.shelves {
                            if idx >= seen && idx < seen + shelf.items.len() {
                                shelf.items.remove(idx - seen);
                                break;
                            }
                            seen += shelf.items.len();
                        }
                    }
                    let c = client.clone();
                    tokio::spawn(async move {
                        let _ = api::ytmusic::delete_ytm_playlist(&c, &sess, &pid).await;
                    });
                    state.show_toast(format!("Deleted playlist '{}'", it.title));
                }
            } else {
                state.show_toast("Sign in [L] to delete playlists");
            }
        }
        (MusicContextAction::RefreshLibrary, _) => {
            ensure_music_section_loaded(YtmSection::Library, true, state, tx, client);
            state.show_toast("Refreshing YouTube Music library...");
        }
        _ => {}
    }
}

async fn handle_mouse_event(
    mouse: MouseEvent,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) -> bool {
    let Ok((w, h)) = crossterm::terminal::size() else {
        return false;
    };
    let frame_area = ratatui::layout::Rect::new(0, 0, w, h);

    // 0. Active Right-Click Context Menu captures mouse events first
    if let Some(menu) = state.context_menu.clone() {
        let in_rect = |r: ratatui::layout::Rect| -> bool {
            r.width > 0
                && r.height > 0
                && mouse.column >= r.x
                && mouse.column < r.x + r.width
                && mouse.row >= r.y
                && mouse.row < r.y + r.height
        };
        match mouse.kind {
            MouseEventKind::Moved => {
                if let Some((idx, _)) = menu
                    .hitboxes
                    .iter()
                    .enumerate()
                    .find(|(_, (r, _))| in_rect(*r))
                {
                    if let Some(ref mut m) = state.context_menu {
                        if m.cursor != idx {
                            m.cursor = idx;
                            return true;
                        }
                    }
                }
                return false;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, act)) = menu.hitboxes.iter().find(|(r, _)| in_rect(*r)).copied() {
                    let vid = menu.video.clone();
                    state.context_menu = None;
                    state.kitty_flush_needed = true;
                    execute_context_menu_action(act, vid, state, pool, tx, client).await;
                    return true;
                }
                state.context_menu = None;
                state.kitty_flush_needed = true;
                return true;
            }
            MouseEventKind::Down(MouseButton::Right) => {
                state.context_menu = None;
                state.kitty_flush_needed = true;
                return true;
            }
            _ => return false,
        }
    }

    // 0b. Active Music/Karaoke Right-Click Context Menu captures mouse events first
    if let Some(menu) = state.music_context_menu.clone() {
        let in_rect = |r: ratatui::layout::Rect| -> bool {
            r.width > 0
                && r.height > 0
                && mouse.column >= r.x
                && mouse.column < r.x + r.width
                && mouse.row >= r.y
                && mouse.row < r.y + r.height
        };
        match mouse.kind {
            MouseEventKind::Moved => {
                if let Some((idx, _)) = menu
                    .hitboxes
                    .iter()
                    .enumerate()
                    .find(|(_, (r, _))| in_rect(*r))
                {
                    if let Some(ref mut m) = state.music_context_menu {
                        if m.cursor != idx {
                            m.cursor = idx;
                            return true;
                        }
                    }
                }
                return false;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, act)) = menu.hitboxes.iter().find(|(r, _)| in_rect(*r)).copied() {
                    let target = menu.target.clone();
                    state.music_context_menu = None;
                    state.kitty_flush_needed = true;
                    execute_music_context_action(act, target, state, pool, tx, client).await;
                    return true;
                }
                state.music_context_menu = None;
                state.kitty_flush_needed = true;
                return true;
            }
            MouseEventKind::Down(MouseButton::Right) => {
                state.music_context_menu = None;
                state.kitty_flush_needed = true;
                return true;
            }
            _ => return false,
        }
    }

    // 0c. Active Terminal Video Right-Click Context Menu captures mouse events first
    if state.overlay == ActiveOverlay::None {
        if let Some(menu) = state.terminal_video.context_menu.clone() {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some((idx, _)) = menu
                        .hitboxes
                        .iter()
                        .enumerate()
                        .find(|(_, (r, _))| in_rect(*r))
                    {
                        if let Some(ref mut m) = state.terminal_video.context_menu {
                            if m.cursor != idx {
                                m.cursor = idx;
                                return true;
                            }
                        }
                    }
                    return false;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((_, act)) =
                        menu.hitboxes.iter().find(|(r, _)| in_rect(*r)).copied()
                    {
                        state.terminal_video.context_menu = None;
                        if act == crate::state::TerminalVideoMenuAction::SwitchEngine {
                            switch_terminal_video_engine(state, pool, tx, client).await;
                        } else {
                            execute_terminal_video_menu_action(act, state);
                        }
                        return true;
                    }
                    state.terminal_video.context_menu = None;
                    state.kitty_flush_needed = true;
                    return true;
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    state.terminal_video.context_menu = None;
                    state.kitty_flush_needed = true;
                    return true;
                }
                _ => return false,
            }
        }
    }

    // 0d. Active Terminal Video Box & Split Screen Partition Divider (captures 100% of clicks/drags/scrolls
    //     inside the box or divider across Home, Detail, and Channel so background thumbnails NEVER fire!)
    if state.overlay == ActiveOverlay::None && state.terminal_video.active {
        let in_rect = |r: ratatui::layout::Rect| -> bool {
            r.width > 0
                && r.height > 0
                && mouse.column >= r.x
                && mouse.column < r.x + r.width
                && mouse.row >= r.y
                && mouse.row < r.y + r.height
        };
        let inside_box = state.terminal_video.box_rect.is_some_and(in_rect);
        let hit_match = state
            .terminal_video
            .hitboxes
            .iter()
            .rev()
            .find(|(r, _)| in_rect(*r))
            .copied();

        match mouse.kind {
            MouseEventKind::Up(MouseButton::Left) => {
                if state.terminal_video.dragging_move.is_some()
                    || state.terminal_video.dragging_resize
                    || state.terminal_video.dragging_divider
                {
                    state.terminal_video.dragging_move = None;
                    state.terminal_video.dragging_resize = false;
                    state.terminal_video.dragging_divider = false;
                    state.kitty_flush_needed = true;
                    return true;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if state.terminal_video.dragging_divider {
                    match state.terminal_video.layout {
                        crate::state::TerminalVideoLayout::SplitRight => {
                            let right_w = frame_area.right().saturating_sub(mouse.column);
                            let pct = ((right_w as u32 * 100) / frame_area.width.max(1) as u32)
                                .clamp(24, 74) as u16;
                            state.terminal_video.split_pct = pct;
                        }
                        crate::state::TerminalVideoLayout::SplitBottom => {
                            let bot_h = frame_area.bottom().saturating_sub(mouse.row);
                            let pct = ((bot_h as u32 * 100) / frame_area.height.max(1) as u32)
                                .clamp(24, 74) as u16;
                            state.terminal_video.split_pct = pct;
                        }
                        crate::state::TerminalVideoLayout::Floating => {}
                    }
                    return true;
                }
                if let Some((gx, gy)) = state.terminal_video.dragging_move {
                    let nx = mouse.column.saturating_sub(gx);
                    let ny = mouse.row.saturating_sub(gy);
                    state.terminal_video.anchor_pos = Some((nx, ny));
                    return true;
                }
                if state.terminal_video.dragging_resize {
                    if let Some(br) = state.terminal_video.box_rect {
                        let new_w = mouse
                            .column
                            .saturating_sub(br.x)
                            .saturating_add(1)
                            .clamp(32, frame_area.width.saturating_sub(2).max(32));
                        let new_h = mouse
                            .row
                            .saturating_sub(br.y)
                            .saturating_add(1)
                            .clamp(10, frame_area.height.saturating_sub(2).max(10));
                        state.terminal_video.anchor_pos = Some((br.x, br.y));
                        state.terminal_video.custom_size = Some((new_w, new_h));
                        return true;
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if inside_box || matches!(hit_match, Some((_, TerminalVideoHit::DividerDrag))) {
                    state.terminal_video.focused = true;
                    state.terminal_video.context_menu =
                        Some(crate::state::TerminalVideoContextMenu {
                            x: mouse.column,
                            y: mouse.row,
                            cursor: 0,
                            hitboxes: Vec::new(),
                        });
                    return true;
                }
                // Right-click outside the video box unfocuses it so Phaenna handles it normally
                state.terminal_video.focused = false;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, hit)) = hit_match {
                    let was_focused = state.terminal_video.focused;
                    state.terminal_video.focused = true;
                    match hit {
                        TerminalVideoHit::DividerDrag => {
                            state.terminal_video.dragging_divider = true;
                            return true;
                        }
                        TerminalVideoHit::TitleDrag => {
                            if let Some(br) = state.terminal_video.box_rect {
                                let gx = mouse.column.saturating_sub(br.x);
                                let gy = mouse.row.saturating_sub(br.y);
                                state.terminal_video.anchor_pos = Some((br.x, br.y));
                                state.terminal_video.dragging_move = Some((gx, gy));
                            }
                            return true;
                        }
                        TerminalVideoHit::ResizeCorner => {
                            if let Some(br) = state.terminal_video.box_rect {
                                state.terminal_video.anchor_pos = Some((br.x, br.y));
                                state.terminal_video.dragging_resize = true;
                            }
                            return true;
                        }
                        TerminalVideoHit::TogglePlay => {
                            if state.has_live_ipc() {
                                state.send_player_cmd(PlayerCommand::TogglePause);
                            }
                            return true;
                        }
                        TerminalVideoHit::Body => {
                            // First click when unfocused focuses the video pane cleanly without accidentally
                            // pausing; clicking when already focused toggles play/pause!
                            if was_focused && state.has_live_ipc() {
                                state.send_player_cmd(PlayerCommand::TogglePause);
                            }
                            return true;
                        }
                        TerminalVideoHit::ScrubBar(r) => {
                            if state.has_live_ipc()
                                && state.active_playback_dur > 0.5
                                && r.width > 0
                            {
                                let rel = mouse.column.saturating_sub(r.x) as f64
                                    / (r.width.saturating_sub(1).max(1) as f64);
                                let target = (rel.clamp(0.0, 1.0)) * state.active_playback_dur;
                                state.send_player_cmd(PlayerCommand::SeekAbsolute(target));
                            }
                            return true;
                        }
                    }
                }
                if inside_box {
                    state.terminal_video.focused = true;
                    return true;
                }
                // Clicking anywhere in Phaenna outside the video box shifts keyboard focus back to Phaenna
                if state.terminal_video.focused {
                    state.terminal_video.focused = false;
                }
            }
            MouseEventKind::ScrollUp => {
                if inside_box {
                    if state.has_live_ipc() {
                        let next_vol = (state.live_playback.volume + 5).clamp(0, 150);
                        state.live_playback.volume = next_vol;
                        state.send_player_cmd(PlayerCommand::SetVolume(next_vol));
                    }
                    return true;
                }
            }
            MouseEventKind::ScrollDown => {
                if inside_box {
                    if state.has_live_ipc() {
                        let next_vol = (state.live_playback.volume - 5).clamp(0, 150);
                        state.live_playback.volume = next_vol;
                        state.send_player_cmd(PlayerCommand::SetVolume(next_vol));
                    }
                    return true;
                }
            }
            _ => {
                if inside_box {
                    return false;
                }
            }
        }
    }

    if state.overlay != ActiveOverlay::None || state.screen != Screen::Home {
        if state.overlay == ActiveOverlay::ConfirmQuit {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                let (exit_btn, cancel_btn) = confirm_quit_button_rects(frame_area);
                let in_rect = |r: ratatui::layout::Rect| -> bool {
                    r.width > 0
                        && r.height > 0
                        && mouse.column >= r.x
                        && mouse.column < r.x + r.width
                        && mouse.row >= r.y
                        && mouse.row < r.y + r.height
                };
                if in_rect(exit_btn) {
                    state.should_quit = true;
                } else if in_rect(cancel_btn)
                    || crate::state::active_modal_rect(frame_area, ActiveOverlay::ConfirmQuit)
                        .map(|m| !in_rect(m))
                        .unwrap_or(false)
                {
                    state.overlay = ActiveOverlay::None;
                }
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollUp) {
                state.help_scroll = state.help_scroll.saturating_sub(3);
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                state.help_scroll = (state.help_scroll + 3).min(state.help_max_scroll);
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                state.overlay = ActiveOverlay::None;
                return true;
            }
            return false;
        }
        if state.overlay == ActiveOverlay::PlayOptions {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Moved) {
                if state.studio.hwdec_dropdown_open {
                    if let Some((_, PlayOptionsHit::ApplyHwdecMode(mode))) = state
                        .live_playback
                        .play_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| {
                            in_rect(*r) && matches!(h, PlayOptionsHit::ApplyHwdecMode(_))
                        })
                    {
                        if let Some(idx) =
                            crate::config::HwdecMode::ALL.iter().position(|m| m == mode)
                        {
                            if state.studio.hwdec_dropdown_cursor != idx {
                                state.studio.hwdec_dropdown_cursor = idx;
                                return true;
                            }
                        }
                    }
                } else if state.studio.profile_dropdown_open {
                    if let Some((_, PlayOptionsHit::ApplyContentProfile(prof))) = state
                        .live_playback
                        .play_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| {
                            in_rect(*r) && matches!(h, PlayOptionsHit::ApplyContentProfile(_))
                        })
                    {
                        if let Some(idx) =
                            ContentProfile::ALL.iter().position(|p| p == prof)
                        {
                            if state.studio.profile_dropdown_cursor != idx {
                                state.studio.profile_dropdown_cursor = idx;
                                return true;
                            }
                        }
                    }
                } else if state.studio.picture_dropdown_open {
                    if let Some((_, PlayOptionsHit::SelectPicturePreset(pic))) = state
                        .live_playback
                        .play_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| {
                            in_rect(*r) && matches!(h, PlayOptionsHit::SelectPicturePreset(_))
                        })
                    {
                        if let Some(idx) = PicturePreset::ALL.iter().position(|p| p == pic) {
                            if state.studio.picture_dropdown_cursor != idx {
                                state.studio.picture_dropdown_cursor = idx;
                                return true;
                            }
                        }
                    }
                } else if state.studio.eq_dropdown_open {
                    if let Some((_, PlayOptionsHit::SelectAudioEq(eq))) = state
                        .live_playback
                        .play_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| {
                            in_rect(*r) && matches!(h, PlayOptionsHit::SelectAudioEq(_))
                        })
                    {
                        let mut all_eq: Vec<AudioEqPreset> = AudioEqPreset::PRESETS_12.to_vec();
                        all_eq.push(AudioEqPreset::Custom);
                        if let Some(idx) = all_eq.iter().position(|p| p == eq) {
                            if state.studio.eq_dropdown_cursor != idx {
                                state.studio.eq_dropdown_cursor = idx;
                                return true;
                            }
                        }
                    }
                }
                return false;
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((rect, hit)) = state
                    .live_playback
                    .play_hitboxes
                    .iter()
                    .rev()
                    .find(|(r, h)| {
                        in_rect(*r)
                            && !matches!(
                                h,
                                PlayOptionsHit::FocusSection(_) | PlayOptionsHit::FocusPane(_)
                            )
                    })
                    .or_else(|| {
                        state
                            .live_playback
                            .play_hitboxes
                            .iter()
                            .rev()
                            .find(|(r, _)| in_rect(*r))
                    })
                    .cloned()
                {
                    apply_play_options_hit(hit, mouse.column, rect, state, pool, tx, client).await;
                    return true;
                }
                let modal = crate::state::play_options_modal_rect_for(
                    frame_area,
                    state.config.modal_proportion,
                    state.is_lite_mode(),
                );
                if !in_rect(modal) {
                    if state.studio.sub_lang_dropdown_open
                        || state.studio.eq_dropdown_open
                        || state.studio.picture_dropdown_open
                        || state.studio.profile_dropdown_open
                        || state.studio.hwdec_dropdown_open
                        || state.studio.hwdec_guide_open
                    {
                        state.studio.sub_lang_dropdown_open = false;
                        state.studio.eq_dropdown_open = false;
                        state.studio.picture_dropdown_open = false;
                        state.studio.profile_dropdown_open = false;
                        state.studio.hwdec_dropdown_open = false;
                        state.studio.hwdec_guide_open = false;
                    } else {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                    }
                    return true;
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                if let Some((rect, pic_prop)) = state
                    .live_playback
                    .play_hitboxes
                    .iter()
                    .find_map(|(r, h)| {
                        if !in_rect(*r) {
                            return None;
                        }
                        match h {
                            PlayOptionsHit::PictureDelta(prop, _)
                            | PlayOptionsHit::SetPictureRatio(prop) => Some((*r, *prop)),
                            _ => None,
                        }
                    })
                {
                    apply_play_options_hit(
                        PlayOptionsHit::PictureDelta(pic_prop, -5),
                        mouse.column,
                        rect,
                        state,
                        pool,
                        tx,
                        client,
                    )
                    .await;
                    return true;
                }
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown) {
                let delta = if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                    1
                } else {
                    -1
                };
                if state.studio.hwdec_dropdown_open {
                    let len = crate::config::HwdecMode::ALL.len();
                    if len > 0 {
                        state.studio.hwdec_dropdown_cursor = if delta > 0 {
                            (state.studio.hwdec_dropdown_cursor + 1).min(len - 1)
                        } else {
                            state.studio.hwdec_dropdown_cursor.saturating_sub(1)
                        };
                    }
                    return true;
                }
                if state.studio.profile_dropdown_open {
                    let len = ContentProfile::ALL.len();
                    if len > 0 {
                        state.studio.profile_dropdown_cursor = if delta > 0 {
                            (state.studio.profile_dropdown_cursor + 1).min(len - 1)
                        } else {
                            state.studio.profile_dropdown_cursor.saturating_sub(1)
                        };
                    }
                    return true;
                }
                if state.studio.picture_dropdown_open {
                    let len = PicturePreset::ALL.len();
                    if len > 0 {
                        state.studio.picture_dropdown_cursor = if delta > 0 {
                            (state.studio.picture_dropdown_cursor + 1).min(len - 1)
                        } else {
                            state.studio.picture_dropdown_cursor.saturating_sub(1)
                        };
                    }
                    return true;
                }
                if state.studio.eq_dropdown_open {
                    let len = AudioEqPreset::PRESETS_12.len() + 1;
                    state.studio.eq_dropdown_cursor = if delta > 0 {
                        (state.studio.eq_dropdown_cursor + 1).min(len - 1)
                    } else {
                        state.studio.eq_dropdown_cursor.saturating_sub(1)
                    };
                    return true;
                }
                if state.studio.page == StudioPage::CaptionsSkip
                    && state.studio.sub_lang_dropdown_open
                {
                    let opts = crate::api::subtitles::filter_subtitle_languages(
                        &state.studio.sub_lang_query,
                        &state.live_playback.available_yt_subtitles,
                    );
                    if !opts.is_empty() {
                        state.studio.sub_lang_cursor = if delta > 0 {
                            (state.studio.sub_lang_cursor + 1).min(opts.len() - 1)
                        } else {
                            state.studio.sub_lang_cursor.saturating_sub(1)
                        };
                    }
                    return true;
                }
                let scroll_hit = match state.studio.page {
                    StudioPage::AudioSync => Some(PlayOptionsHit::ScrollAudioTracks(delta)),
                    StudioPage::CaptionsSkip => {
                        let in_left = state.live_playback.play_hitboxes.iter().any(|(r, h)| {
                            in_rect(*r) && matches!(h, PlayOptionsHit::FocusPane(0))
                        });
                        Some(if in_left {
                            PlayOptionsHit::ScrollSubTracks(delta)
                        } else {
                            PlayOptionsHit::ScrollSponsorSegments(delta)
                        })
                    }
                    StudioPage::LiveTelemetry => Some(PlayOptionsHit::ScrollEventLog(delta)),
                    _ => None,
                };
                if let Some(hit) = scroll_hit {
                    apply_play_options_hit(
                        hit,
                        mouse.column,
                        ratatui::layout::Rect::default(),
                        state,
                        pool,
                        tx,
                        client,
                    )
                    .await;
                    return true;
                }
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Search {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .search_hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| in_rect(*r))
                    .cloned()
                {
                    apply_search_hit(hit, state, pool, tx, client).await;
                    return true;
                }
                if let Some(modal) =
                    crate::state::active_modal_rect(frame_area, ActiveOverlay::Search)
                {
                    if !in_rect(modal) {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollDown | MouseEventKind::ScrollUp) {
                let total = state.combined_search_items().len();
                if total > 0 {
                    let step = if state.search_view_mode == SearchViewMode::Grid {
                        state.search_grid_cols.max(1)
                    } else {
                        1
                    };
                    if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                        state.search_cursor = (state.search_cursor + step).min(total - 1);
                        if state.search_cursor + step * 2 >= total
                            && state.search_continuation.is_some()
                            && !state.is_searching_remote
                        {
                            apply_search_hit(SearchHit::LoadMore, state, pool, tx, client).await;
                        }
                    } else {
                        state.search_cursor = state.search_cursor.saturating_sub(step);
                    }
                    state.kitty_flush_needed = true;
                    return true;
                }
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Analytics {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .analysis_hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| in_rect(*r))
                    .copied()
                {
                    apply_analysis_hit(hit, state, pool, tx, client).await;
                    return true;
                }
                if let Some(modal) = crate::state::active_modal_rect_for(
                    frame_area,
                    ActiveOverlay::Analytics,
                    state.config.modal_proportion,
                    state.is_lite_mode(),
                ) {
                    if !in_rect(modal) {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollDown | MouseEventKind::ScrollUp) {
                let len = match state.analysis_tab {
                    AnalysisTab::Overview | AnalysisTab::Channels => {
                        state.analytics.top_channels.len()
                    }
                    AnalysisTab::Habits => state.analytics.recent_watch_log.len(),
                };
                if len > 0 {
                    if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                        state.analysis_cursor = (state.analysis_cursor + 1).min(len - 1);
                    } else {
                        state.analysis_cursor = state.analysis_cursor.saturating_sub(1);
                    }
                    return true;
                }
            }
            return false;
        }
        if state.overlay == ActiveOverlay::MusicAlbum {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .music
                    .album_popup
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| in_rect(*r))
                    .copied()
                {
                    apply_album_popup_hit(hit, state, pool, tx, client).await;
                    return true;
                }
                if let Some(modal) = crate::state::active_modal_rect_for(
                    frame_area,
                    ActiveOverlay::MusicAlbum,
                    state.config.modal_proportion,
                    state.is_lite_mode(),
                ) {
                    if !in_rect(modal) {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                if let Some((_, hit)) = state
                    .music
                    .album_popup
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, h)| {
                        matches!(
                            h,
                            YtmAlbumPopupHit::SelectRow(_)
                                | YtmAlbumPopupHit::PlayTrack(_)
                                | YtmAlbumPopupHit::OpenItem(_)
                        ) && in_rect(*r)
                    })
                    .copied()
                {
                    let target = match hit {
                        YtmAlbumPopupHit::PlayTrack(t_idx) => state
                            .music
                            .album_popup
                            .page
                            .as_ref()
                            .and_then(|p| p.tracks.get(t_idx).cloned())
                            .map(|tr| crate::state::MusicContextTarget::AlbumPopupTrack(t_idx, tr)),
                        YtmAlbumPopupHit::OpenItem(i_idx) => state
                            .music
                            .album_popup
                            .page
                            .as_ref()
                            .and_then(|p| {
                                p.shelves
                                    .iter()
                                    .flat_map(|s| s.items.iter())
                                    .nth(i_idx)
                                    .cloned()
                            })
                            .map(|it| crate::state::MusicContextTarget::ShelfItem(i_idx, it)),
                        YtmAlbumPopupHit::SelectRow(sel_idx) => {
                            state.music.album_popup.cursor = sel_idx;
                            state.music.album_popup.page.as_ref().and_then(|p| {
                                match ui::music::popup_target_for_cursor_filtered(
                                    p,
                                    state.music.album_popup.section_filter,
                                    sel_idx,
                                    &state.music.album_popup.filter_query,
                                ) {
                                    Some((YtmAlbumPopupHit::PlayTrack(t_idx), _)) => p
                                        .tracks
                                        .get(t_idx)
                                        .cloned()
                                        .map(|tr| {
                                            crate::state::MusicContextTarget::AlbumPopupTrack(
                                                t_idx, tr,
                                            )
                                        }),
                                    Some((YtmAlbumPopupHit::OpenItem(i_idx), _)) => p
                                        .shelves
                                        .iter()
                                        .flat_map(|s| s.items.iter())
                                        .nth(i_idx)
                                        .cloned()
                                        .map(|it| {
                                            crate::state::MusicContextTarget::ShelfItem(i_idx, it)
                                        }),
                                    _ => None,
                                }
                            })
                        }
                        _ => None,
                    };
                    if let Some(ctx_target) = target {
                        state.open_music_context_menu(ctx_target, mouse.column, mouse.row);
                        return true;
                    }
                }
                if let Some(modal) = crate::state::active_modal_rect_for(
                    frame_area,
                    ActiveOverlay::MusicAlbum,
                    state.config.modal_proportion,
                    state.is_lite_mode(),
                ) {
                    if !in_rect(modal) {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                        return true;
                    }
                }
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollDown | MouseEventKind::ScrollUp) {
                let total = state
                    .music
                    .album_popup
                    .page
                    .as_ref()
                    .map(|p| {
                        ui::music::popup_nav_rows_filtered(
                            p,
                            state.music.album_popup.section_filter,
                            80,
                            &state.music.album_popup.filter_query,
                        )
                        .1
                    })
                    .unwrap_or(0);
                if total > 0 {
                    if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                        state.music.album_popup.cursor =
                            (state.music.album_popup.cursor + 3).min(total - 1);
                        maybe_load_more_album_popup(state, tx, client);
                    } else {
                        state.music.album_popup.cursor =
                            state.music.album_popup.cursor.saturating_sub(3);
                    }
                    return true;
                }
                if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                    state.music.album_popup.scroll =
                        state.music.album_popup.scroll.saturating_add(3);
                } else {
                    state.music.album_popup.scroll =
                        state.music.album_popup.scroll.saturating_sub(3);
                }
                return true;
            }
            return false;
        }
        if state.overlay == ActiveOverlay::MusicEq {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .music
                    .eq
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| in_rect(*r))
                    .copied()
                {
                    apply_music_eq_hit(hit, state);
                    return true;
                }
                if let Some(modal) = crate::state::active_modal_rect_for(
                    frame_area,
                    ActiveOverlay::MusicEq,
                    state.config.modal_proportion,
                    state.is_lite_mode(),
                ) {
                    if !in_rect(modal) {
                        state.music.eq.save_editing = false;
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                if state.music.eq.dropdown_open {
                    state.music.eq.dropdown_open = false;
                } else {
                    state.music.eq.save_editing = false;
                    state.overlay = ActiveOverlay::None;
                }
                state.kitty_flush_needed = true;
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown) {
                if state.music.eq.dropdown_open {
                    let delta = if matches!(mouse.kind, MouseEventKind::ScrollDown) { 1 } else { -1 };
                    move_eq_dropdown_cursor(delta, state);
                    return true;
                }
                let hovered_band = state
                    .music
                    .eq
                    .hitboxes
                    .iter()
                    .find_map(|(r, h)| {
                        if !in_rect(*r) {
                            return None;
                        }
                        match h {
                            MusicEqHit::SelectBand(idx)
                            | MusicEqHit::BandDelta(idx, _)
                            | MusicEqHit::SetBandGain(idx, _) => Some(*idx),
                            _ => None,
                        }
                    })
                    .unwrap_or(state.music.eq.band_cursor.min(9));
                let delta = if matches!(mouse.kind, MouseEventKind::ScrollUp) {
                    1
                } else {
                    -1
                };
                apply_music_eq_hit(MusicEqHit::BandDelta(hovered_band, delta), state);
                return true;
            }
            return false;
        }
        if state.overlay == ActiveOverlay::MusicSettings {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .music
                    .settings_hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| in_rect(*r))
                    .copied()
                {
                    match hit {
                        MusicSettingsHit::Close => {
                            state.overlay = ActiveOverlay::None;
                            state.kitty_flush_needed = true;
                        }
                        MusicSettingsHit::OpenEqStudio => {
                            state.music.eq.save_editing = false;
                            state.music.eq.dropdown_open = false;
                            state.overlay = ActiveOverlay::MusicEq;
                            state.kitty_flush_needed = true;
                        }
                        MusicSettingsHit::ActivateRow(idx) => {
                            state.music.settings_cursor = idx;
                            apply_music_settings_action(idx, 1, state);
                        }
                    }
                    return true;
                }
                if let Some(modal) = crate::state::active_modal_rect_for(
                    frame_area,
                    ActiveOverlay::MusicSettings,
                    state.config.modal_proportion,
                    state.is_lite_mode(),
                ) {
                    if !in_rect(modal) {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollDown | MouseEventKind::ScrollUp) {
                if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                    state.music.settings_cursor =
                        (state.music.settings_cursor + 1).min(ui::music::MUSIC_SETTINGS_ROW_COUNT - 1);
                } else {
                    state.music.settings_cursor = state.music.settings_cursor.saturating_sub(1);
                }
                return true;
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Calendar {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    state.calendar_item_cursor = state.calendar_item_cursor.saturating_sub(1);
                    return true;
                }
                MouseEventKind::ScrollDown => {
                    state.calendar_item_cursor = state.calendar_item_cursor.saturating_add(1);
                    return true;
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    // Right-click a list row or Live Preview -> open Video Context Menu
                    if let Some((_, hit)) = state
                        .calendar_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| in_rect(*r))
                        .cloned()
                    {
                        let target_vid = match hit {
                            crate::state::CalendarHit::SelectRow(idx, v) => {
                                state.calendar_item_cursor = idx;
                                Some(v)
                            }
                            crate::state::CalendarHit::PlayVideo(v)
                            | crate::state::CalendarHit::OpenDetail(v)
                            | crate::state::CalendarHit::ToggleQueue(v)
                            | crate::state::CalendarHit::ToggleWatchLater(v)
                            | crate::state::CalendarHit::DownloadVideo(v) => Some(v),
                            _ => None,
                        };
                        if let Some(vid) = target_vid {
                            state.open_video_context_menu(vid, mouse.column, mouse.row);
                            return true;
                        }
                    }
                    if let Some(vid) = state.calendar_preview_video.clone() {
                        if let Some(modal) = crate::state::active_modal_rect_for(
                            frame_area,
                            ActiveOverlay::Calendar,
                            state.config.modal_proportion,
                            state.is_lite_mode(),
                        ) {
                            if in_rect(modal) {
                                state.open_video_context_menu(vid, mouse.column, mouse.row);
                                return true;
                            }
                        }
                    }
                    state.overlay = ActiveOverlay::None;
                    state.kitty_flush_needed = true;
                    return true;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((_, hit)) = state
                        .calendar_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| in_rect(*r))
                        .cloned()
                    {
                        match hit {
                            crate::state::CalendarHit::PrevWeek => {
                                state.calendar_bounds = compute_week_bounds(
                                    now_unix(),
                                    state.calendar_tz_offset,
                                    state.calendar_bounds.week_offset - 1,
                                );
                                state.calendar_item_cursor = 0;
                                state.calendar_last_click = None;
                            }
                            crate::state::CalendarHit::NextWeek => {
                                state.calendar_bounds = compute_week_bounds(
                                    now_unix(),
                                    state.calendar_tz_offset,
                                    state.calendar_bounds.week_offset + 1,
                                );
                                state.calendar_item_cursor = 0;
                                state.calendar_last_click = None;
                            }
                            crate::state::CalendarHit::SelectDay(day_idx) => {
                                state.calendar_day_cursor = day_idx % 7;
                                state.calendar_item_cursor = 0;
                                state.calendar_last_click = None;
                            }
                            crate::state::CalendarHit::CycleFilter => {
                                state.calendar_filter = state.calendar_filter.next();
                                state.calendar_item_cursor = 0;
                                state.calendar_last_click = None;
                            }
                            crate::state::CalendarHit::SelectRow(idx, vid) => {
                                let is_double = state.calendar_last_click.is_some_and(|(prev, ts)| {
                                    prev == idx && ts.elapsed() <= Duration::from_millis(450)
                                });
                                state.calendar_item_cursor = idx;
                                if is_double {
                                    state.calendar_last_click = None;
                                    state.overlay = ActiveOverlay::None;
                                    start_nonblocking_playback(&vid, None, state, pool, tx, client)
                                        .await;
                                } else {
                                    state.calendar_last_click = Some((idx, Instant::now()));
                                }
                            }
                            crate::state::CalendarHit::PlayVideo(vid) => {
                                state.overlay = ActiveOverlay::None;
                                start_nonblocking_playback(&vid, None, state, pool, tx, client)
                                    .await;
                            }
                            crate::state::CalendarHit::OpenDetail(vid) => {
                                open_detail_for_video(vid, state, pool, tx, client);
                            }
                            crate::state::CalendarHit::ToggleQueue(vid) => {
                                pin_video_to_continue_watching(&vid, state, pool).await;
                            }
                            crate::state::CalendarHit::ToggleWatchLater(vid) => {
                                toggle_watch_later(&vid, state, pool, client).await;
                            }
                            crate::state::CalendarHit::DownloadVideo(vid) => {
                                spawn_offline_download(&vid, state, pool, tx);
                            }
                        }
                        return true;
                    }
                    if let Some(modal) = crate::state::active_modal_rect_for(
                        frame_area,
                        ActiveOverlay::Calendar,
                        state.config.modal_proportion,
                        state.is_lite_mode(),
                    ) {
                        if !in_rect(modal) {
                            state.overlay = ActiveOverlay::None;
                            state.kitty_flush_needed = true;
                            return true;
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Login {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Right) => {
                    if state.login_ui.step == LoginStep::Hub {
                        state.login_ui.reset_transient();
                        state.overlay = ActiveOverlay::None;
                        return true;
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((_, hit)) = state
                        .login_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| in_rect(*r))
                        .copied()
                    {
                        match hit {
                            LoginHit::Tab(idx) if state.login_ui.step == LoginStep::Hub => {
                                if let Some(&tab) = LoginTab::ALL.get(idx) {
                                    state.login_ui.tab = tab;
                                    state.login_ui.guide_scroll = 0;
                                    state.login_ui.error_banner = None;
                                    state.login_ui.browser_dropdown_open = false;
                                    return true;
                                }
                            }
                            LoginHit::AccountRow(idx) if state.login_ui.step == LoginStep::Hub => {
                                if let Some(acct) = state.auth_vault.accounts.get(idx).cloned() {
                                    state.login_ui.account_cursor = idx;
                                    let changed = state.auth_vault.active_account_id.as_deref()
                                        != Some(acct.account_id.as_str());
                                    if state.auth_vault.set_active(&acct.account_id) {
                                        let _ = set_active_account(pool, &acct.account_id).await;
                                        persist_auth_vault_and_cookies(state, pool).await;
                                        if changed {
                                            state.login_ui.status_banner = Some(format!(
                                                "Switched active account to {}",
                                                acct.email
                                            ));
                                            reload_feeds_and_music_for_identity_change(
                                                state, pool, tx, client,
                                            )
                                            .await;
                                        }
                                        if acct.sapisid().is_some() && !acct.profiles_checked {
                                            spawn_brand_profile_sync(acct, tx, client, false);
                                        }
                                    }
                                    return true;
                                }
                            }
                            LoginHit::CycleProfile if state.login_ui.step == LoginStep::Hub => {
                                cycle_active_brand_profile(state, pool, tx, client).await;
                                return true;
                            }
                            LoginHit::SyncProfiles if state.login_ui.step == LoginStep::Hub => {
                                if let Some(acct) = state.auth_vault.active_account().cloned() {
                                    if acct.sapisid().is_some() {
                                        spawn_brand_profile_sync(acct, tx, client, true);
                                        state.login_ui.status_banner =
                                            Some("Syncing YouTube channels & brand profiles...".into());
                                    } else {
                                        state.login_ui.status_banner = Some(
                                            "Brand profile sync requires YouTube cookies (Browser Popup or Cookie Import).".into(),
                                        );
                                    }
                                    trigger_swr_feed_refreshes(state, pool, tx, client, true);
                                }
                                return true;
                            }
                            LoginHit::GuestMode if state.login_ui.step == LoginStep::Hub => {
                                if state.auth_vault.is_authenticated() {
                                    state.auth_vault.switch_to_guest();
                                    persist_auth_vault_and_cookies(state, pool).await;
                                    reload_feeds_and_music_for_identity_change(
                                        state, pool, tx, client,
                                    )
                                    .await;
                                    state.login_ui.status_banner = Some(
                                        "Switched to Guest Mode (saved accounts preserved in vault)"
                                            .into(),
                                    );
                                    state.show_toast("Guest Mode active — saved accounts kept");
                                }
                                return true;
                            }
                            LoginHit::ToggleBrowserDropdown
                                if state.login_ui.step == LoginStep::Hub
                                    && state.login_ui.tab == LoginTab::BrowserPopup =>
                            {
                                let last = cached_browser_catalog().len().saturating_sub(1);
                                state.login_ui.browser_dropdown_open =
                                    !state.login_ui.browser_dropdown_open;
                                if state.login_ui.browser_dropdown_open {
                                    state.login_ui.browser_dropdown_cursor =
                                        state.login_ui.browser_selected_idx.min(last);
                                }
                                state.login_ui.error_banner = None;
                                return true;
                            }
                            LoginHit::SelectBrowserRow(idx)
                                if state.login_ui.step == LoginStep::Hub
                                    && state.login_ui.tab == LoginTab::BrowserPopup =>
                            {
                                let catalog = cached_browser_catalog();
                                let last = catalog.len().saturating_sub(1);
                                let picked = idx.min(last);
                                state.login_ui.browser_selected_idx = picked;
                                state.login_ui.browser_dropdown_cursor = picked;
                                state.login_ui.browser_dropdown_open = false;
                                state.login_ui.error_banner = None;
                                if let Some(entry) = catalog.get(picked) {
                                    state.login_ui.custom_browser_focused =
                                        entry.engine == BrowserSignInEngine::CustomBinary;
                                }
                                return true;
                            }
                            LoginHit::TriggerBrowserSignIn
                                if state.login_ui.step == LoginStep::Hub
                                    && state.login_ui.tab == LoginTab::BrowserPopup
                                    && !state.login_ui.browser_dropdown_open =>
                            {
                                start_browser_popup_signin(state, tx, client);
                                return true;
                            }
                            _ => {}
                        }
                    }
                }
                MouseEventKind::Moved
                    if state.login_ui.step == LoginStep::Hub
                        && state.login_ui.tab == LoginTab::BrowserPopup
                        && state.login_ui.browser_dropdown_open =>
                {
                    if let Some((_, LoginHit::SelectBrowserRow(idx))) = state
                        .login_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| matches!(h, LoginHit::SelectBrowserRow(_)) && in_rect(*r))
                        .copied()
                    {
                        if state.login_ui.browser_dropdown_cursor != idx {
                            state.login_ui.browser_dropdown_cursor = idx;
                            return true;
                        }
                    }
                }
                MouseEventKind::ScrollUp
                    if state.login_ui.step == LoginStep::Hub
                        && state.login_ui.tab == LoginTab::BrowserPopup
                        && state.login_ui.browser_dropdown_open =>
                {
                    state.login_ui.browser_dropdown_cursor =
                        state.login_ui.browser_dropdown_cursor.saturating_sub(1);
                    return true;
                }
                MouseEventKind::ScrollDown
                    if state.login_ui.step == LoginStep::Hub
                        && state.login_ui.tab == LoginTab::BrowserPopup
                        && state.login_ui.browser_dropdown_open =>
                {
                    let last = cached_browser_catalog().len().saturating_sub(1);
                    state.login_ui.browser_dropdown_cursor =
                        (state.login_ui.browser_dropdown_cursor + 1).min(last);
                    return true;
                }
                _ => {}
            }
            return false;
        }
        if state.overlay == ActiveOverlay::ModePicker {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if state.mode_picker_hitboxes[0].is_some_and(in_rect) {
                    state.config.ui_mode = crate::config::UiMode::Lite;
                    state.config.ui_mode_chosen = true;
                    let _ = state.config.save();
                    sync_ui_mode_to_live_player(state);
                    state.dismiss_mode_picker(Some(
                        "Sprout Mode enabled! Switch anytime in Settings [s].".to_string(),
                    ));
                    return true;
                }
                if state.mode_picker_hitboxes[1].is_some_and(in_rect) {
                    state.config.ui_mode = crate::config::UiMode::Pro;
                    state.config.ui_mode_chosen = true;
                    let _ = state.config.save();
                    sync_ui_mode_to_live_player(state);
                    state.dismiss_mode_picker(Some(
                        "Savage Mode enabled! Switch anytime in Settings [s].".to_string(),
                    ));
                    return true;
                }
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Settings {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some(ref mut dd) = state.settings_dropdown {
                        if let Some((_, crate::state::SettingsHit::PickDropdown(idx))) = state
                            .settings_hitboxes
                            .iter()
                            .rev()
                            .find(|(r, h)| {
                                in_rect(*r)
                                    && matches!(h, crate::state::SettingsHit::PickDropdown(_))
                            })
                            .copied()
                        {
                            if dd.cursor != idx {
                                dd.cursor = idx;
                                return true;
                            }
                        }
                    }
                    return false;
                }
                MouseEventKind::ScrollUp => {
                    if let Some(ref mut dd) = state.settings_dropdown {
                        dd.cursor = dd.cursor.saturating_sub(1);
                    } else {
                        state.settings_cursor = state.settings_cursor.saturating_sub(1);
                    }
                    return true;
                }
                MouseEventKind::ScrollDown => {
                    if let Some(ref mut dd) = state.settings_dropdown {
                        if !dd.options.is_empty() {
                            dd.cursor = (dd.cursor + 1).min(dd.options.len() - 1);
                        }
                    } else {
                        let len = filtered_hub_items(state).len();
                        if len > 0 {
                            state.settings_cursor = (state.settings_cursor + 1).min(len - 1);
                        }
                    }
                    return true;
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    if state.settings_dropdown.is_some() {
                        state.settings_dropdown = None;
                    } else {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                    }
                    return true;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((_, hit)) = state
                        .settings_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| in_rect(*r))
                        .copied()
                    {
                        match hit {
                            crate::state::SettingsHit::CloseDropdown => {
                                state.settings_dropdown = None;
                            }
                            crate::state::SettingsHit::DropdownNoop => {}
                            crate::state::SettingsHit::PickDropdown(idx) => {
                                if let Some(dd) = state.settings_dropdown.clone() {
                                    apply_settings_dropdown_pick(dd.action, idx, state).await;
                                }
                            }
                            crate::state::SettingsHit::ClickRow(idx, action) => {
                                state.settings_cursor = idx;
                                if let Some(dd) =
                                    ui::settings::dropdown_options_for_action(action, state)
                                {
                                    state.settings_dropdown = Some(dd);
                                } else {
                                    execute_hub_action(action, state, pool, tx, client).await;
                                }
                            }
                        }
                        return true;
                    }
                    if let Some(modal) = crate::state::active_modal_rect_for(
                        frame_area,
                        ActiveOverlay::Settings,
                        state.config.modal_proportion,
                        state.is_lite_mode(),
                    ) {
                        if !in_rect(modal) {
                            state.settings_dropdown = None;
                            state.overlay = ActiveOverlay::None;
                            state.kitty_flush_needed = true;
                            return true;
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Proxy {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    if !state.proxy_modal.editing {
                        let cur = state.proxy_modal.active_cursor_mut();
                        *cur = cur.saturating_sub(1);
                        return true;
                    }
                }
                MouseEventKind::ScrollDown => {
                    if !state.proxy_modal.editing {
                        let max = state.proxy_modal.active_row_count().saturating_sub(1);
                        let cur = state.proxy_modal.active_cursor_mut();
                        *cur = (*cur + 1).min(max);
                        return true;
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    if state.proxy_modal.editing {
                        state.proxy_modal.editing = false;
                        state.proxy_modal.edit_buf.clear();
                    } else {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                    }
                    return true;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((_, hit)) = state
                        .proxy_modal
                        .hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| in_rect(*r))
                        .copied()
                    {
                        match hit {
                            crate::state::ProxyHit::Tab(target_tab) => {
                                state.proxy_modal.editing = false;
                                state.proxy_modal.edit_buf.clear();
                                state.proxy_modal.tab = target_tab;
                            }
                            crate::state::ProxyHit::AutoDetect => {
                                state.proxy_modal.editing = false;
                                state.proxy_modal.edit_buf.clear();
                                trigger_proxy_auto_detect(state, tx);
                            }
                            crate::state::ProxyHit::QuickRow(idx) => {
                                state.proxy_modal.editing = false;
                                state.proxy_modal.edit_buf.clear();
                                state.proxy_modal.tab = crate::state::ProxyModalTab::Quick;
                                state.proxy_modal.quick_cursor = idx;
                                handle_proxy_modal_key(KeyCode::Enter, KeyModifiers::NONE, state, tx);
                            }
                            crate::state::ProxyHit::ManualRow(idx) => {
                                state.proxy_modal.editing = false;
                                state.proxy_modal.edit_buf.clear();
                                state.proxy_modal.tab = crate::state::ProxyModalTab::Manual;
                                state.proxy_modal.manual_cursor = idx;
                                handle_proxy_modal_key(KeyCode::Enter, KeyModifiers::NONE, state, tx);
                            }
                            crate::state::ProxyHit::Preset(idx) => {
                                state.proxy_modal.editing = false;
                                state.proxy_modal.edit_buf.clear();
                                if let Some(preset) = crate::config::PROXY_PRESETS.get(idx) {
                                    state.proxy_modal.preset_idx =
                                        (idx + 1) % crate::config::PROXY_PRESETS.len();
                                    apply_proxy_preset(state, preset, tx);
                                }
                            }
                        }
                        return true;
                    }
                    if let Some(modal) = crate::state::active_modal_rect_for(
                        frame_area,
                        ActiveOverlay::Proxy,
                        state.config.modal_proportion,
                        state.is_lite_mode(),
                    ) {
                        if !in_rect(modal) {
                            state.proxy_modal.editing = false;
                            state.proxy_modal.edit_buf.clear();
                            state.overlay = ActiveOverlay::None;
                            state.kitty_flush_needed = true;
                            return true;
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        if state.overlay == ActiveOverlay::PlaylistPicker {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    state.playlist_picker.cursor =
                        state.playlist_picker.cursor.saturating_sub(1);
                    return true;
                }
                MouseEventKind::ScrollDown => {
                    let len = state.playlist_picker.playlists.len();
                    if len > 0 {
                        state.playlist_picker.cursor =
                            (state.playlist_picker.cursor + 1).min(len - 1);
                    }
                    return true;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(&(_, pl_idx)) = state
                        .playlist_picker
                        .row_hitboxes
                        .iter()
                        .find(|(r, _)| in_rect(*r))
                    {
                        state.playlist_picker.creating_new = false;
                        state.playlist_picker.cursor = pl_idx;
                        toggle_playlist_picker_item(pl_idx, state, tx, client);
                        return true;
                    }
                    if let Some(new_r) = state.playlist_picker.new_btn_hitbox {
                        if in_rect(new_r) {
                            state.playlist_picker.creating_new = true;
                            return true;
                        }
                    }
                    if let Some(modal) = crate::state::active_modal_rect_for(
                        frame_area,
                        ActiveOverlay::PlaylistPicker,
                        state.config.modal_proportion,
                        state.is_lite_mode(),
                    ) {
                        if !in_rect(modal) {
                            state.overlay = state
                                .playlist_picker
                                .return_overlay
                                .take()
                                .unwrap_or(ActiveOverlay::None);
                            state.kitty_flush_needed = true;
                            return true;
                        }
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    state.overlay = state
                        .playlist_picker
                        .return_overlay
                        .take()
                        .unwrap_or(ActiveOverlay::None);
                    state.kitty_flush_needed = true;
                    return true;
                }
                _ => {}
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Update {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    state.update_modal_scroll = state.update_modal_scroll.saturating_sub(2);
                    return true;
                }
                MouseEventKind::ScrollDown => {
                    state.update_modal_scroll = state.update_modal_scroll.saturating_add(2);
                    return true;
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    state.close_update_modal();
                    return true;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if state.update_modal_tab_hitboxes[0].is_some_and(in_rect) {
                        if state.update_modal_tab != 0 {
                            state.update_modal_tab = 0;
                            state.update_modal_scroll = 0;
                            state.kitty_flush_needed = true;
                        }
                        return true;
                    }
                    if state.update_modal_tab_hitboxes[1].is_some_and(in_rect) {
                        if state.update_modal_tab != 1 {
                            state.update_modal_tab = 1;
                            state.update_modal_scroll = 0;
                            state.kitty_flush_needed = true;
                        }
                        return true;
                    }
                    // Interactive 1–3 preview gallery pager clicks: [◀, 1, 2, 3, ▶]
                    if state.update_modal_tab % 2 == 0 {
                        let count = crate::ui::update_modal::UPDATE_MODAL_PREVIEW_COUNT;
                        for (hb_idx, hb) in state.update_modal_preview_hitboxes.iter().enumerate() {
                            if hb.is_some_and(in_rect) {
                                let next_idx = if hb_idx == 0 {
                                    (state.update_modal_preview_idx + count - 1) % count
                                } else if hb_idx <= count {
                                    hb_idx - 1
                                } else {
                                    (state.update_modal_preview_idx + 1) % count
                                };
                                if next_idx != state.update_modal_preview_idx {
                                    state.update_modal_preview_idx = next_idx;
                                    state.kitty_flush_needed = true;
                                }
                                return true;
                            }
                        }
                    }
                    if state.update_modal_close_hitbox.is_some_and(in_rect) {
                        state.close_update_modal();
                        return true;
                    }
                    if let Some(modal) = crate::state::active_modal_rect_for(
                        frame_area,
                        ActiveOverlay::Update,
                        state.config.modal_proportion,
                        state.is_lite_mode(),
                    ) {
                        if !in_rect(modal) {
                            state.close_update_modal();
                            return true;
                        }
                    }
                }
                _ => {}
            }
            return false;
        }
        if state.overlay == ActiveOverlay::Help {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .help_hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| in_rect(*r))
                    .copied()
                {
                    apply_help_hit(hit, state, pool).await;
                    return true;
                }
                if let Some(modal) =
                    crate::state::active_modal_rect(frame_area, ActiveOverlay::Help)
                {
                    if !in_rect(modal) {
                        state.overlay = ActiveOverlay::None;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::ScrollUp) {
                state.help_scroll = state.help_scroll.saturating_sub(3);
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                state.help_scroll = (state.help_scroll + 3).min(state.help_max_scroll);
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                state.overlay = ActiveOverlay::None;
                return true;
            }
            return false;
        }
        if state.overlay == ActiveOverlay::None && state.screen == Screen::Detail {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some((_, hit)) = state
                    .live_playback
                    .now_playing_hitboxes
                    .iter()
                    .find(|(r, _)| in_rect(*r))
                    .copied()
                {
                    apply_now_playing_hit(hit, state, pool, tx, client).await;
                    return true;
                }
            }

            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((_, hit)) = state
                        .detail_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| in_rect(*r) && !matches!(h, DetailHit::FocusPane(_)))
                        .cloned()
                    {
                        match hit {
                            DetailHit::Play => {
                                if let Some(v) = state.detail_video.clone() {
                                    start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                                }
                            }
                            DetailHit::PlayLiveFromStart => {
                                if let Some(v) = state.detail_video.clone() {
                                    relaunch_with_live_opts(&v, true, false, state, pool, tx, client)
                                        .await;
                                }
                            }
                            DetailHit::PlayAudioRadio => {
                                if let Some(v) = state.detail_video.clone() {
                                    relaunch_with_live_opts(&v, false, true, state, pool, tx, client)
                                        .await;
                                }
                            }
                            DetailHit::CycleLiveMode => {
                                cycle_live_mode(state);
                            }
                            DetailHit::VoteLike => {
                                toggle_video_vote(VideoVote::Liked, state, pool, tx, client).await;
                            }
                            DetailHit::VoteDislike => {
                                toggle_video_vote(VideoVote::Disliked, state, pool, tx, client).await;
                            }
                            DetailHit::PinQueue => {
                                if let Some(v) = state.detail_video.clone() {
                                    pin_video_to_continue_watching(&v, state, pool).await;
                                }
                            }
                            DetailHit::WatchLater => {
                                if let Some(v) = state.detail_video.clone() {
                                    toggle_watch_later(&v, state, pool, client).await;
                                }
                            }
                            DetailHit::Download => {
                                if let Some(v) = state.detail_video.clone() {
                                    spawn_offline_download(&v, state, pool, tx);
                                }
                            }
                            DetailHit::OpenChannel(v) => {
                                open_channel_for_video(&v, state, tx, client);
                            }
                            DetailHit::ToggleSubscribe(v) => {
                                toggle_channel_subscription(
                                    v.channel_id.clone(),
                                    v.display_uploader().to_string(),
                                    state,
                                    pool,
                                    tx,
                                    client,
                                )
                                .await;
                            }
                            DetailHit::SelectUpNext(v) => {
                                open_detail_for_video(v, state, pool, tx, client);
                            }
                            DetailHit::SelectChapter(ci) => {
                                state.detail_focus_pane = 1;
                                state.detail_chapter_cursor = ci;
                                if let Some(v) = state.detail_video.clone() {
                                    if let Some(ch) = v.effective_chapters().get(ci) {
                                        start_nonblocking_playback(
                                            &v,
                                            Some(ch.start_time),
                                            state,
                                            pool,
                                            tx,
                                            client,
                                        )
                                        .await;
                                    }
                                }
                            }
                            DetailHit::SortComments(sort) => {
                                state.detail_focus_pane = 2;
                                state.detail_comment_sort = sort;
                                state.detail_comment_cursor = 0;
                            }
                            DetailHit::LiveChatMode(mode) => {
                                state.detail_focus_pane = 2;
                                if let Some(v) = state.detail_video.clone() {
                                    start_live_chat_for_video(&v.id, mode, state, tx, client);
                                    state.show_toast(format!("Live Chat -> {}", mode.label()));
                                }
                            }
                            DetailHit::LiveChatJumpLive => {
                                state.detail_focus_pane = 2;
                                state.live_chat.jump_to_live();
                            }
                            DetailHit::LiveChatRetry => {
                                state.detail_focus_pane = 2;
                                if let Some(v) = state.detail_video.clone() {
                                    start_live_chat_for_video(
                                        &v.id,
                                        state.live_chat.mode,
                                        state,
                                        tx,
                                        client,
                                    );
                                    state.show_toast("Reconnecting to YouTube Live Chat…");
                                }
                            }
                            DetailHit::JumpHighlight(hl_ts) => {
                                if let Some(v) = state.detail_video.clone() {
                                    let mm = (hl_ts as u64) / 60;
                                    let ss = (hl_ts as u64) % 60;
                                    if state.has_live_ipc()
                                        && state
                                            .active_playback_video_id
                                            .as_deref()
                                            .is_some_and(|id| id.trim_start_matches("RD") == v.clean_id())
                                    {
                                        state.send_player_cmd(PlayerCommand::SeekAbsolute(hl_ts));
                                    } else {
                                        start_nonblocking_playback(&v, Some(hl_ts), state, pool, tx, client).await;
                                    }
                                    state.show_toast(format!("★ Jumped to Community Highlight ({mm}:{ss:02})"));
                                }
                            }
                            DetailHit::EditTranslateLang => {
                                state.detail_focus_pane = 2;
                                state.detail_comment_composing = false;
                                state.detail_translate_editing = true;
                                state.detail_translate_input.clear();
                            }
                            DetailHit::TranslateNode(idx) => {
                                state.detail_focus_pane = 2;
                                state.detail_comment_cursor = idx;
                                toggle_translate_comment_node(idx, state, tx, client);
                            }
                            DetailHit::FocusPane(_) => {}
                        }
                        return true;
                    }
                    if in_rect(state.detail_comment_composer_rect) {
                        state.detail_focus_pane = 2;
                        state.detail_reply_target = None;
                        state.detail_comment_input.clear();
                        state.detail_comment_composing = true;
                        state.detail_translate_editing = false;
                        state.detail_last_node_click = None;
                        return true;
                    }
                    if in_rect(state.detail_comments_panel_rect) {
                        state.detail_focus_pane = 2;
                        state.detail_comment_composing = false;
                        state.detail_translate_editing = false;
                        if let Some(nh) = state
                            .detail_comment_node_hitboxes
                            .iter()
                            .find(|h| mouse.row >= h.y0 && mouse.row <= h.y1)
                            .cloned()
                        {
                            state.detail_comment_cursor = nh.flat_idx;
                            if nh.reply_rect.map(&in_rect).unwrap_or(false) {
                                state.detail_last_node_click = None;
                                begin_reply_to_selected_node(state);
                                return true;
                            }
                            if nh.translate_rect.map(&in_rect).unwrap_or(false) {
                                state.detail_last_node_click = None;
                                toggle_translate_comment_node(nh.flat_idx, state, tx, client);
                                return true;
                            }
                            if nh.fold_rect.map(&in_rect).unwrap_or(false) {
                                state.detail_last_node_click = None;
                                toggle_comment_tree_node(state, tx, client);
                                return true;
                            }
                            let is_dbl = matches!(
                                state.detail_last_node_click,
                                Some((ref prev_id, ts))
                                    if prev_id == &nh.node_id && ts.elapsed() <= Duration::from_millis(450)
                            );
                            if is_dbl {
                                state.detail_last_node_click = None;
                                if let Some(flat_row) = state.build_comment_tree().get(nh.flat_idx)
                                {
                                    if flat_row.depth == 0 && flat_row.has_children {
                                        if let Some(c) =
                                            state.detail_comments.get_mut(flat_row.root_idx)
                                        {
                                            c.replies_expanded = true;
                                        }
                                    }
                                }
                                begin_reply_to_selected_node(state);
                            } else {
                                state.detail_last_node_click =
                                    Some((nh.node_id.clone(), Instant::now()));
                                if let Some(flat_row) = state.build_comment_tree().get(nh.flat_idx)
                                {
                                    if flat_row.depth == 0 && flat_row.has_children {
                                        toggle_comment_tree_node(state, tx, client);
                                    }
                                }
                            }
                        }
                        return true;
                    }
                    if let Some((_, DetailHit::FocusPane(pane))) = state
                        .detail_hitboxes
                        .iter()
                        .find(|(r, h)| in_rect(*r) && matches!(h, DetailHit::FocusPane(_)))
                        .cloned()
                    {
                        state.detail_focus_pane = pane;
                        return true;
                    }
                }
                MouseEventKind::ScrollDown if in_rect(state.detail_comments_panel_rect) => {
                    if state.live_chat.active
                        && state
                            .detail_video
                            .as_ref()
                            .is_some_and(|v| state.live_chat.is_for_video(&v.id))
                    {
                        state.live_chat.scroll_down(3);
                        return true;
                    }
                    let n = state.build_comment_tree().len();
                    if n > 0 {
                        state.detail_comment_cursor = (state.detail_comment_cursor + 1).min(n - 1);
                    }
                    return true;
                }
                MouseEventKind::ScrollUp if in_rect(state.detail_comments_panel_rect) => {
                    if state.live_chat.active
                        && state
                            .detail_video
                            .as_ref()
                            .is_some_and(|v| state.live_chat.is_for_video(&v.id))
                    {
                        state.live_chat.scroll_up(3);
                        return true;
                    }
                    state.detail_comment_cursor = state.detail_comment_cursor.saturating_sub(1);
                    return true;
                }
                _ => {}
            }
        }

        if state.overlay == ActiveOverlay::None && state.screen == Screen::Channel {
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some(sub_r) = state.channel_subscribe_hitbox {
                    if in_rect(sub_r) {
                        toggle_channel_subscription(
                            state.channel_id.clone(),
                            state.channel_title.clone(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                        return true;
                    }
                }
                if in_rect(state.channel_list_rect) {
                    let rel = (mouse.row - state.channel_list_rect.y) as usize;
                    let idx = state.channel_list_scroll + rel;
                    if idx < state.channel_videos.len() {
                        state.channel_cursor = idx;
                        return true;
                    }
                }
            }
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right))
                && in_rect(state.channel_list_rect)
            {
                let rel = (mouse.row - state.channel_list_rect.y) as usize;
                let idx = state.channel_list_scroll + rel;
                if let Some(v) = state.channel_videos.get(idx).cloned() {
                    state.channel_cursor = idx;
                    state.open_video_context_menu(v, mouse.column, mouse.row);
                    return true;
                }
            }
        }

        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
            if state.overlay != ActiveOverlay::None {
                state.overlay = ActiveOverlay::None;
                return true;
            }
            if state.screen == Screen::Channel {
                state.screen = state.channel_return_screen;
                return true;
            }
            if state.screen != Screen::Home {
                state.screen = Screen::Home;
                return true;
            }
        }
        return false;
    }

    let home_area = state.screen_area.unwrap_or(frame_area);
    let [top_area, _, grid_area, footer_area] =
        home_layout_for_mode(home_area, state.is_lite_mode());
    let active_cat = state.categories[state.active_category].0;
    let cw_deck = active_cat == Category::ContinueWatching && !state.continue_watching_grid_mode;

    match mouse.kind {
        MouseEventKind::Moved => {
            if active_cat == Category::Music {
                if state.music.section == YtmSection::Karaoke {
                    let next_hover = state
                        .music
                        .karaoke
                        .hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| {
                            r.width > 0
                                && r.height > 0
                                && mouse.column >= r.x
                                && mouse.column < r.x + r.width
                                && mouse.row >= r.y
                                && mouse.row < r.y + r.height
                        })
                        .map(|(_, h)| *h);
                    if state.music.karaoke.hovered_hit != next_hover {
                        state.music.karaoke.hovered_hit = next_hover;
                        return true;
                    }
                } else {
                    let next_m_hover = state
                        .music
                        .hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| {
                            matches!(h, MusicHit::SelectItem(_))
                                && r.width > 0
                                && r.height > 0
                                && mouse.column >= r.x
                                && mouse.column < r.x + r.width
                                && mouse.row >= r.y
                                && mouse.row < r.y + r.height
                        })
                        .and_then(|(_, h)| match h {
                            MusicHit::SelectItem(i) => Some(*i),
                            _ => None,
                        });
                    if state.music.hovered_index != next_m_hover {
                        state.music.hovered_index = next_m_hover;
                        return true;
                    }
                }
            } else {
                let next_hover = state
                    .home_card_hitboxes
                    .iter()
                    .rev()
                    .find(|(r, _)| {
                        r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    })
                    .map(|(_, idx)| *idx);
                if state.home_hovered_index != next_hover {
                    state.home_hovered_index = next_hover;
                    return true;
                }
            }
            return false;
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some((_, hit)) = state
                .live_playback
                .now_playing_hitboxes
                .iter()
                .find(|(r, _)| {
                    r.width > 0
                        && r.height > 0
                        && mouse.column >= r.x
                        && mouse.column < r.x + r.width
                        && mouse.row >= r.y
                        && mouse.row < r.y + r.height
                })
                .copied()
            {
                apply_now_playing_hit(hit, state, pool, tx, client).await;
                return true;
            }
            if let Some(ch_video) = state
                .home_channel_hitboxes
                .iter()
                .rev()
                .find(|(r, _)| {
                    r.width > 0
                        && r.height > 0
                        && mouse.column >= r.x
                        && mouse.column < r.x + r.width
                        && mouse.row >= r.y
                        && mouse.row < r.y + r.height
                })
                .map(|(_, v)| v.clone())
            {
                open_channel_for_video(&ch_video, state, tx, client);
                return true;
            }
            let in_rect = |r: ratatui::layout::Rect| -> bool {
                r.width > 0
                    && r.height > 0
                    && mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
            };
            if mouse.row == top_area.y {
                if state.top_account_hitbox.is_some_and(in_rect) {
                    open_login_modal(state);
                    return true;
                }
                if state.top_whats_new_hitbox.is_some_and(in_rect) {
                    if let Some(info) = state.available_update.clone() {
                        state.open_update_modal(info);
                    } else {
                        state.open_post_update_welcome(
                            services::updater::current_display_version_label(),
                            services::updater::default_current_release_notes(),
                        );
                    }
                    return true;
                }
            }
            if mouse.row == top_area.y + 1 || (top_area.height == 1 && mouse.row == top_area.y) {
                if let Some(idx) = top_bar_shelf_at(&state.categories, mouse.column) {
                    state.active_category = idx;
                    if state.categories[idx].0 == Category::Music {
                        ensure_music_tab_loaded(state, tx, client);
                    }
                    return true;
                }
            }
            if active_cat == Category::Music {
                return handle_music_mouse_event(mouse, state, pool, tx, client).await;
            }
            if mouse.row >= grid_area.y && mouse.row < grid_area.y + grid_area.height {
                if active_cat == Category::Shorts {
                    if let Some(src) = shorts_source_at(
                        grid_area,
                        state.shorts_suggested.len(),
                        state.shorts_subscribed.len(),
                        mouse.column,
                        mouse.row,
                    ) {
                        set_shorts_source(src, state, pool, tx, client);
                        return true;
                    }
                }
                if active_cat == Category::Subscriptions && !state.subs_live_strip_hitboxes.is_empty() {
                    if let Some((_, vid_id)) = state.subs_live_strip_hitboxes.iter().find(|(r, _)| {
                        r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    }) {
                        let target_id = vid_id.clone();
                        let live_subs = state.live_subscriptions();
                        if let Some((idx, vid)) = live_subs.into_iter().enumerate().find(|(_, v)| v.id == target_id) {
                            state.subs_live_focus = true;
                            state.subs_live_cursor = idx;
                            open_detail_for_video(vid, state, pool, tx, client);
                            return true;
                        }
                    }
                }
                if active_cat == Category::WatchLater {
                    if let Some(r) = state.playlist_delete_hitbox {
                        if r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                        {
                            delete_active_user_playlist(state, tx, client);
                            return true;
                        }
                    }
                    if !state.playlist_chip_hitboxes.is_empty() {
                        if let Some(&(_, pl_idx)) =
                            state.playlist_chip_hitboxes.iter().find(|(r, _)| {
                                r.width > 0
                                    && r.height > 0
                                    && mouse.column >= r.x
                                    && mouse.column < r.x + r.width
                                    && mouse.row >= r.y
                                    && mouse.row < r.y + r.height
                            })
                        {
                            select_watch_later_playlist(pl_idx, state, tx, client);
                            return true;
                        }
                    }
                }
                if active_cat == Category::History && !state.history_filter_hitboxes.is_empty() {
                    if let Some(&(_, flt)) = state.history_filter_hitboxes.iter().find(|(r, _)| {
                        r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    }) {
                        state.set_history_filter(flt);
                        return true;
                    }
                }
                if active_cat == Category::Recommended && !state.home_chip_hitboxes.is_empty() {
                    if let Some(&(_, chip_idx)) = state.home_chip_hitboxes.iter().find(|(r, _)| {
                        r.width > 0
                            && r.height > 0
                            && mouse.column >= r.x
                            && mouse.column < r.x + r.width
                            && mouse.row >= r.y
                            && mouse.row < r.y + r.height
                    }) {
                        select_home_topic_chip(chip_idx, state, pool, tx, client);
                        return true;
                    }
                }
                let card_grid = effective_grid_area_with_chips(
                    grid_area,
                    active_cat,
                    !state.home_topic_chips.is_empty(),
                );
                let total = state.current_filtered_videos().len();
                let scroll = state.grid_scroll_rows[state.active_category];
                let hit = if cw_deck {
                    continue_watching_row_at(grid_area, mouse.column, mouse.row, scroll, total)
                } else {
                    state
                        .home_card_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| {
                            r.width > 0
                                && r.height > 0
                                && mouse.column >= r.x
                                && mouse.column < r.x + r.width
                                && mouse.row >= r.y
                                && mouse.row < r.y + r.height
                        })
                        .map(|(_, idx)| *idx)
                        .or_else(|| {
                            grid_card_index_at_for_size(
                                card_grid,
                                mouse.column,
                                mouse.row,
                                scroll,
                                total,
                                state.config.grid_card_size,
                            )
                        })
                };
                if let Some(idx) = hit {
                    if state.category_cursors[state.active_category] == idx {
                        if let Some(v) = state.current_home_video() {
                            if cw_deck {
                                start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                            } else {
                                open_detail_for_video(v, state, pool, tx, client);
                            }
                        }
                    } else {
                        state.category_cursors[state.active_category] = idx;
                    }
                    return true;
                }
            }
            if let Some(act) = footer_action_at(footer_area, mouse.column, mouse.row) {
                match act {
                    HomeFooterAction::Search => open_search_overlay(state, pool).await,
                    HomeFooterAction::Calendar => {
                        state.sync_calendar_tz(pool).await;
                        state.overlay = ActiveOverlay::Calendar;
                    }
                    HomeFooterAction::Analytics => open_analytics(state, pool).await,
                    HomeFooterAction::Remote => state.overlay = ActiveOverlay::Remote,
                    HomeFooterAction::Cast => execute_hub_action(HubActionId::CastScan, state, pool, tx, client).await,
                    HomeFooterAction::Filter => state.overlay = ActiveOverlay::Filter,
                    HomeFooterAction::Settings => state.overlay = ActiveOverlay::Settings,
                    HomeFooterAction::Help => state.overlay = ActiveOverlay::Help,
                    HomeFooterAction::Quit => open_confirm_quit(state),
                }
                return true;
            }
        }
        MouseEventKind::Down(MouseButton::Right) => {
            if active_cat == Category::Music {
                let in_rect = |r: ratatui::layout::Rect| -> bool {
                    r.width > 0
                        && r.height > 0
                        && mouse.column >= r.x
                        && mouse.column < r.x + r.width
                        && mouse.row >= r.y
                        && mouse.row < r.y + r.height
                };
                if state.music.section == YtmSection::Karaoke {
                    if let Some((_, crate::state::KaraokeHit::SelectItem(idx))) = state
                        .music
                        .karaoke
                        .hitboxes
                        .iter()
                        .rev()
                        .find(|(r, h)| matches!(h, crate::state::KaraokeHit::SelectItem(_)) && in_rect(*r))
                        .copied()
                    {
                        if let Some(entry) = state.music.karaoke.items.get(idx).cloned() {
                            state.music.karaoke.cursor = idx;
                            state.open_music_context_menu(
                                crate::state::MusicContextTarget::KaraokeTrack(idx, entry),
                                mouse.column,
                                mouse.row,
                            );
                            return true;
                        }
                    }
                } else if let Some((_, hit)) = state
                    .music
                    .hitboxes
                    .iter()
                    .rev()
                    .find(|(r, h)| {
                        matches!(
                            h,
                            MusicHit::SelectItem(_)
                                | MusicHit::SelectQueueTrack(_)
                                | MusicHit::OpenSidebarPlaylist(_)
                        ) && in_rect(*r)
                    })
                    .copied()
                {
                    match hit {
                        MusicHit::SelectItem(idx) => {
                            let items = state.music.selectable_items();
                            if let Some(it) = items.get(idx).cloned() {
                                state.music.cursor = idx;
                                state.open_music_context_menu(
                                    crate::state::MusicContextTarget::ShelfItem(idx, it),
                                    mouse.column,
                                    mouse.row,
                                );
                                return true;
                            }
                        }
                        MusicHit::SelectQueueTrack(idx) => {
                            if let Some(tr) = state.music.queue.get(idx).cloned() {
                                state.music.queue_cursor = idx;
                                state.open_music_context_menu(
                                    crate::state::MusicContextTarget::UpNextTrack(idx, tr),
                                    mouse.column,
                                    mouse.row,
                                );
                                return true;
                            }
                        }
                        MusicHit::OpenSidebarPlaylist(idx) => {
                            let lib_item = state.music.library_page.as_ref().and_then(|p| {
                                p.shelves
                                    .iter()
                                    .flat_map(|s| s.items.iter())
                                    .nth(idx)
                                    .cloned()
                            });
                            if let Some(it) = lib_item {
                                state.open_music_context_menu(
                                    crate::state::MusicContextTarget::SidebarPlaylist(idx, it),
                                    mouse.column,
                                    mouse.row,
                                );
                                return true;
                            }
                        }
                        _ => {}
                    }
                } else if in_rect(state.music.sidebar_rect) {
                    state.open_music_context_menu(
                        crate::state::MusicContextTarget::SidebarEmpty,
                        mouse.column,
                        mouse.row,
                    );
                    return true;
                }
            } else {
                let videos = state.current_filtered_videos();
                let scroll = state.grid_scroll_rows[state.active_category];
                let hit_idx = if cw_deck {
                    continue_watching_row_at(grid_area, mouse.column, mouse.row, scroll, videos.len())
                } else {
                    state
                        .home_card_hitboxes
                        .iter()
                        .rev()
                        .find(|(r, _)| {
                            r.width > 0
                                && r.height > 0
                                && mouse.column >= r.x
                                && mouse.column < r.x + r.width
                                && mouse.row >= r.y
                                && mouse.row < r.y + r.height
                        })
                        .map(|(_, idx)| *idx)
                        .or_else(|| {
                            let card_grid = effective_grid_area_with_chips(
                                grid_area,
                                active_cat,
                                !state.home_topic_chips.is_empty(),
                            );
                            grid_card_index_at_for_size(
                                card_grid,
                                mouse.column,
                                mouse.row,
                                scroll,
                                videos.len(),
                                state.config.grid_card_size,
                            )
                        })
                };
                if let Some(idx) = hit_idx {
                    if let Some(v) = videos.get(idx).cloned() {
                        state.category_cursors[state.active_category] = idx;
                        state.open_video_context_menu(v, mouse.column, mouse.row);
                        return true;
                    }
                }
            }
        }
        MouseEventKind::ScrollDown => {
            if active_cat == Category::Music {
                return handle_music_mouse_event(mouse, state, pool, tx, client).await;
            }
            let len = state.current_filtered_videos().len();
            if cw_deck {
                if len > 0 {
                    let cur = &mut state.category_cursors[state.active_category];
                    *cur = (*cur + 1).min(len - 1);
                    return true;
                }
            } else {
                let card_grid = effective_grid_area_with_chips(
                    grid_area,
                    active_cat,
                    !state.home_topic_chips.is_empty(),
                );
                let cols = compute_grid_metrics_for_size(card_grid, state.config.grid_card_size).cols;
                scroll_down_grid_and_prefetch(state, pool, tx, client, cols, 1, len);
                return true;
            }
        }
        MouseEventKind::ScrollUp => {
            if active_cat == Category::Music {
                return handle_music_mouse_event(mouse, state, pool, tx, client).await;
            }
            if cw_deck {
                let cur = &mut state.category_cursors[state.active_category];
                *cur = cur.saturating_sub(1);
            } else {
                let card_grid = effective_grid_area_with_chips(
                    grid_area,
                    active_cat,
                    !state.home_topic_chips.is_empty(),
                );
                let cols = compute_grid_metrics_for_size(card_grid, state.config.grid_card_size).cols;
                let cur = &mut state.category_cursors[state.active_category];
                *cur = cur.saturating_sub(cols);
            }
            return true;
        }
        _ => {}
    }
    false
}

pub(crate) fn open_confirm_quit(state: &mut AppState) {
    state.quit_confirm_yes = false;
    state.overlay = ActiveOverlay::ConfirmQuit;
}

/// Returns true only when application should quit.
async fn handle_key_event(
    code: KeyCode,
    modifiers: KeyModifiers,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) -> bool {
    // 0. Active Right-Click Context Menu captures keyboard first
    if let Some(menu) = state.context_menu.clone() {
        let count = menu.hitboxes.len().max(1);
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                state.context_menu = None;
                state.kitty_flush_needed = true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(ref mut m) = state.context_menu {
                    m.cursor = if m.cursor == 0 { count - 1 } else { m.cursor - 1 };
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(ref mut m) = state.context_menu {
                    m.cursor = (m.cursor + 1) % count;
                }
            }
            KeyCode::Enter => {
                if let Some((_, act)) = menu.hitboxes.get(menu.cursor).copied() {
                    let vid = menu.video.clone();
                    state.context_menu = None;
                    state.kitty_flush_needed = true;
                    execute_context_menu_action(act, vid, state, pool, tx, client).await;
                }
            }
            _ => {}
        }
        return false;
    }

    // 0c. Active Create / Rename Playlist prompt captures keyboard first
    if let Some(prompt) = state.playlist_prompt.clone() {
        match code {
            KeyCode::Esc => {
                state.playlist_prompt = None;
                state.kitty_flush_needed = true;
            }
            KeyCode::Tab => {
                if let Some(ref mut p) = state.playlist_prompt {
                    if matches!(p.kind, crate::state::PlaylistPromptKind::Create) {
                        p.privacy_idx = (p.privacy_idx + 1) % 3;
                    }
                }
            }
            KeyCode::Backspace => {
                if let Some(ref mut p) = state.playlist_prompt {
                    p.input.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(ref mut p) = state.playlist_prompt {
                    if p.input.chars().count() < 80 {
                        p.input.push(c);
                    }
                }
            }
            KeyCode::Enter => {
                let name = prompt.input.trim().to_string();
                state.playlist_prompt = None;
                state.kitty_flush_needed = true;
                if !name.is_empty() {
                    if let Some(sess) = state.auth_vault.active_account().cloned() {
                        match prompt.kind {
                            crate::state::PlaylistPromptKind::Create => {
                                let priv_str = match prompt.privacy_idx {
                                    1 => "UNLISTED",
                                    2 => "PUBLIC",
                                    _ => "PRIVATE",
                                };
                                match api::ytmusic::create_ytm_playlist(client, &sess, &name, priv_str).await {
                                    Ok(_) => {
                                        state.show_toast(format!("Created playlist '{name}'"));
                                        ensure_music_section_loaded(YtmSection::Library, true, state, tx, client);
                                    }
                                    Err(e) => {
                                        state.show_toast(format!("Could not create playlist: {e}"));
                                    }
                                }
                            }
                            crate::state::PlaylistPromptKind::Rename { playlist_id } => {
                                match api::ytmusic::rename_ytm_playlist(client, &sess, &playlist_id, &name).await {
                                    Ok(_) => {
                                        state.show_toast(format!("Renamed playlist to '{name}'"));
                                        ensure_music_section_loaded(YtmSection::Library, true, state, tx, client);
                                    }
                                    Err(e) => {
                                        state.show_toast(format!("Could not rename playlist: {e}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        return false;
    }

    // 0b. Active Music/Karaoke Right-Click Context Menu captures keyboard first
    if let Some(menu) = state.music_context_menu.clone() {
        let count = menu.hitboxes.len().max(1);
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                state.music_context_menu = None;
                state.kitty_flush_needed = true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(ref mut m) = state.music_context_menu {
                    m.cursor = if m.cursor == 0 { count - 1 } else { m.cursor - 1 };
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(ref mut m) = state.music_context_menu {
                    m.cursor = (m.cursor + 1) % count;
                }
            }
            KeyCode::Enter => {
                if let Some((_, act)) = menu.hitboxes.get(menu.cursor).copied() {
                    let target = menu.target.clone();
                    state.music_context_menu = None;
                    state.kitty_flush_needed = true;
                    execute_music_context_action(act, target, state, pool, tx, client).await;
                }
            }
            _ => {}
        }
        return false;
    }

    // 0d. Active Terminal Video Right-Click Context Menu keyboard navigation
    if let Some(menu) = state.terminal_video.context_menu.clone() {
        let len = menu.hitboxes.len();
        match code {
            KeyCode::Esc => {
                state.terminal_video.context_menu = None;
                state.kitty_flush_needed = true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(ref mut m) = state.terminal_video.context_menu {
                    m.cursor = m.cursor.saturating_sub(1);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(ref mut m) = state.terminal_video.context_menu {
                    if len > 0 {
                        m.cursor = (m.cursor + 1).min(len - 1);
                    }
                }
            }
            KeyCode::Enter => {
                if let Some((_, act)) = menu.hitboxes.get(menu.cursor).copied() {
                    state.terminal_video.context_menu = None;
                    if act == crate::state::TerminalVideoMenuAction::SwitchEngine {
                        switch_terminal_video_engine(state, pool, tx, client).await;
                    } else {
                        execute_terminal_video_menu_action(act, state);
                    }
                }
            }
            _ => {}
        }
        return false;
    }

    // 1. Handle active modal overlay first
    if state.overlay != ActiveOverlay::None {
        handle_overlay_key(code, modifiers, state, pool, tx, client).await;
        return false;
    }

    // 1b. Focused Terminal Video Box captures playback keyboard controls so users never
    //     accidentally navigate or launch another video while controlling the active stream!
    if state.terminal_video.active && state.terminal_video.focused {
        match code {
            KeyCode::Esc => {
                state.terminal_video.focused = false;
                state.show_toast("Focus -> Phaenna (Space still pauses video · Click video to refocus)");
            }
            KeyCode::Char(' ') | KeyCode::Char('k') => {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::TogglePause);
                }
            }
            KeyCode::Left => {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::SeekRelative(-5.0));
                }
            }
            KeyCode::Right => {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::SeekRelative(5.0));
                }
            }
            KeyCode::Char('j') => {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::SeekRelative(-10.0));
                }
            }
            KeyCode::Char('l') => {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::SeekRelative(10.0));
                }
            }
            KeyCode::Up => {
                if state.has_live_ipc() {
                    let next_vol = (state.live_playback.volume + 5).clamp(0, 150);
                    state.live_playback.volume = next_vol;
                    state.send_player_cmd(PlayerCommand::SetVolume(next_vol));
                }
            }
            KeyCode::Down => {
                if state.has_live_ipc() {
                    let next_vol = (state.live_playback.volume - 5).clamp(0, 150);
                    state.live_playback.volume = next_vol;
                    state.send_player_cmd(PlayerCommand::SetVolume(next_vol));
                }
            }
            KeyCode::Char('m') => {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::ToggleMute);
                }
            }
            KeyCode::Char('c') => {
                if state.has_live_ipc() {
                    let next = !state.live_playback.sub_visible;
                    state.live_playback.sub_visible = next;
                    state.send_player_cmd(PlayerCommand::SetSubVisible(next));
                }
            }
            KeyCode::Char('-') => {
                state.terminal_video.step_size(-10);
                state.kitty_flush_needed = true;
            }
            KeyCode::Char('=') | KeyCode::Char('+') => {
                state.terminal_video.step_size(10);
                state.kitty_flush_needed = true;
            }
            KeyCode::Char('q') => {
                execute_terminal_video_menu_action(
                    crate::state::TerminalVideoMenuAction::Close,
                    state,
                );
            }
            KeyCode::Char('s') | KeyCode::Char(',') => {
                state.overlay = ActiveOverlay::Settings;
            }
            KeyCode::Char('/') => {
                state.terminal_video.focused = false;
                state.overlay = ActiveOverlay::Search;
                state.search_focus = SearchFocus::Query;
            }
            _ => {}
        }
        return false;
    }

    // 2. Detail / Channel screens
    match state.screen {
        Screen::Detail => {
            if state.detail_comment_composing {
                match code {
                    KeyCode::Esc => {
                        state.detail_comment_composing = false;
                        state.detail_reply_target = None;
                        state.detail_comment_input.clear();
                    }
                    KeyCode::Backspace => {
                        state.detail_comment_input.pop();
                    }
                    KeyCode::Enter => {
                        let body = state.detail_comment_input.trim().to_string();
                        if !body.is_empty() {
                            if let Some(vid_id) = state.detail_video.as_ref().map(|v| v.id.clone()) {
                                let author = state
                                    .auth_vault
                                    .active_account()
                                    .map(|a| a.display_name.clone())
                                    .unwrap_or_else(|| "You (Local)".to_string());
                                let now = now_unix();
                                if let Some(rt) = state.detail_reply_target.take() {
                                    let _ = save_user_video_comment(
                                        pool,
                                        &vid_id,
                                        &author,
                                        &body,
                                        now,
                                        Some(&rt.parent_id),
                                    )
                                    .await;
                                    let reply_id = format!("local_rep_{now}");
                                    let local_reply = VideoComment {
                                        id: reply_id.clone(),
                                        author,
                                        published_text: "Just now".to_string(),
                                        text: body.clone(),
                                        like_count_text: "0".to_string(),
                                        reply_count: 0,
                                        is_pinned: false,
                                        is_self: true,
                                        parent_id: Some(rt.parent_id.clone()),
                                        ..Default::default()
                                    };
                                    state.insert_comment_reply(&rt.root_id, &rt.parent_id, local_reply);
                                    let flat = state.build_comment_tree();
                                    if let Some(pos) = flat.iter().position(|n| n.comment.id == reply_id) {
                                        state.detail_comment_cursor = pos;
                                    }

                                    if let Some(sess) = state.auth_vault.active_account().cloned() {
                                        let c_post = client.clone();
                                        let tx_post = tx.clone();
                                        let rparams = rt.reply_params.clone();
                                        let v_id_p = vid_id.clone();
                                        state.show_toast(format!("Posting reply to {}...", rt.author));
                                        tokio::spawn(async move {
                                            let msg = match post_comment_reply(
                                                &c_post,
                                                &sess,
                                                &v_id_p,
                                                rparams.as_deref(),
                                                &body,
                                            )
                                            .await
                                            {
                                                Ok(()) => "Reply posted to YouTube!".to_string(),
                                                Err(e) => format!("Reply saved locally (YouTube sync failed: {e})"),
                                            };
                                            let _ = tx_post.send(AppMessage::ShowToast(msg)).await;
                                        });
                                    } else {
                                        state.show_toast("Reply saved locally (Sign in [L] to sync to YouTube)");
                                    }
                                } else if state.live_chat.active
                                    && state.live_chat.is_for_video(&vid_id)
                                {
                                    submit_live_chat_message(
                                        &vid_id,
                                        body,
                                        false,
                                        state,
                                        tx,
                                        client,
                                    );
                                } else {
                                    let _ = save_user_video_comment(
                                        pool,
                                        &vid_id,
                                        &author,
                                        &body,
                                        now,
                                        None,
                                    )
                                    .await;
                                    let local_cmt = VideoComment {
                                        id: format!("local_{now}"),
                                        author,
                                        published_text: "Just now".to_string(),
                                        text: body.clone(),
                                        like_count_text: "0".to_string(),
                                        reply_count: 0,
                                        is_pinned: false,
                                        is_self: true,
                                        ..Default::default()
                                    };
                                    state.detail_comments.insert(0, local_cmt);
                                    state.detail_comment_cursor = 0;

                                    if let Some(sess) = state.auth_vault.active_account().cloned() {
                                        let c_post = client.clone();
                                        let tx_post = tx.clone();
                                        let params = state.detail_create_comment_params.clone();
                                        let v_id_p = vid_id.clone();
                                        state.show_toast("Posting comment to YouTube...");
                                        tokio::spawn(async move {
                                            let msg = match post_video_comment(
                                                &c_post,
                                                &sess,
                                                &v_id_p,
                                                params.as_deref(),
                                                &body,
                                            )
                                            .await
                                            {
                                                Ok(()) => "Comment posted to YouTube!".to_string(),
                                                Err(e) => {
                                                    format!("Saved locally (YouTube sync failed: {e})")
                                                }
                                            };
                                            let _ = tx_post.send(AppMessage::ShowToast(msg)).await;
                                        });
                                    } else {
                                        state.show_toast(
                                            "Comment saved locally (Sign in [L] to post to YouTube)",
                                        );
                                    }
                                }
                            }
                        }
                        state.detail_comment_input.clear();
                        state.detail_comment_composing = false;
                        state.detail_reply_target = None;
                    }
                    KeyCode::Char(c) => {
                        state.detail_comment_input.push(c);
                    }
                    _ => {}
                }
                return false;
            }

            if state.detail_translate_editing {
                match code {
                    KeyCode::Esc => {
                        state.detail_translate_editing = false;
                        state.detail_translate_input.clear();
                    }
                    KeyCode::Left => {
                        state.detail_translate_lang =
                            prev_preset_lang(&state.detail_translate_lang);
                        state.detail_comment_translations.clear();
                        state.show_toast(format!(
                            "Translate target -> {}",
                            crate::api::translate::lang_badge(&state.detail_translate_lang)
                        ));
                    }
                    KeyCode::Right => {
                        state.detail_translate_lang =
                            next_preset_lang(&state.detail_translate_lang);
                        state.detail_comment_translations.clear();
                        state.show_toast(format!(
                            "Translate target -> {}",
                            crate::api::translate::lang_badge(&state.detail_translate_lang)
                        ));
                    }
                    KeyCode::Backspace => {
                        state.detail_translate_input.pop();
                    }
                    KeyCode::Enter => {
                        let typed = state.detail_translate_input.trim().to_string();
                        if !typed.is_empty() {
                            state.detail_translate_lang = normalize_target_lang(&typed);
                            state.detail_comment_translations.clear();
                            state.show_toast(format!(
                                "Translate target -> {}",
                                crate::api::translate::lang_badge(&state.detail_translate_lang)
                            ));
                            toggle_translate_comment_node(
                                state.detail_comment_cursor,
                                state,
                                tx,
                                client,
                            );
                        }
                        state.detail_translate_editing = false;
                        state.detail_translate_input.clear();
                    }
                    KeyCode::Char(c) if state.detail_translate_input.len() < 24 => {
                        state.detail_translate_input.push(c);
                    }
                    _ => {}
                }
                return false;
            }

            match code {
                KeyCode::Esc | KeyCode::Backspace => {
                    if let Some(prev) = state.detail_history.pop() {
                        open_detail_for_video(prev, state, pool, tx, client);
                    } else if state.return_to_search {
                        state.return_to_search = false;
                        state.detail_video = None;
                        state.detail_subtitles.clear();
                        state.detail_selected_sub_idx = 0;
                        state.screen = Screen::Home;
                        state.overlay = ActiveOverlay::Search;
                        state.kitty_flush_needed = true;
                    } else {
                        state.detail_video = None;
                        state.detail_subtitles.clear();
                        state.detail_selected_sub_idx = 0;
                        state.screen = Screen::Home;
                        maybe_stop_unused_live_chat(state);
                    }
                }
                KeyCode::Tab => {
                    state.detail_focus_pane = (state.detail_focus_pane + 1) % 3;
                    state.detail_view_mode = if state.detail_focus_pane == 1 {
                        DetailViewMode::Chapters
                    } else {
                        DetailViewMode::Overview
                    };
                }
                KeyCode::BackTab => {
                    state.detail_focus_pane = (state.detail_focus_pane + 2) % 3;
                    state.detail_view_mode = if state.detail_focus_pane == 1 {
                        DetailViewMode::Chapters
                    } else {
                        DetailViewMode::Overview
                    };
                }
                KeyCode::Char('m') => {
                    state.detail_focus_pane = 2;
                    state.detail_reply_target = None;
                    state.detail_comment_input.clear();
                    state.detail_comment_composing = true;
                    state.detail_translate_editing = false;
                }
                KeyCode::Char('t') => {
                    state.detail_focus_pane = 2;
                    toggle_translate_comment_node(state.detail_comment_cursor, state, tx, client);
                }
                KeyCode::Char('T') => {
                    state.detail_focus_pane = 2;
                    translate_focused_thread(state, tx, client);
                }
                KeyCode::Char('g') => {
                    state.detail_focus_pane = 2;
                    state.detail_comment_composing = false;
                    state.detail_translate_editing = true;
                    state.detail_translate_input.clear();
                }
                KeyCode::Char('u') => {
                    toggle_video_vote(VideoVote::Liked, state, pool, tx, client).await;
                }
                KeyCode::Char('v') => {
                    toggle_video_vote(VideoVote::Disliked, state, pool, tx, client).await;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    match state.detail_focus_pane {
                        1 => {
                            let n = state
                                .detail_video
                                .as_ref()
                                .map(|v| v.effective_chapters().len())
                                .unwrap_or(0);
                            if n > 0 {
                                state.detail_chapter_cursor =
                                    (state.detail_chapter_cursor + 1).min(n - 1);
                            }
                        }
                        2 => {
                            if state.live_chat.active
                                && state
                                    .detail_video
                                    .as_ref()
                                    .is_some_and(|v| state.live_chat.is_for_video(&v.id))
                            {
                                state.live_chat.scroll_down(2);
                            } else {
                                let n = state.build_comment_tree().len();
                                if n > 0 {
                                    state.detail_comment_cursor =
                                        (state.detail_comment_cursor + 1).min(n - 1);
                                }
                            }
                        }
                        _ => {
                            state.detail_scroll = state.detail_scroll.saturating_add(2);
                        }
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    match state.detail_focus_pane {
                        1 => {
                            state.detail_chapter_cursor =
                                state.detail_chapter_cursor.saturating_sub(1);
                        }
                        2 => {
                            if state.live_chat.active
                                && state
                                    .detail_video
                                    .as_ref()
                                    .is_some_and(|v| state.live_chat.is_for_video(&v.id))
                            {
                                state.live_chat.scroll_up(2);
                            } else {
                                state.detail_comment_cursor =
                                    state.detail_comment_cursor.saturating_sub(1);
                            }
                        }
                        _ => {
                            state.detail_scroll = state.detail_scroll.saturating_sub(2);
                        }
                    }
                }
                KeyCode::Char('G') if state.live_chat.active => {
                    state.live_chat.jump_to_live();
                }
                KeyCode::Char('r')
                    if state.detail_focus_pane == 2
                        && state
                            .detail_video
                            .as_ref()
                            .is_some_and(|v| v.is_live_stream())
                        && !state.live_chat.fallback_to_comments =>
                {
                    if let Some(v) = state.detail_video.clone() {
                        start_live_chat_for_video(&v.id, state.live_chat.mode, state, tx, client);
                        state.show_toast("Reconnecting to YouTube Live Chat…");
                    }
                }
                KeyCode::Char('P') => {
                    if let Some(v) = state.detail_video.clone() {
                        open_playlist_picker_for_video(v, state, tx, client);
                    }
                }
                KeyCode::Char('H') => {
                    if let Some(hl_ts) = crate::api::sponsorblock::find_highlight_timestamp(
                        &state.detail_sponsor_segments,
                    ) {
                        if let Some(v) = state.detail_video.clone() {
                            let mm = (hl_ts as u64) / 60;
                            let ss = (hl_ts as u64) % 60;
                            if state.has_live_ipc()
                                && state
                                    .active_playback_video_id
                                    .as_deref()
                                    .is_some_and(|id| id.trim_start_matches("RD") == v.clean_id())
                            {
                                state.send_player_cmd(PlayerCommand::SeekAbsolute(hl_ts));
                            } else {
                                start_nonblocking_playback(&v, Some(hl_ts), state, pool, tx, client)
                                    .await;
                            }
                            state.show_toast(format!(
                                "★ Jumped to Community Highlight ({mm}:{ss:02})"
                            ));
                        }
                    } else {
                        state.show_toast("No community highlight available for this video");
                    }
                }
                KeyCode::Char('r') if state.detail_focus_pane == 2 => {
                    begin_reply_to_selected_node(state);
                }
                KeyCode::Char('l') | KeyCode::Right if state.detail_focus_pane == 2 => {
                    toggle_comment_tree_node(state, tx, client);
                }
                KeyCode::Char('h') | KeyCode::Left if state.detail_focus_pane == 2 => {
                    fold_or_jump_parent(state);
                }
                KeyCode::Char('n') if state.detail_focus_pane == 2 => {
                    load_more_selected_comment_replies(state, tx, client);
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if code == KeyCode::Char(' ') && state.terminal_video.active {
                        if state.has_live_ipc() {
                            state.send_player_cmd(PlayerCommand::TogglePause);
                        }
                    } else if state.detail_focus_pane == 2 && code == KeyCode::Enter {
                        let flat = state.build_comment_tree();
                        if let Some(node) = flat.get(state.detail_comment_cursor) {
                            if node.has_children {
                                toggle_comment_tree_node(state, tx, client);
                            } else {
                                begin_reply_to_selected_node(state);
                            }
                        }
                    } else if let Some(v) = state.detail_video.clone() {
                        let start_ch = if state.detail_focus_pane == 1 {
                            v.effective_chapters()
                                .get(state.detail_chapter_cursor)
                                .map(|c| c.start_time)
                        } else {
                            None
                        };
                        start_nonblocking_playback(&v, start_ch, state, pool, tx, client).await;
                    }
                }
                KeyCode::Char('c') => {
                    if let Some(v) = state.detail_video.clone() {
                        open_channel_for_video(&v, state, tx, client);
                    }
                }
                KeyCode::Char('f') | KeyCode::Char('F') | KeyCode::Char('ب') => {
                    if state.has_active_video_player() {
                        toggle_live_fullscreen_action(state, tx);
                        let flag = if state.live_playback.fullscreen { "ON" } else { "OFF" };
                        state.show_toast(format!("Fullscreen: {flag}"));
                    } else {
                        state.config.auto_fullscreen = !state.config.auto_fullscreen;
                        if state.config.auto_fullscreen && state.config.auto_pip {
                            state.config.auto_pip = false;
                        }
                        let _ = state.config.save();
                        let flag = if state.config.auto_fullscreen { "ON" } else { "OFF" };
                        state.show_toast(format!("Auto-Fullscreen on Launch: {flag}"));
                    }
                }
                KeyCode::Char('p') => state.overlay = ActiveOverlay::PlayOptions,
                KeyCode::Char('b') => {
                    if let Some(vid) = state.detail_video.clone() {
                        start_terminal_box_playback(&vid, None, state, pool, tx, client).await;
                    }
                }
                KeyCode::Char('a') | KeyCode::Char('+') => {
                    if let Some(v) = state.detail_video.clone() {
                        pin_video_to_continue_watching(&v, state, pool).await;
                    }
                }
                KeyCode::Char('w') => {
                    if let Some(v) = state.detail_video.clone() {
                        toggle_watch_later(&v, state, pool, client).await;
                    }
                }
                KeyCode::Char('D') => {
                    if let Some(v) = state.detail_video.clone() {
                        spawn_offline_download(&v, state, pool, tx);
                    }
                }
                KeyCode::Char('E') => {
                    if state.send_player_cmd(PlayerCommand::JumpToLiveEdge) {
                        state.show_toast("Jumping to Live Edge...");
                    }
                }
                KeyCode::Char('S') => {
                    if let Some(v) = state.detail_video.clone() {
                        if v.is_live_stream() {
                            relaunch_with_live_opts(&v, true, false, state, pool, tx, client).await;
                        }
                    }
                }
                KeyCode::Char('R') => {
                    if let Some(v) = state.detail_video.clone() {
                        relaunch_with_live_opts(&v, false, true, state, pool, tx, client).await;
                    }
                }
                KeyCode::Char('L') => {
                    if state
                        .detail_video
                        .as_ref()
                        .map(|v| v.is_live_stream())
                        .unwrap_or(false)
                    {
                        cycle_live_mode(state);
                    }
                }
                KeyCode::Char('M') => state.overlay = ActiveOverlay::Remote,
                KeyCode::Char('C') => execute_hub_action(HubActionId::CastScan, state, pool, tx, client).await,
                KeyCode::Char('s') | KeyCode::Char(',') => state.overlay = ActiveOverlay::Settings,
                KeyCode::Char('?') => state.overlay = ActiveOverlay::Help,
                KeyCode::Char('q') => open_confirm_quit(state),
                _ => {}
            }
            return false;
        }
        Screen::Channel => {
            match code {
                KeyCode::Esc | KeyCode::Backspace => {
                    if state.return_to_search {
                        state.return_to_search = false;
                        state.screen = Screen::Home;
                        state.overlay = ActiveOverlay::Search;
                        state.kitty_flush_needed = true;
                    } else {
                        state.screen = state.channel_return_screen;
                    }
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if !state.channel_videos.is_empty() {
                        state.channel_cursor =
                            (state.channel_cursor + 1).min(state.channel_videos.len() - 1);
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    state.channel_cursor = state.channel_cursor.saturating_sub(1);
                }
                KeyCode::Enter => {
                    if let Some(v) = state.channel_videos.get(state.channel_cursor).cloned() {
                        open_detail_for_video(v, state, pool, tx, client);
                    }
                }
                KeyCode::Char('p') | KeyCode::Char(' ') => {
                    if code == KeyCode::Char(' ') && state.terminal_video.active {
                        if state.has_live_ipc() {
                            state.send_player_cmd(PlayerCommand::TogglePause);
                        }
                    } else if let Some(v) = state.channel_videos.get(state.channel_cursor).cloned() {
                        start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                    }
                }
                KeyCode::Char('a') | KeyCode::Char('+') => {
                    if let Some(v) = state.channel_videos.get(state.channel_cursor).cloned() {
                        pin_video_to_continue_watching(&v, state, pool).await;
                    }
                }
                KeyCode::Char('f') | KeyCode::Char('F') | KeyCode::Char('ب') => {
                    if state.has_active_video_player() {
                        toggle_live_fullscreen_action(state, tx);
                        let flag = if state.live_playback.fullscreen { "ON" } else { "OFF" };
                        state.show_toast(format!("Fullscreen: {flag}"));
                    }
                }
                KeyCode::Char('q') => open_confirm_quit(state),
                _ => {}
            }
            return false;
        }
        Screen::Home => {}
    }

    // 3. Home Global Keybindings
    let list_len = state.current_filtered_videos().len();
    let active_cat = state.categories[state.active_category].0;
    if active_cat == Category::Music {
        return handle_music_key_event(code, modifiers, state, pool, tx, client).await;
    }
    let cw_deck = active_cat == Category::ContinueWatching && !state.continue_watching_grid_mode;
    let grid_size = state.config.grid_card_size;
    let (cols, visible_rows) = crossterm::terminal::size()
        .map(|(w, h)| {
            let [_, _, grid_area, _] = home_layout_for_mode(
                ratatui::layout::Rect::new(0, 0, w, h),
                state.is_lite_mode(),
            );
            let card_grid = effective_grid_area_with_chips(
                grid_area,
                active_cat,
                !state.home_topic_chips.is_empty(),
            );
            let m = compute_grid_metrics_for_size(card_grid, grid_size);
            (m.cols, m.visible_rows)
        })
        .unwrap_or((3, 2));

    match code {
        KeyCode::Char('q') => open_confirm_quit(state),
        KeyCode::Char('?') => state.overlay = ActiveOverlay::Help,
        KeyCode::Char('/') => {
            open_search_overlay(state, pool).await;
        }
        KeyCode::Char('s') | KeyCode::Char(',') => {
            state.settings_query.clear();
            state.settings_cursor = 0;
            state.overlay = ActiveOverlay::Settings;
        }
        KeyCode::Char('L') => {
            open_login_modal(state);
        }
        KeyCode::Char('f') | KeyCode::Char('F') | KeyCode::Char('ب') => {
            if state.has_active_video_player() {
                toggle_live_fullscreen_action(state, tx);
                let flag = if state.live_playback.fullscreen { "ON" } else { "OFF" };
                state.show_toast(format!("Fullscreen: {flag}"));
            } else if code == KeyCode::Char('f') {
                state.overlay = ActiveOverlay::Filter;
            }
        }
        KeyCode::Char('p') => state.overlay = ActiveOverlay::PlayOptions,
        KeyCode::Char('A') => open_analytics(state, pool).await,
        KeyCode::Char('a') | KeyCode::Char('+') => {
            if let Some(v) = state.current_home_video() {
                pin_video_to_continue_watching(&v, state, pool).await;
            }
        }
        KeyCode::Char('c') => {
            state.sync_calendar_tz(pool).await;
            state.overlay = ActiveOverlay::Calendar;
        }
        KeyCode::Char('m') => state.overlay = ActiveOverlay::Remote,
        KeyCode::Char('C') => execute_hub_action(HubActionId::CastScan, state, pool, tx, client).await,
        KeyCode::Char('U') => {
            if let Some(info) = state.available_update.clone() {
                state.open_update_modal(info);
            } else {
                state.overlay = ActiveOverlay::Update;
            }
        }
        KeyCode::Char('T') => {
            state.config.theme_index = (state.config.theme_index + 1) % ui::theme::THEMES.len();
            let _ = state.config.save();
            state.show_toast(format!("Theme: {}", state.base_theme().name));
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            trigger_swr_feed_refreshes(state, pool, tx, client, true);
            state.show_toast("Refreshing all YouTube shelves...");
        }
        KeyCode::Char('x')
            if matches!(active_cat, Category::Recommended | Category::Shorts) =>
        {
            apply_video_feedback_shortcut(false, state, pool, client).await;
            if state.current_filtered_videos().len() <= 6 {
                maybe_trigger_infinite_scroll(state, pool, tx, client, false);
            }
        }
        KeyCode::Char('X')
            if matches!(active_cat, Category::Recommended | Category::Shorts) =>
        {
            apply_video_feedback_shortcut(true, state, pool, client).await;
            if state.current_filtered_videos().len() <= 6 {
                maybe_trigger_infinite_scroll(state, pool, tx, client, false);
            }
        }
        KeyCode::Char('u')
            if !modifiers.contains(KeyModifiers::CONTROL)
                && matches!(active_cat, Category::Recommended | Category::Shorts) =>
        {
            undo_last_feed_hide(state, pool).await;
        }
        KeyCode::Char('n') | KeyCode::Char(']') => {
            maybe_trigger_infinite_scroll(state, pool, tx, client, true);
        }
        KeyCode::Char('<')
            if active_cat == Category::WatchLater && state.user_playlists.len() > 1 =>
        {
            let len = state.user_playlists.len();
            let prev = (state.active_playlist_idx + len - 1) % len;
            select_watch_later_playlist(prev, state, tx, client);
        }
        KeyCode::Char('>')
            if active_cat == Category::WatchLater && state.user_playlists.len() > 1 =>
        {
            let len = state.user_playlists.len();
            let next = (state.active_playlist_idx + 1) % len;
            select_watch_later_playlist(next, state, tx, client);
        }
        KeyCode::Char('<') if active_cat == Category::History => {
            let prev = state.history_filter.prev();
            state.set_history_filter(prev);
            state.show_toast(format!("History: {}", prev.label()));
        }
        KeyCode::Char('>') if active_cat == Category::History => {
            let next = state.history_filter.next();
            state.set_history_filter(next);
            state.show_toast(format!("History: {}", next.label()));
        }
        KeyCode::Char('<')
            if active_cat == Category::Recommended && state.home_topic_chips.len() > 1 =>
        {
            let len = state.home_topic_chips.len();
            let prev = (state.active_home_chip + len - 1) % len;
            select_home_topic_chip(prev, state, pool, tx, client);
        }
        KeyCode::Char('>')
            if active_cat == Category::Recommended && state.home_topic_chips.len() > 1 =>
        {
            let len = state.home_topic_chips.len();
            let next = (state.active_home_chip + 1) % len;
            select_home_topic_chip(next, state, pool, tx, client);
        }
        KeyCode::Char('S') => {
            if let Some(shorts_idx) = state.categories.iter().position(|(c, _)| *c == Category::Shorts)
            {
                if state.active_category != shorts_idx {
                    state.active_category = shorts_idx;
                } else {
                    let next = state.shorts_source.toggle();
                    set_shorts_source(next, state, pool, tx, client);
                }
            }
        }
        KeyCode::Char('w') => {
            if let Some(v) = state.current_home_video() {
                toggle_watch_later(&v, state, pool, client).await;
            }
        }
        KeyCode::Char('W') => {
            cycle_network_mode(state);
        }
        KeyCode::Char('D') => {
            if let Some(v) = state.current_home_video() {
                spawn_offline_download(&v, state, pool, tx);
            }
        }
        KeyCode::Char('v') if active_cat == Category::ContinueWatching => {
            state.continue_watching_grid_mode = !state.continue_watching_grid_mode;
            state.show_toast(if state.continue_watching_grid_mode {
                "Continue Watching: Grid View"
            } else {
                "Continue Watching: Queue Deck View"
            });
        }
        KeyCode::Char('X') if active_cat == Category::WatchLater => {
            delete_active_user_playlist(state, tx, client);
        }
        KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace
            if active_cat == Category::WatchLater =>
        {
            if let Some(v) = state.current_home_video() {
                remove_video_from_active_playlist(&v, state, tx, client);
            }
        }
        KeyCode::Char('x') | KeyCode::Char('d') | KeyCode::Delete
            if active_cat == Category::ContinueWatching =>
        {
            if let Some(v) = state.current_home_video() {
                remove_video_from_continue_watching(&v, state, pool).await;
            }
        }
        KeyCode::Backspace if cw_deck => {
            if let Some(v) = state.current_home_video() {
                remove_video_from_continue_watching(&v, state, pool).await;
            }
        }
        KeyCode::Char('X') if active_cat == Category::ContinueWatching => {
            if let Ok(cleared) = clear_finished_continue_watching(pool).await {
                refresh_continue_watching_state(state, pool).await;
                state.show_toast(format!("Cleared {cleared} finished videos from Continue Watching"));
            }
        }
        KeyCode::Char('P') => {
            if let Some(v) = state.current_home_video() {
                open_playlist_picker_for_video(v, state, tx, client);
            }
        }
        KeyCode::Char('E')
            if active_cat == Category::ContinueWatching || active_cat == Category::WatchLater =>
        {
            let vids: Vec<String> = state
                .current_filtered_videos()
                .iter()
                .take(50)
                .map(|v| v.clean_id().to_string())
                .collect();
            let src_label = if active_cat == Category::WatchLater {
                "Watch Later"
            } else {
                "Continue Watching"
            };
            if vids.is_empty() {
                state.show_toast(format!("{src_label} is empty"));
            } else if let Some(sess) = state.auth_vault.active_account().cloned() {
                let c = client.clone();
                let tx_p = tx.clone();
                let n = vids.len();
                let pl_title = format!("Phaenna {src_label} ({n})");
                state.show_toast(format!("Saving {n} videos to private playlist \"{pl_title}\"..."));
                tokio::spawn(async move {
                    let (ok, msg) = match crate::api::innertube::create_youtube_playlist(
                        &c, &sess, &pl_title, "PRIVATE", &vids,
                    )
                    .await
                    {
                        Ok(_) => (
                            true,
                            format!(
                                "Saved {n} videos to \"{pl_title}\" — open Watch Later [6] to browse!"
                            ),
                        ),
                        Err(e) => (false, format!("Could not save playlist: {e}")),
                    };
                    let _ = tx_p
                        .send(AppMessage::PlaylistActionDone {
                            ok,
                            message: msg,
                            reload_for_video: None,
                        })
                        .await;
                });
            } else {
                state.show_toast("Sign in with YouTube cookies ([L]) to save as a playlist");
            }
        }
        KeyCode::Up
            if (active_cat == Category::ContinueWatching || active_cat == Category::WatchLater)
                && modifiers.contains(KeyModifiers::SHIFT) =>
        {
            if let Some(v) = state.current_home_video() {
                if active_cat == Category::ContinueWatching {
                    if move_continue_watching_item(pool, &v.id, -1).await.unwrap_or(false) {
                        refresh_continue_watching_state(state, pool).await;
                        let c = &mut state.category_cursors[state.active_category];
                        *c = c.saturating_sub(1);
                    }
                } else if move_watch_later_item(&v.id, -1, state) {
                    state.show_toast("Moved video earlier in list");
                }
            }
        }
        KeyCode::Down
            if (active_cat == Category::ContinueWatching || active_cat == Category::WatchLater)
                && modifiers.contains(KeyModifiers::SHIFT) =>
        {
            if let Some(v) = state.current_home_video() {
                if active_cat == Category::ContinueWatching {
                    if move_continue_watching_item(pool, &v.id, 1).await.unwrap_or(false) {
                        refresh_continue_watching_state(state, pool).await;
                        let len = state.current_filtered_videos().len();
                        if len > 0 {
                            let c = &mut state.category_cursors[state.active_category];
                            *c = (*c + 1).min(len - 1);
                        }
                    }
                } else if move_watch_later_item(&v.id, 1, state) {
                    state.show_toast("Moved video later in list");
                }
            }
        }
        KeyCode::Char('K')
            if active_cat == Category::ContinueWatching || active_cat == Category::WatchLater =>
        {
            if let Some(v) = state.current_home_video() {
                if active_cat == Category::ContinueWatching {
                    if move_continue_watching_item(pool, &v.id, -1).await.unwrap_or(false) {
                        refresh_continue_watching_state(state, pool).await;
                        let c = &mut state.category_cursors[state.active_category];
                        *c = c.saturating_sub(1);
                    }
                } else if move_watch_later_item(&v.id, -1, state) {
                    state.show_toast("Moved video earlier in list");
                }
            }
        }
        KeyCode::Char('J')
            if active_cat == Category::ContinueWatching || active_cat == Category::WatchLater =>
        {
            if let Some(v) = state.current_home_video() {
                if active_cat == Category::ContinueWatching {
                    if move_continue_watching_item(pool, &v.id, 1).await.unwrap_or(false) {
                        refresh_continue_watching_state(state, pool).await;
                        let len = state.current_filtered_videos().len();
                        if len > 0 {
                            let c = &mut state.category_cursors[state.active_category];
                            *c = (*c + 1).min(len - 1);
                        }
                    }
                } else if move_watch_later_item(&v.id, 1, state) {
                    state.show_toast("Moved video later in list");
                }
            }
        }
        KeyCode::Char('i') => {
            if active_cat == Category::Subscriptions && state.subs_live_focus {
                let live_subs = state.live_subscriptions();
                if let Some(v) = live_subs.get(state.subs_live_cursor).cloned() {
                    open_detail_for_video(v, state, pool, tx, client);
                }
            } else if let Some(v) = state.current_home_video() {
                open_detail_for_video(v, state, pool, tx, client);
            }
        }
        KeyCode::Enter => {
            if active_cat == Category::Subscriptions && state.subs_live_focus {
                let live_subs = state.live_subscriptions();
                if let Some(v) = live_subs.get(state.subs_live_cursor).cloned() {
                    start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                }
            } else if let Some(v) = state.current_home_video() {
                if active_cat == Category::ContinueWatching {
                    start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                } else {
                    open_detail_for_video(v, state, pool, tx, client);
                }
            }
        }
        KeyCode::Char(' ') => {
            // Safety guard: whenever the Terminal Video Box is actively playing, Space ALWAYS
            // pauses/resumes the current video instead of accidentally replacing it with another card!
            // Use Enter or double-click when intentionally switching videos.
            if state.terminal_video.active {
                if state.has_live_ipc() {
                    state.send_player_cmd(PlayerCommand::TogglePause);
                }
            } else if let Some(v) = state.current_home_video() {
                start_nonblocking_playback(&v, None, state, pool, tx, client).await;
            }
        }
        KeyCode::Char('1') => state.active_category = 0,
        KeyCode::Char('2') => state.active_category = 1.min(state.categories.len() - 1),
        KeyCode::Char('3') => state.active_category = 2.min(state.categories.len() - 1),
        KeyCode::Char('4') => state.active_category = 3.min(state.categories.len() - 1),
        KeyCode::Char('5') => state.active_category = 4.min(state.categories.len() - 1),
        KeyCode::Char('6') => state.active_category = 5.min(state.categories.len() - 1),
        KeyCode::Char('7') => {
            state.active_category = 6.min(state.categories.len() - 1);
            if state.categories[state.active_category].0 == Category::Music {
                ensure_music_tab_loaded(state, tx, client);
            }
        }
        KeyCode::Tab => {
            state.active_category = (state.active_category + 1) % state.categories.len();
            if state.categories[state.active_category].0 == Category::Music {
                ensure_music_tab_loaded(state, tx, client);
            }
        }
        KeyCode::BackTab => {
            state.active_category =
                (state.active_category + state.categories.len() - 1) % state.categories.len();
            if state.categories[state.active_category].0 == Category::Music {
                ensure_music_tab_loaded(state, tx, client);
            }
        }
        KeyCode::Char('l') | KeyCode::Right => {
            if active_cat == Category::Subscriptions && state.subs_live_focus {
                let live_len = state.live_subscriptions().len();
                if live_len > 0 {
                    state.subs_live_cursor = (state.subs_live_cursor + 1).min(live_len - 1);
                }
            } else if list_len > 0 && !cw_deck {
                let c = &mut state.category_cursors[state.active_category];
                *c = (*c + 1).min(list_len - 1);
            }
        }
        KeyCode::Char('h') | KeyCode::Left => {
            if active_cat == Category::Subscriptions && state.subs_live_focus {
                state.subs_live_cursor = state.subs_live_cursor.saturating_sub(1);
            } else if !cw_deck {
                let c = &mut state.category_cursors[state.active_category];
                *c = c.saturating_sub(1);
            }
        }
        KeyCode::Char('j') | KeyCode::Down => {
            if active_cat == Category::Subscriptions && state.subs_live_focus {
                state.subs_live_focus = false;
            } else if cw_deck {
                if list_len > 0 {
                    let c = &mut state.category_cursors[state.active_category];
                    *c = (*c + 1).min(list_len - 1);
                }
            } else {
                scroll_down_grid_and_prefetch(state, pool, tx, client, cols, 1, list_len);
            }
        }
        KeyCode::Char('k') | KeyCode::Up => {
            if cw_deck {
                let c = &mut state.category_cursors[state.active_category];
                *c = c.saturating_sub(1);
            } else if active_cat == Category::Subscriptions
                && !state.subs_live_focus
                && state.category_cursors[state.active_category] < cols
                && !state.live_subscriptions().is_empty()
            {
                state.subs_live_focus = true;
            } else if !(active_cat == Category::Subscriptions && state.subs_live_focus) {
                let c = &mut state.category_cursors[state.active_category];
                *c = c.saturating_sub(cols);
            }
        }
        KeyCode::PageDown => {
            if cw_deck {
                if list_len > 0 {
                    let c = &mut state.category_cursors[state.active_category];
                    *c = (*c + 5).min(list_len - 1);
                }
            } else {
                scroll_down_grid_and_prefetch(state, pool, tx, client, cols, visible_rows, list_len);
            }
        }
        KeyCode::Char('d') if modifiers.contains(KeyModifiers::CONTROL) => {
            if cw_deck {
                if list_len > 0 {
                    let c = &mut state.category_cursors[state.active_category];
                    *c = (*c + 5).min(list_len - 1);
                }
            } else {
                scroll_down_grid_and_prefetch(state, pool, tx, client, cols, visible_rows, list_len);
            }
        }
        KeyCode::PageUp => {
            let step = if cw_deck { 5 } else { cols * visible_rows.max(1) };
            let c = &mut state.category_cursors[state.active_category];
            *c = c.saturating_sub(step);
        }
        KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
            let step = if cw_deck { 5 } else { cols * visible_rows.max(1) };
            let c = &mut state.category_cursors[state.active_category];
            *c = c.saturating_sub(step);
        }
        KeyCode::Home | KeyCode::Char('g') => {
            state.category_cursors[state.active_category] = 0;
        }
        KeyCode::End | KeyCode::Char('G') => {
            if list_len > 0 {
                state.category_cursors[state.active_category] = list_len - 1;
            }
            if !cw_deck {
                maybe_trigger_infinite_scroll(state, pool, tx, client, false);
            }
        }
        _ => {}
    }

    false
}

async fn handle_overlay_key(
    code: KeyCode,
    modifiers: KeyModifiers,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match state.overlay {
        ActiveOverlay::None => {}
        ActiveOverlay::Help => match code {
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') => {
                apply_help_hit(HelpHit::Close, state, pool).await;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.help_scroll = state.help_scroll.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                state.help_scroll = (state.help_scroll + 1).min(state.help_max_scroll);
            }
            KeyCode::PageUp => {
                state.help_scroll = state.help_scroll.saturating_sub(10);
            }
            KeyCode::PageDown => {
                state.help_scroll = (state.help_scroll + 10).min(state.help_max_scroll);
            }
            KeyCode::Home | KeyCode::Char('g') => {
                state.help_scroll = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                state.help_scroll = state.help_max_scroll;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => {
                state.help_category = state.help_category.next();
                state.help_scroll = 0;
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::BackTab => {
                state.help_category = state.help_category.prev();
                state.help_scroll = 0;
            }
            KeyCode::Char(d @ '1'..='7') => {
                let idx = (d as usize) - ('1' as usize);
                if let Some(&cat) = crate::state::HelpCategory::ALL.get(idx) {
                    state.help_category = cat;
                    state.help_scroll = 0;
                }
            }
            KeyCode::Char('s') | KeyCode::Char(',') => {
                apply_help_hit(HelpHit::OpenSettings, state, pool).await;
            }
            KeyCode::Char('/') => apply_help_hit(HelpHit::OpenSearch, state, pool).await,
            KeyCode::Char('p') => apply_help_hit(HelpHit::OpenStudio, state, pool).await,
            KeyCode::Char('A') => apply_help_hit(HelpHit::OpenAnalytics, state, pool).await,
            KeyCode::Char('c') => apply_help_hit(HelpHit::OpenCalendar, state, pool).await,
            KeyCode::Char('L') => apply_help_hit(HelpHit::OpenLogin, state, pool).await,
            KeyCode::Char('T') => apply_help_hit(HelpHit::CycleTheme, state, pool).await,
            KeyCode::Char('U') => {
            if let Some(info) = state.available_update.clone() {
                state.open_update_modal(info);
            } else {
                state.overlay = ActiveOverlay::Update;
            }
        }
            _ => {}
        },
        ActiveOverlay::Login => {
            handle_login_overlay_key(code, modifiers, state, pool, tx, client).await;
        }
        ActiveOverlay::Filter => match code {
            KeyCode::Esc | KeyCode::Char('f') | KeyCode::Enter => {
                state.overlay = ActiveOverlay::None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.filter_modal_section = (state.filter_modal_section + 2) % 3;
                state.filter_modal_option = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                state.filter_modal_section = (state.filter_modal_section + 1) % 3;
                state.filter_modal_option = 0;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Left | KeyCode::Char('h') => {
                let dir: isize = if matches!(code, KeyCode::Right | KeyCode::Char('l')) { 1 } else { -1 };
                if state.filter_modal_section == 0 {
                    let next = (state.filter_modal_option as isize + dir).rem_euclid(3) as usize;
                    state.filter_modal_option = next;
                    state.content_filter = match next {
                        1 => ContentFilter::Longform,
                        2 => ContentFilter::Shorts,
                        _ => ContentFilter::All,
                    };
                } else if state.filter_modal_section == 1 {
                    let next = (state.filter_modal_option as isize + dir).rem_euclid(5) as usize;
                    state.filter_modal_option = next;
                    state.sort_order = match next {
                        1 => SortOrder::Newest,
                        2 => SortOrder::DurationLongest,
                        3 => SortOrder::DurationShortest,
                        4 => SortOrder::ChannelAZ,
                        _ => SortOrder::Default,
                    };
                } else {
                    let next = (state.filter_modal_option as isize + dir).rem_euclid(2) as usize;
                    state.filter_modal_option = next;
                    let src = if next == 1 {
                        ShortsSource::Subscribed
                    } else {
                        ShortsSource::Suggested
                    };
                    set_shorts_source(src, state, pool, tx, client);
                }
            }
            _ => {}
        },
        ActiveOverlay::PlayOptions => {
            if (state.studio.page == StudioPage::CaptionsSkip || state.is_lite_mode())
                && state.studio.sub_lang_dropdown_open
            {
                let opts = crate::api::subtitles::filter_subtitle_languages(
                    &state.studio.sub_lang_query,
                    &state.live_playback.available_yt_subtitles,
                );
                match code {
                    KeyCode::Esc => {
                        state.studio.sub_lang_dropdown_open = false;
                        state.studio.sub_lang_query.clear();
                    }
                    KeyCode::Up => {
                        state.studio.sub_lang_cursor =
                            state.studio.sub_lang_cursor.saturating_sub(1);
                    }
                    KeyCode::Down => {
                        if !opts.is_empty() {
                            state.studio.sub_lang_cursor =
                                (state.studio.sub_lang_cursor + 1).min(opts.len() - 1);
                        }
                    }
                    KeyCode::Enter => {
                        if let Some(opt) = opts.get(state.studio.sub_lang_cursor) {
                            let picked = opt.code.clone();
                            state.studio.sub_lang_dropdown_open = false;
                            state.studio.sub_lang_query.clear();
                            select_subtitle_language_live(&picked, state, tx, client);
                        } else {
                            state.studio.sub_lang_dropdown_open = false;
                        }
                    }
                    KeyCode::Backspace => {
                        state.studio.sub_lang_query.pop();
                        state.studio.sub_lang_cursor = 0;
                        state.studio.sub_lang_scroll = 0;
                    }
                    KeyCode::Char(c)
                        if !modifiers.contains(KeyModifiers::CONTROL)
                            && !modifiers.contains(KeyModifiers::ALT) =>
                    {
                        state.studio.sub_lang_query.push(c);
                        state.studio.sub_lang_cursor = 0;
                        state.studio.sub_lang_scroll = 0;
                    }
                    _ => {}
                }
                return;
            }
            if state.is_lite_mode() {
                let dummy = ratatui::layout::Rect::default();
                if state.studio.eq_dropdown_open {
                    let presets = crate::config::AudioEqPreset::PRESETS_12;
                    match code {
                        KeyCode::Esc | KeyCode::Char('e') | KeyCode::Char('E') => {
                            state.studio.eq_dropdown_open = false;
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            state.studio.eq_dropdown_cursor =
                                state.studio.eq_dropdown_cursor.saturating_sub(1);
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            state.studio.eq_dropdown_cursor =
                                (state.studio.eq_dropdown_cursor + 1).min(presets.len() - 1);
                        }
                        KeyCode::Enter | KeyCode::Char(' ') => {
                            let picked = presets[state
                                .studio
                                .eq_dropdown_cursor
                                .min(presets.len() - 1)];
                            apply_play_options_hit(
                                PlayOptionsHit::SelectAudioEq(picked),
                                0,
                                dummy,
                                state,
                                pool,
                                tx,
                                client,
                            )
                            .await;
                        }
                        _ => {}
                    }
                    return;
                }
                match code {
                    KeyCode::Esc | KeyCode::Char('p') => {
                        state.studio.sub_lang_dropdown_open = false;
                        state.studio.eq_dropdown_open = false;
                        state.overlay = ActiveOverlay::None;
                    }
                    KeyCode::Char('e') | KeyCode::Char('E') => {
                        apply_play_options_hit(
                            PlayOptionsHit::ToggleEqDropdown,
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('0') => {
                        apply_play_options_hit(
                            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Swift),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('1') => {
                        apply_play_options_hit(
                            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Efficient),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('2') => {
                        apply_play_options_hit(
                            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Balanced),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('3') => {
                        apply_play_options_hit(
                            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Quality),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Left => {
                        let next_idx = if state.play_quality_idx == 0 {
                            Quality::ALL.len() - 1
                        } else {
                            state.play_quality_idx - 1
                        };
                        apply_play_options_hit(
                            PlayOptionsHit::SelectQuality(next_idx),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Right => {
                        let next_idx = (state.play_quality_idx + 1) % Quality::ALL.len();
                        apply_play_options_hit(
                            PlayOptionsHit::SelectQuality(next_idx),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        apply_play_options_hit(
                            PlayOptionsHit::ToggleSubtitles,
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('/') | KeyCode::Char('l') => {
                        state.studio.sub_lang_dropdown_open = true;
                        state.studio.sub_lang_query.clear();
                        state.studio.sub_lang_cursor = 0;
                        state.studio.sub_lang_scroll = 0;
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') => {
                        apply_play_options_hit(
                            PlayOptionsHit::ToggleLoudnorm,
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    KeyCode::Char('g') | KeyCode::Char('G') => {
                        let next_gpu = state.config.gpu_backend.next();
                        apply_play_options_hit(
                            PlayOptionsHit::SetGpuBackend(next_gpu),
                            0,
                            dummy,
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    _ => {}
                }
                return;
            }
            if state.studio.page == StudioPage::Deck && state.studio.picture_dropdown_open {
                let presets = PicturePreset::ALL;
                match code {
                    KeyCode::Esc | KeyCode::Char('g') | KeyCode::Char('G') => {
                        state.studio.picture_dropdown_open = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.studio.picture_dropdown_cursor =
                            state.studio.picture_dropdown_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.studio.picture_dropdown_cursor =
                            (state.studio.picture_dropdown_cursor + 1).min(presets.len() - 1);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let picked = presets[state
                            .studio
                            .picture_dropdown_cursor
                            .min(presets.len() - 1)];
                        apply_play_options_hit(
                            PlayOptionsHit::SelectPicturePreset(picked),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    _ => {}
                }
                return;
            }
            if state.studio.page == StudioPage::AudioSync && state.studio.eq_dropdown_open {
                let mut presets: Vec<AudioEqPreset> = AudioEqPreset::PRESETS_12.to_vec();
                presets.push(AudioEqPreset::Custom);
                match code {
                    KeyCode::Esc | KeyCode::Char('e') | KeyCode::Char('E') => {
                        state.studio.eq_dropdown_open = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.studio.eq_dropdown_cursor =
                            state.studio.eq_dropdown_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.studio.eq_dropdown_cursor =
                            (state.studio.eq_dropdown_cursor + 1).min(presets.len() - 1);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let picked = presets[state
                            .studio
                            .eq_dropdown_cursor
                            .min(presets.len() - 1)];
                        apply_play_options_hit(
                            PlayOptionsHit::SelectAudioEq(picked),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    _ => {}
                }
                return;
            }
            if state.studio.page == StudioPage::MasteringGpu && state.studio.hwdec_guide_open {
                match code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('q') => {
                        state.studio.hwdec_guide_open = false;
                    }
                    _ => {}
                }
                return;
            }
            if state.studio.page == StudioPage::MasteringGpu && state.studio.hwdec_dropdown_open {
                let recipes = crate::config::HwdecMode::ALL;
                match code {
                    KeyCode::Esc => {
                        state.studio.hwdec_dropdown_open = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.studio.hwdec_dropdown_cursor =
                            state.studio.hwdec_dropdown_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.studio.hwdec_dropdown_cursor =
                            (state.studio.hwdec_dropdown_cursor + 1).min(recipes.len() - 1);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let picked = recipes
                            [state.studio.hwdec_dropdown_cursor.min(recipes.len() - 1)];
                        apply_hwdec_recipe(state, picked);
                    }
                    _ => {}
                }
                return;
            }
            if state.studio.page == StudioPage::MasteringGpu && state.studio.profile_dropdown_open {
                let profiles = ContentProfile::ALL;
                match code {
                    KeyCode::Esc => {
                        state.studio.profile_dropdown_open = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.studio.profile_dropdown_cursor =
                            state.studio.profile_dropdown_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.studio.profile_dropdown_cursor =
                            (state.studio.profile_dropdown_cursor + 1).min(profiles.len() - 1);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let picked = profiles
                            [state.studio.profile_dropdown_cursor.min(profiles.len() - 1)];
                        apply_content_profile(state, picked);
                    }
                    _ => {}
                }
                return;
            }
            match code {
            KeyCode::Esc | KeyCode::Char('p') => {
                state.studio.sub_lang_dropdown_open = false;
                state.studio.profile_dropdown_open = false;
                state.studio.hwdec_dropdown_open = false;
                state.studio.hwdec_guide_open = false;
                state.studio.picture_dropdown_open = false;
                state.studio.eq_dropdown_open = false;
                state.overlay = ActiveOverlay::None;
            }
            KeyCode::Char('/') if state.studio.page == StudioPage::CaptionsSkip => {
                state.studio.sub_lang_dropdown_open = true;
                state.studio.sub_lang_query.clear();
                state.studio.sub_lang_cursor = 0;
                state.studio.sub_lang_scroll = 0;
            }
            KeyCode::Char('1') => {
                state.studio.page = StudioPage::Deck;
                state.studio.pane_focus = 0;
            }
            KeyCode::Char('2') => {
                state.studio.page = StudioPage::MasteringGpu;
                state.studio.pane_focus = 0;
            }
            KeyCode::Char('3') => {
                state.studio.page = StudioPage::AudioSync;
                state.studio.pane_focus = 0;
            }
            KeyCode::Char('4') => {
                state.studio.page = StudioPage::CaptionsSkip;
                state.studio.pane_focus = 0;
            }
            KeyCode::Char('5') => {
                state.studio.page = StudioPage::LiveTelemetry;
                state.studio.pane_focus = 0;
            }
            KeyCode::Tab => {
                state.studio.page = state.studio.page.next();
                state.studio.pane_focus = 0;
            }
            KeyCode::BackTab => {
                state.studio.page = state.studio.page.prev();
                state.studio.pane_focus = 0;
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Right | KeyCode::Char('l') => {
                let right = matches!(code, KeyCode::Right | KeyCode::Char('l'));
                match (state.studio.page, state.studio.pane_focus) {
                    (StudioPage::Deck, 1) => {
                        let prop = match state.studio.eq_cursor {
                            0 => "brightness",
                            1 => "contrast",
                            2 => "saturation",
                            3 => "gamma",
                            4 => "hue",
                            _ => "sharpen",
                        };
                        let delta = if right { 5 } else { -5 };
                        apply_play_options_hit(
                            PlayOptionsHit::PictureDelta(prop, delta),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    (StudioPage::AudioSync, 0) => {
                        state.studio.audio_eq_band_cursor = if right {
                            (state.studio.audio_eq_band_cursor + 1) % 10
                        } else {
                            (state.studio.audio_eq_band_cursor + 9) % 10
                        };
                    }
                    (StudioPage::CaptionsSkip, 0) => {
                        let delta = if right { 100 } else { -100 };
                        apply_play_options_hit(
                            PlayOptionsHit::SubDelayDelta(delta),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    _ => {
                        state.studio.pane_focus = usize::from(state.studio.pane_focus == 0);
                    }
                }
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('k') => {
                let down = matches!(code, KeyCode::Down | KeyCode::Char('j'));
                let step = if down { 1 } else { -1 };
                match (state.studio.page, state.studio.pane_focus) {
                    (StudioPage::Deck, 1) => {
                        state.studio.eq_cursor = if down {
                            (state.studio.eq_cursor + 1) % 6
                        } else {
                            (state.studio.eq_cursor + 5) % 6
                        };
                    }
                    (StudioPage::Deck, _) => {
                        let delta = if down { -5 } else { 5 };
                        state.live_playback.volume =
                            (state.live_playback.volume + delta).clamp(0, 150);
                        state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
                    }
                    (StudioPage::MasteringGpu, 1) => {
                        let n = ManualToggle::STREAMLINED_7.len();
                        state.manual_mastering_cursor = if down {
                            (state.manual_mastering_cursor + 1) % n
                        } else {
                            (state.manual_mastering_cursor + n - 1) % n
                        };
                    }
                    (StudioPage::MasteringGpu, _) => {
                        let next = if down {
                            state.config.shader_mode.next()
                        } else {
                            let mut cur = state.config.shader_mode;
                            for _ in 0..4 {
                                cur = cur.next();
                            }
                            cur
                        };
                        apply_shader_mode(state, next);
                    }
                    (StudioPage::AudioSync, 0) => {
                        apply_play_options_hit(
                            PlayOptionsHit::AudioEqBandDelta(
                                state.studio.audio_eq_band_cursor,
                                if down { -1 } else { 1 },
                            ),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    (StudioPage::AudioSync, _) => {
                        toggle_dub_live_or_config(state, pool, tx, client).await;
                    }
                    (StudioPage::CaptionsSkip, 0) => {
                        apply_play_options_hit(
                            PlayOptionsHit::ScrollSubTracks(step),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    (StudioPage::CaptionsSkip, _) => {
                        apply_play_options_hit(
                            PlayOptionsHit::ScrollSponsorSegments(step),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                    (StudioPage::LiveTelemetry, _) => {
                        apply_play_options_hit(
                            PlayOptionsHit::ScrollEventLog(step),
                            0,
                            ratatui::layout::Rect::default(),
                            state,
                            pool,
                            tx,
                            client,
                        )
                        .await;
                    }
                }
            }
            KeyCode::Char('a') => {
                state.studio.page = StudioPage::MasteringGpu;
                state.studio.pane_focus = 1;
            }
            KeyCode::Char('i') => {
                apply_play_options_hit(
                    PlayOptionsHit::ToggleForceIpv4,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('A') => {
                apply_play_options_hit(
                    PlayOptionsHit::ToggleAutoAbr,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('d') => toggle_dub_live_or_config(state, pool, tx, client).await,
            KeyCode::Char('L') => {
                state.config.dub_lang = next_dub_lang(&state.config.dub_lang);
                let _ = state.config.save();
                if state.has_live_ipc() && state.config.dub_preference.is_dub_on() {
                    if let Some(aid) = state.find_audio_track_for_dub(true) {
                        state.send_player_cmd(PlayerCommand::SetAudioTrack(aid));
                    }
                }
            }
            KeyCode::Char('n') => {
                state.config.audio_loudnorm = !state.config.audio_loudnorm;
                let _ = state.config.save();
                apply_audio_filter_chain(state);
            }
            KeyCode::Char('c') => {
                if state.has_live_ipc() {
                    state.live_playback.sub_visible = !state.live_playback.sub_visible;
                    state.send_player_cmd(PlayerCommand::SetSubVisible(
                        state.live_playback.sub_visible,
                    ));
                    if state.live_playback.sub_visible {
                        ensure_preferred_subtitle_ready_on_show(state, tx, client);
                    }
                } else {
                    state.config.subtitles_enabled = !state.config.subtitles_enabled;
                    let _ = state.config.save();
                }
            }
            KeyCode::Char('y') => {
                state.config.subtitle_style.cycle_preset();
                let _ = state.config.save();
                apply_live_subtitle_style(state);
            }
            KeyCode::Char('o') => {
                state.config.skip_outro = !state.config.skip_outro;
                let _ = state.config.save();
            }
            KeyCode::Char('s') => {
                let next = state.config.shader_mode.next();
                apply_shader_mode(state, next);
            }
            KeyCode::Char('m') => {
                let next = state.config.performance_mode.next();
                apply_performance_mode(state, next);
            }
            KeyCode::Char('t') => {
                let next = state.config.motion_mode.next();
                apply_motion_mode(state, next);
            }
            KeyCode::Char('w') => {
                cycle_network_mode(state);
            }
            KeyCode::Char(' ') => {
                if state.studio.page == StudioPage::MasteringGpu && state.studio.pane_focus == 1 {
                    if let Some(&toggle) =
                        ManualToggle::STREAMLINED_7.get(state.manual_mastering_cursor)
                    {
                        apply_manual_toggle(state, toggle);
                    }
                } else if state.has_live_ipc() {
                    state.live_playback.paused = !state.live_playback.paused;
                    state.send_player_cmd(PlayerCommand::TogglePause);
                } else {
                    toggle_dub_live_or_config(state, pool, tx, client).await;
                }
            }
            KeyCode::Char('-') => {
                state.live_playback.volume = (state.live_playback.volume - 5).clamp(0, 150);
                state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                state.live_playback.volume = (state.live_playback.volume + 5).clamp(0, 150);
                state.send_player_cmd(PlayerCommand::SetVolume(state.live_playback.volume));
            }
            KeyCode::Char('[') => {
                let next = (state.live_playback.speed - 0.25).clamp(0.5, 2.5);
                state.live_playback.speed = next;
                state.send_player_cmd(PlayerCommand::SetSpeed(next));
            }
            KeyCode::Char(']') => {
                let next = (state.live_playback.speed + 0.25).clamp(0.5, 2.5);
                state.live_playback.speed = next;
                state.send_player_cmd(PlayerCommand::SetSpeed(next));
            }
            KeyCode::Char('M') => {
                state.live_playback.muted = !state.live_playback.muted;
                state.send_player_cmd(PlayerCommand::ToggleMute);
            }
            KeyCode::Char('0') => {
                let hit = if state.studio.page == StudioPage::AudioSync {
                    PlayOptionsHit::ResetAudioEq
                } else {
                    PlayOptionsHit::ResetPicture
                };
                apply_play_options_hit(
                    hit,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('G') => {
                let next_gpu = state.config.gpu_backend.next();
                apply_play_options_hit(
                    PlayOptionsHit::SetGpuBackend(next_gpu),
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('g') => {
                if state.studio.page == StudioPage::Deck {
                    apply_play_options_hit(
                        PlayOptionsHit::TogglePictureDropdown,
                        0,
                        ratatui::layout::Rect::default(),
                        state,
                        pool,
                        tx,
                        client,
                    )
                    .await;
                } else {
                    let next_p = state.config.picture.preset.next();
                    apply_play_options_hit(
                        PlayOptionsHit::SelectPicturePreset(next_p),
                        0,
                        ratatui::layout::Rect::default(),
                        state,
                        pool,
                        tx,
                        client,
                    )
                    .await;
                }
            }
            KeyCode::Char('b') => {
                let hit = if state.studio.page == StudioPage::AudioSync {
                    PlayOptionsHit::ToggleAudioEqBypass
                } else {
                    PlayOptionsHit::TogglePictureBypass
                };
                apply_play_options_hit(
                    hit,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('f') | KeyCode::Char('ب') => {
                apply_play_options_hit(
                    PlayOptionsHit::ToggleFullscreen,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('P') => {
                apply_play_options_hit(
                    PlayOptionsHit::TogglePitchCorrection,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char(',') | KeyCode::Char('.') => {
                let dir = if code == KeyCode::Char(',') { -1 } else { 1 };
                apply_play_options_hit(
                    PlayOptionsHit::FrameStep(dir),
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('{') | KeyCode::Char('}') | KeyCode::Char('\\') => {
                let hit = match code {
                    KeyCode::Char('{') => PlayOptionsHit::MarkAbLoopA,
                    KeyCode::Char('}') => PlayOptionsHit::MarkAbLoopB,
                    _ => PlayOptionsHit::ClearAbLoop,
                };
                apply_play_options_hit(
                    hit,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('K') => {
                apply_play_options_hit(
                    PlayOptionsHit::TakeScreenshot,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('T') => {
                apply_play_options_hit(
                    PlayOptionsHit::CycleSleepTimer,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('z') | KeyCode::Char('Z') => {
                let delta = if code == KeyCode::Char('z') { -0.10 } else { 0.10 };
                apply_play_options_hit(
                    PlayOptionsHit::ZoomDelta(delta),
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('v') | KeyCode::Char('E') | KeyCode::Char('R') | KeyCode::Char('S') => {
                let hit = match code {
                    KeyCode::Char('v') => PlayOptionsHit::CycleLiveMode,
                    KeyCode::Char('E') => PlayOptionsHit::JumpToLiveEdge,
                    KeyCode::Char('R') => {
                        if state.studio.page == StudioPage::CaptionsSkip {
                            PlayOptionsHit::ReScanSponsorBlock
                        } else {
                            PlayOptionsHit::LaunchAudioRadio
                        }
                    }
                    _ => PlayOptionsHit::PlayLiveFromStart,
                };
                apply_play_options_hit(
                    hit,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('C') | KeyCode::Char('r') | KeyCode::Char('e') | KeyCode::Char('u') | KeyCode::Char('F') => {
                let hit = match code {
                    KeyCode::Char('C') => PlayOptionsHit::CycleCodecPriority,
                    KeyCode::Char('r') => PlayOptionsHit::RefreshStreamLadder,
                    KeyCode::Char('e') => {
                        if state.studio.page == StudioPage::AudioSync {
                            PlayOptionsHit::ToggleEqDropdown
                        } else {
                            PlayOptionsHit::CycleAudioEq
                        }
                    }
                    KeyCode::Char('u') => {
                        let has_chaps = state
                            .active_selected_video()
                            .map(|v| !v.effective_chapters().is_empty())
                            .unwrap_or(false);
                        let cur = state.studio.captions_tab.unwrap_or(
                            if state.detail_sponsor_segments.is_empty() && has_chaps {
                                CaptionsTab::Chapters
                            } else {
                                CaptionsTab::Segments
                            },
                        );
                        PlayOptionsHit::SetCaptionsTab(cur.next())
                    }
                    _ => PlayOptionsHit::SetEventLogFilter(state.studio.event_log_filter.next()),
                };
                apply_play_options_hit(
                    hit,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('U') => {
                apply_play_options_hit(
                    PlayOptionsHit::UndoLastSponsorSkip,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('W') => {
                apply_play_options_hit(
                    PlayOptionsHit::ToggleWhitelistChannel,
                    0,
                    ratatui::layout::Rect::default(),
                    state,
                    pool,
                    tx,
                    client,
                )
                .await;
            }
            KeyCode::Char('X') => {
                state.send_player_cmd(PlayerCommand::Stop);
                state.overlay = ActiveOverlay::None;
            }
            KeyCode::Enter => {
                state.overlay = ActiveOverlay::None;
                if state.has_live_ipc() {
                    relaunch_live_video_from_pos(state, pool, tx, client).await;
                } else if let Some(v) = state.active_selected_video() {
                    start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                }
            }
            _ => {}
            }
        }
        ActiveOverlay::Search => match code {
            KeyCode::Esc => {
                if state.search_focus == SearchFocus::Results {
                    state.search_focus = SearchFocus::Query;
                } else {
                    state.abort_search_tasks();
                    state.search_pending_local = false;
                    state.search_pending_suggest = false;
                    state.search_pending_remote = false;
                    state.is_searching_remote = false;
                    state.overlay = ActiveOverlay::None;
                    state.kitty_flush_needed = true;
                }
            }
            KeyCode::Tab => {
                if state.search_focus == SearchFocus::Results {
                    state.search_focus = SearchFocus::Query;
                } else {
                    let candidate = state
                        .search_did_you_mean
                        .as_ref()
                        .or_else(|| state.search_suggestions.first())
                        .or_else(|| state.search_history.first())
                        .cloned();
                    if let Some(s) = candidate {
                        apply_search_hit(SearchHit::ApplySuggestion(s), state, pool, tx, client)
                            .await;
                    }
                }
            }
            KeyCode::Up => {
                let cols = if state.search_view_mode == SearchViewMode::Grid {
                    state.search_grid_cols.max(1)
                } else {
                    1
                };
                if state.search_focus == SearchFocus::Results {
                    if state.search_cursor < cols {
                        state.search_focus = SearchFocus::Query;
                    } else {
                        state.search_cursor -= cols;
                        state.kitty_flush_needed = true;
                    }
                }
            }
            KeyCode::Down => {
                let total = state.combined_search_items().len();
                let cols = if state.search_view_mode == SearchViewMode::Grid {
                    state.search_grid_cols.max(1)
                } else {
                    1
                };
                if total > 0 {
                    if state.search_focus == SearchFocus::Query {
                        state.search_focus = SearchFocus::Results;
                        state.search_cursor = state.search_cursor.min(total - 1);
                    } else {
                        let prev = state.search_cursor;
                        state.search_cursor = (state.search_cursor + cols).min(total - 1);
                        if state.search_cursor != prev {
                            state.kitty_flush_needed = true;
                        }
                        if state.search_cursor + cols * 2 >= total
                            && state.search_continuation.is_some()
                            && !state.is_searching_remote
                        {
                            apply_search_hit(SearchHit::LoadMore, state, pool, tx, client).await;
                        }
                    }
                }
            }
            KeyCode::Left => {
                if state.search_focus == SearchFocus::Results && state.search_cursor > 0 {
                    state.search_cursor -= 1;
                }
            }
            KeyCode::Right => {
                if state.search_focus == SearchFocus::Results {
                    let total = state.combined_search_items().len();
                    if state.search_cursor + 1 < total {
                        state.search_cursor += 1;
                    }
                }
            }
            KeyCode::PageUp => {
                let step = if state.search_view_mode == SearchViewMode::Grid {
                    state.search_grid_cols.max(1) * 2
                } else {
                    5
                };
                state.search_cursor = state.search_cursor.saturating_sub(step);
                state.kitty_flush_needed = true;
            }
            KeyCode::PageDown => {
                let total = state.combined_search_items().len();
                if total > 0 {
                    let step = if state.search_view_mode == SearchViewMode::Grid {
                        state.search_grid_cols.max(1) * 2
                    } else {
                        5
                    };
                    state.search_cursor = (state.search_cursor + step).min(total - 1);
                    state.kitty_flush_needed = true;
                    if state.search_cursor + step >= total
                        && state.search_continuation.is_some()
                        && !state.is_searching_remote
                    {
                        apply_search_hit(SearchHit::LoadMore, state, pool, tx, client).await;
                    }
                }
            }
            KeyCode::Enter => {
                let q = state.search_query.trim().to_string();
                if let Some(vid) = extract_youtube_video_id(&q) {
                    apply_search_hit(SearchHit::DirectJumpDetail(vid), state, pool, tx, client)
                        .await;
                } else if !q.is_empty()
                    && (state.search_pending_remote || q != state.search_last_executed_query)
                {
                    trigger_search_update(state, pool, tx, client, true).await;
                    state.search_focus = SearchFocus::Results;
                } else if let Some(v) = state.combined_search_items().get(state.search_cursor).cloned() {
                    if !q.is_empty() {
                        state.push_search_history(&q);
                    }
                    state.return_to_search = true;
                    state.kitty_flush_needed = true;
                    open_detail_for_video(v, state, pool, tx, client);
                } else if !q.is_empty() {
                    trigger_search_update(state, pool, tx, client, true).await;
                }
            }
            KeyCode::Char('t') if modifiers.contains(KeyModifiers::CONTROL) => {
                let next = state.search_type_filter.next();
                apply_search_hit(SearchHit::SetType(next), state, pool, tx, client).await;
            }
            KeyCode::Char('d') if modifiers.contains(KeyModifiers::CONTROL) => {
                let next = state.search_date_filter.next();
                apply_search_hit(SearchHit::SetDate(next), state, pool, tx, client).await;
            }
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                let next = state.search_duration_filter.next();
                apply_search_hit(SearchHit::SetDuration(next), state, pool, tx, client).await;
            }
            KeyCode::Char('s') if modifiers.contains(KeyModifiers::CONTROL) => {
                let next = state.search_sort_order.next();
                apply_search_hit(SearchHit::SetSort(next), state, pool, tx, client).await;
            }
            KeyCode::Char('w') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::ToggleHideWatched, state, pool, tx, client).await;
            }
            KeyCode::Char('g') if modifiers.contains(KeyModifiers::CONTROL) => {
                let next = state.search_scope.next();
                apply_search_hit(SearchHit::SetScope(next), state, pool, tx, client).await;
            }
            KeyCode::Char('v') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::ToggleViewMode, state, pool, tx, client).await;
            }
            KeyCode::Char('n') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::LoadMore, state, pool, tx, client).await;
            }
            KeyCode::Char('a') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::ActionPinCw, state, pool, tx, client).await;
            }
            KeyCode::Char('l') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::ActionWatchLater, state, pool, tx, client).await;
            }
            KeyCode::Char('o') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::ActionChannel, state, pool, tx, client).await;
            }
            KeyCode::Char('p') if modifiers.contains(KeyModifiers::CONTROL) => {
                apply_search_hit(SearchHit::ActionPlay, state, pool, tx, client).await;
            }
            KeyCode::Char('r') | KeyCode::Char('R')
                if state.search_focus == SearchFocus::Results =>
            {
                apply_search_hit(SearchHit::RetryThumbs, state, pool, tx, client).await;
            }
            KeyCode::Char('/') if state.search_focus == SearchFocus::Results => {
                state.search_focus = SearchFocus::Query;
            }
            KeyCode::Char(' ') if state.search_focus == SearchFocus::Results => {
                apply_search_hit(SearchHit::ActionPlay, state, pool, tx, client).await;
            }
            KeyCode::Char('p') if state.search_focus == SearchFocus::Results => {
                apply_search_hit(SearchHit::ActionPlay, state, pool, tx, client).await;
            }
            KeyCode::Backspace => {
                state.search_focus = SearchFocus::Query;
                state.search_query.pop();
                state.schedule_debounced_search();
            }
            KeyCode::Char(c)
                if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                state.search_focus = SearchFocus::Query;
                state.search_query.push(c);
                state.schedule_debounced_search();
            }
            _ => {}
        },
        ActiveOverlay::Settings => {
            if let Some(mut dd) = state.settings_dropdown.take() {
                match code {
                    KeyCode::Esc => {
                        // Dismiss dropdown only
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        dd.cursor = dd.cursor.saturating_sub(1);
                        state.settings_dropdown = Some(dd);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if !dd.options.is_empty() {
                            dd.cursor = (dd.cursor + 1).min(dd.options.len() - 1);
                        }
                        state.settings_dropdown = Some(dd);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        apply_settings_dropdown_pick(dd.action, dd.cursor, state).await;
                    }
                    _ => {
                        state.settings_dropdown = Some(dd);
                    }
                }
            } else {
                match code {
                    KeyCode::Esc => {
                        state.overlay = ActiveOverlay::None;
                        state.kitty_flush_needed = true;
                    }
                    KeyCode::Up => state.settings_cursor = state.settings_cursor.saturating_sub(1),
                    KeyCode::Down => {
                        let len = filtered_hub_items(state).len();
                        if len > 0 {
                            state.settings_cursor = (state.settings_cursor + 1).min(len - 1);
                        }
                    }
                    KeyCode::Enter => {
                        let items = filtered_hub_items(state);
                        if let Some(sel) = items.get(state.settings_cursor) {
                            if let Some(dd) =
                                ui::settings::dropdown_options_for_action(sel.id, state)
                            {
                                state.settings_dropdown = Some(dd);
                            } else {
                                execute_hub_action(sel.id, state, pool, tx, client).await;
                            }
                        }
                    }
                    KeyCode::Backspace => {
                        state.settings_query.pop();
                        state.settings_cursor = 0;
                    }
                    KeyCode::Char(c) => {
                        state.settings_query.push(c);
                        state.settings_cursor = 0;
                    }
                    _ => {}
                }
            }
        }
        ActiveOverlay::MusicSettings => match code {
            KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char(',') | KeyCode::Char('q') => {
                state.overlay = ActiveOverlay::None;
                state.kitty_flush_needed = true;
            }
            KeyCode::Char('e') => {
                state.music.eq.save_editing = false;
                state.music.eq.dropdown_open = false;
                state.overlay = ActiveOverlay::MusicEq;
                state.kitty_flush_needed = true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.music.settings_cursor = state.music.settings_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                state.music.settings_cursor = (state.music.settings_cursor + 1)
                    .min(ui::music::MUSIC_SETTINGS_ROW_COUNT - 1);
            }
            KeyCode::Left | KeyCode::Char('h') => {
                apply_music_settings_action(state.music.settings_cursor, -1, state);
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter | KeyCode::Char(' ') => {
                apply_music_settings_action(state.music.settings_cursor, 1, state);
            }
            _ => {}
        },
        ActiveOverlay::MusicEq => {
            if state.music.eq.save_editing {
                match code {
                    KeyCode::Esc => apply_music_eq_hit(MusicEqHit::CancelSavePrompt, state),
                    KeyCode::Enter => commit_music_eq_save_name(state),
                    KeyCode::Backspace => {
                        state.music.eq.save_input.pop();
                    }
                    KeyCode::Char(c)
                        if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        if state.music.eq.save_input.chars().count() < 24 {
                            state.music.eq.save_input.push(c);
                        }
                    }
                    _ => {}
                }
            } else if state.music.eq.dropdown_open {
                match code {
                    KeyCode::Esc | KeyCode::Char('p') => {
                        state.music.eq.dropdown_open = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        move_eq_dropdown_cursor(-1, state);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        move_eq_dropdown_cursor(1, state);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let rows = eq_dropdown_rows(state);
                        if let Some(Some(hit)) = rows.get(state.music.eq.dropdown_cursor).copied() {
                            apply_music_eq_hit(hit, state);
                        }
                    }
                    _ => {}
                }
            } else {
                match code {
                    KeyCode::Esc | KeyCode::Char('e') | KeyCode::Char('q') => {
                        apply_music_eq_hit(MusicEqHit::Close, state);
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        let next = (state.music.eq.band_cursor + 9) % 10;
                        apply_music_eq_hit(MusicEqHit::SelectBand(next), state);
                    }
                    KeyCode::Right | KeyCode::Char('l') => {
                        let next = (state.music.eq.band_cursor + 1) % 10;
                        apply_music_eq_hit(MusicEqHit::SelectBand(next), state);
                    }
                    KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('+') | KeyCode::Char('=') => {
                        let cur = state.music.eq.band_cursor;
                        apply_music_eq_hit(MusicEqHit::BandDelta(cur, 1), state);
                    }
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('-') | KeyCode::Char('_') => {
                        let cur = state.music.eq.band_cursor;
                        apply_music_eq_hit(MusicEqHit::BandDelta(cur, -1), state);
                    }
                    KeyCode::Char('[') => apply_music_eq_hit(MusicEqHit::PreampDelta(-1), state),
                    KeyCode::Char(']') => apply_music_eq_hit(MusicEqHit::PreampDelta(1), state),
                    KeyCode::Char('b') => apply_music_eq_hit(MusicEqHit::ToggleBypass, state),
                    KeyCode::Char('0') => apply_music_eq_hit(MusicEqHit::ResetFlat, state),
                    KeyCode::Char('w') => apply_music_eq_hit(MusicEqHit::StartSavePrompt, state),
                    KeyCode::Char('p') => apply_music_eq_hit(MusicEqHit::ToggleDropdown, state),
                    _ => {}
                }
            }
        }
        ActiveOverlay::MusicAlbum => {
            if state.music.album_popup.filter_editing {
                match code {
                    KeyCode::Esc => {
                        state.music.album_popup.filter_editing = false;
                        state.music.album_popup.filter_query.clear();
                        state.music.album_popup.cursor = 0;
                        state.music.album_popup.scroll = 0;
                    }
                    KeyCode::Enter => {
                        state.music.album_popup.filter_editing = false;
                    }
                    KeyCode::Backspace => {
                        state.music.album_popup.filter_query.pop();
                        state.music.album_popup.cursor = 0;
                        state.music.album_popup.scroll = 0;
                    }
                    KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                        state.music.album_popup.filter_query.clear();
                        state.music.album_popup.cursor = 0;
                        state.music.album_popup.scroll = 0;
                    }
                    KeyCode::Char(c) if !modifiers.contains(KeyModifiers::CONTROL) => {
                        state.music.album_popup.filter_query.push(c);
                        state.music.album_popup.cursor = 0;
                        state.music.album_popup.scroll = 0;
                    }
                    _ => {}
                }
                return;
            }
            let total = state
                .music
                .album_popup
                .page
                .as_ref()
                .map(|p| {
                    ui::music::popup_nav_rows_filtered(
                        p,
                        state.music.album_popup.section_filter,
                        80,
                        &state.music.album_popup.filter_query,
                    )
                    .1
                })
                .unwrap_or(0);
            let is_artist = state
                .music
                .album_popup
                .page
                .as_ref()
                .is_some_and(|p| p.is_artist_profile);
            match code {
                KeyCode::Esc => {
                    if !state.music.album_popup.filter_query.is_empty() {
                        state.music.album_popup.filter_query.clear();
                        state.music.album_popup.cursor = 0;
                        state.music.album_popup.scroll = 0;
                    } else {
                        apply_album_popup_hit(YtmAlbumPopupHit::Close, state, pool, tx, client)
                            .await;
                    }
                }
                KeyCode::Char('q') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::Close, state, pool, tx, client).await;
                }
                KeyCode::Char('/') => {
                    state.music.album_popup.filter_editing = true;
                }
                KeyCode::Char('m') => {
                    if let Some(p) = state.music.album_popup.page.as_ref() {
                        if let Some(s_idx) = ui::music::popup_active_more_shelf_idx(
                            p,
                            state.music.album_popup.section_filter,
                            state.music.album_popup.cursor,
                            &state.music.album_popup.filter_query,
                        ) {
                            apply_album_popup_hit(
                                YtmAlbumPopupHit::ExpandShelf(s_idx),
                                state,
                                pool,
                                tx,
                                client,
                            )
                            .await;
                        }
                    }
                }
                KeyCode::Backspace | KeyCode::Char('h') | KeyCode::Left => {
                    apply_album_popup_hit(YtmAlbumPopupHit::Back, state, pool, tx, client).await;
                }
                KeyCode::Char('d') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::ToggleDrawer, state, pool, tx, client)
                        .await;
                }
                KeyCode::Tab if is_artist => {
                    let next = state.music.album_popup.section_filter.next();
                    apply_album_popup_hit(
                        YtmAlbumPopupHit::SelectArtistTab(next),
                        state,
                        pool,
                        tx,
                        client,
                    )
                    .await;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if total > 0 {
                        state.music.album_popup.cursor =
                            state.music.album_popup.cursor.saturating_sub(1);
                    } else {
                        state.music.album_popup.scroll =
                            state.music.album_popup.scroll.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if total > 0 {
                        state.music.album_popup.cursor =
                            (state.music.album_popup.cursor + 1).min(total - 1);
                        maybe_load_more_album_popup(state, tx, client);
                    } else {
                        state.music.album_popup.scroll =
                            state.music.album_popup.scroll.saturating_add(1);
                    }
                }
                KeyCode::PageUp => {
                    if total > 0 {
                        state.music.album_popup.cursor =
                            state.music.album_popup.cursor.saturating_sub(10);
                    } else {
                        state.music.album_popup.scroll =
                            state.music.album_popup.scroll.saturating_sub(10);
                    }
                }
                KeyCode::PageDown => {
                    if total > 0 {
                        state.music.album_popup.cursor =
                            (state.music.album_popup.cursor + 10).min(total - 1);
                        maybe_load_more_album_popup(state, tx, client);
                    } else {
                        state.music.album_popup.scroll =
                            state.music.album_popup.scroll.saturating_add(10);
                    }
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    state.music.album_popup.cursor = 0;
                    state.music.album_popup.scroll = 0;
                }
                KeyCode::End | KeyCode::Char('G') => {
                    if total > 0 {
                        state.music.album_popup.cursor = total - 1;
                        maybe_load_more_album_popup(state, tx, client);
                    }
                }
                KeyCode::Enter => {
                    activate_album_popup_cursor(state, pool, tx, client).await;
                }
                KeyCode::Char(' ') => {
                    if state.has_live_ipc() {
                        state.live_playback.paused = !state.live_playback.paused;
                        state.send_player_cmd(PlayerCommand::TogglePause);
                    } else {
                        apply_album_popup_hit(YtmAlbumPopupHit::PlayAll, state, pool, tx, client)
                            .await;
                    }
                }
                KeyCode::Char('p') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::PlayAll, state, pool, tx, client)
                        .await;
                }
                KeyCode::Char('z') | KeyCode::Char('r') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::ShuffleAll, state, pool, tx, client)
                        .await;
                }
                KeyCode::Char('a') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::PreviewQueue, state, pool, tx, client)
                        .await;
                }
                KeyCode::Char('l') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::PreviewLike, state, pool, tx, client)
                        .await;
                }
                KeyCode::Char('K') => {
                    apply_album_popup_hit(YtmAlbumPopupHit::PreviewKaraoke, state, pool, tx, client)
                        .await;
                }
                _ => {}
            }
        }
        ActiveOverlay::Analytics => match code {
            KeyCode::Esc | KeyCode::Char('a') | KeyCode::Char('A') => {
                state.overlay = ActiveOverlay::None;
            }
            KeyCode::Char('1') => {
                apply_analysis_hit(AnalysisHit::SelectTab(AnalysisTab::Overview), state, pool, tx, client).await;
            }
            KeyCode::Char('2') => {
                apply_analysis_hit(AnalysisHit::SelectTab(AnalysisTab::Channels), state, pool, tx, client).await;
            }
            KeyCode::Char('3') => {
                apply_analysis_hit(AnalysisHit::SelectTab(AnalysisTab::Habits), state, pool, tx, client).await;
            }
            KeyCode::Tab => {
                let next = match state.analysis_tab {
                    AnalysisTab::Overview => AnalysisTab::Channels,
                    AnalysisTab::Channels => AnalysisTab::Habits,
                    AnalysisTab::Habits => AnalysisTab::Overview,
                };
                apply_analysis_hit(AnalysisHit::SelectTab(next), state, pool, tx, client).await;
            }
            KeyCode::BackTab => {
                let prev = match state.analysis_tab {
                    AnalysisTab::Overview => AnalysisTab::Habits,
                    AnalysisTab::Channels => AnalysisTab::Overview,
                    AnalysisTab::Habits => AnalysisTab::Channels,
                };
                apply_analysis_hit(AnalysisHit::SelectTab(prev), state, pool, tx, client).await;
            }
            KeyCode::Left | KeyCode::Char('h') => {
                let r = state.analysis_range.prev();
                apply_analysis_hit(AnalysisHit::SelectRange(r), state, pool, tx, client).await;
            }
            KeyCode::Right | KeyCode::Char('l') => {
                let r = state.analysis_range.next();
                apply_analysis_hit(AnalysisHit::SelectRange(r), state, pool, tx, client).await;
            }
            KeyCode::Char('o') => {
                apply_analysis_hit(AnalysisHit::ToggleYtSync, state, pool, tx, client).await;
            }
            KeyCode::Char('s') => {
                apply_analysis_hit(AnalysisHit::CycleChannelSort, state, pool, tx, client).await;
            }
            KeyCode::Char('b') => {
                apply_analysis_hit(AnalysisHit::BudgetDelta(-15), state, pool, tx, client).await;
            }
            KeyCode::Char('B') => {
                apply_analysis_hit(AnalysisHit::BudgetDelta(15), state, pool, tx, client).await;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.analysis_cursor = state.analysis_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = match state.analysis_tab {
                    AnalysisTab::Overview | AnalysisTab::Channels => {
                        state.analytics.top_channels.len()
                    }
                    AnalysisTab::Habits => state.analytics.recent_watch_log.len(),
                };
                if len > 0 {
                    state.analysis_cursor = (state.analysis_cursor + 1).min(len - 1);
                }
            }
            KeyCode::Enter => open_selected_analysis_row(state, pool, tx, client),
            KeyCode::Char('r') => open_analytics(state, pool).await,
            _ => {}
        },
        ActiveOverlay::Calendar => match code {
            KeyCode::Esc | KeyCode::Char('c') => state.overlay = ActiveOverlay::None,
            KeyCode::Left | KeyCode::Char('h') => {
                state.calendar_day_cursor = (state.calendar_day_cursor + 6) % 7;
                state.calendar_item_cursor = 0;
            }
            KeyCode::Right | KeyCode::Char('l') => {
                state.calendar_day_cursor = (state.calendar_day_cursor + 1) % 7;
                state.calendar_item_cursor = 0;
            }
            KeyCode::Char('[') | KeyCode::Char(']') => {
                let delta = if code == KeyCode::Char(']') { 1 } else { -1 };
                state.calendar_bounds = compute_week_bounds(
                    now_unix(),
                    state.calendar_tz_offset,
                    state.calendar_bounds.week_offset + delta,
                );
                state.calendar_item_cursor = 0;
            }
            KeyCode::Char('f') => {
                state.calendar_filter = state.calendar_filter.next();
                state.calendar_item_cursor = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.calendar_item_cursor = state.calendar_item_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                state.calendar_item_cursor = state.calendar_item_cursor.saturating_add(1);
            }
            KeyCode::Char('w') | KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('p') | KeyCode::Char('a') | KeyCode::Char('+') => {
                let pool_v = state.all_known_videos();
                let wl_ids: HashSet<String> = state.watch_later_sources.keys().cloned().collect();
                let buckets = bucket_videos_by_week(
                    &pool_v,
                    &state.calendar_bounds,
                    state.calendar_tz_offset,
                    &state.watched_ids,
                    &wl_ids,
                    state.calendar_filter,
                );
                if let Some(day_list) = buckets.get(&state.calendar_day_cursor) {
                    if let Some(entry) = day_list.get(state.calendar_item_cursor.min(day_list.len().saturating_sub(1))) {
                        let vid = entry.video.clone();
                        match code {
                            KeyCode::Char('w') => toggle_watch_later(&vid, state, pool, client).await,
                            KeyCode::Char('a') | KeyCode::Char('+') => pin_video_to_continue_watching(&vid, state, pool).await,
                            KeyCode::Char(' ') | KeyCode::Char('p') => {
                                state.overlay = ActiveOverlay::None;
                                start_nonblocking_playback(&vid, None, state, pool, tx, client).await;
                            }
                            _ => open_detail_for_video(vid, state, pool, tx, client),
                        }
                    }
                }
            }
            _ => {}
        },
        ActiveOverlay::Remote => match code {
            KeyCode::Esc | KeyCode::Char('m') => state.overlay = ActiveOverlay::None,
            KeyCode::Char('o') => {
                if let Some(ref handle) = state.remote_handle {
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg(&handle.url).spawn();
                    #[cfg(target_os = "linux")]
                    let _ = std::process::Command::new("xdg-open").arg(&handle.url).spawn();
                }
            }
            _ => {}
        },
        ActiveOverlay::Cast => match code {
            KeyCode::Esc | KeyCode::Char('C') => state.overlay = ActiveOverlay::None,
            KeyCode::Char('s') => {
                execute_hub_action(HubActionId::CastScan, state, pool, tx, client).await;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.cast_cursor = state.cast_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !state.cast_devices.is_empty() {
                    state.cast_cursor = (state.cast_cursor + 1).min(state.cast_devices.len() - 1);
                }
            }
            KeyCode::Enter => {
                if let (Some(dev), Some(vid)) = (
                    state.cast_devices.get(state.cast_cursor).cloned(),
                    state.active_selected_video(),
                ) {
                    let tx_cast = tx.clone();
                    let name = dev.name.clone();
                    let start_pos = state.progress_map.get(&vid.id).map(|(p, _)| *p).unwrap_or(0.0);
                    state.show_toast(format!("Resolving stream for {}...", name));
                    tokio::spawn(async move {
                        match resolve_tv_stream_url(&vid.id).await {
                            Ok(url) => match start_casting(&dev, &url, start_pos).await {
                                Ok(_) => {
                                    let _ = tx_cast.send(AppMessage::CastStarted(name)).await;
                                }
                                Err(e) => {
                                    let _ = tx_cast.send(AppMessage::CastFailed(e)).await;
                                }
                            },
                            Err(e) => {
                                let _ = tx_cast.send(AppMessage::CastFailed(e)).await;
                            }
                        }
                    });
                } else if state.cast_devices.is_empty() {
                    // Fallback: check youtube_watch_url diagnostic cleanly
                    let _ = youtube_watch_url("dQw4w9WgXcQ");
                }
            }
            _ => {}
        },
        ActiveOverlay::Proxy => {
            handle_proxy_modal_key(code, modifiers, state, tx);
        }
        ActiveOverlay::Download => {
            if matches!(code, KeyCode::Tab | KeyCode::BackTab) {
                state.download_modal_tab = (state.download_modal_tab + 1) % 2;
                return;
            }
            if state.download_modal_tab == 1 {
                let entries = state.offline_library_entries();
                match code {
                    KeyCode::Esc | KeyCode::Char('D') => {
                        state.overlay = ActiveOverlay::None;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.download_library_cursor =
                            state.download_library_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if !entries.is_empty() {
                            state.download_library_cursor =
                                (state.download_library_cursor + 1).min(entries.len() - 1);
                        }
                    }
                    KeyCode::Enter => {
                        if let Some((vid_id, path)) = entries.get(state.download_library_cursor) {
                            let fname = std::path::Path::new(path)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or(vid_id.as_str())
                                .to_string();
                            let v = VideoItem {
                                id: vid_id.clone(),
                                title: fname,
                                ..Default::default()
                            };
                            state.overlay = ActiveOverlay::None;
                            start_nonblocking_playback(&v, None, state, pool, tx, client).await;
                        }
                    }
                    KeyCode::Char('x') | KeyCode::Delete => {
                        if let Some((vid_id, path)) = entries.get(state.download_library_cursor) {
                            let _ = std::fs::remove_file(path);
                            state.offline_paths.remove(vid_id);
                            let _ = sqlx::query("DELETE FROM offline_downloads WHERE video_id = ?")
                                .bind(vid_id)
                                .execute(pool)
                                .await;
                            let rem = state.offline_library_entries().len();
                            if rem == 0 {
                                state.download_library_cursor = 0;
                            } else {
                                state.download_library_cursor =
                                    state.download_library_cursor.min(rem - 1);
                            }
                            state.show_toast("Deleted offline download");
                        }
                    }
                    _ => {}
                }
            } else if state.download_modal.step == crate::state::DownloadModalStep::Configure
                && !state.download_modal.video_id.is_empty()
            {
                let is_music = state.download_modal.kind == crate::state::DownloadMediaKind::Music;
                let max_cursor = if is_music { 3 } else { 4 };
                match code {
                    KeyCode::Esc => {
                        state.overlay = ActiveOverlay::None;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.download_modal.cursor =
                            state.download_modal.cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.download_modal.cursor =
                            (state.download_modal.cursor + 1).min(max_cursor);
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        if is_music {
                            match state.download_modal.cursor {
                                0 => {
                                    state.download_modal.music_format =
                                        state.download_modal.music_format.prev();
                                }
                                1 => {
                                    state.download_modal.music_bitrate =
                                        state.download_modal.music_bitrate.prev();
                                }
                                2 => {
                                    state.download_modal.embed_metadata =
                                        !state.download_modal.embed_metadata;
                                }
                                _ => {}
                            }
                        } else {
                            match state.download_modal.cursor {
                                0 => {
                                    state.download_modal.video_quality_idx =
                                        if state.download_modal.video_quality_idx == 0 {
                                            Quality::ALL.len() - 1
                                        } else {
                                            state.download_modal.video_quality_idx - 1
                                        };
                                }
                                1 => {
                                    state.download_modal.video_format =
                                        state.download_modal.video_format.prev();
                                }
                                2 => {
                                    state.download_modal.embed_subtitles =
                                        !state.download_modal.embed_subtitles;
                                }
                                3 => {
                                    state.download_modal.embed_chapters =
                                        !state.download_modal.embed_chapters;
                                }
                                _ => {}
                            }
                        }
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                        if is_music {
                            match state.download_modal.cursor {
                                0 => {
                                    state.download_modal.music_format =
                                        state.download_modal.music_format.next();
                                }
                                1 => {
                                    state.download_modal.music_bitrate =
                                        state.download_modal.music_bitrate.next();
                                }
                                2 => {
                                    state.download_modal.embed_metadata =
                                        !state.download_modal.embed_metadata;
                                }
                                _ => {}
                            }
                        } else {
                            match state.download_modal.cursor {
                                0 => {
                                    state.download_modal.video_quality_idx =
                                        (state.download_modal.video_quality_idx + 1)
                                            % Quality::ALL.len();
                                }
                                1 => {
                                    state.download_modal.video_format =
                                        state.download_modal.video_format.next();
                                }
                                2 => {
                                    state.download_modal.embed_subtitles =
                                        !state.download_modal.embed_subtitles;
                                }
                                3 => {
                                    state.download_modal.embed_chapters =
                                        !state.download_modal.embed_chapters;
                                }
                                _ => {}
                            }
                        }
                    }
                    KeyCode::Enter => {
                        launch_configured_download(state, pool, tx);
                    }
                    _ => {}
                }
            } else if code == KeyCode::Char('c') && !state.download_queue.is_empty() {
                let n = state.download_queue.len();
                state.download_queue.clear();
                state.show_toast(format!("Cleared {n} pending downloads from queue"));
            } else if matches!(code, KeyCode::Esc | KeyCode::Char('D')) {
                state.overlay = ActiveOverlay::None;
            }
        }
        ActiveOverlay::PlaylistPicker => {
            if state.playlist_picker.creating_new {
                match code {
                    KeyCode::Esc => {
                        state.playlist_picker.creating_new = false;
                        state.playlist_picker.new_name_input.clear();
                    }
                    KeyCode::Tab => {
                        state.playlist_picker.new_privacy_idx =
                            (state.playlist_picker.new_privacy_idx + 1) % 3;
                    }
                    KeyCode::Backspace => {
                        state.playlist_picker.new_name_input.pop();
                    }
                    KeyCode::Char(ch) if !modifiers.contains(KeyModifiers::CONTROL) => {
                        if state.playlist_picker.new_name_input.chars().count() < 80 {
                            state.playlist_picker.new_name_input.push(ch);
                        }
                    }
                    KeyCode::Enter => {
                        let title = state.playlist_picker.new_name_input.trim().to_string();
                        let privacy = state.playlist_picker.privacy_api_str().to_string();
                        let vid_opt = state
                            .playlist_picker
                            .video
                            .as_ref()
                            .map(|v| v.clean_id().to_string());
                        if title.is_empty() {
                            state.playlist_picker.status_msg =
                                Some("Enter a playlist name first.".into());
                        } else if let Some(sess) = state
                            .auth_vault
                            .active_account()
                            .filter(|s| s.capabilities().innertube_cookies)
                            .cloned()
                        {
                            state.playlist_picker.creating_new = false;
                            state.playlist_picker.new_name_input.clear();
                            state.playlist_picker.status_msg =
                                Some(format!("Creating playlist \"{title}\"..."));
                            let c = client.clone();
                            let tx_p = tx.clone();
                            let init_vids = vid_opt.clone().into_iter().collect::<Vec<_>>();
                            tokio::spawn(async move {
                                let (ok, msg) = match crate::api::innertube::create_youtube_playlist(
                                    &c, &sess, &title, &privacy, &init_vids,
                                )
                                .await
                                {
                                    Ok(_) => (true, format!("Created playlist \"{title}\"")),
                                    Err(e) => (false, format!("Create failed: {e}")),
                                };
                                let _ = tx_p
                                    .send(AppMessage::PlaylistActionDone {
                                        ok,
                                        message: msg,
                                        reload_for_video: vid_opt,
                                    })
                                    .await;
                            });
                        } else {
                            state.playlist_picker.creating_new = false;
                            state.playlist_picker.status_msg = Some(
                                "Sign in with YouTube cookies ([L]) to create playlists.".into(),
                            );
                        }
                    }
                    _ => {}
                }
            } else {
                match code {
                    KeyCode::Esc | KeyCode::Char('P') => {
                        state.overlay = state
                            .playlist_picker
                            .return_overlay
                            .take()
                            .unwrap_or(ActiveOverlay::None);
                        state.kitty_flush_needed = true;
                    }
                    KeyCode::Char('L') => {
                        state.playlist_picker.return_overlay = None;
                        state.overlay = ActiveOverlay::Login;
                        state.kitty_flush_needed = true;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.playlist_picker.cursor =
                            state.playlist_picker.cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let len = state.playlist_picker.playlists.len();
                        if len > 0 {
                            state.playlist_picker.cursor =
                                (state.playlist_picker.cursor + 1).min(len - 1);
                        }
                    }
                    KeyCode::Char('n') => {
                        state.playlist_picker.creating_new = true;
                        state.playlist_picker.new_name_input.clear();
                    }
                    KeyCode::Char(' ') | KeyCode::Enter => {
                        let idx = state.playlist_picker.cursor;
                        toggle_playlist_picker_item(idx, state, tx, client);
                    }
                    KeyCode::Delete | KeyCode::Backspace => {
                        let idx = state.playlist_picker.cursor;
                        if let (Some(pl), Some(sess)) = (
                            state.playlist_picker.playlists.get(idx).cloned(),
                            state.auth_vault.active_account().cloned(),
                        ) {
                            if pl.id == "WL" || pl.id == "LL" {
                                state.playlist_picker.status_msg =
                                    Some("Watch Later cannot be deleted.".into());
                            } else {
                                let vid_opt = state
                                    .playlist_picker
                                    .video
                                    .as_ref()
                                    .map(|v| v.clean_id().to_string());
                                let c = client.clone();
                                let tx_p = tx.clone();
                                state.playlist_picker.status_msg =
                                    Some(format!("Deleting \"{}\"...", pl.title));
                                tokio::spawn(async move {
                                    let (ok, msg) = match crate::api::innertube::delete_youtube_playlist(
                                        &c, &sess, &pl.id,
                                    )
                                    .await
                                    {
                                        Ok(()) => (true, format!("Deleted playlist \"{}\"", pl.title)),
                                        Err(e) => (false, format!("Delete failed: {e}")),
                                    };
                                    let _ = tx_p
                                        .send(AppMessage::PlaylistActionDone {
                                            ok,
                                            message: msg,
                                            reload_for_video: vid_opt,
                                        })
                                        .await;
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        ActiveOverlay::Update => {
            if matches!(code, KeyCode::Tab | KeyCode::BackTab) {
                state.update_modal_tab = (state.update_modal_tab + 1) % 2;
                state.update_modal_scroll = 0;
                state.kitty_flush_needed = true;
                return;
            }
            if state.update_modal_tab == 0 {
                let count = crate::ui::update_modal::UPDATE_MODAL_PREVIEW_COUNT;
                let target_preview = match code {
                    KeyCode::Char('1') if count >= 1 => Some(0),
                    KeyCode::Char('2') if count >= 2 => Some(1),
                    KeyCode::Char('3') if count >= 3 => Some(2),
                    KeyCode::Char('4') if count >= 4 => Some(3),
                    KeyCode::Char('5') if count >= 5 => Some(4),
                    KeyCode::Char('6') if count >= 6 => Some(5),
                    KeyCode::Char('7') if count >= 7 => Some(6),
                    KeyCode::Char('8') if count >= 8 => Some(7),
                    KeyCode::Char('9') if count >= 9 => Some(8),
                    KeyCode::Char('0') if count >= 10 => Some(9),
                    KeyCode::Left => Some((state.update_modal_preview_idx + count - 1) % count),
                    KeyCode::Right => Some((state.update_modal_preview_idx + 1) % count),
                    _ => None,
                };
                if let Some(next_idx) = target_preview {
                    if next_idx != state.update_modal_preview_idx {
                        state.update_modal_preview_idx = next_idx;
                        state.kitty_flush_needed = true;
                    }
                    return;
                }
            } else if matches!(code, KeyCode::Left | KeyCode::Right) {
                state.update_modal_tab = (state.update_modal_tab + 1) % 2;
                state.update_modal_scroll = 0;
                state.kitty_flush_needed = true;
                return;
            }
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    state.update_modal_scroll = state.update_modal_scroll.saturating_sub(1);
                    return;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    state.update_modal_scroll = state.update_modal_scroll.saturating_add(1);
                    return;
                }
                KeyCode::PageUp => {
                    state.update_modal_scroll = state.update_modal_scroll.saturating_sub(6);
                    return;
                }
                KeyCode::PageDown => {
                    state.update_modal_scroll = state.update_modal_scroll.saturating_add(6);
                    return;
                }
                _ => {}
            }
            let phase_opt = state.update_modal_phase.clone();
            match phase_opt {
                Some(crate::state::UpdateModalPhase::Available { info }) => match code {
                    KeyCode::Enter
                    | KeyCode::Char('u')
                    | KeyCode::Char('U')
                    | KeyCode::Char('y')
                    | KeyCode::Char('Y') => {
                        if !info.is_externally_managed() && !state.is_updating {
                            state.is_updating = true;
                            state.update_modal_phase =
                                Some(crate::state::UpdateModalPhase::Downloading {
                                    info: Some(info.clone()),
                                    progress_pct: 0.0,
                                    speed: "Connecting...".to_string(),
                                });
                            spawn_self_update(client.clone(), info, tx.clone());
                        }
                    }
                    KeyCode::Char('b') | KeyCode::Char('B') => {
                        if !info.is_externally_managed() && !state.is_updating {
                            state.is_updating = true;
                            spawn_self_update(client.clone(), info.clone(), tx.clone());
                            state.close_update_modal();
                            state.show_toast(format!(
                                "◈ Downloading Phaenna {} in background...",
                                info.latest_version
                            ));
                        }
                    }
                    KeyCode::Char('r') => {
                        execute_hub_action(HubActionId::CheckUpdates, state, pool, tx, client)
                            .await;
                    }
                    KeyCode::Esc | KeyCode::Char('q') => {
                        state.close_update_modal();
                    }
                    _ => {}
                },
                Some(crate::state::UpdateModalPhase::Downloading { .. }) => {
                    if matches!(
                        code,
                        KeyCode::Esc | KeyCode::Char('b') | KeyCode::Char('B') | KeyCode::Char('U')
                    ) {
                        state.close_update_modal();
                        state.show_toast("◈ Update download continuing quietly in background...");
                    }
                }
                Some(crate::state::UpdateModalPhase::RestartRequired { .. }) => match code {
                    KeyCode::Enter => {
                        state.auto_relaunch_at = None;
                        state.deferred_auto_relaunch = false;
                        state.should_relaunch = true;
                        state.should_quit = true;
                    }
                    KeyCode::Char('q') => {
                        state.auto_relaunch_at = None;
                        state.deferred_auto_relaunch = false;
                        state.should_relaunch = false;
                        state.should_quit = true;
                    }
                    KeyCode::Esc | KeyCode::Char('U') => {
                        let had_auto = state.auto_relaunch_at.is_some() || state.deferred_auto_relaunch;
                        state.close_update_modal();
                        if had_auto {
                            state.show_toast(
                                "Auto-relaunch cancelled — press [U] -> [Enter] anytime to relaunch.",
                            );
                        }
                    }
                    _ => {}
                },
                Some(crate::state::UpdateModalPhase::PostUpdateWelcome { .. }) => {
                    if matches!(
                        code,
                        KeyCode::Enter
                            | KeyCode::Esc
                            | KeyCode::Char(' ')
                            | KeyCode::Char('q')
                            | KeyCode::Char('U')
                    ) {
                        state.close_update_modal();
                    }
                }
                Some(crate::state::UpdateModalPhase::Failed { .. }) => {
                    if matches!(
                        code,
                        KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('U')
                    ) {
                        state.close_update_modal();
                    }
                }
                None => match code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        state.close_update_modal();
                    }
                    KeyCode::Char('r') => {
                        execute_hub_action(HubActionId::CheckUpdates, state, pool, tx, client)
                            .await;
                    }
                    KeyCode::Enter => {
                        if state.update_completed_version.is_some() {
                            state.auto_relaunch_at = None;
                            state.deferred_auto_relaunch = false;
                            state.should_relaunch = true;
                            state.should_quit = true;
                        } else if !state.is_updating {
                            if let Some(info) = state.available_update.clone() {
                                if !info.is_externally_managed() {
                                    state.is_updating = true;
                                    state.update_modal_phase =
                                        Some(crate::state::UpdateModalPhase::Downloading {
                                            info: Some(info.clone()),
                                            progress_pct: 0.0,
                                            speed: "Connecting...".to_string(),
                                        });
                                    spawn_self_update(client.clone(), info, tx.clone());
                                }
                            }
                        }
                    }
                    _ => {}
                },
            }
        }
        ActiveOverlay::ConfirmQuit => match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => state.should_quit = true,
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                state.overlay = ActiveOverlay::None;
            }
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                state.quit_confirm_yes = !state.quit_confirm_yes;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if state.quit_confirm_yes {
                    state.should_quit = true;
                } else {
                    state.overlay = ActiveOverlay::None;
                }
            }
            _ => {}
        },
        ActiveOverlay::ModePicker => match code {
            KeyCode::Left | KeyCode::Char('h') => state.mode_picker_lite = true,
            KeyCode::Right | KeyCode::Char('l') => state.mode_picker_lite = false,
            KeyCode::Tab | KeyCode::BackTab => state.mode_picker_lite = !state.mode_picker_lite,
            KeyCode::Char('1') => {
                state.config.ui_mode = crate::config::UiMode::Lite;
                state.config.ui_mode_chosen = true;
                let _ = state.config.save();
                sync_ui_mode_to_live_player(state);
                state.dismiss_mode_picker(Some(
                    "Sprout Mode enabled! Switch anytime in Settings [s].".to_string(),
                ));
            }
            KeyCode::Char('2') => {
                state.config.ui_mode = crate::config::UiMode::Pro;
                state.config.ui_mode_chosen = true;
                let _ = state.config.save();
                sync_ui_mode_to_live_player(state);
                state.dismiss_mode_picker(Some(
                    "Savage Mode enabled! Switch anytime in Settings [s].".to_string(),
                ));
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                state.config.ui_mode = if state.mode_picker_lite {
                    crate::config::UiMode::Lite
                } else {
                    crate::config::UiMode::Pro
                };
                state.config.ui_mode_chosen = true;
                let _ = state.config.save();
                sync_ui_mode_to_live_player(state);
                let mode_toast = format!(
                    "{} Mode enabled! Switch anytime in Settings [s].",
                    state.config.ui_mode.label()
                );
                state.dismiss_mode_picker(Some(mode_toast));
            }
            KeyCode::Esc => {
                state.config.ui_mode_chosen = true;
                let _ = state.config.save();
                state.dismiss_mode_picker(None);
            }
            _ => {}
        },
    }
}

fn open_login_modal(state: &mut AppState) {
    let has_popup_browser = cached_dependencies().popup_browser.is_some();
    state
        .login_ui
        .open_for_state(state.auth_vault.is_authenticated(), has_popup_browser);
    state.overlay = ActiveOverlay::Login;
}

async fn persist_auth_vault_and_cookies(state: &AppState, pool: &SqlitePool) {
    if let Ok(vpath) = Config::auth_vault_path() {
        let _ = state.auth_vault.save_to_path(&vpath);
    }
    if let Ok(cpath) = state.config.cookies_path() {
        let _ = state.auth_vault.sync_isolated_cookie_jar(&cpath);
    }
    if let Some(active) = state.auth_vault.active_account() {
        let _ = upsert_account(pool, &active.to_account_row(true)).await;
    } else {
        let _ = sqlx::query("UPDATE accounts SET is_active = 0")
            .execute(pool)
            .await;
    }
}

fn start_browser_popup_signin(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let catalog = cached_browser_catalog();
    let idx = state
        .login_ui
        .browser_selected_idx
        .min(catalog.len().saturating_sub(1));
    let selected = catalog[idx].clone();

    if selected.engine == BrowserSignInEngine::ExternalBrowserHelper {
        state.login_ui.browser_dropdown_open = false;
        state.login_ui.error_banner = None;
        state.login_ui.cookie_browser_hint = selected.ytdlp_hint.map(str::to_string);
        match open_url_in_specific_browser(&selected, GOOGLE_YOUTUBE_SERVICE_LOGIN_URL) {
            Ok(msg) => {
                state.login_ui.tab = LoginTab::CookieImport;
                state.login_ui.guide_scroll = 0;
                state.login_ui.status_banner = Some(msg);
            }
            Err(err) => {
                state.login_ui.tab = LoginTab::CookieImport;
                state.login_ui.guide_scroll = 0;
                state.login_ui.error_banner = Some(err);
            }
        }
        return;
    }

    let custom_bin = if selected.engine == BrowserSignInEngine::CustomBinary {
        let trimmed = state.login_ui.custom_browser_input.trim().to_string();
        if trimmed.is_empty() {
            state.login_ui.custom_browser_focused = true;
            state.login_ui.error_banner = Some(
                "Type a Chromium-based browser command name or executable path first, then press [Enter]."
                    .into(),
            );
            return;
        }
        Some(trimmed)
    } else {
        None
    };

    state.login_ui.reset_transient();
    state.login_ui.error_banner = None;
    state.login_ui.busy = true;
    state.login_ui.tab = LoginTab::BrowserPopup;
    state.login_ui.step = LoginStep::AwaitingBrowserPopup;
    state.login_ui.status_banner = Some(format!(
        "Launching isolated Google Sign-In popup via {}...",
        custom_bin.as_deref().unwrap_or(selected.name)
    ));

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    state.login_ui.cancel_tx = Some(cancel_tx);

    let c_clone = client.clone();
    let tx_clone = tx.clone();
    tokio::spawn(async move {
        let tx_status = tx_clone.clone();
        let res = run_browser_popup_google_signin_for(
            c_clone,
            selected,
            custom_bin,
            cancel_rx,
            move |launcher| {
                let _ = tx_status.try_send(AppMessage::AuthPopupReady { launcher });
            },
        )
        .await;
        match res {
            Ok(session) => {
                let _ = tx_clone.send(AppMessage::AuthSignedIn(session)).await;
            }
            Err(e) if e != "Sign-in cancelled" => {
                let _ = tx_clone.send(AppMessage::AuthFailed(e)).await;
            }
            Err(_) => {}
        }
    });
}

fn start_cookie_import_signin(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    if state.login_ui.busy {
        return;
    }
    let raw_path = state.login_ui.cookie_path_input.trim().to_string();
    if raw_path.is_empty() {
        state.login_ui.cookie_input_focused = true;
        state.login_ui.error_banner =
            Some("Enter a path to your exported Netscape cookies.txt file first.".into());
        return;
    }
    state.login_ui.reset_transient();
    state.login_ui.cookie_input_focused = false;
    state.login_ui.error_banner = None;
    state.login_ui.busy = true;
    state.login_ui.status_banner = Some(format!("Importing cookies from {raw_path}..."));

    let c_clone = client.clone();
    let tx_clone = tx.clone();
    tokio::spawn(async move {
        match import_cookies_from_file(&c_clone, &raw_path).await {
            Ok(session) => {
                let _ = tx_clone.send(AppMessage::AuthSignedIn(session)).await;
            }
            Err(e) => {
                let _ = tx_clone.send(AppMessage::AuthFailed(e)).await;
            }
        }
    });
}

fn start_oauth_pkce_signin(
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(creds) = resolve_oauth_client(&state.config.google_oauth) else {
        state.login_ui.error_banner = Some(
            "OAuth client not configured. Set [google_oauth] client_id in config.toml or PHAENNA_GOOGLE_CLIENT_ID."
                .into(),
        );
        return;
    };

    state.login_ui.reset_transient();
    state.login_ui.error_banner = None;
    state.login_ui.busy = true;
    state.login_ui.tab = LoginTab::OAuthPkce;
    state.login_ui.step = LoginStep::AwaitingOAuthPkce;
    state.login_ui.status_banner =
        Some("Starting local OAuth 2.0 PKCE loopback server...".into());

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    state.login_ui.cancel_tx = Some(cancel_tx);

    let c_clone = client.clone();
    let tx_clone = tx.clone();
    tokio::spawn(async move {
        let tx_status = tx_clone.clone();
        let res = run_oauth_pkce_signin(c_clone, creds, cancel_rx, move |url, opened_browser| {
            let _ = tx_status.try_send(AppMessage::AuthOAuthReady {
                url,
                opened_browser,
            });
        })
        .await;
        match res {
            Ok(session) => {
                let _ = tx_clone.send(AppMessage::AuthSignedIn(session)).await;
            }
            Err(e) if e != "Sign-in cancelled" => {
                let _ = tx_clone.send(AppMessage::AuthFailed(e)).await;
            }
            Err(_) => {}
        }
    });
}

async fn handle_login_overlay_key(
    code: KeyCode,
    modifiers: KeyModifiers,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    match state.login_ui.step {
        LoginStep::Hub => {
            // 1. Open Browser Selector Dropdown inside [2] Browser Popup
            if state.login_ui.tab == LoginTab::BrowserPopup && state.login_ui.browser_dropdown_open
            {
                let total = cached_browser_catalog().len();
                let last = total.saturating_sub(1);
                match code {
                    KeyCode::Esc => {
                        state.login_ui.browser_dropdown_open = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.login_ui.browser_dropdown_cursor =
                            state.login_ui.browser_dropdown_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.login_ui.browser_dropdown_cursor =
                            (state.login_ui.browser_dropdown_cursor + 1).min(last);
                    }
                    KeyCode::PageUp => {
                        state.login_ui.browser_dropdown_cursor =
                            state.login_ui.browser_dropdown_cursor.saturating_sub(8);
                    }
                    KeyCode::PageDown => {
                        state.login_ui.browser_dropdown_cursor =
                            (state.login_ui.browser_dropdown_cursor + 8).min(last);
                    }
                    KeyCode::Home => {
                        state.login_ui.browser_dropdown_cursor = 0;
                    }
                    KeyCode::End => {
                        state.login_ui.browser_dropdown_cursor = last;
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let picked = state.login_ui.browser_dropdown_cursor.min(last);
                        state.login_ui.browser_selected_idx = picked;
                        state.login_ui.browser_dropdown_open = false;
                        state.login_ui.error_banner = None;
                        if let Some(entry) = cached_browser_catalog().get(picked) {
                            state.login_ui.status_banner =
                                Some(format!("Selected browser: {}", entry.name));
                            if entry.engine == BrowserSignInEngine::CustomBinary
                                && state.login_ui.custom_browser_input.trim().is_empty()
                            {
                                state.login_ui.custom_browser_focused = true;
                            }
                        }
                    }
                    _ => {}
                }
                return;
            }

            // 2. Custom Browser Path typing mode inside [2] Browser Popup
            if state.login_ui.tab == LoginTab::BrowserPopup && state.login_ui.custom_browser_focused
            {
                match code {
                    KeyCode::Esc => {
                        state.login_ui.custom_browser_focused = false;
                    }
                    KeyCode::Enter => {
                        state.login_ui.custom_browser_focused = false;
                        start_browser_popup_signin(state, tx, client);
                    }
                    KeyCode::Backspace => {
                        state.login_ui.custom_browser_input.pop();
                    }
                    KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                        state.login_ui.custom_browser_input.clear();
                    }
                    KeyCode::Tab => {
                        state.login_ui.custom_browser_focused = false;
                        state.login_ui.tab = state.login_ui.tab.next();
                        state.login_ui.guide_scroll = 0;
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::BackTab => {
                        state.login_ui.custom_browser_focused = false;
                        state.login_ui.tab = state.login_ui.tab.prev();
                        state.login_ui.guide_scroll = 0;
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::Char(c)
                        if !modifiers.contains(KeyModifiers::CONTROL)
                            && !modifiers.contains(KeyModifiers::ALT) =>
                    {
                        state.login_ui.custom_browser_input.push(c);
                        state.login_ui.error_banner = None;
                    }
                    _ => {}
                }
                return;
            }

            // 3. Dedicated text-input mode inside [3] Cookie Import
            if state.login_ui.tab == LoginTab::CookieImport && state.login_ui.cookie_input_focused {
                match code {
                    KeyCode::Esc => {
                        state.login_ui.cookie_input_focused = false;
                    }
                    KeyCode::Enter => {
                        start_cookie_import_signin(state, tx, client);
                    }
                    KeyCode::Backspace => {
                        state.login_ui.cookie_path_input.pop();
                    }
                    KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                        state.login_ui.cookie_path_input.clear();
                    }
                    KeyCode::Tab => {
                        state.login_ui.cookie_input_focused = false;
                        state.login_ui.tab = state.login_ui.tab.next();
                        state.login_ui.guide_scroll = 0;
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::BackTab => {
                        state.login_ui.cookie_input_focused = false;
                        state.login_ui.tab = state.login_ui.tab.prev();
                        state.login_ui.guide_scroll = 0;
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::Char(c)
                        if !modifiers.contains(KeyModifiers::CONTROL)
                            && !modifiers.contains(KeyModifiers::ALT) =>
                    {
                        state.login_ui.cookie_path_input.push(c);
                        state.login_ui.error_banner = None;
                    }
                    _ => {}
                }
                return;
            }

            // Global modal & tab navigation keys
            match code {
                KeyCode::Esc | KeyCode::Char('L') => {
                    state.login_ui.reset_transient();
                    state.overlay = ActiveOverlay::None;
                    return;
                }
                KeyCode::Tab | KeyCode::Right => {
                    state.login_ui.tab = state.login_ui.tab.next();
                    state.login_ui.guide_scroll = 0;
                    state.login_ui.error_banner = None;
                    return;
                }
                KeyCode::BackTab | KeyCode::Left => {
                    state.login_ui.tab = state.login_ui.tab.prev();
                    state.login_ui.guide_scroll = 0;
                    state.login_ui.error_banner = None;
                    return;
                }
                KeyCode::Char('1') => {
                    state.login_ui.tab = LoginTab::Accounts;
                    state.login_ui.guide_scroll = 0;
                    state.login_ui.error_banner = None;
                    return;
                }
                KeyCode::Char('2') => {
                    state.login_ui.tab = LoginTab::BrowserPopup;
                    state.login_ui.guide_scroll = 0;
                    state.login_ui.error_banner = None;
                    return;
                }
                KeyCode::Char('3') => {
                    state.login_ui.tab = LoginTab::CookieImport;
                    state.login_ui.guide_scroll = 0;
                    state.login_ui.error_banner = None;
                    return;
                }
                KeyCode::Char('4') => {
                    state.login_ui.tab = LoginTab::OAuthPkce;
                    state.login_ui.guide_scroll = 0;
                    state.login_ui.error_banner = None;
                    return;
                }
                _ => {}
            }

            // Per-tab actions
            match state.login_ui.tab {
                LoginTab::Accounts => match code {
                    KeyCode::Char('+') | KeyCode::Char('a') => {
                        state.login_ui.tab = if cached_dependencies().popup_browser.is_some() {
                            LoginTab::BrowserPopup
                        } else {
                            LoginTab::CookieImport
                        };
                        state.login_ui.guide_scroll = 0;
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::Char('g') => {
                        if state.auth_vault.is_authenticated() {
                            state.auth_vault.switch_to_guest();
                            persist_auth_vault_and_cookies(state, pool).await;
                            reload_feeds_and_music_for_identity_change(state, pool, tx, client).await;
                            state.login_ui.status_banner = Some(
                                "Switched to Guest Mode (saved accounts preserved in vault)".into(),
                            );
                            state.show_toast("Guest Mode active — saved accounts kept");
                        } else {
                            state.login_ui.status_banner =
                                Some("Already browsing in Guest Mode".into());
                        }
                    }
                    KeyCode::Char('m') if state.auth_vault.is_authenticated() => {
                        cycle_active_brand_profile(state, pool, tx, client).await;
                    }
                    KeyCode::Char('r') if state.auth_vault.is_authenticated() => {
                        if let Some(acct) = state.auth_vault.active_account().cloned() {
                            if acct.sapisid().is_some() {
                                spawn_brand_profile_sync(acct, tx, client, true);
                            }
                        }
                        trigger_swr_feed_refreshes(state, pool, tx, client, true);
                        state.show_toast("Refreshing YouTube channels & shelves...");
                    }
                    KeyCode::Up | KeyCode::Char('k') if !state.auth_vault.accounts.is_empty() => {
                        state.login_ui.account_cursor =
                            state.login_ui.account_cursor.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') if !state.auth_vault.accounts.is_empty() => {
                        let max = state.auth_vault.accounts.len().saturating_sub(1);
                        state.login_ui.account_cursor =
                            (state.login_ui.account_cursor + 1).min(max);
                    }
                    KeyCode::Enter if !state.auth_vault.accounts.is_empty() => {
                        let idx = state
                            .login_ui
                            .account_cursor
                            .min(state.auth_vault.accounts.len().saturating_sub(1));
                        if let Some(acct) = state.auth_vault.accounts.get(idx).cloned() {
                            if state.auth_vault.set_active(&acct.account_id) {
                                let _ = set_active_account(pool, &acct.account_id).await;
                                persist_auth_vault_and_cookies(state, pool).await;
                                state.login_ui.status_banner =
                                    Some(format!("Switched active account to {}", acct.email));
                                reload_feeds_and_music_for_identity_change(state, pool, tx, client).await;
                                if acct.sapisid().is_some() && !acct.profiles_checked {
                                    spawn_brand_profile_sync(acct, tx, client, false);
                                }
                            }
                        }
                    }
                    KeyCode::Char('x') | KeyCode::Char('d')
                        if !state.auth_vault.accounts.is_empty() =>
                    {
                        let idx = state
                            .login_ui
                            .account_cursor
                            .min(state.auth_vault.accounts.len().saturating_sub(1));
                        if let Some(acct) = state.auth_vault.accounts.get(idx).cloned() {
                            state.auth_vault.remove_account(&acct.account_id);
                            let _ = delete_account(pool, &acct.account_id).await;
                            state.login_ui.account_cursor = state
                                .login_ui
                                .account_cursor
                                .min(state.auth_vault.accounts.len().saturating_sub(1));
                            persist_auth_vault_and_cookies(state, pool).await;
                            reload_feeds_and_music_for_identity_change(state, pool, tx, client).await;
                            state.login_ui.status_banner = Some(format!(
                                "Signed out and purged credentials for {}",
                                acct.email
                            ));
                            state.show_toast("Signed out & wiped Phaenna vault entry");
                        }
                    }
                    _ => {}
                },
                LoginTab::BrowserPopup => {
                    let total = cached_browser_catalog().len();
                    let last = total.saturating_sub(1);
                    match code {
                        KeyCode::Char(' ') | KeyCode::Char('b') => {
                            state.login_ui.browser_dropdown_cursor =
                                state.login_ui.browser_selected_idx.min(last);
                            state.login_ui.browser_dropdown_open = true;
                            state.login_ui.error_banner = None;
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            state.login_ui.browser_selected_idx =
                                state.login_ui.browser_selected_idx.saturating_sub(1);
                            state.login_ui.error_banner = None;
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            state.login_ui.browser_selected_idx =
                                (state.login_ui.browser_selected_idx + 1).min(last);
                            state.login_ui.error_banner = None;
                        }
                        KeyCode::Char('i') => {
                            if let Some(entry) = cached_browser_catalog()
                                .get(state.login_ui.browser_selected_idx.min(last))
                            {
                                if entry.engine == BrowserSignInEngine::CustomBinary {
                                    state.login_ui.custom_browser_focused = true;
                                    state.login_ui.error_banner = None;
                                }
                            }
                        }
                        KeyCode::Enter => {
                            start_browser_popup_signin(state, tx, client);
                        }
                        _ => {}
                    }
                }
                LoginTab::CookieImport => match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.login_ui.guide_scroll =
                            state.login_ui.guide_scroll.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.login_ui.guide_scroll =
                            (state.login_ui.guide_scroll + 1).min(18);
                    }
                    KeyCode::Char('i') => {
                        state.login_ui.cookie_input_focused = true;
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::Char(c @ ('/' | '~' | '.')) => {
                        state.login_ui.cookie_input_focused = true;
                        state.login_ui.cookie_path_input.push(c);
                        state.login_ui.error_banner = None;
                    }
                    KeyCode::Enter => {
                        if state.login_ui.cookie_path_input.trim().is_empty() {
                            state.login_ui.cookie_input_focused = true;
                            state.login_ui.error_banner = None;
                        } else {
                            start_cookie_import_signin(state, tx, client);
                        }
                    }
                    _ => {}
                },
                LoginTab::OAuthPkce => match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.login_ui.guide_scroll =
                            state.login_ui.guide_scroll.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        state.login_ui.guide_scroll =
                            (state.login_ui.guide_scroll + 1).min(20);
                    }
                    KeyCode::Enter => {
                        start_oauth_pkce_signin(state, tx, client);
                    }
                    _ => {}
                },
            }
        }
        LoginStep::AwaitingBrowserPopup | LoginStep::AwaitingOAuthPkce => match code {
            KeyCode::Esc => {
                let was_oauth = state.login_ui.step == LoginStep::AwaitingOAuthPkce;
                state.login_ui.back_to_hub();
                state.login_ui.status_banner = Some(if was_oauth {
                    "OAuth PKCE sign-in cancelled".into()
                } else {
                    "Browser sign-in cancelled".into()
                });
            }
            KeyCode::Char('L') => {
                state.login_ui.back_to_hub();
                state.overlay = ActiveOverlay::None;
            }
            _ => {}
        },
    }
}

async fn switch_terminal_video_engine(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(vid) = state.terminal_video.last_video.clone() else {
        return;
    };
    let resume_pos = if state.active_playback_pos > 1.0 {
        Some(state.active_playback_pos)
    } else {
        None
    };
    let next_mode = if state.terminal_video.is_gpu_overlay {
        crate::config::VideoDisplayMode::TerminalBoxAuto
    } else {
        crate::config::VideoDisplayMode::GpuSplitOverlay
    };
    state.config.video_display_mode = next_mode;
    let _ = state.config.save();
    state.kitty_flush_needed = true;
    state.show_toast(format!("Switching to {}...", next_mode.label()));
    start_nonblocking_playback_with_live_opts(
        &vid,
        resume_pos,
        false,
        false,
        false,
        state,
        pool,
        tx,
        client,
    )
    .await;
}

fn execute_terminal_video_menu_action(
    act: crate::state::TerminalVideoMenuAction,
    state: &mut AppState,
) {
    use crate::state::TerminalVideoMenuAction;
    match act {
        TerminalVideoMenuAction::TogglePlay => {
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::TogglePause);
            }
            state.kitty_flush_needed = true;
        }
        TerminalVideoMenuAction::SwitchEngine => {}
        TerminalVideoMenuAction::SetLayout(layout) => {
            state.terminal_video.layout = layout;
            state.terminal_video.custom_size = None;
            state.terminal_video.anchor_pos = None;
            state.kitty_flush_needed = true;
            state.show_toast(format!("Terminal Video: {}", layout.label()));
        }
        TerminalVideoMenuAction::SizePreset(pct) => {
            state.terminal_video.apply_preset(pct);
            state.kitty_flush_needed = true;
        }
        TerminalVideoMenuAction::Shrink => {
            state.terminal_video.step_size(-10);
            state.kitty_flush_needed = true;
        }
        TerminalVideoMenuAction::Grow => {
            state.terminal_video.step_size(10);
            state.kitty_flush_needed = true;
        }
        TerminalVideoMenuAction::Close => {
            if state.has_live_ipc() {
                state.send_player_cmd(PlayerCommand::Stop);
            }
            // Immediately invalidate active_session_id so any late PlaybackDone(old_sess)
            // from the dying mpv IPC task can NEVER collide with the next launched video!
            state.active_session_id = state.active_session_id.wrapping_add(1).max(1);
            state.active_playback_video_id = None;
            state.active_playback_title = None;
            state.active_playback_pos = 0.0;
            state.active_playback_dur = 0.0;
            state.reset_live_playback();
            state.terminal_video.stop_session();
            terminate_owned_player_processes();
            state.kitty_flush_needed = true;
            state.show_toast("Closed Terminal Video Box");
        }
    }
}

fn spawn_brand_profile_sync(
    mut acct: crate::services::auth::GoogleAccountSession,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
    manual: bool,
) {
    let c = client.clone();
    let tx_p = tx.clone();
    tokio::spawn(async move {
        let updated = discover_brand_profiles(&c, &mut acct).await;
        if updated || manual {
            let _ = tx_p
                .send(AppMessage::AuthProfilesSynced {
                    account_id: acct.account_id,
                    profiles: acct.profiles,
                    active_profile_page_id: acct.active_profile_page_id,
                    updated,
                    manual,
                })
                .await;
        }
    });
}

fn select_home_topic_chip(
    chip_idx: usize,
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    let Some(chip) = state.home_topic_chips.get(chip_idx).cloned() else {
        return;
    };
    state.active_home_chip = chip_idx;
    state.home_chip_generation = state.home_chip_generation.wrapping_add(1);
    let generation = state.home_chip_generation;
    state.loading_feeds.insert(RECOMMENDED.to_string());
    state.show_toast(format!("Home Topic: {}", chip.label));

    let sess = state.auth_vault.active_account().cloned();
    let client_clone = client.clone();
    let tx_clone = tx.clone();
    let p_clone = pool.clone();
    let id_gen = state.identity_gen.clone();
    let expected_gen = id_gen.load(std::sync::atomic::Ordering::Acquire);
    let cont_tok = chip.continuation.clone();

    tokio::spawn(async move {
        let watched_set = get_watched_ids(&p_clone).await.unwrap_or_default();
        if let Ok(page) =
            fetch_innertube_home_chip(&client_clone, sess.as_ref(), cont_tok.as_deref()).await
        {
            if id_gen.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            let overlay_watched: HashSet<&str> = page
                .watched_progress
                .iter()
                .filter(|(_, pct)| *pct >= 70)
                .map(|(id, _)| id.as_str())
                .collect();
            let items: Vec<VideoItem> = page
                .videos
                .into_iter()
                .filter(|v| {
                    !v.is_shorts()
                        && !watched_set.contains(&v.id)
                        && !watched_set.contains(v.clean_id())
                        && !overlay_watched.contains(v.id.as_str())
                        && !overlay_watched.contains(v.clean_id())
                })
                .collect();
            let _ = tx_clone
                .send(AppMessage::HomeTopicFeedLoaded {
                    generation,
                    chip_idx,
                    items,
                    continuation: page.continuation,
                })
                .await;
        }
    });
}

async fn reload_feeds_and_music_for_identity_change(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    // Bump identity generation so any in-flight feed/pagination task from the previous account is discarded.
    state
        .identity_gen
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);

    // Clear cached YouTube Music pages & user playlists so previous account never bleeds through.
    state.user_playlists = vec![crate::api::innertube::UserPlaylistSummary {
        id: "WL".to_string(),
        title: "Watch Later".to_string(),
        privacy: "PRIVATE".to_string(),
        contains_video: false,
    }];
    state.active_playlist_idx = 0;
    state.subs_live_focus = false;
    state.subs_live_cursor = 0;
    state.playlist_picker = crate::state::PlaylistPickerState::default();
    state.music.home_page = None;
    state.music.library_page = None;
    state.music.liked_page = None;
    state.music.browse_page = None;
    state.music.browse_stack.clear();
    state.music.liked_ids.clear();

    // Clear stale pagination tokens, exhausted-feed locks, loading flags, Home chips, Live Chat, and Shorts buffers across identity switches.
    invalidate_innertube_context_cache().await;
    state.live_chat.stop();
    state.loading_feeds.clear();
    state.feed_continuations.clear();
    state.exhausted_feeds.clear();
    state.home_topic_chips.clear();
    state.active_home_chip = 0;
    state.home_chip_generation = state.home_chip_generation.wrapping_add(1);
    state.is_fetching_more = false;
    state.pagination_progress = None;
    state.shorts_suggested.clear();
    state.shorts_subscribed.clear();

    // Clear SQLite cached personalized feeds so signed-out / Guest Mode never shows the previous account's videos.
    let _ = clear_feed_cache(
        pool,
        &[
            RECOMMENDED,
            SUBSCRIPTIONS,
            HISTORY,
            WATCH_LATER,
            SHORTS_SUGGESTED,
            SHORTS_SUBSCRIBED,
        ],
    )
    .await;

    // Clear in-memory personalized YouTube feeds so stale items from the previous channel disappear immediately.
    for (idx, (cat, vids)) in state.categories.iter_mut().enumerate() {
        if matches!(
            cat,
            Category::Recommended
                | Category::Shorts
                | Category::Subscriptions
                | Category::History
                | Category::WatchLater
        ) {
            vids.clear();
            if let Some(c) = state.category_cursors.get_mut(idx) {
                *c = 0;
            }
            if let Some(r) = state.grid_scroll_rows.get_mut(idx) {
                *r = 0;
            }
        }
    }
    state.kitty_flush_needed = true;

    trigger_swr_feed_refreshes(state, pool, tx, client, true);
    if state
        .categories
        .get(state.active_category)
        .is_some_and(|(c, _)| *c == Category::Music)
    {
        ensure_music_tab_loaded(state, tx, client);
    }
}

async fn cycle_active_brand_profile(
    state: &mut AppState,
    pool: &SqlitePool,
    tx: &mpsc::Sender<AppMessage>,
    client: &reqwest::Client,
) {
    // If cursor is pointing at a different linked account, activate it first so [m] works intuitively on any highlighted row.
    if !state.auth_vault.accounts.is_empty() {
        let idx = state
            .login_ui
            .account_cursor
            .min(state.auth_vault.accounts.len().saturating_sub(1));
        if let Some(target_id) = state.auth_vault.accounts.get(idx).map(|a| a.account_id.clone()) {
            if state.auth_vault.active_account_id.as_deref() != Some(target_id.as_str()) {
                let _ = state.auth_vault.set_active(&target_id);
                let _ = set_active_account(pool, &target_id).await;
            }
        }
    }

    let Some(acct) = state.auth_vault.active_account_mut() else {
        state.login_ui.status_banner = Some("Sign in first to switch YouTube brand profiles.".into());
        return;
    };

    if acct.profiles.is_empty() {
        if acct.sapisid().is_some() {
            let acct_clone = acct.clone();
            spawn_brand_profile_sync(acct_clone, tx, client, true);
            state.login_ui.status_banner = Some(
                "Checking YouTube for brand profiles...".into(),
            );
            state.show_toast("Syncing YouTube brand profiles...");
        } else {
            state.login_ui.status_banner = Some(
                "Brand profiles require YouTube cookies (Browser Popup or Cookie Import).".into(),
            );
        }
        return;
    }

    let next_label = match acct.cycle_profile() {
        Some(p) => match p.handle.as_deref() {
            Some(h) if !h.is_empty() && h != p.name => format!("{} ({h})", p.name),
            _ => p.name.clone(),
        },
        None => format!("{} (Personal)", acct.display_name),
    };
    persist_auth_vault_and_cookies(state, pool).await;
    let banner = format!("Switched YouTube channel to {next_label}");
    state.login_ui.status_banner = Some(banner.clone());
    state.show_toast(format!("{banner} · Refreshing feeds & Music..."));
    reload_feeds_and_music_for_identity_change(state, pool, tx, client).await;
}

/// Synchronize live `reqwest` clients, global `yt-dlp`/updater proxy registry, and the in-process
/// local HTTP->SOCKS5 bridge for `mpv` whenever `state.config.proxy` changes.
async fn sync_proxy_runtime(
    state: &mut AppState,
    client: &mut reqwest::Client,
    thumb_client: &mut reqwest::Client,
    socks_bridge: &mut Option<services::proxy::SocksToHttpBridge>,
    rebuild_clients: bool,
) {
    let cfg = state.config.proxy.clone();
    services::proxy::set_active_runtime_proxies(&cfg);

    if rebuild_clients {
        let (c, tc, warn) = services::proxy::build_http_clients(&cfg);
        *client = c;
        *thumb_client = tc;
        if let Some(w) = warn {
            state.proxy_modal.health = crate::state::ProxyHealthStatus::Error(w.clone());
            state.show_toast(format!("Proxy warning: {w}"));
        }
    }

    // Manage the in-process HTTP CONNECT -> SOCKS5 bridge for mpv when mpv routing uses SOCKS5
    let mpv_upstream = services::proxy::resolve_mpv_proxy_with_env(&cfg)
        .and_then(|raw| crate::config::parse_proxy_url(&raw, cfg.remote_dns).ok());

    match mpv_upstream {
        Some(parsed) if parsed.protocol.is_socks5() => {
            let key = parsed.to_uri(true);
            let timeout = Duration::from_millis(cfg.connect_timeout_ms.clamp(1500, 30_000));
            let needs_restart = socks_bridge
                .as_ref()
                .map(|b| !b.matches(&key, cfg.bridge_port, timeout))
                .unwrap_or(true);
            if needs_restart {
                *socks_bridge = None;
                match services::proxy::SocksToHttpBridge::start(
                    parsed.clone(),
                    cfg.bridge_port,
                    timeout,
                )
                .await
                {
                    Ok(bridge) => {
                        state.proxy_modal.bridge_addr = Some(bridge.local_addr().to_string());
                        *socks_bridge = Some(bridge);
                    }
                    Err(e) if cfg.bridge_port != 0 => {
                        // Fall back to an ephemeral localhost port so mpv still tunnels safely
                        match services::proxy::SocksToHttpBridge::start(parsed, 0, timeout).await {
                            Ok(bridge) => {
                                state.proxy_modal.bridge_addr =
                                    Some(bridge.local_addr().to_string());
                                *socks_bridge = Some(bridge);
                                state.show_toast(format!(
                                    "Bridge port {} busy — auto-bound on {}",
                                    cfg.bridge_port,
                                    state.proxy_modal.bridge_addr.as_deref().unwrap_or("")
                                ));
                            }
                            Err(_) => {
                                state.proxy_modal.bridge_addr = None;
                                state.proxy_modal.health =
                                    crate::state::ProxyHealthStatus::Error(e.clone());
                                state.show_toast(format!("mpv bridge error: {e}"));
                            }
                        }
                    }
                    Err(e) => {
                        state.proxy_modal.bridge_addr = None;
                        state.proxy_modal.health =
                            crate::state::ProxyHealthStatus::Error(e.clone());
                        state.show_toast(format!("mpv bridge error: {e}"));
                    }
                }
            } else if let Some(ref b) = socks_bridge {
                state.proxy_modal.bridge_addr = Some(b.local_addr().to_string());
            }
        }
        _ => {
            *socks_bridge = None;
            state.proxy_modal.bridge_addr = None;
        }
    }
}

/// Resolve the `--http-proxy=...` URL to pass to `mpv`:
/// uses the local HTTP->SOCKS5 bridge for SOCKS5 upstreams, or the direct HTTP/HTTPS proxy URL.
fn resolve_mpv_http_proxy_arg(state: &AppState) -> Option<String> {
    let cfg = &state.config.proxy;
    if !cfg.enabled || !cfg.scope.includes_mpv() {
        return None;
    }
    if let Some(ref baddr) = state.proxy_modal.bridge_addr {
        return Some(format!("http://{baddr}"));
    }
    let raw = services::proxy::resolve_mpv_proxy_with_env(cfg)?;
    let parsed = crate::config::parse_proxy_url(&raw, cfg.remote_dns).ok()?;
    if parsed.protocol.is_socks5() {
        None
    } else {
        Some(parsed.to_uri(true))
    }
}

fn invalidate_proxy_test(state: &mut AppState) {
    state.proxy_modal.test_generation = state.proxy_modal.test_generation.wrapping_add(1);
    state.proxy_modal.is_testing = false;
    state.proxy_modal.health = crate::state::ProxyHealthStatus::Idle;
}

fn trigger_proxy_test(state: &mut AppState, tx: &mpsc::Sender<AppMessage>) {
    state.proxy_modal.test_generation = state.proxy_modal.test_generation.wrapping_add(1);
    let gen = state.proxy_modal.test_generation;
    state.proxy_modal.is_testing = true;
    let cfg = state.config.proxy.clone();
    let tx_t = tx.clone();
    tokio::spawn(async move {
        let result = services::proxy::test_proxy_connection(&cfg).await;
        let _ = tx_t
            .send(AppMessage::ProxyTestDone {
                generation: gen,
                result,
            })
            .await;
    });
}

fn apply_proxy_preset(
    state: &mut AppState,
    preset: &crate::config::ProxyPreset,
    tx: &mpsc::Sender<AppMessage>,
) {
    if state.config.proxy.apply_raw_url(preset.url).is_ok() {
        state.config.proxy.username.clear();
        state.config.proxy.password.clear();
        state.config.proxy.enabled = true;
        let _ = state.config.save();
        invalidate_proxy_test(state);
        state.show_toast(format!(
            "Preset applied: {} ({}) · testing...",
            preset.name, preset.url
        ));
        trigger_proxy_test(state, tx);
    }
}

fn trigger_proxy_auto_detect(state: &mut AppState, tx: &mpsc::Sender<AppMessage>) {
    if state.proxy_modal.is_detecting {
        return;
    }
    state.proxy_modal.is_detecting = true;
    let remote_dns = state.config.proxy.remote_dns;
    let tx_d = tx.clone();
    tokio::spawn(async move {
        let candidates = services::proxy::auto_detect_proxies(remote_dns).await;
        let _ = tx_d
            .send(AppMessage::ProxyAutoDetectDone { candidates })
            .await;
    });
}

fn apply_pasted_proxy_uri(state: &mut AppState, raw: &str, tx: &mpsc::Sender<AppMessage>) {
    match state.config.proxy.apply_raw_url(raw) {
        Ok(()) => {
            if !state.config.proxy.url.is_empty() {
                state.config.proxy.enabled = true;
            }
            let _ = state.config.save();
            state.proxy_modal.health = crate::state::ProxyHealthStatus::Idle;
            state.show_toast(format!(
                "◈ Proxy set: {} · testing...",
                state.config.proxy.redacted_display_url()
            ));
            trigger_proxy_test(state, tx);
        }
        Err(e) => {
            state.proxy_modal.health = crate::state::ProxyHealthStatus::Error(e.clone());
            state.show_toast(format!("Invalid proxy URI: {e}"));
        }
    }
}

fn commit_proxy_modal_edit(state: &mut AppState, tx: &mpsc::Sender<AppMessage>) {
    use crate::state::ProxyModalTab;
    let buf = state.proxy_modal.edit_buf.trim().to_string();
    state.proxy_modal.editing = false;
    state.proxy_modal.edit_buf.clear();

    let tab = state.proxy_modal.tab;
    let cursor = state.proxy_modal.active_cursor();
    let mut should_test = false;

    match (tab, cursor) {
        (ProxyModalTab::Quick, 2) => {
            if buf.is_empty() {
                state.config.proxy.url.clear();
                state.config.proxy.enabled = false;
            } else {
                match state.config.proxy.apply_raw_url(&buf) {
                    Ok(()) => {
                        state.config.proxy.enabled = true;
                        should_test = true;
                    }
                    Err(e) => {
                        state.proxy_modal.health =
                            crate::state::ProxyHealthStatus::Error(e.clone());
                        state.show_toast(format!("Invalid proxy address: {e}"));
                        return;
                    }
                }
            }
        }
        (ProxyModalTab::Manual, 2) => {
            // Host
            if buf.is_empty() || buf.chars().any(char::is_whitespace) {
                state.show_toast("Invalid proxy host");
                return;
            }
            let proto = state.config.proxy.protocol();
            let port = state.config.proxy.port();
            state.config.proxy.set_structured(proto, &buf, port);
            should_test = state.config.proxy.enabled;
        }
        (ProxyModalTab::Manual, 3) => {
            // Port
            match buf.parse::<u16>() {
                Ok(p) if p > 0 => {
                    let proto = state.config.proxy.protocol();
                    let host = state.config.proxy.host();
                    state.config.proxy.set_structured(proto, &host, p);
                    should_test = state.config.proxy.enabled;
                }
                _ => {
                    state.show_toast("Port must be a number between 1 and 65535");
                    return;
                }
            }
        }
        (ProxyModalTab::Manual, 4) => {
            // Username
            state.config.proxy.username = buf;
            should_test = state.config.proxy.enabled;
        }
        (ProxyModalTab::Manual, 5) => {
            // Password
            state.config.proxy.password = buf;
            should_test = state.config.proxy.enabled;
        }
        (ProxyModalTab::Manual, 7) => {
            // mpv Proxy Override
            if buf.is_empty() {
                state.config.proxy.mpv_url.clear();
            } else {
                match crate::config::normalize_proxy_url(&buf, state.config.proxy.remote_dns) {
                    Ok(norm) => state.config.proxy.mpv_url = norm,
                    Err(e) => {
                        state.show_toast(format!("Invalid mpv override URI: {e}"));
                        return;
                    }
                }
            }
        }
        (ProxyModalTab::Manual, 9) => {
            // no_proxy bypass list
            state.config.proxy.no_proxy = if buf.is_empty() {
                crate::config::default_no_proxy()
            } else {
                buf
            };
        }
        (ProxyModalTab::Manual, 10) => {
            // Local bridge port (0 = Auto)
            match buf.parse::<u16>() {
                Ok(p) => state.config.proxy.bridge_port = p,
                Err(_) => {
                    state.show_toast("Bridge port must be 0 (Auto) or 1..65535");
                    return;
                }
            }
        }
        (ProxyModalTab::Manual, 11) => {
            // Connect timeout ms
            match buf.parse::<u64>() {
                Ok(ms) if (1500..=30_000).contains(&ms) => {
                    state.config.proxy.connect_timeout_ms = ms;
                }
                _ => {
                    state.show_toast("Timeout must be between 1500 and 30000 ms");
                    return;
                }
            }
        }
        _ => {}
    }

    invalidate_proxy_test(state);
    let _ = state.config.save();
    if should_test {
        trigger_proxy_test(state, tx);
    }
}

fn handle_proxy_modal_key(
    code: KeyCode,
    modifiers: KeyModifiers,
    state: &mut AppState,
    tx: &mpsc::Sender<AppMessage>,
) {
    use crate::state::{ProxyHealthStatus, ProxyModalTab};

    // Inline text editing mode
    if state.proxy_modal.editing {
        match code {
            KeyCode::Esc => {
                state.proxy_modal.editing = false;
                state.proxy_modal.edit_buf.clear();
            }
            KeyCode::Enter => {
                commit_proxy_modal_edit(state, tx);
            }
            KeyCode::Backspace => {
                state.proxy_modal.edit_buf.pop();
            }
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                state.proxy_modal.edit_buf.clear();
            }
            KeyCode::Char(c) if !modifiers.contains(KeyModifiers::CONTROL) => {
                state.proxy_modal.edit_buf.push(c);
            }
            _ => {}
        }
        return;
    }

    match code {
        KeyCode::Esc => {
            state.overlay = ActiveOverlay::None;
            state.kitty_flush_needed = true;
        }
        KeyCode::Tab | KeyCode::BackTab => {
            state.proxy_modal.tab = match state.proxy_modal.tab {
                ProxyModalTab::Quick => ProxyModalTab::Manual,
                ProxyModalTab::Manual => ProxyModalTab::Quick,
            };
        }
        KeyCode::Up | KeyCode::Char('k') => {
            let cur = state.proxy_modal.active_cursor_mut();
            *cur = cur.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let max = state.proxy_modal.active_row_count().saturating_sub(1);
            let cur = state.proxy_modal.active_cursor_mut();
            *cur = (*cur + 1).min(max);
        }
        KeyCode::Char('a') => {
            trigger_proxy_auto_detect(state, tx);
        }
        KeyCode::Char('t') => {
            trigger_proxy_test(state, tx);
        }
        KeyCode::Char('v') => {
            if let Some(clip) = services::platform::read_clipboard_text() {
                apply_pasted_proxy_uri(state, &clip, tx);
            } else {
                state.show_toast("Clipboard empty — copy a proxy URI or press [Enter] to type");
            }
        }
        KeyCode::Char('p') => {
            let presets = crate::config::PROXY_PRESETS;
            let idx = state.proxy_modal.preset_idx % presets.len();
            let preset = presets[idx];
            state.proxy_modal.preset_idx = (idx + 1) % presets.len();
            apply_proxy_preset(state, &preset, tx);
        }
        KeyCode::Char('r') if state.proxy_modal.tab == ProxyModalTab::Manual => {
            state.config.proxy = crate::config::ProxyConfig::default();
            invalidate_proxy_test(state);
            state.proxy_modal.last_detected_source = None;
            let _ = state.config.save();
            state.show_toast("Proxy configuration reset to defaults");
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            let tab = state.proxy_modal.tab;
            let cur = state.proxy_modal.active_cursor();
            match (tab, cur) {
                // Row 0 in both tabs: Enable Proxy toggle
                (_, 0) => {
                    state.config.proxy.enabled = !state.config.proxy.enabled;
                    let _ = state.config.save();
                    if state.config.proxy.enabled {
                        invalidate_proxy_test(state);
                        if !state.config.proxy.url.trim().is_empty()
                            || state.config.proxy.follow_system_env
                        {
                            trigger_proxy_test(state, tx);
                        } else {
                            state.show_toast("Proxy ON — press [a] Auto-Detect or set an address");
                        }
                    } else {
                        invalidate_proxy_test(state);
                        state.show_toast("Proxy OFF (reverted to direct connections)");
                    }
                }
                // Quick Tab rows
                (ProxyModalTab::Quick, 1) => {
                    state.config.proxy.scope = state.config.proxy.scope.next();
                    let _ = state.config.save();
                }
                (ProxyModalTab::Quick, 2) => {
                    state.proxy_modal.edit_buf = state.config.proxy.redacted_display_url();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Quick, 3) => {
                    state.config.proxy.remote_dns = !state.config.proxy.remote_dns;
                    let proto = if state.config.proxy.protocol().is_socks5() {
                        if state.config.proxy.remote_dns {
                            crate::config::ProxyProtocol::Socks5h
                        } else {
                            crate::config::ProxyProtocol::Socks5
                        }
                    } else {
                        state.config.proxy.protocol()
                    };
                    if !state.config.proxy.url.trim().is_empty() {
                        let host = state.config.proxy.host();
                        let port = state.config.proxy.port();
                        state.config.proxy.set_structured(proto, &host, port);
                    }
                    let _ = state.config.save();
                }
                // Manual (Pro) Tab rows
                (ProxyModalTab::Manual, 1) => {
                    let next_proto = state.config.proxy.protocol().next();
                    let host = state.config.proxy.host();
                    let port = state.config.proxy.port();
                    state.config.proxy.set_structured(next_proto, &host, port);
                    state.proxy_modal.health = ProxyHealthStatus::Idle;
                    let _ = state.config.save();
                }
                (ProxyModalTab::Manual, 2) => {
                    state.proxy_modal.edit_buf = state.config.proxy.host();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 3) => {
                    state.proxy_modal.edit_buf = state.config.proxy.port().to_string();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 4) => {
                    state.proxy_modal.edit_buf = state.config.proxy.username.clone();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 5) => {
                    state.proxy_modal.edit_buf = state.config.proxy.password.clone();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 6) => {
                    state.config.proxy.scope = state.config.proxy.scope.next();
                    let _ = state.config.save();
                }
                (ProxyModalTab::Manual, 7) => {
                    state.proxy_modal.edit_buf = state.config.proxy.mpv_url.clone();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 8) => {
                    state.config.proxy.ytdlp_route = state.config.proxy.ytdlp_route.next();
                    let _ = state.config.save();
                }
                (ProxyModalTab::Manual, 9) => {
                    state.proxy_modal.edit_buf = state.config.proxy.no_proxy.clone();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 10) => {
                    state.proxy_modal.edit_buf = state.config.proxy.bridge_port.to_string();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 11) => {
                    state.proxy_modal.edit_buf = state.config.proxy.connect_timeout_ms.to_string();
                    state.proxy_modal.editing = true;
                }
                (ProxyModalTab::Manual, 12) => {
                    state.config.proxy.follow_system_env = !state.config.proxy.follow_system_env;
                    state.proxy_modal.health = ProxyHealthStatus::Idle;
                    let _ = state.config.save();
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod ghostty_protocol_tests {
    use super::should_force_ghostty_kitty;

    #[test]
    fn test_ghostty_kitty_override_detects_libghostty_and_guards_multiplexers() {
        assert!(should_force_ghostty_kitty(Some("ghostty"), Some("xterm-256color"), false, false));
        assert!(should_force_ghostty_kitty(Some("Ghostty"), None, false, false));
        assert!(should_force_ghostty_kitty(None, Some("xterm-ghostty"), false, false));
        assert!(!should_force_ghostty_kitty(Some("WezTerm"), Some("xterm-256color"), false, false));
        assert!(!should_force_ghostty_kitty(None, Some("xterm-256color"), false, false));
        // Must NOT force raw Kitty escapes when running inside tmux or GNU screen
        assert!(!should_force_ghostty_kitty(Some("ghostty"), Some("xterm-ghostty"), true, false));
        assert!(!should_force_ghostty_kitty(Some("ghostty"), Some("xterm-ghostty"), false, true));
    }

    #[test]
    fn test_konsole_detection_version_gating_and_protocol_resolution() {
        use super::{
            is_konsole_terminal, konsole_supports_hd_inline, parse_konsole_version,
            resolve_effective_graphics_protocol,
        };
        use crate::config::TerminalGraphicsProtocol;
        use ratatui_image::picker::ProtocolType;

        assert_eq!(parse_konsole_version(Some("240802")), Some(240802));
        assert_eq!(parse_konsole_version(Some("  ")), None);

        // Modern Konsole (>= 22.04) -> cell-locked Konsole HD (Iterm2)
        assert!(is_konsole_terminal(Some("240802"), Some("/Sessions/1"), None, false, false));
        assert!(konsole_supports_hd_inline(Some("240802")));
        assert_eq!(
            resolve_effective_graphics_protocol(
                TerminalGraphicsProtocol::Auto,
                ProtocolType::Kitty,
                true,
                Some("240802"),
                false,
            ),
            (ProtocolType::Iterm2, true)
        );

        // Legacy Konsole (< 22.04) -> safe Halfblocks fallback
        assert!(!konsole_supports_hd_inline(Some("211203")));
        assert_eq!(
            resolve_effective_graphics_protocol(
                TerminalGraphicsProtocol::Auto,
                ProtocolType::Kitty,
                true,
                Some("211203"),
                false,
            ),
            (ProtocolType::Halfblocks, false)
        );

        // Multiplexer guard (tmux / screen) must not treat session as raw Konsole
        assert!(!is_konsole_terminal(Some("240802"), Some("/Sessions/1"), None, true, false));
        assert!(!is_konsole_terminal(Some("240802"), Some("/Sessions/1"), None, false, true));

        // Explicit user Settings overrides always take precedence
        assert_eq!(
            resolve_effective_graphics_protocol(
                TerminalGraphicsProtocol::Halfblocks,
                ProtocolType::Iterm2,
                true,
                Some("240802"),
                false,
            ),
            (ProtocolType::Halfblocks, false)
        );
        assert_eq!(
            resolve_effective_graphics_protocol(
                TerminalGraphicsProtocol::Sixel,
                ProtocolType::Iterm2,
                true,
                Some("240802"),
                false,
            ),
            (ProtocolType::Sixel, false)
        );
        assert_eq!(
            resolve_effective_graphics_protocol(
                TerminalGraphicsProtocol::KonsoleIterm2,
                ProtocolType::Halfblocks,
                false,
                None,
                false,
            ),
            (ProtocolType::Iterm2, true)
        );
    }
}

#[cfg(test)]
mod recommendation_feedback_tests {
    use super::{apply_video_feedback_shortcut, undo_last_feed_hide};
    use crate::config::Config;
    use crate::db::cache::VideoItem;
    use crate::state::{AppState, Category};

    fn recommended_videos() -> Vec<VideoItem> {
        vec![
            VideoItem {
                id: "vid_chan_a_01".into(),
                title: "First from Channel A".into(),
                uploader: Some("Channel A".into()),
                channel_id: Some("UC_CHANNEL_A".into()),
                ..Default::default()
            },
            VideoItem {
                id: "vid_chan_a_02".into(),
                title: "Second from Channel A".into(),
                uploader: Some("Channel A".into()),
                channel_id: Some("UC_CHANNEL_A".into()),
                ..Default::default()
            },
            VideoItem {
                id: "vid_chan_b_01".into(),
                title: "First from Channel B".into(),
                uploader: Some("Channel B".into()),
                channel_id: Some("UC_CHANNEL_B".into()),
                ..Default::default()
            },
        ]
    }

    #[tokio::test]
    async fn test_not_interested_shortcut_removes_only_selected_video() {
        let pool = crate::db::init(":memory:").await.unwrap();
        let mut state = AppState::new(Config::default());
        let idx = state
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Recommended)
            .unwrap();
        state.active_category = idx;
        state.categories[idx].1 = recommended_videos();
        state.category_cursors[idx] = 0;

        let client = reqwest::Client::new();
        apply_video_feedback_shortcut(false, &mut state, &pool, &client).await;

        let remaining = state.current_filtered_videos();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|v| v.id != "vid_chan_a_01"));
        assert!(state.dismissed_video_ids.contains("vid_chan_a_01"));
        assert!(state.muted_channel_keys.is_empty());
        assert!(state.toast.as_ref().unwrap().0.contains("saved locally"));
        let persisted = crate::db::user::get_dismissed_video_ids(&pool).await.unwrap();
        assert!(persisted.contains("vid_chan_a_01"));
    }

    #[tokio::test]
    async fn test_not_interested_plus_dont_recommend_removes_channel_and_persists_mute_and_undo() {
        let pool = crate::db::init(":memory:").await.unwrap();
        let mut state = AppState::new(Config::default());
        let idx = state
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Recommended)
            .unwrap();
        state.active_category = idx;
        state.categories[idx].1 = recommended_videos();
        state.category_cursors[idx] = 0;

        let client = reqwest::Client::new();
        apply_video_feedback_shortcut(true, &mut state, &pool, &client).await;

        let remaining = state.current_filtered_videos();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "vid_chan_b_01");
        assert!(state.dismissed_video_ids.contains("vid_chan_a_01"));
        assert!(state.muted_channel_keys.contains("id:UC_CHANNEL_A"));
        let persisted = crate::db::user::get_muted_channel_keys(&pool).await.unwrap();
        assert!(persisted.contains("id:UC_CHANNEL_A"));

        // Pressing [u] undoes both the video dismissal and channel mute in memory + SQLite.
        assert!(undo_last_feed_hide(&mut state, &pool).await);
        let restored = state.current_filtered_videos();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored[0].id, "vid_chan_a_01");
        assert!(state.dismissed_video_ids.is_empty());
        assert!(state.muted_channel_keys.is_empty());
        assert!(crate::db::user::get_dismissed_video_ids(&pool).await.unwrap().is_empty());
        assert!(crate::db::user::get_muted_channel_keys(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_shorts_unknown_uploader_guard_does_not_mute_all_unknown_shorts() {
        let pool = crate::db::init(":memory:").await.unwrap();
        let mut state = AppState::new(Config::default());
        let idx = state
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Shorts)
            .unwrap();
        state.active_category = idx;
        state.shorts_suggested = vec![
            VideoItem {
                id: "short_anon_01".into(),
                title: "Short One".into(),
                is_short_flag: true,
                ..Default::default()
            },
            VideoItem {
                id: "short_anon_02".into(),
                title: "Short Two".into(),
                is_short_flag: true,
                ..Default::default()
            },
        ];
        state.sync_active_shorts_list();
        state.category_cursors[idx] = 0;

        let client = reqwest::Client::new();
        apply_video_feedback_shortcut(true, &mut state, &pool, &client).await;

        // Only the selected Short is dismissed; sibling Short without uploader stays intact!
        let remaining = state.current_filtered_videos();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "short_anon_02");
        assert!(state.muted_channel_keys.is_empty());
        assert!(crate::db::user::get_muted_channel_keys(&pool).await.unwrap().is_empty());
    }
}
