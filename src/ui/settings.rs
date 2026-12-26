//! Split-Deck Fuzzy Feature Command Hub (`s` / `,`) powered by `SkimMatcherV2`.

use crate::state::{
    settings_modal_rect_for, AppState, SettingsDropdownState, SettingsHit,
};
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubActionId {
    UiModeSwitch,
    QualityPreset,
    AutoFullscreen,
    PipMode,
    NetworkMode,
    ProxyConfig,
    ForceIpv4,
    AutoAbrDownshift,
    SponsorBlockMode,
    VideoShaders,
    PerformanceMode,
    DynamicGovernor,
    OrganicGrain,
    InstallShaderPack,
    SubtitlesEnabled,
    OsMediaControls,
    GpuBackend,
    ArabicShaping,
    SubtitlePreset,
    SubtitleCollisionGuard,
    AmbilightBorders,
    ShowMembersOnlyVideos,
    SponsorCatSponsor,
    SponsorCatIntro,
    SponsorCatOutro,
    SponsorCatSelfPromo,
    SponsorCatInteraction,
    SponsorCatFiller,
    GridCardSize,
    ThumbnailStyle,
    TerminalGraphics,
    ModalProportion,
    VideoDisplayMode,
    ThemePalette,
    RemoteQrModal,
    CastScan,
    GoogleAccountHub,
    UploadRadar,
    AnalysisDashboard,
    CheckUpdates,
    WhatsNewNotes,
    ReportIssue,
    AutoUpdateMode,
}

#[derive(Debug, Clone)]
pub struct HubItem {
    pub id: HubActionId,
    pub category: &'static str,
    pub label: &'static str,
    pub keywords: &'static str,
    pub badge: String,
    pub description: &'static str,
}

fn short_quality_badge(q: crate::config::Quality) -> &'static str {
    use crate::config::Quality;
    match q {
        Quality::Best => "Auto (4K)",
        Quality::P2160 => "4K UHD",
        Quality::P1440 => "1440p",
        Quality::P1080 => "1080p",
        Quality::P720 => "720p",
        Quality::P480 => "480p",
        Quality::P360 => "360p",
        Quality::AudioOnly => "Audio Only",
    }
}

fn short_proxy_badge(state: &AppState) -> String {
    let cfg = &state.config.proxy;
    if !cfg.enabled {
        return "[ OFF ]".to_string();
    }
    let proto = cfg.protocol_badge();
    match &state.proxy_modal.health {
        crate::state::ProxyHealthStatus::Connected { latency_ms, .. } => {
            format!("[ ON · {proto} · {latency_ms}ms ]")
        }
        crate::state::ProxyHealthStatus::Error(_) => format!("[ {proto} · ERR ]"),
        crate::state::ProxyHealthStatus::Idle => format!("[ ON · {proto} ]"),
    }
}

fn short_network_badge(n: crate::config::NetworkMode) -> &'static str {
    use crate::config::NetworkMode;
    match n {
        NetworkMode::Normal => "Full Speed",
        NetworkMode::CongestedWifi => "Slow Wi-Fi",
        NetworkMode::UltraSaver => "Data Saver",
    }
}

fn short_governor_badge(g: crate::config::DynamicGovernorMode) -> &'static str {
    use crate::config::DynamicGovernorMode;
    match g {
        DynamicGovernorMode::Auto => "Auto · Smart",
        DynamicGovernorMode::CoolGuard => "Cool Guard",
        DynamicGovernorMode::MaxLocked => "Max Locked",
        DynamicGovernorMode::Off => "Off",
    }
}

fn short_grain_badge(g: crate::config::OrganicGrainTier) -> &'static str {
    use crate::config::OrganicGrainTier;
    match g {
        OrganicGrainTier::Off => "Off",
        OrganicGrainTier::Subtle => "Subtle",
        OrganicGrainTier::Cinema => "Cinema",
    }
}

fn short_perf_badge(p: crate::config::PerformanceMode) -> &'static str {
    use crate::config::PerformanceMode;
    match p {
        PerformanceMode::Swift => "Swift",
        PerformanceMode::Efficient => "Eco",
        PerformanceMode::Balanced => "Balanced",
        PerformanceMode::Quality => "Quality",
        PerformanceMode::Manual => "Custom",
    }
}

/// Truncate plain text cleanly on a word boundary (never chopping mid-word).
fn fit_word_boundary(text: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if text.chars().count() <= max_w {
        return text.to_string();
    }
    if max_w <= 2 {
        return text.chars().take(max_w).collect();
    }
    let budget = max_w - 1; // reserve 1 col for '…'
    let prefix: String = text.chars().take(budget).collect();
    let trimmed = if let Some(sp) = prefix.rfind(' ') {
        if sp >= budget / 2 {
            prefix[..sp].trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '(' | '/' | '·' | '-'))
        } else {
            prefix.trim_end()
        }
    } else {
        prefix.trim_end()
    };
    format!("{trimmed}…")
}

/// Truncate bracketed badges like `[ Foo Bar ▾ ]` while ALWAYS preserving the closing `▾ ]` or `]`.
fn fit_bracket_badge(badge: &str, max_w: usize) -> String {
    if badge.chars().count() <= max_w {
        return badge.to_string();
    }
    if max_w < 6 {
        return crate::ui::bidi::truncate_to_width(badge, max_w);
    }
    let (prefix, inner, suffix) = if let Some(rest) = badge.strip_prefix("[ ") {
        if let Some(mid) = rest.strip_suffix(" ▾ ]") {
            ("[ ", mid, " ▾ ]")
        } else if let Some(mid) = rest.strip_suffix(" ]") {
            ("[ ", mid, " ]")
        } else {
            return fit_word_boundary(badge, max_w);
        }
    } else {
        return fit_word_boundary(badge, max_w);
    };
    let chrome = prefix.chars().count() + suffix.chars().count();
    let inner_budget = max_w.saturating_sub(chrome);
    if inner_budget <= 2 {
        return crate::ui::bidi::truncate_to_width(badge, max_w);
    }
    format!("{prefix}{}{suffix}", fit_word_boundary(inner, inner_budget))
}

pub fn get_hub_items(state: &AppState) -> Vec<HubItem> {
    let cfg = &state.config;
    if cfg.ui_mode.is_lite() {
        return vec![
            HubItem {
                id: HubActionId::UiModeSwitch,
                category: "APPEARANCE & MODE",
                label: "Interface Mode",
                keywords: "sprout savage lite pro simple mode interface beginner advanced",
                badge: format!("[ {} ▾ ]", cfg.ui_mode.label()),
                description: "Switch between Sprout (relaxed, clean presets) and Savage (full 5-page studio and all power controls).",
            },
            HubItem {
                id: HubActionId::PerformanceMode,
                category: "PLAYBACK",
                label: "Performance & Heat Preset",
                keywords: "eco balanced quality battery cool smooth heat preset",
                badge: format!("[ {} ▾ ]", short_perf_badge(cfg.performance_mode)),
                description: "Choose Eco (cool & quiet), Balanced (everyday), or Quality (sharpest picture).",
            },
            HubItem {
                id: HubActionId::QualityPreset,
                category: "PLAYBACK",
                label: "Default Video Resolution",
                keywords: "resolution quality 4k 1440p 1080p 720p 480p audio",
                badge: format!("[ {} ▾ ]", short_quality_badge(cfg.quality)),
                description: "Pick the maximum video resolution to stream by default.",
            },
            HubItem {
                id: HubActionId::SubtitlesEnabled,
                category: "PLAYBACK",
                label: "Subtitles by Default",
                keywords: "subtitles captions language text",
                badge: if cfg.subtitles_enabled { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
                description: "Show subtitles automatically when starting a video (you can still press 'c' anytime while watching).",
            },
            #[cfg(target_os = "linux")]
            HubItem {
                id: HubActionId::OsMediaControls,
                category: "PLAYBACK",
                label: "OS Media Controls (MPRIS)",
                keywords: "mpris dbus media keys lock screen playerctl audio player desktop metadata",
                badge: if cfg.os_media_controls { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
                description: "Expose playback controls, track metadata, and cover art to your desktop environment, lock screen, and media keys.",
            },
            HubItem {
                id: HubActionId::GpuBackend,
                category: "PLAYBACK",
                label: "Video Backend (GPU API)",
                keywords: "gpu api backend vulkan opengl wayland hyprland crash window safe video",
                badge: format!("[ {} ▾ ]", cfg.gpu_backend.label()),
                description: "Choose Auto, Vulkan, OpenGL, or Safe Wayland if video windows close immediately on Linux/Hyprland.",
            },
            HubItem {
                id: HubActionId::ArabicShaping,
                category: "APPEARANCE & MODE",
                label: "Arabic & RTL Text Shaping",
                keywords: "arabic rtl connected cursive lyrics karaoke bidi font harfbuzz persian urdu",
                badge: format!("[ {} ▾ ]", cfg.arabic_text_shaping.label()),
                description: "Render seamless connected Arabic lyrics via HarfBuzz graphics, native terminal BiDi, or classic text cells.",
            },
            HubItem {
                id: HubActionId::AutoFullscreen,
                category: "PLAYBACK",
                label: "Start Videos in Fullscreen",
                keywords: "fullscreen theater big screen",
                badge: if cfg.auto_fullscreen { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
                description: "Open videos directly in fullscreen. Press [f] or [Esc] to exit fullscreen anytime.",
            },
            HubItem {
                id: HubActionId::VideoDisplayMode,
                category: "PLAYBACK",
                label: "Video Display Mode",
                keywords: "video display terminal box inline kitty tct halfblock resize window mpv",
                badge: format!("[ {} ▾ ]", cfg.video_display_mode.short_label()),
                description: "Play videos in an external GPU window or inside a movable, resizable box right inside Phaenna's terminal interface.",
            },
            HubItem {
                id: HubActionId::SponsorBlockMode,
                category: "PLAYBACK",
                label: "Auto-Skip Sponsors & Intros",
                keywords: "skip sponsor intro outro ads",
                badge: format!("[ {} ▾ ]", cfg.sponsorblock_mode.label()),
                description: "Automatically jump past sponsor segments, intros, and outros in videos.",
            },
            HubItem {
                id: HubActionId::SponsorCatSponsor,
                category: "PLAYBACK",
                label: "  SB: Sponsor",
                keywords: "sponsorblock sponsor paid promotion ad read skip",
                badge: format!("[ {} ]", cfg.effective_sponsor_policy("sponsor").label()),
                description: "Paid sponsorships & ad reads (cycling switches SponsorBlock to Custom).",
            },
            HubItem {
                id: HubActionId::SponsorCatIntro,
                category: "PLAYBACK",
                label: "  SB: Intro / Intermission",
                keywords: "sponsorblock intro intermission opening animation skip",
                badge: format!("[ {} ]", cfg.effective_sponsor_policy("intro").label()),
                description: "Opening animations & intermission pauses.",
            },
            HubItem {
                id: HubActionId::SponsorCatOutro,
                category: "PLAYBACK",
                label: "  SB: Outro / Endcards",
                keywords: "sponsorblock outro endcard credits skip",
                badge: format!("[ {} ]", cfg.effective_sponsor_policy("outro").label()),
                description: "Ending credits and YouTube endcard screens.",
            },
            HubItem {
                id: HubActionId::SponsorCatSelfPromo,
                category: "PLAYBACK",
                label: "  SB: Self-Promotion",
                keywords: "sponsorblock selfpromo merch channel plug skip",
                badge: format!("[ {} ]", cfg.effective_sponsor_policy("selfpromo").label()),
                description: "Unpaid merch, Patreon, and channel self-promotion.",
            },
            HubItem {
                id: HubActionId::SponsorCatInteraction,
                category: "PLAYBACK",
                label: "  SB: Interaction Prompts",
                keywords: "sponsorblock interaction subscribe like bell reminder skip",
                badge: format!("[ {} ]", cfg.effective_sponsor_policy("interaction").label()),
                description: "Like, comment, and subscribe reminder segments.",
            },
            HubItem {
                id: HubActionId::SponsorCatFiller,
                category: "PLAYBACK",
                label: "  SB: Filler / Tangent",
                keywords: "sponsorblock filler tangent jokes off topic skip",
                badge: format!("[ {} ]", cfg.effective_sponsor_policy("filler").label()),
                description: "Tangential jokes or filler scenes unrelated to the main topic.",
            },
            HubItem {
                id: HubActionId::ThemePalette,
                category: "APPEARANCE & MODE",
                label: "Color Theme",
                keywords: "theme color dark palette look",
                badge: format!("[ {} ▾ ]", crate::ui::theme::THEMES[cfg.theme_index % crate::ui::theme::THEMES.len()].name),
                description: "Pick your favorite color theme for Phaenna.",
            },
            HubItem {
                id: HubActionId::ShowMembersOnlyVideos,
                category: "APPEARANCE & MODE",
                label: "Show Members-Only Videos",
                keywords: "members only paid join sponsor perk home feed hide filter",
                badge: if cfg.show_members_only_videos { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
                description: "Include paid channel members-only videos in the Home Feed (hidden by default).",
            },
            HubItem {
                id: HubActionId::GridCardSize,
                category: "APPEARANCE & MODE",
                label: "Video Grid Size",
                keywords: "grid size cards thumbnails large compact",
                badge: format!("[ {} ▾ ]", cfg.grid_card_size.short_badge()),
                description: "Switch between larger thumbnails or more videos visible on screen.",
            },
            HubItem {
                id: HubActionId::ThumbnailStyle,
                category: "APPEARANCE & MODE",
                label: "Thumbnail Quality & Style",
                keywords: "thumbnail quality style retro pixel mid hd lofi halfblock aesthetic",
                badge: format!("[ {} ▾ ]", cfg.thumbnail_style.label()),
                description: "Pick Full HD, Retro Crisp (Mid pixel-art), Retro Lo-Fi, or Classic Half-Block terminal thumbnails.",
            },
            HubItem {
                id: HubActionId::TerminalGraphics,
                category: "APPEARANCE & MODE",
                label: "Terminal Graphics",
                keywords: "terminal graphics protocol konsole kitty ghostty sixel iterm2 halfblock image render kde",
                badge: if cfg.terminal_graphics_protocol == crate::config::TerminalGraphicsProtocol::Auto
                    && state.is_konsole
                {
                    if state.use_konsole_cell_iterm2 {
                        "[ Auto · Konsole HD ▾ ]".to_string()
                    } else {
                        "[ Auto · Half-Block ▾ ]".to_string()
                    }
                } else {
                    format!("[ {} ▾ ]", cfg.terminal_graphics_protocol.label())
                },
                description: "Choose how thumbnails render in your terminal (Auto detects Kitty, Ghostty, and KDE Konsole HD automatically).",
            },
            HubItem {
                id: HubActionId::ModalProportion,
                category: "APPEARANCE & MODE",
                label: "Popup & Studio Size",
                keywords: "modal popup studio settings size proportion compact fitted balanced classic macos kitty spacing dead space",
                badge: format!("[ {} ▾ ]", cfg.modal_proportion.label()),
                description: "Control how Playback Studio and Settings size on large displays (e.g. macOS Kitty / 4K). Switch to Classic anytime to restore legacy v2.5 frames.",
            },
            HubItem {
                id: HubActionId::GoogleAccountHub,
                category: "ACCOUNT & UPDATES",
                label: "YouTube Account & Sign-In",
                keywords: "account login sign in google subscriptions history",
                badge: if state.auth_vault.is_authenticated() { "[ Signed In ]".to_string() } else { "[ Guest ]".to_string() },
                description: "Sign in to sync your subscriptions, watch history, and YouTube Music library.",
            },
            HubItem {
                id: HubActionId::ProxyConfig,
                category: "NETWORK & PROXY",
                label: "Proxy & Tunnel (App + mpv)",
                keywords: "proxy socks socks5 http tunnel vpn v2ray clash tor mpv bypass auto",
                badge: short_proxy_badge(state),
                description: "Route Phaenna and mpv through a SOCKS5 or HTTP proxy with 1-click Auto-Detect or manual pro controls.",
            },
            HubItem {
                id: HubActionId::CheckUpdates,
                category: "ACCOUNT & UPDATES",
                label: "Check for Updates",
                keywords: "update upgrade latest version",
                badge: if state.available_update.is_some() { "[ Update Ready ]".to_string() } else { "[ Check Now ]".to_string() },
                description: "Check if a newer version of Phaenna is available.",
            },
            HubItem {
                id: HubActionId::WhatsNewNotes,
                category: "ACCOUNT & UPDATES",
                label: "What's New & Shoutouts",
                keywords: "whats new release notes changelog shoutouts credits",
                badge: format!("[ v{} ]", crate::services::updater::short_version()),
                description: "Read what changed in this update and see community shoutouts.",
            },
            HubItem {
                id: HubActionId::ReportIssue,
                category: "ACCOUNT & UPDATES",
                label: "Report a Bug / Export Logs",
                keywords: "bug report issue log logs debug crash ticket github support",
                badge: "[ Export & Report ]".to_string(),
                description: "Save a privacy-scrubbed diagnostic log file, copy summary, and open a pre-filled GitHub Issue.",
            },
            HubItem {
                id: HubActionId::AutoUpdateMode,
                category: "ACCOUNT & UPDATES",
                label: "Automatic Updates",
                keywords: "auto update startup check",
                badge: if !cfg.update.check_on_startup {
                    "[ Off ]".to_string()
                } else if cfg.update.auto_install {
                    "[ Auto-Install ]".to_string()
                } else {
                    "[ Notify Me ]".to_string()
                },
                description: "Choose whether Phaenna checks for updates on startup or installs them automatically.",
            },
        ];
    }

    vec![
        HubItem {
            id: HubActionId::UiModeSwitch,
            category: "▶ PLAYBACK & STREAMING",
            label: "Interface Mode",
            keywords: "sprout savage lite pro simple mode interface beginner advanced",
            badge: format!("[ {} ▾ ]", cfg.ui_mode.label()),
            description: "Switch between Savage (full 5-page studio & all controls) and Sprout (relaxed, clean presets).",
        },
        HubItem {
            id: HubActionId::QualityPreset,
            category: "▶ PLAYBACK & STREAMING",
            label: "Default Quality & Codec",
            keywords: "quality 4k 1440p 1080p 720p audio codec format",
            badge: format!("[ {} ▾ ]", short_quality_badge(cfg.quality)),
            description: "Select preferred stream cap (Best/4K60 down to Audio Only).",
        },
        HubItem {
            id: HubActionId::VideoDisplayMode,
            category: "▶ PLAYBACK & STREAMING",
            label: "Video Display Mode",
            keywords: "video display terminal box inline kitty tct halfblock resize window mpv",
            badge: format!("[ {} ▾ ]", cfg.video_display_mode.short_label()),
            description: "Play in a native GPU mpv window or inside a resizable in-terminal box (Kitty Crisp, Retro Mid Pixel, or Universal Half-Block).",
        },
        HubItem {
            id: HubActionId::AutoFullscreen,
            category: "▶ PLAYBACK & STREAMING",
            label: "Auto-Fullscreen on Launch",
            keywords: "fullscreen auto launch cinema theater max screen",
            badge: if cfg.auto_fullscreen { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Automatically launch videos in fullscreen mode (and syncs active mpv immediately). Pressing [f] or [Esc] inside mpv exits anytime.",
        },
        HubItem {
            id: HubActionId::PipMode,
            category: "▶ PLAYBACK & STREAMING",
            label: "Picture-in-Picture (PiP)",
            keywords: "pip picture in picture float floating mini corner ontop work",
            badge: if state.live_playback.pip_mode || cfg.auto_pip { "[ ON · Float ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Pin a borderless 16:9 floating mpv window in the corner above all apps so you can watch & work simultaneously ([p] toggle, [P] corner in mpv).",
        },
        HubItem {
            id: HubActionId::NetworkMode,
            category: "▶ PLAYBACK & STREAMING",
            label: "Network & Wi-Fi Resilience",
            keywords: "network wifi buffer slow congested saver cache bandwidth",
            badge: format!("[ {} ▾ ]", short_network_badge(cfg.network_mode)),
            description: "Cycle Normal, Congested Wi-Fi (720p30 + 120s readahead + disk cache), or Ultra Saver (480p30).",
        },
        HubItem {
            id: HubActionId::ForceIpv4,
            category: "▶ PLAYBACK & STREAMING",
            label: "Force IPv4 Stream Routing",
            keywords: "ipv4 route dns cdn wifi timeout",
            badge: if cfg.force_ipv4 { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Bypass congested ISP IPv6 YouTube CDN routes by forcing IPv4 in yt-dlp.",
        },
        HubItem {
            id: HubActionId::AutoAbrDownshift,
            category: "▶ PLAYBACK & STREAMING",
            label: "Auto-ABR Stall Downshift",
            keywords: "abr adaptive bitrate downshift stall buffer auto quality",
            badge: if cfg.auto_abr_downshift { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Automatically step down video resolution mid-stream via mpv IPC if shared Wi-Fi stalls.",
        },
        HubItem {
            id: HubActionId::SponsorBlockMode,
            category: "▶ PLAYBACK & STREAMING",
            label: "SponsorBlock Auto-Skip",
            keywords: "sponsorblock skip sponsor intro outro selfpromo chapters",
            badge: format!("[ {} ▾ ]", cfg.sponsorblock_mode.label()),
            description: "Automatically seek past sponsor reads, intros, outros, and interaction prompts.",
        },
        HubItem {
            id: HubActionId::SponsorCatSponsor,
            category: "▶ PLAYBACK & STREAMING",
            label: "  SB: Sponsor",
            keywords: "sponsorblock sponsor paid promotion ad read skip",
            badge: format!("[ {} ]", cfg.effective_sponsor_policy("sponsor").label()),
            description: "Cycle Auto-Skip / Notify Only / Ignore for paid sponsor segments.",
        },
        HubItem {
            id: HubActionId::SponsorCatIntro,
            category: "▶ PLAYBACK & STREAMING",
            label: "  SB: Intro / Intermission",
            keywords: "sponsorblock intro intermission opening animation skip",
            badge: format!("[ {} ]", cfg.effective_sponsor_policy("intro").label()),
            description: "Cycle Auto-Skip / Notify Only / Ignore for intro animations.",
        },
        HubItem {
            id: HubActionId::SponsorCatOutro,
            category: "▶ PLAYBACK & STREAMING",
            label: "  SB: Outro / Endcards",
            keywords: "sponsorblock outro endcard credits skip",
            badge: format!("[ {} ]", cfg.effective_sponsor_policy("outro").label()),
            description: "Cycle Auto-Skip / Notify Only / Ignore for outro/endcard sections.",
        },
        HubItem {
            id: HubActionId::SponsorCatSelfPromo,
            category: "▶ PLAYBACK & STREAMING",
            label: "  SB: Self-Promotion",
            keywords: "sponsorblock selfpromo merch channel plug skip",
            badge: format!("[ {} ]", cfg.effective_sponsor_policy("selfpromo").label()),
            description: "Cycle Auto-Skip / Notify Only / Ignore for unpaid merch/channel plugs.",
        },
        HubItem {
            id: HubActionId::SponsorCatInteraction,
            category: "▶ PLAYBACK & STREAMING",
            label: "  SB: Interaction Prompts",
            keywords: "sponsorblock interaction subscribe like bell reminder skip",
            badge: format!("[ {} ]", cfg.effective_sponsor_policy("interaction").label()),
            description: "Cycle Auto-Skip / Notify Only / Ignore for like & subscribe reminders.",
        },
        HubItem {
            id: HubActionId::SponsorCatFiller,
            category: "▶ PLAYBACK & STREAMING",
            label: "  SB: Filler / Tangent",
            keywords: "sponsorblock filler tangent jokes off topic skip",
            badge: format!("[ {} ]", cfg.effective_sponsor_policy("filler").label()),
            description: "Cycle Auto-Skip / Notify Only / Ignore for off-topic filler tangents.",
        },
        #[cfg(target_os = "linux")]
        HubItem {
            id: HubActionId::OsMediaControls,
            category: "▶ PLAYBACK & STREAMING",
            label: "OS Media Controls (MPRIS)",
            keywords: "mpris dbus media keys lock screen playerctl audio player desktop metadata",
            badge: if cfg.os_media_controls { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Expose playback controls, track metadata, and cover art to your desktop environment, lock screen, and media keys.",
        },
        HubItem {
            id: HubActionId::GpuBackend,
            category: "▶ PLAYBACK & STREAMING",
            label: "Video Backend (GPU API)",
            keywords: "gpu api backend vulkan opengl wayland hyprland crash window safe video",
            badge: format!("[ {} ▾ ]", cfg.gpu_backend.label()),
            description: "Persistent mpv GPU API & Wayland compatibility profile (Auto, Vulkan, OpenGL, or Safe Wayland).",
        },
        HubItem {
            id: HubActionId::ArabicShaping,
            category: "APPEARANCE & DISPLAY",
            label: "Arabic & RTL Text Shaping",
            keywords: "arabic rtl connected cursive lyrics karaoke bidi font harfbuzz persian urdu",
            badge: format!("[ {} ▾ ]", cfg.arabic_text_shaping.label()),
            description: "Switch between HarfBuzz connected Arabic lyrics canvas, native terminal BiDi, or classic TUI text cells.",
        },
        HubItem {
            id: HubActionId::VideoShaders,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "4K Shaders & Upscaling",
            keywords: "shader glsl sharpen rcas upscale 4k deblock chroma quality video super resolution mastering",
            badge: format!("[ {} ▾ ]", cfg.shader_mode.short_label()),
            description: "Cycle Reference 4K Studio (bilateral deblock + 4:4:4 chroma + 2x RCAS), Neural Cinema, or Anime4K.",
        },
        HubItem {
            id: HubActionId::PerformanceMode,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Playback Performance Mode",
            keywords: "performance efficient balanced quality eco ram memory cache battery thermal gpu",
            badge: format!("[ {} ▾ ]", short_perf_badge(cfg.performance_mode)),
            description: "Switch Efficient (Cool Battery), Balanced (4:4:4 Cool), Quality (Adaptive Uncompressed 4K), or Custom.",
        },
        HubItem {
            id: HubActionId::DynamicGovernor,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Thermal & Speed Governor",
            keywords: "governor thermal heat cpu gpu auto cool battery smart cadence bpp dynamic",
            badge: format!("[ {} ▾ ]", short_governor_badge(cfg.effective_mastering().governor_mode)),
            description: "Automatically adapts shader deblock, deband, 120Hz cadence & thermal step-down to live stream BPP & device headroom.",
        },
        HubItem {
            id: HubActionId::OrganicGrain,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Film Micro-Grain",
            keywords: "grain film uncompressed banding texture detail master pts organic",
            badge: format!("[ {} ▾ ]", short_grain_badge(cfg.effective_mastering().organic_grain)),
            description: "Cycle PTS-seeded midtone micro-grain (OFF / Subtle Studio / Cinema Film) for uncompressed-grade texture & zero 8-bit banding.",
        },
        HubItem {
            id: HubActionId::InstallShaderPack,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Shader Pack (ArtCNN + SSIM)",
            keywords: "artcnn ssim downscaler neural cnn download shader 4k upscale light fast install c4f16 sync",
            badge: if crate::services::shaders::shader_pack_installed() {
                "[ INSTALLED ]".to_string()
            } else {
                "[ Sync / Download ]".to_string()
            },
            description: "Auto-synced FP16 ArtCNN-C4F16 neural upscaler + SSimDownscaler (press Enter to re-sync).",
        },
        HubItem {
            id: HubActionId::SubtitlesEnabled,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Enable Subtitles / Captions",
            keywords: "subtitles captions cc enable toggle",
            badge: if cfg.subtitles_enabled { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Automatically load preferred captions when launching playback.",
        },
        HubItem {
            id: HubActionId::SubtitlePreset,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Subtitle Typography Preset",
            keywords: "subtitle font style preset studio netflix gold oled",
            badge: format!("[ {} ▾ ]", cfg.subtitle_style.preset.label()),
            description: "Switch curated libass font/border/shadow/backdrop styling presets.",
        },
        HubItem {
            id: HubActionId::SubtitleCollisionGuard,
            category: "VIDEO & SUBTITLE MASTERING",
            label: "Subtitle Collision Guard",
            keywords: "subtitle collision signage an8 overlap",
            badge: if cfg.subtitle_style.collision_avoidance { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Prevent dialogue lines from colliding with on-screen ASS signage.",
        },
        HubItem {
            id: HubActionId::AmbilightBorders,
            category: "VISUALS & THEMING",
            label: "Dynamic Thumbnail Ambilight",
            keywords: "ambilight glow border color extract theme",
            badge: if cfg.ambilight_enabled { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Sample HSV dominant hues from focused thumbnails to tint active frames.",
        },
        HubItem {
            id: HubActionId::ShowMembersOnlyVideos,
            category: "VISUALS & THEMING",
            label: "Show Members-Only Videos",
            keywords: "members only paid join sponsor perk home feed hide filter",
            badge: if cfg.show_members_only_videos { "[ ON ]".to_string() } else { "[ OFF ]".to_string() },
            description: "Include paid channel members-only videos in the Home Feed (hidden by default; tagged [MEMBERS] when enabled).",
        },
        HubItem {
            id: HubActionId::GridCardSize,
            category: "VISUALS & THEMING",
            label: "Browse Grid Card Size",
            keywords: "card size grid large cinema adaptive home shorts subscriptions history watch later layout",
            badge: format!("[ {} ▾ ]", cfg.grid_card_size.short_badge()),
            description: "Switch Home -> Watch Later grid between Cinema 4×2 (Search-style large cards) and Adaptive Tall (3–4 wide 16:9 cards, zero slack).",
        },
        HubItem {
            id: HubActionId::ThumbnailStyle,
            category: "VISUALS & THEMING",
            label: "Thumbnail Quality & Style",
            keywords: "thumbnail quality style retro pixel mid hd lofi halfblock aesthetic",
            badge: format!("[ {} ▾ ]", cfg.thumbnail_style.label()),
            description: "Choose Full HD, Retro Crisp (Mid ~160px pixel-art), Retro Lo-Fi (~96px), or Classic Half-Block terminal thumbnails.",
        },
        HubItem {
            id: HubActionId::TerminalGraphics,
            category: "VISUALS & THEMING",
            label: "Terminal Graphics Protocol",
            keywords: "terminal graphics protocol konsole kitty ghostty sixel iterm2 halfblock image render kde",
            badge: if cfg.terminal_graphics_protocol == crate::config::TerminalGraphicsProtocol::Auto
                && state.is_konsole
            {
                if state.use_konsole_cell_iterm2 {
                    "[ Auto · Konsole HD ▾ ]".to_string()
                } else {
                    "[ Auto · Half-Block ▾ ]".to_string()
                }
            } else {
                format!("[ {} ▾ ]", cfg.terminal_graphics_protocol.label())
            },
            description: "Select terminal image backend live: Auto (recommended for Kitty, Ghostty & KDE Konsole HD), Kitty, Konsole / iTerm2 (OSC 1337), Sixel, or Half-Block.",
        },
        HubItem {
            id: HubActionId::ModalProportion,
            category: "VISUALS & THEMING",
            label: "Popup & Studio Size",
            keywords: "modal popup studio settings size proportion compact fitted balanced classic macos kitty spacing dead space",
            badge: format!("[ {} ▾ ]", cfg.modal_proportion.label()),
            description: "Control how Playback Studio and Settings size on large displays (e.g. macOS Kitty / 4K). Switch to Classic anytime to restore legacy v2.5 spacious frames.",
        },
        HubItem {
            id: HubActionId::ThemePalette,
            category: "VISUALS & THEMING",
            label: "Active Theme Palette",
            keywords: "theme palette tokyo cyberpunk phaenna zen violet dracula nord",
            badge: format!("[ {} ▾ ]", state.base_theme().name),
            description: "Cycle between all 6 high-contrast curated terminal color palettes.",
        },
        HubItem {
            id: HubActionId::RemoteQrModal,
            category: "COMPANION & CAST",
            label: "Mobile LAN Remote QR",
            keywords: "remote qr phone websocket companion port",
            badge: state.remote_handle.as_ref().map(|h| format!("[ {} ]", h.url)).unwrap_or_else(|| "[ Open ]".to_string()),
            description: "Pair your phone over local Wi-Fi via WebSocket + QR code (<1ms latency).",
        },
        HubItem {
            id: HubActionId::CastScan,
            category: "COMPANION & CAST",
            label: "AirPlay / DLNA TV Cast",
            keywords: "cast tv airplay dlna upnp ssdp living room",
            badge: format!("[ {} found ]", state.cast_devices.len()),
            description: "Scan local network for AirPlay 2 & DLNA Smart TVs and hand off streams.",
        },
        HubItem {
            id: HubActionId::ProxyConfig,
            category: "NETWORK & PROXY",
            label: "Proxy & Tunnel (App + mpv)",
            keywords: "proxy socks socks5 socks5h http https tunnel vpn v2ray clash singbox tor ssh mpv bridge",
            badge: short_proxy_badge(state),
            description: "Configure SOCKS5/HTTP proxy for App + mpv (with automatic in-process mpv SOCKS5 bridge, 1-click Auto-Detect, and full manual controls).",
        },
        HubItem {
            id: HubActionId::GoogleAccountHub,
            category: "ACCOUNT & TOOLS",
            label: "Google Account & Identity Hub",
            keywords: "google login account oauth qr 2fa auth passkey",
            badge: if let Some(acct) = state.auth_vault.active_account() {
                if let Some(profile) = acct.active_profile() {
                    format!("[ OK {} (Brand) ]", profile.name)
                } else {
                    format!("[ OK {} ]", acct.email)
                }
            } else {
                "[ Guest ]".to_string()
            },
            description: "Sign in via isolated Google Browser Popup (Passkeys, 2FA & multi-account vault).",
        },
        HubItem {
            id: HubActionId::UploadRadar,
            category: "ACCOUNT & TOOLS",
            label: "7-Day Upload Radar Calendar",
            keywords: "calendar uploads schedule radar week",
            badge: "[ Open (c) ]".to_string(),
            description: "Open the local-timezone Mon-Sun upload schedule for subscriptions.",
        },
        HubItem {
            id: HubActionId::AnalysisDashboard,
            category: "ACCOUNT & TOOLS",
            label: "Phaenna Analysis Dashboard",
            keywords: "analysis analytics wrapped telemetry habits watch time budget",
            badge: "[ Open (A) ]".to_string(),
            description: "Inspect viewing hours, daily budget pace, finish rates, channels & habits.",
        },
        HubItem {
            id: HubActionId::CheckUpdates,
            category: "ACCOUNT & TOOLS",
            label: "Check GitHub Releases Update",
            keywords: "update version github release semver rolling",
            badge: if state.is_checking_update {
                "[ Checking... ]".to_string()
            } else if let Some(ref u) = state.available_update {
                format!("[ Update: {} ]", u.latest_version)
            } else {
                format!(
                    "[ v{} · {} ]",
                    crate::services::updater::short_version(),
                    crate::services::updater::short_sha(env!("PHAENNA_GIT_SHA"))
                )
            },
            description: "Check upstream GitHub Releases and self-update cleanly.",
        },
        HubItem {
            id: HubActionId::WhatsNewNotes,
            category: "ACCOUNT & TOOLS",
            label: "What's New & Release Notes",
            keywords: "whats new release notes changelog update fixes features plain english",
            badge: "[ View Notes ]".to_string(),
            description: "Open a clean, jargon-free popup showing what is new, fixed, and how to use updated features.",
        },
        HubItem {
            id: HubActionId::ReportIssue,
            category: "ACCOUNT & TOOLS",
            label: "Report a Bug / Export Logs",
            keywords: "bug report issue log logs debug crash ticket github support",
            badge: "[ Export & Report ]".to_string(),
            description: "Save a privacy-scrubbed diagnostic log file, copy summary, and open a pre-filled GitHub Issue.",
        },
        HubItem {
            id: HubActionId::AutoUpdateMode,
            category: "ACCOUNT & TOOLS",
            label: "Auto-Update Mode",
            keywords: "auto update startup channel install check background",
            badge: if !cfg.update.check_on_startup {
                "[ Disabled ▾ ]".to_string()
            } else if cfg.update.auto_install {
                "[ Auto-Install ▾ ]".to_string()
            } else {
                "[ On Startup ▾ ]".to_string()
            },
            description: "Cycle between On Startup prompt, silent Auto-Install, or Disabled.",
        },
    ]
}

pub fn filtered_hub_items(state: &AppState) -> Vec<HubItem> {
    let all = get_hub_items(state);
    let q = state.settings_query.trim();
    if q.is_empty() {
        return all;
    }

    let matcher = SkimMatcherV2::default();
    let mut scored: Vec<(i64, HubItem)> = all
        .into_iter()
        .filter_map(|item| {
            let hay = format!("{} {} {}", item.category, item.label, item.keywords);
            matcher.fuzzy_match(&hay, q).map(|s| (s, item))
        })
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().map(|(_, item)| item).collect()
}

/// Build a real clickable dropdown menu for multi-choice Settings Hub items.
/// Returns `None` for immediate toggles (booleans) or action launchers (Account, Updates, etc.).
pub fn dropdown_options_for_action(
    id: HubActionId,
    state: &AppState,
) -> Option<SettingsDropdownState> {
    let cfg = &state.config;
    match id {
        HubActionId::UiModeSwitch => Some(SettingsDropdownState {
            action: id,
            title: "Interface Mode".to_string(),
            options: vec![
                ("Sprout".to_string(), "Relaxed, clean & easy presets".to_string()),
                ("Savage".to_string(), "Full 5-page studio & all power controls".to_string()),
            ],
            active_idx: if cfg.ui_mode.is_lite() { 0 } else { 1 },
            cursor: if cfg.ui_mode.is_lite() { 0 } else { 1 },
        }),
        HubActionId::PerformanceMode => {
            use crate::config::PerformanceMode;
            let modes = [
                (
                    PerformanceMode::Swift,
                    "Swift",
                    "Instant start, 1440p HW VP9, 0 shaders, manual reduce",
                ),
                (PerformanceMode::Efficient, "Eco", "Coolest & quietest battery mode"),
                (PerformanceMode::Balanced, "Balanced", "Everyday smooth clarity & cool fans"),
                (PerformanceMode::Quality, "Quality", "Sharpest picture, optimized thermals"),
                (PerformanceMode::Manual, "Custom", "Use custom Savage studio tuning"),
            ];
            let active = modes
                .iter()
                .position(|(m, _, _)| *m == cfg.performance_mode)
                .unwrap_or(1);
            Some(SettingsDropdownState {
                action: id,
                title: "Performance & Heat Preset".to_string(),
                options: modes
                    .iter()
                    .map(|(_, name, desc)| ((*name).to_string(), (*desc).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::QualityPreset => {
            use crate::config::Quality;
            let active = Quality::ALL
                .iter()
                .position(|&q| q == cfg.quality)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Default Video Resolution".to_string(),
                options: Quality::ALL
                    .iter()
                    .map(|q| (q.label().to_string(), String::new()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::SponsorBlockMode => {
            use crate::config::SponsorBlockMode;
            let modes = [
                (SponsorBlockMode::AutoSkipAll, "Auto-Skip All", "Skip sponsors, intros, outros & reminders"),
                (SponsorBlockMode::SponsorOnly, "Sponsors Only", "Skip paid sponsor reads only"),
                (SponsorBlockMode::ShowChaptersOnly, "Chapters Only", "Highlight segments without skipping"),
                (SponsorBlockMode::Custom, "Custom Rules", "Use your per-category SponsorBlock rules"),
                (SponsorBlockMode::Off, "Off", "Never skip segments"),
            ];
            let active = modes
                .iter()
                .position(|(m, _, _)| *m == cfg.sponsorblock_mode)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Auto-Skip Sponsors & Intros".to_string(),
                options: modes
                    .iter()
                    .map(|(_, l, d)| ((*l).to_string(), (*d).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::ThemePalette => {
            let themes = crate::ui::theme::THEMES;
            let active = cfg.theme_index % themes.len();
            Some(SettingsDropdownState {
                action: id,
                title: "Color Theme".to_string(),
                options: themes
                    .iter()
                    .map(|t| (t.name.to_string(), String::new()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::GridCardSize => {
            use crate::config::GridCardSize;
            let sizes = [
                (GridCardSize::CinemaLarge, "Large Cinema", "Bigger 16:9 cards (2–3 rows)"),
                (GridCardSize::AdaptiveLarge, "Balanced Grid", "Adaptive 3-row YouTube grid"),
            ];
            let active = sizes
                .iter()
                .position(|(s, _, _)| *s == cfg.grid_card_size)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Video Grid Size".to_string(),
                options: sizes
                    .iter()
                    .map(|(_, l, d)| ((*l).to_string(), (*d).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::ThumbnailStyle => {
            use crate::config::ThumbnailStyle;
            let styles = [
                (ThumbnailStyle::FullHd, "Full HD", "Native sharp terminal graphics"),
                (ThumbnailStyle::RetroCrisp, "Retro Crisp", "Mid 160px sharp pixel-art look"),
                (ThumbnailStyle::RetroLoFi, "Retro Lo-Fi", "Chunky 96px retro pixel-art look"),
                (ThumbnailStyle::ClassicHalfblock, "Half-Block", "Classic truecolor terminal blocks"),
            ];
            let active = styles
                .iter()
                .position(|(s, _, _)| *s == cfg.thumbnail_style)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Thumbnail Quality & Style".to_string(),
                options: styles
                    .iter()
                    .map(|(_, l, d)| ((*l).to_string(), (*d).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::GpuBackend => {
            use crate::config::GpuBackendPreference;
            let backends = GpuBackendPreference::ALL;
            let active = backends
                .iter()
                .position(|&b| b == cfg.gpu_backend)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Video Backend (GPU API)".to_string(),
                options: backends
                    .iter()
                    .map(|b| (b.label().to_string(), b.description().to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::ArabicShaping => {
            use crate::config::ArabicTextShaping;
            let modes = ArabicTextShaping::ALL;
            let active = modes
                .iter()
                .position(|&m| m == cfg.arabic_text_shaping)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Arabic & RTL Text Shaping".to_string(),
                options: modes
                    .iter()
                    .map(|m| (m.label().to_string(), m.description().to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::TerminalGraphics => {
            use crate::config::TerminalGraphicsProtocol;
            let protos = TerminalGraphicsProtocol::all();
            let active = protos
                .iter()
                .position(|&p| p == cfg.terminal_graphics_protocol)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Terminal Graphics Protocol".to_string(),
                options: protos
                    .iter()
                    .map(|p| {
                        let lbl = if *p == TerminalGraphicsProtocol::Auto && state.is_konsole {
                            if state.use_konsole_cell_iterm2 {
                                "Auto (Konsole HD)".to_string()
                            } else {
                                "Auto (Konsole Half-Block)".to_string()
                            }
                        } else {
                            p.label().to_string()
                        };
                        (lbl, p.description().to_string())
                    })
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::ModalProportion => {
            use crate::config::ModalProportion;
            let modes = ModalProportion::all();
            let active = modes
                .iter()
                .position(|&m| m == cfg.modal_proportion)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Popup & Studio Size".to_string(),
                options: modes
                    .iter()
                    .map(|m| (m.label().to_string(), m.description().to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::VideoDisplayMode => {
            use crate::config::VideoDisplayMode;
            let gpu_desc = match crate::services::pip::detect_linux_pip_backend() {
                crate::services::pip::LinuxPipBackend::Hyprland => {
                    "100% GPU borderless mpv synced to pane (Hyprland)"
                }
                crate::services::pip::LinuxPipBackend::Sway => {
                    "100% GPU borderless mpv synced to pane (Sway)"
                }
                crate::services::pip::LinuxPipBackend::X11OrNative => {
                    "Hyprland/Sway only -> uses Terminal Box here"
                }
                crate::services::pip::LinuxPipBackend::UnsupportedWayland(_) => {
                    "Unsupported on this Wayland -> uses Terminal Box"
                }
            };
            let modes = [
                (VideoDisplayMode::NativeWindow, "Native Window", "External GPU mpv window (up to 4K)"),
                (VideoDisplayMode::TerminalBoxAuto, "Terminal Box", "Pane-matched Kitty SHM or Half-Block"),
                (VideoDisplayMode::GpuSplitOverlay, "GPU Split Overlay", gpu_desc),
                (VideoDisplayMode::TerminalBoxRetro, "Retro Term Box", "Mid 240px pixel-art inside TUI"),
                (VideoDisplayMode::TerminalBoxHalfblock, "Half-Block Box", "Universal truecolor block video"),
            ];
            let active = modes
                .iter()
                .position(|(m, _, _)| *m == cfg.video_display_mode)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Video Display Mode".to_string(),
                options: modes
                    .iter()
                    .map(|(_, l, d)| ((*l).to_string(), (*d).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::AutoUpdateMode => {
            let active = if !cfg.update.check_on_startup {
                0
            } else if !cfg.update.auto_install {
                1
            } else {
                2
            };
            Some(SettingsDropdownState {
                action: id,
                title: "Automatic Updates".to_string(),
                options: vec![
                    ("Off".to_string(), "Manual update checks only".to_string()),
                    ("Notify Me".to_string(), "Check on startup and ask before installing".to_string()),
                    ("Auto-Install".to_string(), "Download & install updates quietly in background".to_string()),
                ],
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::NetworkMode => {
            use crate::config::NetworkMode;
            let modes = [
                (NetworkMode::Normal, "Full Speed", "Standard fast connection"),
                (NetworkMode::CongestedWifi, "Slow Wi-Fi (720p)", "Extra buffer + 720p cap for shared Wi-Fi"),
                (NetworkMode::UltraSaver, "Data Saver (480p)", "Lowest bandwidth usage"),
            ];
            let active = modes
                .iter()
                .position(|(m, _, _)| *m == cfg.network_mode)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Network Mode".to_string(),
                options: modes
                    .iter()
                    .map(|(_, l, d)| ((*l).to_string(), (*d).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        HubActionId::VideoShaders => {
            use crate::config::VideoShaderMode;
            let modes = [
                (VideoShaderMode::Reference4K, "Reference 4K", "Crisp clarity & rich color"),
                (VideoShaderMode::NeuralCinema, "Neural Upscale", "AI detail boost for 1080p"),
                (VideoShaderMode::Anime4K, "Anime Clarity", "Clean line restoration for anime"),
                (VideoShaderMode::Balanced, "Balanced Clean", "Light color & anti-banding"),
                (VideoShaderMode::Off, "Original (Off)", "Unprocessed native video"),
            ];
            let active = modes
                .iter()
                .position(|(m, _, _)| *m == cfg.shader_mode)
                .unwrap_or(0);
            Some(SettingsDropdownState {
                action: id,
                title: "Picture Enhancement".to_string(),
                options: modes
                    .iter()
                    .map(|(_, l, d)| ((*l).to_string(), (*d).to_string()))
                    .collect(),
                active_idx: active,
                cursor: active,
            })
        }
        _ => None,
    }
}

pub fn render_settings_modal(frame: &mut Frame, state: &mut AppState) {
    state.settings_hitboxes.clear();
    let theme = *state.base_theme();
    let area = settings_modal_rect_for(
        frame.area(),
        state.config.modal_proportion,
        state.is_lite_mode(),
    );
    frame.render_widget(Clear, area);

    let title = if state.is_lite_mode() {
        " PHAENNA — SETTINGS (SPROUT) "
    } else {
        " PHAENNA — FUZZY COMMAND HUB & SETTINGS "
    };
    let outer = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    let inner = outer.inner(area).inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    frame.render_widget(outer, area);
    if inner.width < 12 || inner.height < 6 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
        ])
        .split(inner);

    let filter_blk = Block::default()
        .title(Span::styled(
            " Search Settings (Type to filter) ",
            Style::default().fg(theme.secondary),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_focus));

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" > ", Style::default().fg(theme.primary)),
            Span::styled(
                &state.settings_query,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled("█", Style::default().fg(theme.accent)),
        ]))
        .block(filter_blk),
        rows[0],
    );

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(64), Constraint::Percentage(36)])
        .split(rows[1]);

    let items = filtered_hub_items(state);
    let cursor = state.settings_cursor.min(items.len().saturating_sub(1));

    let list_blk = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let list_inner = list_blk.inner(cols[0]);
    frame.render_widget(list_blk, cols[0]);

    let max_vis = list_inner.height as usize;
    let start = if cursor >= max_vis && max_vis > 0 {
        cursor + 1 - max_vis
    } else {
        0
    };

    let list_w = list_inner.width as usize;
    let wide_right_align = list_w >= 76;
    let label_w = if wide_right_align {
        (list_w * 54 / 100).clamp(24, 46)
    } else {
        (list_w * 54 / 100).clamp(24, 35)
    };
    let badge_w = list_w.saturating_sub(label_w + 5).max(10);

    let mut lines = Vec::new();
    for (vis_idx, (idx, item)) in items
        .iter()
        .enumerate()
        .skip(start)
        .take(max_vis)
        .enumerate()
    {
        let is_sel = idx == cursor;
        let row_y = list_inner.y + vis_idx as u16;
        state.settings_hitboxes.push((
            Rect::new(list_inner.x, row_y, list_inner.width, 1),
            SettingsHit::ClickRow(idx, item.id),
        ));

        let row_style = if is_sel {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let badge_style = if is_sel {
            row_style
        } else {
            Style::default().fg(theme.accent)
        };
        let prefix = if is_sel { " ▸ " } else { "   " };
        let lbl = fit_word_boundary(item.label, label_w);
        let bdg = fit_bracket_badge(&item.badge, badge_w);
        if wide_right_align {
            let lbl_cols = crate::ui::bidi::display_width(&lbl);
            let bdg_cols = crate::ui::bidi::display_width(&bdg);
            let gap = list_w.saturating_sub(3 + lbl_cols + bdg_cols + 1).max(1);
            lines.push(Line::from(vec![
                Span::styled(prefix, row_style),
                Span::styled(lbl, row_style),
                Span::raw(" ".repeat(gap)),
                Span::styled(bdg, badge_style),
                Span::raw(" "),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::styled(prefix, row_style),
                Span::styled(format!("{:<width$} ", lbl, width = label_w), row_style),
                Span::styled(bdg, badge_style),
            ]));
        }
    }
    frame.render_widget(Paragraph::new(lines), list_inner);

    let detail_blk = Block::default()
        .title(Span::styled(" Inspector ", Style::default().fg(theme.secondary)))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inspector_lines = if let Some(sel) = items.get(cursor) {
        vec![
            Line::from(Span::styled(
                sel.category,
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                sel.label,
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(sel.badge.clone(), Style::default().fg(theme.secondary))),
            Line::from(""),
            Line::from(Span::styled(sel.description, Style::default().fg(theme.text))),
        ]
    } else {
        vec![Line::from(Span::styled(
            "No matching action.",
            Style::default().fg(theme.text_dim),
        ))]
    };
    frame.render_widget(
        Paragraph::new(inspector_lines)
            .wrap(Wrap { trim: true })
            .block(detail_blk),
        cols[1],
    );

    if let Some(dd) = state.settings_dropdown.clone() {
        render_settings_dropdown(frame, area, &dd, &theme, &mut state.settings_hitboxes);
    }
}

fn render_settings_dropdown(
    frame: &mut Frame,
    anchor: Rect,
    dd: &SettingsDropdownState,
    theme: &crate::ui::theme::ThemePalette,
    hitboxes: &mut Vec<(Rect, SettingsHit)>,
) {
    let max_lbl = dd
        .options
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(14)
        .clamp(12, 22);
    let max_desc = dd
        .options
        .iter()
        .map(|(_, d)| d.chars().count())
        .max()
        .unwrap_or(0);
    let ideal_w = if max_desc > 0 {
        (max_lbl + max_desc + 10) as u16
    } else {
        (max_lbl + 12).max(dd.title.chars().count() + 8) as u16
    };
    let max_allowed_w = anchor
        .width
        .saturating_sub(2)
        .min(88)
        .max(anchor.width.min(20))
        .min(anchor.width);
    let min_w = 42u16.min(max_allowed_w);
    let pop_w = ideal_w.clamp(min_w, max_allowed_w);
    let max_allowed_h = anchor.height.saturating_sub(2).max(anchor.height.min(3));
    let pop_h = (dd.options.len() as u16 + 2)
        .min(max_allowed_h)
        .max(anchor.height.min(5))
        .min(anchor.height);
    if pop_w < 6 || pop_h < 3 {
        return;
    }
    let pop_x = anchor.x + anchor.width.saturating_sub(pop_w) / 2;
    let pop_y = anchor.y + anchor.height.saturating_sub(pop_h) / 2;
    let pop_rect = Rect::new(pop_x, pop_y, pop_w, pop_h);

    frame.render_widget(Clear, pop_rect);
    let blk = Block::default()
        .title(Span::styled(
            format!(" {} ", dd.title),
            Style::default()
                .fg(Color::Rgb(56, 189, 248))
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Rgb(56, 189, 248)));
    let inner = blk.inner(pop_rect);
    frame.render_widget(blk, pop_rect);

    hitboxes.push((anchor, SettingsHit::CloseDropdown));
    hitboxes.push((pop_rect, SettingsHit::DropdownNoop));

    let visible = inner.height as usize;
    let cur = dd.cursor.min(dd.options.len().saturating_sub(1));
    let scroll = if cur >= visible && visible > 0 {
        cur + 1 - visible
    } else {
        0
    };
    let mut lines = Vec::new();
    for (vis_idx, (i, (label, desc))) in dd
        .options
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible)
        .enumerate()
    {
        let is_cur = i == cur;
        let is_active = i == dd.active_idx;
        let marker = if is_cur {
            " ▸ "
        } else if is_active {
            " ● "
        } else {
            "   "
        };
        let style = if is_cur {
            Style::default()
                .fg(Color::Rgb(52, 211, 153))
                .add_modifier(Modifier::BOLD)
        } else if is_active {
            Style::default()
                .fg(Color::Rgb(56, 189, 248))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let row_y = inner.y + vis_idx as u16;
        hitboxes.push((
            Rect::new(inner.x, row_y, inner.width, 1),
            SettingsHit::PickDropdown(i),
        ));
        if desc.is_empty() {
            lines.push(Line::from(vec![
                Span::styled(marker, style),
                Span::styled(label.clone(), style),
            ]));
        } else {
            let lbl_col = max_lbl.min((inner.width as usize).saturating_sub(14).max(10));
            let desc_w = (inner.width as usize).saturating_sub(lbl_col + 6).max(8);
            let lbl_trunc = fit_word_boundary(label, lbl_col);
            lines.push(Line::from(vec![
                Span::styled(marker, style),
                Span::styled(format!("{lbl_trunc:<lbl_col$}  "), style),
                Span::styled(
                    fit_word_boundary(desc, desc_w),
                    Style::default().fg(theme.text_dim),
                ),
            ]));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_fuzzy_command_hub_filter_and_render() {
        let mut st = AppState::new(Config::default());
        st.settings_query = "sponsor".to_string();
        let filtered = filtered_hub_items(&st);
        assert!(!filtered.is_empty());
        assert_eq!(filtered[0].id, HubActionId::SponsorBlockMode);

        st.settings_query = "release notes".to_string();
        assert!(filtered_hub_items(&st).iter().any(|it| it.id == HubActionId::WhatsNewNotes));

        st.settings_query = "bug report".to_string();
        assert!(filtered_hub_items(&st).iter().any(|it| it.id == HubActionId::ReportIssue));

        st.settings_query = "card size".to_string();
        let grid_filtered = filtered_hub_items(&st);
        assert!(grid_filtered.iter().any(|it| it.id == HubActionId::GridCardSize));

        let backend = TestBackend::new(110, 32);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_settings_modal(f, &mut st)).unwrap();
        assert!(!st.settings_hitboxes.is_empty());

        // Verify zero PlayerBackend row, zero mid-word cutoffs, and all badges retain closing ']'
        // in both Savage and Sprout settings across standard terminal widths.
        for lite in [false, true] {
            let mut cfg = Config::default();
            cfg.ui_mode = if lite {
                crate::config::UiMode::Lite
            } else {
                crate::config::UiMode::Pro
            };
            let mut s = AppState::new(cfg);
            let all = get_hub_items(&s);
            assert!(all.iter().all(|it| it.label != "Video Player Engine"));
            assert!(all.iter().all(|it| it.label.chars().count() <= 30));

            let mut t = Terminal::new(TestBackend::new(110, 32)).unwrap();
            t.draw(|f| render_settings_modal(f, &mut s)).unwrap();
            let rendered: String = t.backend().buffer().content().iter().map(|c| c.symbol()).collect();
            assert!(!rendered.contains("Termin "));
            assert!(!rendered.contains("Resolutio "));
            assert!(!rendered.contains("Cols ·"));
        }

        // Verify fit_bracket_badge always preserves closing bracket even on very tight widths
        let tight = fit_bracket_badge("[ Very Long Badge Label ▾ ]", 18);
        assert!(tight.starts_with("[ "));
        assert!(tight.ends_with(" ▾ ]"));
        assert!(tight.chars().count() <= 18);

        // Verify Popup & Studio Size fuzzy search, dropdown options, and macOS Kitty 220x64 capping
        st.settings_query = "proportion".to_string();
        assert!(filtered_hub_items(&st)
            .iter()
            .any(|it| it.id == HubActionId::ModalProportion));
        let dd = dropdown_options_for_action(HubActionId::ModalProportion, &st)
            .expect("ModalProportion dropdown");
        assert_eq!(dd.options.len(), 3);
        assert_eq!(dd.options[0].0, "Fitted");
        assert_eq!(dd.options[1].0, "Balanced");
        assert_eq!(dd.options[2].0, "Classic");

        st.settings_query.clear();
        st.settings_dropdown = Some(dd);
        let mut mac_term = Terminal::new(TestBackend::new(220, 64)).unwrap();
        mac_term.draw(|f| render_settings_modal(f, &mut st)).unwrap();
        let mac_txt: String = mac_term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(mac_txt.contains("Popup & Studio Size"));
        assert!(mac_txt.contains("Fitted"));
        assert!(mac_txt.contains("Balanced"));
        assert!(mac_txt.contains("Classic"));
        let fitted_rect = settings_modal_rect_for(
            Rect::new(0, 0, 220, 64),
            crate::config::ModalProportion::Fitted,
            false,
        );
        assert_eq!((fitted_rect.width, fitted_rect.height), (118, 30));
        let classic_rect = settings_modal_rect_for(
            Rect::new(0, 0, 220, 64),
            crate::config::ModalProportion::Classic,
            false,
        );
        assert!(classic_rect.width >= 175 && classic_rect.height >= 45);

        // Verify tiny terminal with open dropdown never panics or overflows buffer bounds
        let mut tiny_term = Terminal::new(TestBackend::new(32, 10)).unwrap();
        tiny_term.draw(|f| render_settings_modal(f, &mut st)).unwrap();

        // Verify Balanced & Classic wide modes render cleanly with right-aligned badges
        st.settings_dropdown = None;
        if let Some(pos) = filtered_hub_items(&st)
            .iter()
            .position(|it| it.id == HubActionId::ModalProportion)
        {
            st.settings_cursor = pos;
        }
        for prop in [
            crate::config::ModalProportion::Balanced,
            crate::config::ModalProportion::Classic,
        ] {
            st.config.modal_proportion = prop;
            let mut wide_term = Terminal::new(TestBackend::new(220, 64)).unwrap();
            wide_term.draw(|f| render_settings_modal(f, &mut st)).unwrap();
            let wide_txt: String = wide_term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(wide_txt.contains("Popup & Studio Size"));
            assert!(wide_txt.contains(&format!("[ {} ▾ ]", prop.label())));
        }
    }

    #[test]
    fn test_gpu_backend_available_in_sprout_and_savage_settings_and_lite_studio() {
        use crate::config::{GpuBackendPreference, UiMode};
        use crate::state::PlayOptionsHit;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        for ui_mode in [UiMode::Lite, UiMode::Pro] {
            let mut st = AppState::new(Config::default());
            st.config.ui_mode = ui_mode;
            st.settings_query = "wayland".to_string();
            let hits = filtered_hub_items(&st);
            assert!(
                hits.iter().any(|it| it.id == HubActionId::GpuBackend),
                "expected GpuBackend in Settings search for {ui_mode:?}"
            );
            let dd = dropdown_options_for_action(HubActionId::GpuBackend, &st)
                .expect("GpuBackend dropdown");
            assert_eq!(dd.options.len(), GpuBackendPreference::ALL.len());
        }

        // Verify Sprout Playback Presets modal renders Video Backend pills & hitboxes cleanly
        for (w, h) in [(80, 24), (120, 36)] {
            let mut st = AppState::new(Config::default());
            st.config.ui_mode = UiMode::Lite;
            st.config.gpu_backend = GpuBackendPreference::SafeWayland;
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| crate::ui::studio::lite::render_lite_studio_modal(f, &mut st))
                .unwrap();
            let txt: String = term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(txt.contains("Video Backend (GPU API)"), "missing GPU section at {w}x{h}");
            assert!(txt.contains("Safe Wayland") || txt.contains("Safe WL"));
            assert!(txt.contains("[Esc]"), "footer should never clip [Esc] at {w}x{h}");
            let gpu_hits = st
                .live_playback
                .play_hitboxes
                .iter()
                .filter(|(_, h)| matches!(h, PlayOptionsHit::SetGpuBackend(_)))
                .count();
            assert_eq!(gpu_hits, 4, "expected 4 GPU API pill hitboxes at {w}x{h}");
        }
    }
}
