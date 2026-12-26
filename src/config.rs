//! Persistent application configuration for Phaenna (`config.toml`).

use crate::error::{AppError, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Stream quality preset translated into `yt-dlp --ytdl-format` selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    Best,
    P2160,
    P1440,
    P1080,
    P720,
    P480,
    P360,
    AudioOnly,
}

#[allow(dead_code)]
impl Quality {
    pub const ALL: [Quality; 8] = Self::all();

    pub const fn all() -> [Quality; 8] {
        [
            Quality::Best,
            Quality::P2160,
            Quality::P1440,
            Quality::P1080,
            Quality::P720,
            Quality::P480,
            Quality::P360,
            Quality::AudioOnly,
        ]
    }

    pub const fn next(self) -> Self {
        match self {
            Quality::Best => Quality::P2160,
            Quality::P2160 => Quality::P1440,
            Quality::P1440 => Quality::P1080,
            Quality::P1080 => Quality::P720,
            Quality::P720 => Quality::P480,
            Quality::P480 => Quality::P360,
            Quality::P360 => Quality::AudioOnly,
            Quality::AudioOnly => Quality::Best,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Quality::Best => "Auto / Best (4K / 60fps)",
            Quality::P2160 => "4K (2160p 60fps UHD)",
            Quality::P1440 => "1440p (2K 60fps QHD)",
            Quality::P1080 => "1080p (FHD 60fps)",
            Quality::P720 => "720p (HD 60fps)",
            Quality::P480 => "480p (SD 30/60fps)",
            Quality::P360 => "360p (Data Saver)",
            Quality::AudioOnly => "Audio Only (Podcast)",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Quality::Best => "Highest available resolution & frame rate",
            Quality::P2160 => "Ultra HD 4K 60fps (maximum visual detail)",
            Quality::P1440 => "Quad HD 1440p 60fps (retina desktop standard)",
            Quality::P1080 => "Full HD 1080p 60fps (smooth high frame rate)",
            Quality::P720 => "Standard HD 720p 60fps (fast buffer streaming)",
            Quality::P480 => "Standard Definition (low bandwidth / mobile)",
            Quality::P360 => "Minimal data consumption",
            Quality::AudioOnly => "Listen to audio stream without video",
        }
    }

    pub const fn ytdl_format(self) -> &'static str {
        match self {
            Quality::Best => "bestvideo[height<=?4320][vcodec^=av01]+bestaudio/bestvideo[height<=?4320][vcodec^=vp9]+bestaudio/bestvideo[height<=?4320]+bestaudio/bestvideo+bestaudio/best",
            Quality::P2160 => "bestvideo[height<=?2160][fps>=?50]+bestaudio/bestvideo[height<=?2160]+bestaudio/best",
            Quality::P1440 => "bestvideo[height<=?1440][fps>=?50]+bestaudio/bestvideo[height<=?1440]+bestaudio/best",
            Quality::P1080 => "bestvideo[height<=?1080][fps>=?50]+bestaudio/bestvideo[height<=?1080]+bestaudio/best",
            Quality::P720 => "bestvideo[height<=?720][fps>=?50]+bestaudio/bestvideo[height<=?720]+bestaudio/best",
            Quality::P480 => "bestvideo[height<=?480]+bestaudio/best",
            Quality::P360 => "bestvideo[height<=?360]+bestaudio/best",
            Quality::AudioOnly => "bestaudio/best",
        }
    }

    pub fn video_selectors(self) -> &'static [&'static str] {
        self.video_selectors_for_codec(CodecPriority::AutoSilicon)
    }

    pub fn video_selectors_for_codec(self, codec: CodecPriority) -> &'static [&'static str] {
        let resolved = codec.resolve_for_host();
        match self {
            Quality::Best => match resolved {
                CodecPriority::Vp9HwFirst | CodecPriority::AutoSilicon => &[
                    "bestvideo[height<=?4320][vcodec^=vp9]",
                    "bestvideo[height<=?4320][vcodec^=hev]",
                    "bestvideo[height<=?4320][vcodec^=avc]",
                    "bestvideo[height<=?4320]",
                    "bestvideo",
                ],
                CodecPriority::Av1First => &[
                    "bestvideo[height<=?4320][vcodec^=av01]",
                    "bestvideo[height<=?4320][vcodec^=vp9]",
                    "bestvideo[height<=?4320]",
                    "bestvideo",
                ],
            },
            Quality::P2160 => &["bestvideo[height<=?2160][fps>=?50]", "bestvideo[height<=?2160]"],
            Quality::P1440 => &["bestvideo[height<=?1440][fps>=?50]", "bestvideo[height<=?1440]"],
            Quality::P1080 => &["bestvideo[height<=?1080][fps>=?50]", "bestvideo[height<=?1080]"],
            Quality::P720 => &["bestvideo[height<=?720][fps>=?50]", "bestvideo[height<=?720]"],
            Quality::P480 => &["bestvideo[height<=?480]"],
            Quality::P360 => &["bestvideo[height<=?360]"],
            Quality::AudioOnly => &[],
        }
    }

    /// Build a `yt-dlp` format selector honoring Original vs. Dubbed audio and multi-stream loading.
    pub fn ytdl_format_with_dub(
        self,
        dub: DubPreference,
        dub_lang: &str,
        multistreams: bool,
    ) -> String {
        self.ytdl_format_with_dub_and_codec(dub, dub_lang, multistreams, CodecPriority::AutoSilicon)
    }

    /// Build a `yt-dlp` format selector honoring audio dubs, multi-stream loading, and codec priority.
    pub fn ytdl_format_with_dub_and_codec(
        self,
        dub: DubPreference,
        dub_lang: &str,
        multistreams: bool,
        codec: CodecPriority,
    ) -> String {
        let lang = sanitize_dub_lang(dub_lang);

        let primary_audio = build_primary_audio_selector(dub, &lang, None);
        let alt_audio = match dub {
            DubPreference::OriginalOnly => format!(
                "(bestaudio[audio_channels<=?2][acodec^=opus][language^={lang}][format_note!*=original]/bestaudio[audio_channels<=?2][language^={lang}][format_note!*=original]/bestaudio[audio_channels<=?2][format_note*=dubbed][language^={lang}]/bestaudio[language^={lang}][format_note!*=original]/bestaudio[format_note*=dubbed][language^={lang}]/bestaudio[format_note*=dubbed])"
            ),
            DubPreference::PreferDubbed => build_primary_audio_selector(DubPreference::OriginalOnly, &lang, None),
        };

        if self == Quality::AudioOnly {
            return match dub {
                DubPreference::OriginalOnly => format!("{primary_audio}/best"),
                DubPreference::PreferDubbed => format!("{primary_audio}/bestaudio/best"),
            };
        }

        let vs = self.video_selectors_for_codec(codec);
        let video_chain = format!("({})", vs.join("/"));
        let mut branches: Vec<String> = Vec::new();
        if multistreams {
            branches.push(format!("{video_chain}+{primary_audio}+{alt_audio}"));
        }
        branches.push(format!("{video_chain}+{primary_audio}"));
        branches.push(format!("{video_chain}+bestaudio"));
        branches.push("best".to_string());
        branches.join("/")
    }

    /// Build a bandwidth-capped `yt-dlp` format selector for normal vs. congested/shared Wi-Fi.
    pub fn ytdl_format_for_network(
        self,
        dub: DubPreference,
        dub_lang: &str,
        multistreams: bool,
        codec: CodecPriority,
        net: NetworkMode,
    ) -> String {
        if !net.is_congested() {
            return self.ytdl_format_with_dub_and_codec(dub, dub_lang, multistreams, codec);
        }

        let lang = sanitize_dub_lang(dub_lang);
        let abr = net.max_audio_abr_kbps().unwrap_or(128);
        let primary_audio = build_primary_audio_selector(dub, &lang, Some(abr));

        if self == Quality::AudioOnly {
            return format!("{primary_audio}/best");
        }

        let h = self.max_height_or_default(net.max_height_cap().unwrap_or(720));
        let fps = net.max_fps_cap().unwrap_or(30);
        let video_chain = format!(
            "(bestvideo[height<=?{h}][fps<=?{fps}][vcodec^=av01]/bestvideo[height<=?{h}][fps<=?{fps}][vcodec^=vp9]/bestvideo[height<=?{h}][fps<=?{fps}]/bestvideo[height<=?{h}])"
        );
        format!("{video_chain}+{primary_audio}/best[height<=?{h}]/best")
    }

    /// Build a `yt-dlp` format selector honoring network profile AND optional explicit max FPS cap.
    pub fn ytdl_format_for_network_and_fps(
        self,
        dub: DubPreference,
        dub_lang: &str,
        multistreams: bool,
        codec: CodecPriority,
        net: NetworkMode,
        max_fps_cap: Option<u16>,
    ) -> String {
        if net.is_congested() || self == Quality::AudioOnly {
            return self.ytdl_format_for_network(dub, dub_lang, multistreams, codec, net);
        }
        let Some(cap) = max_fps_cap.filter(|&f| f > 0 && f <= 120) else {
            return self.ytdl_format_for_network(dub, dub_lang, multistreams, codec, net);
        };
        let lang = sanitize_dub_lang(dub_lang);
        let primary_audio = match dub {
            DubPreference::OriginalOnly => build_primary_audio_selector(DubPreference::OriginalOnly, &lang, None),
            DubPreference::PreferDubbed => return self.ytdl_format_for_network(dub, dub_lang, multistreams, codec, net),
        };
        let h = self.max_height_or_default(4320);
        let v_order = match codec.resolve_for_host() {
            CodecPriority::Vp9HwFirst | CodecPriority::AutoSilicon => ["vp9", "hev", "avc"],
            CodecPriority::Av1First => ["av01", "vp9", "avc"],
        };
        let mut v_parts: Vec<String> = v_order
            .iter()
            .map(|vc| format!("bestvideo[height<=?{h}][fps<=?{cap}][vcodec^={vc}]"))
            .collect();
        v_parts.push(format!("bestvideo[height<=?{h}][fps<=?{cap}]"));
        v_parts.push(format!("bestvideo[height<=?{h}]"));
        let v_chain = format!("({})", v_parts.join("/"));
        let _ = lang;
        format!("{v_chain}+{primary_audio}/{v_chain}+bestaudio/best")
    }

    pub fn max_height_or_default(self, default_max: u16) -> u16 {
        match self {
            Quality::Best | Quality::P2160 => default_max.min(2160),
            Quality::P1440 => default_max.min(1440),
            Quality::P1080 => default_max.min(1080),
            Quality::P720 => 720,
            Quality::P480 => 480,
            Quality::P360 => 360,
            Quality::AudioOnly => 0,
        }
    }

    /// Build a fast-start `yt-dlp` format selector optimized for live broadcasts.
    pub fn ytdl_format_for_live(
        self,
        mode: LiveStreamMode,
        dub: DubPreference,
        dub_lang: &str,
    ) -> String {
        if self == Quality::AudioOnly {
            return "bestaudio[protocol^=m3u8]/bestaudio/best".to_string();
        }
        if mode == LiveStreamMode::Off {
            return self.ytdl_format_with_dub(dub, dub_lang, false);
        }
        let max_cap = match mode {
            LiveStreamMode::LowLatency => 1080,
            LiveStreamMode::BalancedLive => 1440,
            LiveStreamMode::SmoothDvr => 2160,
            LiveStreamMode::Off => 4320,
        };
        let h = self.max_height_or_default(max_cap);
        match mode {
            LiveStreamMode::LowLatency | LiveStreamMode::BalancedLive => format!(
                "best[height<=?{h}][vcodec!^=av01][protocol^=m3u8]/bestvideo[height<=?{h}][vcodec!^=av01][protocol^=m3u8]+bestaudio[protocol^=m3u8]/bestvideo[height<=?{h}][vcodec!^=av01]+bestaudio/best[height<=?{h}]/best"
            ),
            LiveStreamMode::SmoothDvr => format!(
                "bestvideo[height<=?{h}]+bestaudio/best[height<=?{h}]/best"
            ),
            LiveStreamMode::Off => unreachable!(),
        }
    }

    /// Build a live broadcast `yt-dlp` selector honoring `NetworkMode` bitrate/resolution caps.
    pub fn ytdl_format_for_live_with_network(
        self,
        mode: LiveStreamMode,
        dub: DubPreference,
        dub_lang: &str,
        net: NetworkMode,
    ) -> String {
        if !net.is_congested() || self == Quality::AudioOnly {
            return self.ytdl_format_for_live(mode, dub, dub_lang);
        }
        if mode == LiveStreamMode::Off {
            return self.ytdl_format_for_network(
                dub,
                dub_lang,
                false,
                CodecPriority::Vp9HwFirst,
                net,
            );
        }
        let h = self.max_height_or_default(net.max_height_cap().unwrap_or(720));
        format!(
            "best[height<=?{h}][vcodec!^=av01][protocol^=m3u8]/bestvideo[height<=?{h}][vcodec!^=av01][protocol^=m3u8]+bestaudio[protocol^=m3u8]/bestvideo[height<=?{h}]+bestaudio/best[height<=?{h}]/best"
        )
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Quality::Best => "4K-AV1",
            Quality::P2160 => "4K60",
            Quality::P1440 => "2K60",
            Quality::P1080 => "1080p",
            Quality::P720 => "720p",
            Quality::P480 => "480p",
            Quality::P360 => "360p",
            Quality::AudioOnly => "AUDIO",
        }
    }
}

fn sanitize_dub_lang(dub_lang: &str) -> String {
    let lang: String = dub_lang
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(8)
        .collect();
    if lang.is_empty() {
        "en".to_string()
    } else {
        lang
    }
}

/// Build a stereo (`audio_channels<=?2`), Opus-first `yt-dlp` audio selector that avoids
/// 6-channel 5.1 surround tracks (`ec-3`/`ac-3`) hijacking stereo playback while preserving
/// dubbing/original-language and DRC exclusions.
fn build_primary_audio_selector(dub: DubPreference, lang: &str, abr_cap: Option<u16>) -> String {
    let abr = abr_cap.map(|v| format!("[abr<=?{v}]")).unwrap_or_default();
    let stereo = "[audio_channels<=?2]";
    let opus = "[acodec^=opus]";
    let branches: Vec<String> = match dub {
        DubPreference::OriginalOnly => vec![
            format!("bestaudio{abr}{stereo}{opus}[format_note*=original][format_note!*=dubbed][format_note!*=DRC]"),
            format!("bestaudio{abr}{stereo}[format_note*=original][format_note!*=dubbed][format_note!*=DRC]"),
            format!("bestaudio{abr}{stereo}{opus}[format_note*=original][format_note!*=dubbed]"),
            format!("bestaudio{abr}{stereo}[format_note*=original][format_note!*=dubbed]"),
            format!("bestaudio{abr}{stereo}{opus}[language_preference>=0][format_note!*=dubbed][format_note!*=DRC]"),
            format!("bestaudio{abr}{stereo}[language_preference>=0][format_note!*=dubbed][format_note!*=DRC]"),
            format!("bestaudio{abr}{stereo}{opus}[language_preference>=0][format_note!*=dubbed]"),
            format!("bestaudio{abr}{stereo}[language_preference>=0][format_note!*=dubbed]"),
            format!("bestaudio{abr}{stereo}{opus}[format_note!*=dubbed][format_note!*=DRC]"),
            format!("bestaudio{abr}{stereo}[format_note!*=dubbed][format_note!*=DRC]"),
            format!("bestaudio{abr}{stereo}{opus}[format_note!*=dubbed]"),
            format!("bestaudio{abr}{stereo}[format_note!*=dubbed]"),
            format!("bestaudio{abr}{stereo}{opus}"),
            format!("bestaudio{abr}{stereo}"),
            "bestaudio[format_note!*=dubbed][format_note!*=DRC]".to_string(),
            "bestaudio[format_note!*=dubbed]".to_string(),
            "bestaudio".to_string(),
        ],
        DubPreference::PreferDubbed => vec![
            format!("bestaudio{abr}{stereo}{opus}[format_note*=dubbed][language^={lang}]"),
            format!("bestaudio{abr}{stereo}[format_note*=dubbed][language^={lang}]"),
            format!("bestaudio{abr}{stereo}{opus}[language^={lang}][format_note!*=original]"),
            format!("bestaudio{abr}{stereo}[language^={lang}][format_note!*=original]"),
            format!("bestaudio{abr}{stereo}{opus}[format_note*=dubbed]"),
            format!("bestaudio{abr}{stereo}[format_note*=dubbed]"),
            format!("bestaudio{abr}{stereo}{opus}[language^={lang}]"),
            format!("bestaudio{abr}{stereo}[language^={lang}]"),
            format!("bestaudio[format_note*=dubbed][language^={lang}]"),
            format!("bestaudio[language^={lang}][format_note!*=original]"),
            "bestaudio[format_note*=dubbed]".to_string(),
            format!("bestaudio[language^={lang}]"),
            format!("bestaudio{abr}{stereo}"),
            "bestaudio".to_string(),
        ],
    };
    format!("({})", branches.join("/"))
}

/// Network bandwidth & shared-Wi-Fi congestion resilience profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    #[default]
    Normal,
    CongestedWifi,
    UltraSaver,
}

#[allow(dead_code)]
impl NetworkMode {
    pub const ALL: [Self; 3] = [Self::Normal, Self::CongestedWifi, Self::UltraSaver];

    pub const fn next(self) -> Self {
        match self {
            Self::Normal => Self::CongestedWifi,
            Self::CongestedWifi => Self::UltraSaver,
            Self::UltraSaver => Self::Normal,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal (Full Speed)",
            Self::CongestedWifi => "Congested Wi-Fi (720p30 + Cushion)",
            Self::UltraSaver => "Ultra Saver (480p30 + Disk Cache)",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Normal => "NET:FULL",
            Self::CongestedWifi => "NET:WIFI",
            Self::UltraSaver => "NET:ECO",
        }
    }

    pub const fn is_congested(self) -> bool {
        !matches!(self, Self::Normal)
    }

    pub const fn max_height_cap(self) -> Option<u16> {
        match self {
            Self::Normal => None,
            Self::CongestedWifi => Some(720),
            Self::UltraSaver => Some(480),
        }
    }

    pub const fn max_fps_cap(self) -> Option<u16> {
        match self {
            Self::Normal => None,
            Self::CongestedWifi | Self::UltraSaver => Some(30),
        }
    }

    pub const fn max_audio_abr_kbps(self) -> Option<u16> {
        match self {
            Self::Normal => None,
            Self::CongestedWifi => Some(128),
            Self::UltraSaver => Some(72),
        }
    }

    pub const fn vod_cache_pause_wait_secs(self) -> f64 {
        match self {
            Self::Normal => 2.5,
            Self::CongestedWifi => 4.5,
            Self::UltraSaver => 6.0,
        }
    }

    pub const fn vod_readahead_secs(self) -> u32 {
        match self {
            Self::Normal => 45,
            Self::CongestedWifi => 120,
            Self::UltraSaver => 180,
        }
    }

    pub const fn network_timeout_secs(self) -> u32 {
        match self {
            Self::Normal => 15,
            Self::CongestedWifi => 12,
            Self::UltraSaver => 10,
        }
    }

    pub const fn use_disk_cache(self) -> bool {
        !matches!(self, Self::Normal)
    }

    pub const fn live_hls_bitrate(self) -> &'static str {
        match self {
            Self::Normal => "max",
            Self::CongestedWifi => "1800000",
            Self::UltraSaver => "900000",
        }
    }

    pub const fn prefer_compact_thumbs(self) -> bool {
        !matches!(self, Self::Normal)
    }

    pub const fn effective_multistreams(self, config_multi: bool, perf: PerformanceMode) -> bool {
        if self.is_congested() {
            false
        } else {
            perf.loads_multistreams(config_multi)
        }
    }
}

/// Supported `libmpv`-parity playback engines across Windows, Linux, and macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Player {
    #[default]
    #[serde(
        alias = "auto",
        alias = "autobest",
        alias = "mpvnet",
        alias = "mpv.net",
        alias = "mpv_net",
        alias = "celluloid",
        alias = "iina",
        alias = "vlc",
        alias = "browser"
    )]
    Mpv,
}

#[allow(dead_code)]
impl Player {
    pub const fn all() -> [Player; 1] {
        [Player::Mpv]
    }

    pub const fn is_supported_on_host(self) -> bool {
        true
    }

    pub const fn host_supported() -> &'static [Player] {
        &[Player::Mpv]
    }

    pub fn next_for_host(self) -> Self {
        Player::Mpv
    }

    pub const fn resolve_supported_for_host(self) -> Self {
        Player::Mpv
    }

    pub const fn next(self) -> Self {
        Player::Mpv
    }

    pub const fn label(self) -> &'static str {
        "mpv (Universal · 4K GLSL · IPC · PiP)"
    }

    pub const fn as_str(self) -> &'static str {
        "mpv"
    }
}

/// Real-time GPU mastering, compression cleanup & 4K super-resolution GLSL shader profile for `mpv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VideoShaderMode {
    Off,
    Balanced,
    #[default]
    #[serde(alias = "ultra", alias = "reference4k", alias = "reference_4k")]
    Reference4K,
    #[serde(alias = "neural", alias = "neural_cinema", alias = "fsrcnnx")]
    NeuralCinema,
    #[serde(alias = "anime", alias = "anime_4k")]
    Anime4K,
}

#[allow(dead_code)]
impl VideoShaderMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Balanced,
            Self::Balanced => Self::Reference4K,
            Self::Reference4K => Self::NeuralCinema,
            Self::NeuralCinema => Self::Anime4K,
            Self::Anime4K => Self::Off,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Balanced => "balanced",
            Self::Reference4K => "reference4k",
            Self::NeuralCinema => "neuralcinema",
            Self::Anime4K => "anime4k",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Raw Stream)",
            Self::Balanced => "Balanced (Deblock + 4:4:4 + SSIM)",
            Self::Reference4K => "Reference 4K Studio (Deblock + 4:4:4 + 2x RCAS + SSIM)",
            Self::NeuralCinema => "Neural Cinema 4K (ArtCNN-C4F16 FP16 + SSIM + 4:4:4)",
            Self::Anime4K => "Anime4K Restore (Line Reconstruction + 2x + SSIM)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off (Raw Stream)",
            Self::Balanced => "Balanced (Deblock + SSIM)",
            Self::Reference4K => "Reference 4K Studio",
            Self::NeuralCinema => "Neural Cinema 4K (ArtCNN)",
            Self::Anime4K => "Anime4K Restore (2x)",
        }
    }

    pub const fn detail_summary(self) -> &'static str {
        match self {
            Self::Off => "Native decoded stream without post-processing",
            Self::Balanced => "Bilateral deblock + 4:4:4 chroma + SSimDownscaler",
            Self::Reference4K => "AV1/VP9 deblock + 4:4:4 + 2x RCAS + SSIM",
            Self::NeuralCinema => "ArtCNN-C4F16 FP16 neural CNN + SSimDownscaler",
            Self::Anime4K => "Line-art contour reconstruction + 2x + SSIM",
        }
    }

    /// Curated zero-cost Picture EQ preset paired with this upscaling mode.
    /// Users can switch back to `PicturePreset::Neutral` (or `Custom`) at any time.
    pub const fn recommended_picture_preset(self) -> PicturePreset {
        match self {
            Self::Reference4K => PicturePreset::NaturalEnhance,
            Self::NeuralCinema => PicturePreset::Cinema,
            Self::Anime4K => PicturePreset::AnimeVivid,
            Self::Balanced | Self::Off => PicturePreset::Neutral,
        }
    }
}

/// SponsorBlock auto-skip behavior when watching in `mpv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SponsorBlockMode {
    #[default]
    AutoSkipAll,
    SponsorOnly,
    ShowChaptersOnly,
    Custom,
    Off,
}

#[allow(dead_code)]
impl SponsorBlockMode {
    pub const fn next(self) -> Self {
        match self {
            Self::AutoSkipAll => Self::SponsorOnly,
            Self::SponsorOnly => Self::ShowChaptersOnly,
            Self::ShowChaptersOnly => Self::Custom,
            Self::Custom => Self::Off,
            Self::Off => Self::AutoSkipAll,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoSkipAll => "Auto-Skip All",
            Self::SponsorOnly => "Sponsors Only",
            Self::ShowChaptersOnly => "Show Badges Only",
            Self::Custom => "Custom Rules",
            Self::Off => "Disabled",
        }
    }

    pub fn categories(self) -> &'static [&'static str] {
        match self {
            Self::AutoSkipAll | Self::ShowChaptersOnly | Self::Custom => &[
                "sponsor",
                "selfpromo",
                "interaction",
                "intro",
                "outro",
                "preview",
                "music_offtopic",
                "filler",
            ],
            Self::SponsorOnly => &["sponsor"],
            Self::Off => &[],
        }
    }

    pub fn auto_skips_category(self, category: &str) -> bool {
        self.auto_skips_category_with_outro(category, false)
    }

    pub fn auto_skips_category_with_outro(self, category: &str, skip_outro: bool) -> bool {
        if category == "outro" && !skip_outro {
            return false;
        }
        match self {
            Self::AutoSkipAll => true,
            Self::SponsorOnly => category == "sponsor",
            Self::ShowChaptersOnly | Self::Off | Self::Custom => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SponsorCategoryPolicy {
    #[default]
    AutoSkip,
    NotifyOnly,
    Ignore,
}

#[allow(dead_code)]
impl SponsorCategoryPolicy {
    pub const fn next(self) -> Self {
        match self {
            Self::AutoSkip => Self::NotifyOnly,
            Self::NotifyOnly => Self::Ignore,
            Self::Ignore => Self::AutoSkip,
        }
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::AutoSkip => "[SKIP]",
            Self::NotifyOnly => "[NOTF]",
            Self::Ignore => "[IGNR]",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoSkip => "Auto-Skip",
            Self::NotifyOnly => "Notify Only",
            Self::Ignore => "Ignore",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsorCategoryRules {
    #[serde(default = "default_policy_skip")]
    pub sponsor: SponsorCategoryPolicy,
    #[serde(default = "default_policy_skip")]
    pub selfpromo: SponsorCategoryPolicy,
    #[serde(default = "default_policy_skip")]
    pub interaction: SponsorCategoryPolicy,
    #[serde(default = "default_policy_skip")]
    pub intro: SponsorCategoryPolicy,
    #[serde(default = "default_policy_ignore")]
    pub outro: SponsorCategoryPolicy,
    #[serde(default = "default_policy_skip")]
    pub preview: SponsorCategoryPolicy,
    #[serde(default = "default_policy_notify")]
    pub filler: SponsorCategoryPolicy,
    #[serde(default = "default_policy_skip")]
    pub music_offtopic: SponsorCategoryPolicy,
}

fn default_policy_skip() -> SponsorCategoryPolicy {
    SponsorCategoryPolicy::AutoSkip
}
fn default_policy_notify() -> SponsorCategoryPolicy {
    SponsorCategoryPolicy::NotifyOnly
}
fn default_policy_ignore() -> SponsorCategoryPolicy {
    SponsorCategoryPolicy::Ignore
}

impl Default for SponsorCategoryRules {
    fn default() -> Self {
        Self {
            sponsor: SponsorCategoryPolicy::AutoSkip,
            selfpromo: SponsorCategoryPolicy::AutoSkip,
            interaction: SponsorCategoryPolicy::AutoSkip,
            intro: SponsorCategoryPolicy::AutoSkip,
            outro: SponsorCategoryPolicy::Ignore,
            preview: SponsorCategoryPolicy::AutoSkip,
            filler: SponsorCategoryPolicy::NotifyOnly,
            music_offtopic: SponsorCategoryPolicy::AutoSkip,
        }
    }
}

#[allow(dead_code)]
impl SponsorCategoryRules {
    pub fn policy_for(&self, cat: &str) -> SponsorCategoryPolicy {
        match cat {
            "sponsor" => self.sponsor,
            "selfpromo" => self.selfpromo,
            "interaction" => self.interaction,
            "intro" => self.intro,
            "outro" => self.outro,
            "preview" => self.preview,
            "filler" => self.filler,
            "music_offtopic" => self.music_offtopic,
            _ => SponsorCategoryPolicy::Ignore,
        }
    }

    pub fn set_policy(&mut self, cat: &str, p: SponsorCategoryPolicy) {
        match cat {
            "sponsor" => self.sponsor = p,
            "selfpromo" => self.selfpromo = p,
            "interaction" => self.interaction = p,
            "intro" => self.intro = p,
            "outro" => self.outro = p,
            "preview" => self.preview = p,
            "filler" => self.filler = p,
            "music_offtopic" => self.music_offtopic = p,
            _ => {}
        }
    }

    pub fn cycle_category(&mut self, cat: &str) -> SponsorCategoryPolicy {
        let next = self.policy_for(cat).next();
        self.set_policy(cat, next);
        next
    }

    pub fn effective_policy(
        &self,
        mode: SponsorBlockMode,
        skip_outro: bool,
        cat: &str,
    ) -> SponsorCategoryPolicy {
        match mode {
            SponsorBlockMode::Off => SponsorCategoryPolicy::Ignore,
            SponsorBlockMode::ShowChaptersOnly => SponsorCategoryPolicy::NotifyOnly,
            SponsorBlockMode::SponsorOnly => {
                if cat == "sponsor" {
                    SponsorCategoryPolicy::AutoSkip
                } else {
                    SponsorCategoryPolicy::Ignore
                }
            }
            SponsorBlockMode::AutoSkipAll => {
                if cat == "outro" && !skip_outro {
                    SponsorCategoryPolicy::Ignore
                } else {
                    SponsorCategoryPolicy::AutoSkip
                }
            }
            SponsorBlockMode::Custom => {
                if cat == "outro" && !skip_outro && self.outro == SponsorCategoryPolicy::AutoSkip {
                    SponsorCategoryPolicy::NotifyOnly
                } else {
                    self.policy_for(cat)
                }
            }
        }
    }
}

/// Controls whether YouTube multi-language AI/creator audio dubbing is used or suppressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DubPreference {
    #[default]
    OriginalOnly,
    PreferDubbed,
}

#[allow(dead_code)]
impl DubPreference {
    pub const fn toggle(self) -> Self {
        match self {
            Self::OriginalOnly => Self::PreferDubbed,
            Self::PreferDubbed => Self::OriginalOnly,
        }
    }

    pub const fn is_dub_on(self) -> bool {
        matches!(self, Self::PreferDubbed)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::OriginalOnly => "OFF (Original Audio)",
            Self::PreferDubbed => "ON (Dubbed Track)",
        }
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::OriginalOnly => "ORIG",
            Self::PreferDubbed => "DUB",
        }
    }
}

pub const DUB_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English (en)"),
    ("ar", "Arabic (ar)"),
    ("ja", "Japanese (ja)"),
    ("es", "Spanish (es)"),
    ("fr", "French (fr)"),
    ("de", "German (de)"),
    ("ko", "Korean (ko)"),
    ("pt", "Portuguese (pt)"),
    ("hi", "Hindi (hi)"),
];

pub fn dub_lang_label(code: &str) -> &'static str {
    DUB_LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, l)| *l)
        .unwrap_or("English (en)")
}

pub fn next_dub_lang(current: &str) -> String {
    let idx = DUB_LANGUAGES
        .iter()
        .position(|(c, _)| *c == current)
        .map(|i| (i + 1) % DUB_LANGUAGES.len())
        .unwrap_or(0);
    DUB_LANGUAGES[idx].0.to_string()
}

/// Optional Google OAuth2 client settings for in-app Device Code & Kitty Split PKCE flows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleOAuthConfig {
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default = "default_true")]
    pub prefer_kitty_split: bool,
}

impl Default for GoogleOAuthConfig {
    fn default() -> Self {
        Self {
            client_id: None,
            client_secret: None,
            prefer_kitty_split: true,
        }
    }
}

/// Cache TTLs (in seconds) controlling SWR background refresh cadence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheConfig {
    pub recommended_ttl: u64,
    pub subscriptions_ttl: u64,
    pub history_ttl: u64,
    pub watch_later_ttl: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            recommended_ttl: 60 * 5,       // 5 minutes (fresh Home Feed parity)
            subscriptions_ttl: 60 * 15,    // 15 minutes
            history_ttl: 60 * 60,          // 1 hour
            watch_later_ttl: 60 * 60 * 6,  // 6 hours
        }
    }
}

/// Local LAN mobile remote WebSocket/HTTP server settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_remote_port")]
    pub port: u16,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: default_remote_port(),
        }
    }
}

/// AirPlay & DLNA TV cast discovery configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastConfig {
    #[serde(default = "default_true")]
    pub auto_discover: bool,
    #[serde(default = "default_cast_timeout")]
    pub scan_timeout_ms: u64,
}

impl Default for CastConfig {
    fn default() -> Self {
        Self {
            auto_discover: true,
            scan_timeout_ms: default_cast_timeout(),
        }
    }
}

/// GitHub Release self-update preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "default_true")]
    pub check_on_startup: bool,
    #[serde(default = "default_true")]
    pub auto_install: bool,
    #[serde(default)]
    pub check_interval: u64,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            check_on_startup: true,
            auto_install: true,
            check_interval: 0,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_remote_port() -> u16 {
    8485
}

fn default_cast_timeout() -> u64 {
    500
}

fn default_sub_lang() -> String {
    "English".to_string()
}

fn default_dub_lang() -> String {
    "en".to_string()
}

fn default_theme_index() -> usize {
    2 // Phaenna
}

/// Resource / GPU mastering trade-off preset (`Efficient`, `Balanced`, `Quality`, `Manual`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceMode {
    #[default]
    Swift,
    Efficient,
    Balanced,
    Quality,
    Manual,
}

#[allow(dead_code)]
impl PerformanceMode {
    pub const ALL: [Self; 5] = [
        Self::Swift,
        Self::Efficient,
        Self::Balanced,
        Self::Quality,
        Self::Manual,
    ];

    pub const fn next(self) -> Self {
        match self {
            Self::Swift => Self::Efficient,
            Self::Efficient => Self::Balanced,
            Self::Balanced => Self::Quality,
            Self::Quality => Self::Manual,
            Self::Manual => Self::Swift,
        }
    }

    pub const fn is_swift(self) -> bool {
        matches!(self, Self::Swift)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Swift => "Swift",
            Self::Efficient => "Efficient",
            Self::Balanced => "Balanced",
            Self::Quality => "Quality",
            Self::Manual => "Manual",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Swift => "SWIFT",
            Self::Efficient => "ECO",
            Self::Balanced => "BAL",
            Self::Quality => "MAX",
            Self::Manual => "MAN",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::Swift => "Instant start | 1440p HW VP9 | 0 shaders | Manual reduce",
            Self::Efficient => "~350MB RAM | 48M buf | Light Luma CAS",
            Self::Balanced => "~650MB RAM | Cool HW VP9 | 1x 4:4:4 + Deblock",
            Self::Quality => "~1.4GB RAM | 512M buf | Full 4K 2x Master",
            Self::Manual => "Custom Manual GPU / Thermal / Codec Profile",
        }
    }

    pub const fn demuxer_limits(self) -> (&'static str, &'static str) {
        ManualMasteringConfig::from_preset(self).demuxer_cache.limits()
    }

    pub const fn demuxer_max_bytes_num(self) -> u64 {
        ManualMasteringConfig::from_preset(self).demuxer_cache.max_bytes_num()
    }

    pub const fn loads_multistreams(self, config_multi: bool) -> bool {
        match self {
            Self::Swift | Self::Efficient => false,
            Self::Balanced | Self::Quality | Self::Manual => config_multi,
        }
    }
}

/// 2x Super-Resolution framebuffer scaling policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SuperResMode {
    #[default]
    Off,
    Auto1080p,
    Always2x,
}

#[allow(dead_code)]
impl SuperResMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Auto1080p,
            Self::Auto1080p => Self::Always2x,
            Self::Always2x => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF (1x Native)",
            Self::Auto1080p => "<=1080p Only (2x)",
            Self::Always2x => "ON (Always 2x 5K)",
        }
    }
}

/// Hardware-optimal silicon auto-selection vs explicit VP9/HEVC or AV1 priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CodecPriority {
    #[default]
    AutoSilicon,
    Vp9HwFirst,
    Av1First,
}

impl CodecPriority {
    pub const fn next(self) -> Self {
        match self {
            Self::AutoSilicon => Self::Vp9HwFirst,
            Self::Vp9HwFirst => Self::Av1First,
            Self::Av1First => Self::AutoSilicon,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoSilicon => "Auto-Silicon (HW Optimal)",
            Self::Vp9HwFirst => "VP9/HEVC HW (Cool)",
            Self::Av1First => "AV1 First (Max Comp)",
        }
    }

    /// Resolves `AutoSilicon` dynamically against the detected host GPU/Media Engine.
    pub fn resolve_for_host(self) -> Self {
        match self {
            Self::AutoSilicon => {
                crate::services::platform::detect_device_profile().recommended_codec_priority()
            }
            other => other,
        }
    }

    pub fn format_sort_vcodec(self) -> &'static str {
        match self.resolve_for_host() {
            Self::Vp9HwFirst | Self::AutoSilicon => "vp9.2:vp9:h264:av01",
            Self::Av1First => "av01:vp9.2:vp9",
        }
    }
}

/// Cross-platform `mpv` video decoding recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HwdecMode {
    #[default]
    AutoZeroCopy,
    #[serde(alias = "video_toolbox")]
    FullGpu,
    AutoSafe,
    CpuSmoothQueue,
    Off,
}

impl HwdecMode {
    pub const ALL: [Self; 5] = [
        Self::AutoZeroCopy,
        Self::FullGpu,
        Self::AutoSafe,
        Self::CpuSmoothQueue,
        Self::Off,
    ];

    pub const fn next(self) -> Self {
        match self {
            Self::AutoZeroCopy => Self::FullGpu,
            Self::FullGpu => Self::AutoSafe,
            Self::AutoSafe => Self::CpuSmoothQueue,
            Self::CpuSmoothQueue => Self::Off,
            Self::Off => Self::AutoZeroCopy,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoZeroCopy => "Auto Optimal",
            Self::FullGpu => "Full GPU (Vulkan First)",
            Self::AutoSafe => "Safe Compatibility",
            Self::CpuSmoothQueue => "Smooth CPU Queue",
            Self::Off => "Exact CPU (Reference)",
        }
    }

    /// Resolve this decoding recipe against an explicit device profile and player capabilities.
    pub fn resolve_mpv_hwdec(
        self,
        dev: &crate::services::platform::DeviceProfile,
        caps: &crate::services::platform::PlayerCapabilities,
    ) -> &'static str {
        match self {
            Self::AutoZeroCopy => {
                if !dev.has_any_hw_decode() && caps.has_vd_queue {
                    "no"
                } else {
                    dev.recommended_hwdec
                }
            }
            Self::FullGpu => match dev.os_label.as_str() {
                "macOS" => "videotoolbox",
                "Windows" => {
                    if caps.has_vulkan {
                        "vulkan,d3d11va,auto-safe"
                    } else {
                        "d3d11va,auto-safe"
                    }
                }
                _ => match dev.gpu_vendor {
                    crate::services::platform::GpuVendor::Nvidia => {
                        if caps.has_vulkan {
                            "vulkan,nvdec,vaapi,auto-safe"
                        } else {
                            "nvdec,vaapi,auto-safe"
                        }
                    }
                    crate::services::platform::GpuVendor::Apple => "vaapi,auto-safe",
                    _ => {
                        if caps.has_vulkan {
                            "vulkan,vaapi,auto-safe"
                        } else {
                            "vaapi,auto-safe"
                        }
                    }
                },
            },
            Self::AutoSafe => "auto-safe",
            Self::CpuSmoothQueue | Self::Off => "no",
        }
    }

    /// Strict safety invariant: `vd-queue-enable=yes` is ONLY active when `hwdec` resolves to `"no"`
    /// AND the user is in `CpuSmoothQueue` or `AutoZeroCopy` on a software-decode-only host.
    pub fn wants_sw_decode_queue(
        self,
        dev: &crate::services::platform::DeviceProfile,
        caps: &crate::services::platform::PlayerCapabilities,
    ) -> bool {
        caps.has_vd_queue
            && self.resolve_mpv_hwdec(dev, caps) == "no"
            && matches!(self, Self::CpuSmoothQueue | Self::AutoZeroCopy)
    }

    /// Whether FFmpeg's fast software decode mode (`--vd-lavc-fast=yes`) should be used.
    /// Disabled for `Off` (Exact CPU Reference).
    pub fn wants_fast_sw_decode(self, dev: &crate::services::platform::DeviceProfile) -> bool {
        match self {
            Self::Off => false,
            Self::CpuSmoothQueue => true,
            _ => !dev.has_any_hw_decode(),
        }
    }

    /// Resolves this decoding recipe against the detected host profile & player capabilities.
    pub fn effective_mpv_value(self) -> &'static str {
        let dev = crate::services::platform::detect_device_profile();
        let caps = crate::services::platform::detect_player_capabilities();
        self.resolve_mpv_hwdec(dev, caps)
    }
}

/// Luminance-weighted temporal micro-grain restoration tier (`0` cost ~2 ALU ops/px).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OrganicGrainTier {
    Off,
    #[default]
    Subtle,
    Cinema,
}

#[allow(dead_code)]
impl OrganicGrainTier {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Subtle,
            Self::Subtle => Self::Cinema,
            Self::Cinema => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Subtle => "Subtle Studio (Default)",
            Self::Cinema => "Cinema Film",
        }
    }

    pub const fn luma_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Subtle => 0.008,
            Self::Cinema => 0.014,
        }
    }
}

/// Real-time thermal, power & stream BPP governor aggressiveness inside `mpv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DynamicGovernorMode {
    #[default]
    Auto,
    CoolGuard,
    MaxLocked,
    Off,
}

#[allow(dead_code)]
impl DynamicGovernorMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::CoolGuard,
            Self::CoolGuard => Self::MaxLocked,
            Self::MaxLocked => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "AUTO · Smart Uncompressed",
            Self::CoolGuard => "COOL GUARD · Battery/Quiet",
            Self::MaxLocked => "MAX LOCKED · Override",
            Self::Off => "OFF (Static Preset)",
        }
    }

    pub const fn mpv_opt_value(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CoolGuard => "cool",
            Self::MaxLocked => "max",
            Self::Off => "off",
        }
    }
}

/// HDR tone-mapping curve in `vo=gpu-next`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToneMapMode {
    #[default]
    Spline,
    Bt2446a,
    St2094_40,
}

impl ToneMapMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Spline => Self::Bt2446a,
            Self::Bt2446a => Self::St2094_40,
            Self::St2094_40 => Self::Spline,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Spline => "Spline (Balanced)",
            Self::Bt2446a => "BT.2446a (Broadcast)",
            Self::St2094_40 => "ST2094-40 (Dynamic)",
        }
    }

    pub const fn mpv_value(self) -> &'static str {
        match self {
            Self::Spline => "spline",
            Self::Bt2446a => "bt.2446a",
            Self::St2094_40 => "st2094-40",
        }
    }
}

/// Active GLSL post-processing stage chain depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlslStageMode {
    Off,
    LightCas,
    #[default]
    Guided444,
    FullMastering,
}

impl GlslStageMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::LightCas,
            Self::LightCas => Self::Guided444,
            Self::Guided444 => Self::FullMastering,
            Self::FullMastering => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF (Raw Stream)",
            Self::LightCas => "Light Luma CAS",
            Self::Guided444 => "Fast Guided 4:4:4",
            Self::FullMastering => "Full 4K Pipeline",
        }
    }
}

/// Gradient debanding pass count and temporal dithering budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DebandTier {
    Off,
    #[default]
    OnePassCool,
    ThreePassStudio,
}

#[allow(dead_code)]
impl DebandTier {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::OnePassCool,
            Self::OnePassCool => Self::ThreePassStudio,
            Self::ThreePassStudio => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF (Zero GPU)",
            Self::OnePassCool => "1-Pass (Cool)",
            Self::ThreePassStudio => "3-Pass (Studio)",
        }
    }
}

/// GPU luma/chroma scaler kernel preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuScalerMode {
    #[default]
    Spline36,
    EwaLanczos,
    EwaLanczosSharp,
}

#[allow(dead_code)]
impl GpuScalerMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Spline36 => Self::EwaLanczos,
            Self::EwaLanczos => Self::EwaLanczosSharp,
            Self::EwaLanczosSharp => Self::Spline36,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Spline36 => "Spline36 + Mitchell",
            Self::EwaLanczos => "EWA Lanczos",
            Self::EwaLanczosSharp => "EWA LanczosSharp",
        }
    }
}

/// Demuxer forward/back RAM buffer capacity preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DemuxerCachePreset {
    Small48M,
    #[default]
    Medium160M,
    Large512M,
}

impl DemuxerCachePreset {
    pub const fn next(self) -> Self {
        match self {
            Self::Small48M => Self::Medium160M,
            Self::Medium160M => Self::Large512M,
            Self::Large512M => Self::Small48M,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Small48M => "48 MiB / 16 MiB",
            Self::Medium160M => "160 MiB / 48 MiB",
            Self::Large512M => "512 MiB / 128 MiB",
        }
    }

    pub const fn limits(self) -> (&'static str, &'static str) {
        match self {
            Self::Small48M => ("48MiB", "16MiB"),
            Self::Medium160M => ("160MiB", "48MiB"),
            Self::Large512M => ("512MiB", "128MiB"),
        }
    }

    /// Cap non-Manual demuxer cache to `Small48M` (64 MiB total vs 208 MiB) on <=8 GB RAM hosts
    /// to prevent RAM pressure while keeping ample VOD buffer headroom.
    pub const fn effective_for_host(self, perf: PerformanceMode, ram_gb: Option<u32>) -> Self {
        if matches!(perf, PerformanceMode::Manual) {
            return self;
        }
        match (self, ram_gb) {
            (Self::Medium160M, Some(gb)) if gb <= 8 => Self::Small48M,
            _ => self,
        }
    }

    pub const fn max_bytes_num(self) -> u64 {
        match self {
            Self::Small48M => 48 * 1024 * 1024,
            Self::Medium160M => 160 * 1024 * 1024,
            Self::Large512M => 512 * 1024 * 1024,
        }
    }
}

/// Granular per-stage GPU, HDR, codec, and buffer configuration for `PerformanceMode::Manual`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualMasteringConfig {
    #[serde(default)]
    pub super_res: SuperResMode,
    #[serde(default)]
    pub codec_priority: CodecPriority,
    #[serde(default)]
    pub hwdec: HwdecMode,
    #[serde(default)]
    pub hdr_compute_peak: bool,
    #[serde(default)]
    pub tone_map: ToneMapMode,
    #[serde(default)]
    pub glsl_stage: GlslStageMode,
    #[serde(default)]
    pub deband: DebandTier,
    #[serde(default)]
    pub gpu_scaler: GpuScalerMode,
    #[serde(default)]
    pub demuxer_cache: DemuxerCachePreset,
    #[serde(default)]
    pub organic_grain: OrganicGrainTier,
    #[serde(default)]
    pub governor_mode: DynamicGovernorMode,
}

impl Default for ManualMasteringConfig {
    fn default() -> Self {
        Self::from_preset(PerformanceMode::Balanced)
    }
}

impl ManualMasteringConfig {
    pub const fn from_preset(mode: PerformanceMode) -> Self {
        match mode {
            PerformanceMode::Swift => Self {
                super_res: SuperResMode::Off,
                codec_priority: CodecPriority::Vp9HwFirst,
                hwdec: HwdecMode::AutoZeroCopy,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::Off,
                deband: DebandTier::Off,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Small48M,
                organic_grain: OrganicGrainTier::Off,
                governor_mode: DynamicGovernorMode::CoolGuard,
            },
            PerformanceMode::Efficient => Self {
                super_res: SuperResMode::Off,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: HwdecMode::AutoZeroCopy,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::LightCas,
                deband: DebandTier::Off,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Small48M,
                organic_grain: OrganicGrainTier::Off,
                governor_mode: DynamicGovernorMode::CoolGuard,
            },
            PerformanceMode::Balanced | PerformanceMode::Manual => Self {
                super_res: SuperResMode::Off,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: HwdecMode::AutoZeroCopy,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::Guided444,
                deband: DebandTier::OnePassCool,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Medium160M,
                organic_grain: OrganicGrainTier::Subtle,
                governor_mode: DynamicGovernorMode::Auto,
            },
            PerformanceMode::Quality => Self {
                super_res: SuperResMode::Auto1080p,
                codec_priority: CodecPriority::AutoSilicon,
                hwdec: HwdecMode::AutoZeroCopy,
                hdr_compute_peak: false,
                tone_map: ToneMapMode::Spline,
                glsl_stage: GlslStageMode::FullMastering,
                deband: DebandTier::OnePassCool,
                gpu_scaler: GpuScalerMode::Spline36,
                demuxer_cache: DemuxerCachePreset::Medium160M,
                organic_grain: OrganicGrainTier::Subtle,
                governor_mode: DynamicGovernorMode::Auto,
            },
        }
    }
}

/// Interface complexity mode: `Lite` ("Sprout" — clean presets & zero jargon) vs `Pro` ("Savage" — full Studio & power controls).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiMode {
    #[serde(alias = "sprout")]
    Lite,
    #[default]
    #[serde(alias = "savage")]
    Pro,
}

impl UiMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lite => "Sprout",
            Self::Pro => "Savage",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Lite => Self::Pro,
            Self::Pro => Self::Lite,
        }
    }

    pub const fn is_lite(self) -> bool {
        matches!(self, Self::Lite)
    }
}

/// 120Hz display refresh cadence & GPU motion interpolation profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MotionMode {
    Off,
    #[default]
    Cadence,
    Smooth120Hz,
}

#[allow(dead_code)]
impl MotionMode {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Cadence,
            Self::Cadence => Self::Smooth120Hz,
            Self::Smooth120Hz => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Native FPS)",
            Self::Cadence => "Cadence (120Hz Match)",
            Self::Smooth120Hz => "Smooth 120Hz",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Off => "NAT",
            Self::Cadence => "120C",
            Self::Smooth120Hz => "120S",
        }
    }
}

/// Live broadcast optimization profile controlling buffer depth, CDN codec cap, and edge catch-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LiveStreamMode {
    LowLatency,
    #[default]
    BalancedLive,
    SmoothDvr,
    Off,
}

impl LiveStreamMode {
    pub const fn next(self) -> Self {
        match self {
            Self::LowLatency => Self::BalancedLive,
            Self::BalancedLive => Self::SmoothDvr,
            Self::SmoothDvr => Self::Off,
            Self::Off => Self::LowLatency,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::LowLatency => "Low-Latency (3s buf)",
            Self::BalancedLive => "Balanced Live (6s buf)",
            Self::SmoothDvr => "Smooth DVR (20s buf)",
            Self::Off => "Off (VOD Pipeline)",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::LowLatency => "LIVE-LL",
            Self::BalancedLive => "LIVE-BAL",
            Self::SmoothDvr => "LIVE-DVR",
            Self::Off => "LIVE-OFF",
        }
    }

    pub const fn readahead_secs(self) -> u32 {
        match self {
            Self::LowLatency => 3,
            Self::BalancedLive => 6,
            Self::SmoothDvr => 20,
            Self::Off => 10,
        }
    }

    pub const fn cache_pause_wait_secs(self) -> f64 {
        match self {
            Self::LowLatency => 1.2,
            Self::BalancedLive => 2.5,
            Self::SmoothDvr => 4.0,
            Self::Off => 1.5,
        }
    }

    pub const fn cache_pause_initial(self) -> bool {
        !matches!(self, Self::LowLatency)
    }

    pub const fn demuxer_limits(self) -> (&'static str, &'static str) {
        match self {
            Self::LowLatency => ("24MiB", "8MiB"),
            Self::BalancedLive => ("48MiB", "32MiB"),
            Self::SmoothDvr => ("96MiB", "128MiB"),
            Self::Off => ("160MiB", "48MiB"),
        }
    }

    pub const fn catchup_threshold_and_speed(self) -> Option<(f64, f64, f64)> {
        match self {
            Self::LowLatency => Some((6.0, 2.2, 1.06)),
            Self::BalancedLive => Some((12.0, 4.5, 1.04)),
            Self::SmoothDvr | Self::Off => None,
        }
    }
}

/// Persistent application configuration for Phaenna (`config.toml`).
/// Root user configuration persisted to `<config_dir>/config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisConfig {
    #[serde(default = "default_daily_budget_mins")]
    pub daily_budget_mins: u32,
}

fn default_daily_budget_mins() -> u32 {
    60
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            daily_budget_mins: default_daily_budget_mins(),
        }
    }
}

/// Color-grade equalizer preset for `mpv` picture controls (`brightness`, `contrast`,
/// `saturation`, `gamma`, `hue`, `sharpen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PicturePreset {
    #[default]
    Neutral,
    NaturalEnhance,
    Cinema,
    OledPunch,
    HdrPop,
    AnimeVivid,
    StudioCrisp,
    WarmFilm,
    ShadowBoost,
    Daylight,
    NightWarm,
    NoirBw,
    Custom,
}

#[allow(dead_code)]
impl PicturePreset {
    pub const PRESETS_12: [Self; 12] = [
        Self::Neutral,
        Self::NaturalEnhance,
        Self::Cinema,
        Self::OledPunch,
        Self::HdrPop,
        Self::AnimeVivid,
        Self::StudioCrisp,
        Self::WarmFilm,
        Self::ShadowBoost,
        Self::Daylight,
        Self::NightWarm,
        Self::NoirBw,
    ];

    pub const ALL: [Self; 13] = [
        Self::Neutral,
        Self::NaturalEnhance,
        Self::Cinema,
        Self::OledPunch,
        Self::HdrPop,
        Self::AnimeVivid,
        Self::StudioCrisp,
        Self::WarmFilm,
        Self::ShadowBoost,
        Self::Daylight,
        Self::NightWarm,
        Self::NoirBw,
        Self::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::NaturalEnhance => "Natural Enhance",
            Self::Cinema => "Cinema",
            Self::OledPunch => "OLED Punch",
            Self::HdrPop => "HDR Pop",
            Self::AnimeVivid => "Anime Vivid",
            Self::StudioCrisp => "Studio Crisp",
            Self::WarmFilm => "Warm 35mm Film",
            Self::ShadowBoost => "Shadow Boost",
            Self::Daylight => "Daylight",
            Self::NightWarm => "Night Warm",
            Self::NoirBw => "Noir B&W",
            Self::Custom => "Custom",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::NaturalEnhance => "Natural+",
            Self::Cinema => "Cinema",
            Self::OledPunch => "OLED",
            Self::HdrPop => "HDR Pop",
            Self::AnimeVivid => "Anime",
            Self::StudioCrisp => "Crisp",
            Self::WarmFilm => "35mm",
            Self::ShadowBoost => "Shadow+",
            Self::Daylight => "Daylight",
            Self::NightWarm => "Night",
            Self::NoirBw => "Noir",
            Self::Custom => "Custom",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Neutral => "Reference creator output (all sliders zeroed)",
            Self::NaturalEnhance => "Subtle everyday clarity, gentle contrast & lifelike tones",
            Self::Cinema => "Filmic contrast curve + subtle highlight roll-off",
            Self::OledPunch => "Deepened true blacks + vibrant color punch for OLED",
            Self::HdrPop => "Expanded perceived dynamic range & crisp highlights",
            Self::AnimeVivid => "Rich cel-color vibrancy & crisp line-art definition",
            Self::StudioCrisp => "Neutral tone + sharp text/UI clarity for tutorials & code",
            Self::WarmFilm => "Cozy 35mm golden warmth with gentle shadow roll-off",
            Self::ShadowBoost => "Lifts crushed dark scenes without clipping bright whites",
            Self::Daylight => "Shadow & gamma lift for bright daytime rooms",
            Self::NightWarm => "Low-glare darkened whites + warm late-night tint",
            Self::NoirBw => "High-contrast monochrome cinema (-100% saturation)",
            Self::Custom => "User-customized 6-channel color grade",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Neutral => Self::NaturalEnhance,
            Self::NaturalEnhance => Self::Cinema,
            Self::Cinema => Self::OledPunch,
            Self::OledPunch => Self::HdrPop,
            Self::HdrPop => Self::AnimeVivid,
            Self::AnimeVivid => Self::StudioCrisp,
            Self::StudioCrisp => Self::WarmFilm,
            Self::WarmFilm => Self::ShadowBoost,
            Self::ShadowBoost => Self::Daylight,
            Self::Daylight => Self::NightWarm,
            Self::NightWarm => Self::NoirBw,
            Self::NoirBw => Self::Custom,
            Self::Custom => Self::Neutral,
        }
    }

    pub const fn grade(self) -> PictureGrade {
        match self {
            Self::Neutral | Self::Custom => PictureGrade {
                brightness: 0,
                contrast: 0,
                saturation: 0,
                gamma: 0,
                hue: 0,
                sharpness: 0,
            },
            Self::NaturalEnhance => PictureGrade {
                brightness: 1,
                contrast: 4,
                saturation: 5,
                gamma: 1,
                hue: 0,
                sharpness: 8,
            },
            Self::Cinema => PictureGrade {
                brightness: -2,
                contrast: 6,
                saturation: 4,
                gamma: -4,
                hue: 0,
                sharpness: 8,
            },
            Self::OledPunch => PictureGrade {
                brightness: -3,
                contrast: 10,
                saturation: 12,
                gamma: -6,
                hue: 0,
                sharpness: 12,
            },
            Self::HdrPop => PictureGrade {
                brightness: -1,
                contrast: 9,
                saturation: 8,
                gamma: -3,
                hue: 0,
                sharpness: 10,
            },
            Self::AnimeVivid => PictureGrade {
                brightness: 0,
                contrast: 5,
                saturation: 14,
                gamma: -2,
                hue: 0,
                sharpness: 16,
            },
            Self::StudioCrisp => PictureGrade {
                brightness: 0,
                contrast: 3,
                saturation: 2,
                gamma: 2,
                hue: 0,
                sharpness: 18,
            },
            Self::WarmFilm => PictureGrade {
                brightness: -2,
                contrast: 4,
                saturation: 3,
                gamma: -2,
                hue: 4,
                sharpness: 4,
            },
            Self::ShadowBoost => PictureGrade {
                brightness: 5,
                contrast: 2,
                saturation: 3,
                gamma: 10,
                hue: 0,
                sharpness: 6,
            },
            Self::Daylight => PictureGrade {
                brightness: 10,
                contrast: 6,
                saturation: 4,
                gamma: 8,
                hue: 0,
                sharpness: 10,
            },
            Self::NightWarm => PictureGrade {
                brightness: -8,
                contrast: -4,
                saturation: -8,
                gamma: -6,
                hue: 6,
                sharpness: 0,
            },
            Self::NoirBw => PictureGrade {
                brightness: 0,
                contrast: 14,
                saturation: -100,
                gamma: -4,
                hue: 0,
                sharpness: 15,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PictureGrade {
    #[serde(default)]
    pub brightness: i64,
    #[serde(default)]
    pub contrast: i64,
    #[serde(default)]
    pub saturation: i64,
    #[serde(default)]
    pub gamma: i64,
    #[serde(default)]
    pub hue: i64,
    #[serde(default)]
    pub sharpness: i64,
}

#[allow(dead_code)]
impl PictureGrade {
    pub fn clamped(self) -> Self {
        Self {
            brightness: self.brightness.clamp(-50, 50),
            contrast: self.contrast.clamp(-50, 50),
            saturation: self.saturation.clamp(-100, 50),
            gamma: self.gamma.clamp(-50, 50),
            hue: self.hue.clamp(-50, 50),
            sharpness: self.sharpness.clamp(-50, 50),
        }
    }

    pub const fn is_neutral(self) -> bool {
        self.brightness == 0
            && self.contrast == 0
            && self.saturation == 0
            && self.gamma == 0
            && self.hue == 0
            && self.sharpness == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PictureConfig {
    #[serde(default)]
    pub preset: PicturePreset,
    #[serde(default)]
    pub custom_grade: PictureGrade,
}

impl PictureConfig {
    pub fn active_grade(&self) -> PictureGrade {
        match self.preset {
            PicturePreset::Custom => self.custom_grade.clamped(),
            preset => preset.grade(),
        }
    }
}

pub const EQ_BAND_FREQS_HZ: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const EQ_BAND_LABELS: [&str; 10] = [
    "31Hz", "62Hz", "125Hz", "250Hz", "500Hz", "1kHz", "2kHz", "4kHz", "8kHz", "16kHz",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AudioEqPreset {
    #[default]
    Flat,
    Harman,
    VoiceClarity,
    Podcast,
    BassBoost,
    DeepSub,
    TrebleCrisp,
    Rock,
    Electronic,
    HipHop,
    Acoustic,
    Jazz,
    Classical,
    WarmTube,
    LoFi,
    Loudness,
    Cinema,
    LateNight,
    Custom,
}

#[allow(dead_code)]
impl AudioEqPreset {
    pub const PRESETS_12: [Self; 12] = [
        Self::Flat,
        Self::VoiceClarity,
        Self::Podcast,
        Self::BassBoost,
        Self::DeepSub,
        Self::TrebleCrisp,
        Self::Rock,
        Self::Electronic,
        Self::Acoustic,
        Self::Jazz,
        Self::Cinema,
        Self::LateNight,
    ];

    /// Full 18-preset audiophile catalog sorted for the Music EQ Dropdown menu.
    pub const AUDIOPHILE_PRESETS: [Self; 18] = [
        Self::Flat,
        Self::Harman,
        Self::BassBoost,
        Self::DeepSub,
        Self::WarmTube,
        Self::Classical,
        Self::Jazz,
        Self::Acoustic,
        Self::Rock,
        Self::Electronic,
        Self::HipHop,
        Self::LoFi,
        Self::Loudness,
        Self::VoiceClarity,
        Self::TrebleCrisp,
        Self::Podcast,
        Self::Cinema,
        Self::LateNight,
    ];

    pub const ALL: [Self; 19] = [
        Self::Flat,
        Self::Harman,
        Self::BassBoost,
        Self::DeepSub,
        Self::WarmTube,
        Self::Classical,
        Self::Jazz,
        Self::Acoustic,
        Self::Rock,
        Self::Electronic,
        Self::HipHop,
        Self::LoFi,
        Self::Loudness,
        Self::VoiceClarity,
        Self::TrebleCrisp,
        Self::Podcast,
        Self::Cinema,
        Self::LateNight,
        Self::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat (Reference)",
            Self::Harman => "Harman Target",
            Self::VoiceClarity => "Vocal Presence",
            Self::Podcast => "Podcast Studio",
            Self::BassBoost => "Audiophile Bass+",
            Self::DeepSub => "Deep Sub",
            Self::TrebleCrisp => "Treble Air",
            Self::Rock => "Rock",
            Self::Electronic => "Electronic",
            Self::HipHop => "Hip-Hop",
            Self::Acoustic => "Acoustic",
            Self::Jazz => "Jazz",
            Self::Classical => "Classical",
            Self::WarmTube => "Warm Tube",
            Self::LoFi => "Lo-Fi / Chillhop",
            Self::Loudness => "Equal Loudness",
            Self::Cinema => "Cinema",
            Self::LateNight => "Late Night",
            Self::Custom => "Custom User Curve",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Harman => "Harman",
            Self::VoiceClarity => "Voice",
            Self::Podcast => "Podcast",
            Self::BassBoost => "Bass+",
            Self::DeepSub => "Deep Sub",
            Self::TrebleCrisp => "Treble+",
            Self::Rock => "Rock",
            Self::Electronic => "EDM",
            Self::HipHop => "HipHop",
            Self::Acoustic => "Acoustic",
            Self::Jazz => "Jazz",
            Self::Classical => "Classical",
            Self::WarmTube => "Tube",
            Self::LoFi => "Lo-Fi",
            Self::Loudness => "Loudness",
            Self::Cinema => "Cinema",
            Self::LateNight => "Night",
            Self::Custom => "Custom",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Flat => Self::Harman,
            Self::Harman => Self::BassBoost,
            Self::BassBoost => Self::DeepSub,
            Self::DeepSub => Self::WarmTube,
            Self::WarmTube => Self::Classical,
            Self::Classical => Self::Jazz,
            Self::Jazz => Self::Acoustic,
            Self::Acoustic => Self::Rock,
            Self::Rock => Self::Electronic,
            Self::Electronic => Self::HipHop,
            Self::HipHop => Self::LoFi,
            Self::LoFi => Self::Loudness,
            Self::Loudness => Self::VoiceClarity,
            Self::VoiceClarity => Self::TrebleCrisp,
            Self::TrebleCrisp => Self::Podcast,
            Self::Podcast => Self::Cinema,
            Self::Cinema => Self::LateNight,
            Self::LateNight | Self::Custom => Self::Flat,
        }
    }

    /// Calibrated 10-band graphic EQ gains (dB) at `[31Hz, 62Hz, 125Hz, 250Hz, 500Hz, 1kHz, 2kHz, 4kHz, 8kHz, 16kHz]`,
    /// tuned against Sean Olive Harman Target, AutoEq, and Fletcher-Munson equal-loudness contours.
    pub const fn band_gains_db(self) -> [i8; 10] {
        match self {
            Self::Flat | Self::Custom => [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            Self::Harman => [4, 3, 1, 0, -1, -1, 1, 3, 2, 1],
            Self::BassBoost => [5, 4, 2, -1, -1, -1, 0, 1, 1, 1],
            Self::DeepSub => [6, 5, 2, -1, -2, -1, 0, 2, 2, 1],
            Self::WarmTube => [1, 2, 3, 1, 0, -1, -2, -3, -4, -5],
            Self::Classical => [2, 1, 0, 0, 0, 0, 1, 1, 2, 2],
            Self::Jazz => [2, 1, 1, 0, -1, 0, 1, 2, 2, 3],
            Self::Acoustic => [1, 1, 1, -1, 0, 1, 2, 2, 2, 1],
            Self::Rock => [2, 3, 2, -1, -1, 0, 2, 3, 2, 1],
            Self::Electronic => [5, 4, 2, -1, -2, -1, 1, 2, 3, 3],
            Self::HipHop => [5, 4, 1, -1, -1, 0, 1, 2, 2, 1],
            Self::LoFi => [2, 3, 2, 1, 0, 2, 1, -1, -4, -6],
            Self::Loudness => [5, 4, 2, 0, -1, -2, 0, 2, 3, 4],
            Self::VoiceClarity => [-1, -1, 0, -2, 0, 1, 3, 2, 1, 0],
            Self::TrebleCrisp => [-1, 0, 0, 0, 0, 1, 2, 3, 4, 4],
            Self::Podcast => [-2, -1, 1, -1, 1, 2, 2, 1, 0, -1],
            Self::Cinema => [4, 3, 1, -1, 0, 2, 3, 2, 1, 2],
            Self::LateNight => [-3, -2, 1, 2, 1, 0, -1, -2, -4, -5],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AudioChannelMode {
    #[default]
    Stereo,
    Mono,
    Crossfeed,
    WideStage,
}

#[allow(dead_code)]
impl AudioChannelMode {
    pub const ALL: [Self; 4] = [Self::Stereo, Self::Mono, Self::Crossfeed, Self::WideStage];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Stereo => "Stereo 2.0 (Native)",
            Self::Mono => "Mono Downmix (Centered)",
            Self::Crossfeed => "Headphone Crossfeed (Natural Stage)",
            Self::WideStage => "Wide Stereo Stage (+45% Width)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Stereo => "Stereo",
            Self::Mono => "Mono",
            Self::Crossfeed => "Crossfeed",
            Self::WideStage => "Wide",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Stereo => Self::Mono,
            Self::Mono => Self::Crossfeed,
            Self::Crossfeed => Self::WideStage,
            Self::WideStage => Self::Stereo,
        }
    }
}

fn default_sb_min_secs() -> u8 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GridCardSize {
    #[default]
    #[serde(alias = "cinema", alias = "4x2")]
    CinemaLarge,
    #[serde(alias = "adaptive", alias = "tall")]
    AdaptiveLarge,
}

/// Terminal image graphics protocol preference for thumbnails and inline previews.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerminalGraphicsProtocol {
    /// Auto-detect optimal backend (Kitty, Ghostty, Konsole HD, iTerm2, Sixel, or Half-Block).
    #[default]
    Auto,
    /// Kitty Graphics Protocol with Unicode placeholders (Kitty / Ghostty).
    Kitty,
    /// Cell-locked iTerm2 inline images (OSC 1337 — optimal for KDE Konsole & iTerm2).
    #[serde(alias = "iterm2", alias = "konsole")]
    KonsoleIterm2,
    /// Legacy DEC Sixel 256-color bitmap graphics.
    Sixel,
    /// Universal truecolor Unicode half-blocks (`▀`) — zero escape quirks anywhere.
    #[serde(alias = "halfblock")]
    Halfblocks,
}

#[allow(dead_code)]
impl TerminalGraphicsProtocol {
    pub const fn all() -> [Self; 5] {
        [
            Self::Auto,
            Self::Kitty,
            Self::KonsoleIterm2,
            Self::Sixel,
            Self::Halfblocks,
        ]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Kitty => "Kitty",
            Self::KonsoleIterm2 => "Konsole / iTerm2",
            Self::Sixel => "Sixel",
            Self::Halfblocks => "Half-Block",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Auto => "Detect best mode (Kitty / Konsole HD / Half-Block)",
            Self::Kitty => "Kitty / Ghostty Unicode placeholders",
            Self::KonsoleIterm2 => "Cell-locked HD inline images (OSC 1337)",
            Self::Sixel => "Legacy VT340 256-color bitmap graphics",
            Self::Halfblocks => "Universal truecolor Unicode blocks",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Kitty,
            Self::Kitty => Self::KonsoleIterm2,
            Self::KonsoleIterm2 => Self::Sixel,
            Self::Sixel => Self::Halfblocks,
            Self::Halfblocks => Self::Auto,
        }
    }
}

/// Visual rendering style for thumbnails across Home, Detail, Channel, and Music views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailStyle {
    #[default]
    FullHd,
    RetroCrisp,
    RetroLoFi,
    ClassicHalfblock,
}

/// Outer modal proportion preset for Playback Studio and Settings across displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModalProportion {
    /// Content-fitted proportions eliminating dead space on macOS Kitty / Retina / 4K displays.
    #[default]
    #[serde(alias = "compact", alias = "snug")]
    Fitted,
    /// Extra breathing room for tall or ultrawide displays without unbounded sprawl.
    #[serde(alias = "medium", alias = "comfort")]
    Balanced,
    /// Legacy v2.5 spacious proportions (156x40 Studio, 82%x74% unbounded Settings).
    #[serde(alias = "spacious", alias = "legacy", alias = "large")]
    Classic,
}

#[allow(dead_code)]
impl ModalProportion {
    pub const fn all() -> [Self; 3] {
        [Self::Fitted, Self::Balanced, Self::Classic]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fitted => "Fitted",
            Self::Balanced => "Balanced",
            Self::Classic => "Classic",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fitted => "Content-fitted, zero dead space",
            Self::Balanced => "Extra breathing room for tall displays",
            Self::Classic => "Legacy spacious sizing (v2.5 default)",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Fitted => Self::Balanced,
            Self::Balanced => Self::Classic,
            Self::Classic => Self::Fitted,
        }
    }
}

#[allow(dead_code)]
impl ThumbnailStyle {
    pub const fn all() -> [Self; 4] {
        [
            Self::FullHd,
            Self::RetroCrisp,
            Self::RetroLoFi,
            Self::ClassicHalfblock,
        ]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FullHd => "Full HD",
            Self::RetroCrisp => "Retro Crisp",
            Self::RetroLoFi => "Retro Lo-Fi",
            Self::ClassicHalfblock => "Half-Block",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::FullHd => Self::RetroCrisp,
            Self::RetroCrisp => Self::RetroLoFi,
            Self::RetroLoFi => Self::ClassicHalfblock,
            Self::ClassicHalfblock => Self::FullHd,
        }
    }

    /// Target downscale width before nearest-neighbor pixel-art upscale (None for FullHd/Halfblock).
    pub const fn pixel_art_width(self) -> Option<u32> {
        match self {
            Self::RetroCrisp => Some(160),
            Self::RetroLoFi => Some(96),
            Self::FullHd | Self::ClassicHalfblock => None,
        }
    }
}

/// Where and how videos are displayed when launched from Phaenna.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoDisplayMode {
    #[default]
    NativeWindow,
    TerminalBoxAuto,
    GpuSplitOverlay,
    TerminalBoxRetro,
    TerminalBoxHalfblock,
}

#[allow(dead_code)]
impl VideoDisplayMode {
    pub const fn all() -> [Self; 5] {
        [
            Self::NativeWindow,
            Self::TerminalBoxAuto,
            Self::GpuSplitOverlay,
            Self::TerminalBoxRetro,
            Self::TerminalBoxHalfblock,
        ]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::NativeWindow => "Native Window",
            Self::TerminalBoxAuto => "Terminal Box",
            Self::GpuSplitOverlay => "GPU Split Overlay",
            Self::TerminalBoxRetro => "Retro Term Box",
            Self::TerminalBoxHalfblock => "Half-Block Box",
        }
    }

    pub const fn short_label(self) -> &'static str {
        self.label()
    }

    pub const fn is_terminal_box(self) -> bool {
        !matches!(self, Self::NativeWindow)
    }

    pub const fn is_gpu_overlay(self) -> bool {
        matches!(self, Self::GpuSplitOverlay)
    }

    pub const fn next(self) -> Self {
        match self {
            Self::NativeWindow => Self::TerminalBoxAuto,
            Self::TerminalBoxAuto => Self::GpuSplitOverlay,
            Self::GpuSplitOverlay => Self::TerminalBoxRetro,
            Self::TerminalBoxRetro => Self::TerminalBoxHalfblock,
            Self::TerminalBoxHalfblock => Self::NativeWindow,
        }
    }
}

#[allow(dead_code)]
impl GridCardSize {
    pub const fn all() -> [Self; 2] {
        [Self::CinemaLarge, Self::AdaptiveLarge]
    }

    pub const fn next(self) -> Self {
        match self {
            Self::CinemaLarge => Self::AdaptiveLarge,
            Self::AdaptiveLarge => Self::CinemaLarge,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::CinemaLarge => "YouTube Cinema (3–4 Cols · Big 16:9)",
            Self::AdaptiveLarge => "Compact 3-Row (Dense 16:9)",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::CinemaLarge => "YT Cinema",
            Self::AdaptiveLarge => "3-Row Dense",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MusicAudioQuality {
    #[default]
    HiFiOpus,
    AacHigh,
    DataSaver,
}

impl MusicAudioQuality {
    pub const fn next(self) -> Self {
        match self {
            Self::HiFiOpus => Self::AacHigh,
            Self::AacHigh => Self::DataSaver,
            Self::DataSaver => Self::HiFiOpus,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::HiFiOpus => "Hi-Fi Opus (Best 48 kHz)",
            Self::AacHigh => "AAC High Compatibility",
            Self::DataSaver => "Data Saver (<= 96 kbps)",
        }
    }

    pub const fn ytdl_format(self) -> &'static str {
        match self {
            Self::HiFiOpus => {
                "bestaudio[audio_channels<=?2][abr>=200][acodec^=opus]/bestaudio[audio_channels<=?2][acodec^=opus]/bestaudio[audio_channels<=?2][abr>=192]/bestaudio[audio_channels<=?2]/bestaudio[acodec^=opus]/bestaudio/best"
            }
            Self::AacHigh => {
                "bestaudio[audio_channels<=?2][acodec^=mp4a]/bestaudio[acodec^=mp4a]/bestaudio[audio_channels<=?2][ext=m4a]/bestaudio[audio_channels<=?2]/bestaudio/best"
            }
            Self::DataSaver => {
                "bestaudio[audio_channels<=?2][abr<=?96][acodec^=opus]/bestaudio[audio_channels<=?2][abr<=?96]/bestaudio[abr<=?96]/bestaudio[audio_channels<=?2]/bestaudio/best"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MusicNormMode {
    #[default]
    ReplayGain,
    DynamicSoft,
    Off,
}

impl MusicNormMode {
    pub const fn next(self) -> Self {
        match self {
            Self::ReplayGain => Self::DynamicSoft,
            Self::DynamicSoft => Self::Off,
            Self::Off => Self::ReplayGain,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ReplayGain => "ReplayGain (Clip-Safe Match)",
            Self::DynamicSoft => "Soft Dynamic Leveling",
            Self::Off => "Off (Studio Direct / Bit-Accurate)",
        }
    }
}

/// User-saved 10-band Equalizer + Preamp preset persisted inside `[music]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedMusicEqPreset {
    pub name: String,
    #[serde(default)]
    pub bands: [i8; 10],
    #[serde(default)]
    pub preamp_db: i8,
}

/// Card density preset for the YouTube Music cover-shelf grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicGridSize {
    Compact,
    #[default]
    Medium,
    Large,
}

impl MusicGridSize {
    pub fn next(self) -> Self {
        match self {
            Self::Medium => Self::Compact,
            Self::Compact => Self::Large,
            Self::Large => Self::Medium,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    pub fn target_card_w(self) -> u16 {
        match self {
            Self::Compact => 16,
            Self::Medium => 20,
            Self::Large => 28,
        }
    }

    pub fn min_card_w(self) -> u16 {
        match self {
            Self::Compact => 14,
            Self::Medium => 17,
            Self::Large => 22,
        }
    }

    pub fn max_card_w(self) -> u16 {
        match self {
            Self::Compact => 24,
            Self::Medium => 30,
            Self::Large => 36,
        }
    }

    pub fn max_cols(self) -> u16 {
        match self {
            Self::Compact => 6,
            Self::Medium => 5,
            Self::Large => 4,
        }
    }
}

/// Separate configuration profile for the YouTube Music Spotify-style workspace & audio engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusicSettingsConfig {
    #[serde(default)]
    pub audio_quality: MusicAudioQuality,
    #[serde(default)]
    pub normalization: MusicNormMode,
    #[serde(default = "default_true")]
    pub anti_clip_limiter: bool,
    #[serde(default)]
    pub eq_preset: AudioEqPreset,
    #[serde(default)]
    pub custom_eq_bands: [i8; 10],
    #[serde(default)]
    pub eq_bypass: bool,
    #[serde(default)]
    pub active_saved_eq: Option<String>,
    #[serde(default)]
    pub saved_eq_presets: Vec<SavedMusicEqPreset>,
    #[serde(default)]
    pub preamp_db: i8,
    #[serde(default)]
    pub channel_mode: AudioChannelMode,
    #[serde(default = "default_true")]
    pub show_right_drawer: bool,
    #[serde(default = "default_true")]
    pub gapless_audio: bool,
    #[serde(default = "default_true")]
    pub autoplay_mix: bool,
    #[serde(default)]
    pub default_video_mode: bool,
    #[serde(default)]
    pub grid_size: MusicGridSize,
}

impl Default for MusicSettingsConfig {
    fn default() -> Self {
        Self {
            audio_quality: MusicAudioQuality::default(),
            normalization: MusicNormMode::default(),
            anti_clip_limiter: true,
            eq_preset: AudioEqPreset::Flat,
            custom_eq_bands: [0; 10],
            eq_bypass: false,
            active_saved_eq: None,
            saved_eq_presets: Vec::new(),
            preamp_db: 0,
            channel_mode: AudioChannelMode::Stereo,
            show_right_drawer: true,
            gapless_audio: true,
            autoplay_mix: true,
            default_video_mode: false,
            grid_size: MusicGridSize::default(),
        }
    }
}

impl MusicSettingsConfig {
    /// Active 10-band Music EQ gains respecting named saved profile, Custom curve, or preset.
    pub fn active_eq_bands(&self) -> [i8; 10] {
        if let Some(ref saved_name) = self.active_saved_eq {
            if let Some(found) = self
                .saved_eq_presets
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(saved_name))
            {
                return found.bands;
            }
        }
        if self.eq_preset == AudioEqPreset::Custom {
            self.custom_eq_bands
        } else {
            self.eq_preset.band_gains_db()
        }
    }

    /// Concise badge label for the bottom player bar & Music EQ header.
    pub fn eq_badge_label(&self) -> String {
        if self.eq_bypass {
            return "BYP".to_string();
        }
        if let Some(ref name) = self.active_saved_eq {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(8).collect();
            }
        }
        self.eq_preset.short_label().to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentProfile {
    Cinema24p,
    Sports60p,
    Anime2x,
    CrispCode,
    GamingFast,
    PodcastChill,
    HdrShowcase,
    CoolBattery,
}

#[allow(dead_code)]
impl ContentProfile {
    pub const ALL: [Self; 8] = [
        Self::Cinema24p,
        Self::Sports60p,
        Self::Anime2x,
        Self::CrispCode,
        Self::GamingFast,
        Self::PodcastChill,
        Self::HdrShowcase,
        Self::CoolBattery,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cinema24p => "Cinema & Movies",
            Self::Sports60p => "Sports & 60fps Action",
            Self::Anime2x => "Anime & Cartoons",
            Self::CrispCode => "Tutorials, Code & Text",
            Self::GamingFast => "Gaming & Fast Motion",
            Self::PodcastChill => "Podcasts & Talking",
            Self::HdrShowcase => "HDR Showcase",
            Self::CoolBattery => "Battery Saver / Quiet",
        }
    }

    pub const fn short_label(self) -> &'static str {
        self.label()
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Cinema24p => "ArtCNN FP16 neural upscale + SSIM + Cinema grade & 24p cadence",
            Self::Sports60p => "Fluid 60fps clarity + SSIM downscale + Natural grade (low RAM)",
            Self::Anime2x => "Sharp line restoration on <=1080p + SSIM + Anime Vivid grade",
            Self::CrispCode => "Razor-sharp text via SSIM + Studio Crisp grade (zero grain, low RAM)",
            Self::GamingFast => "Zero-latency detail + SSIM + Natural grade & low RAM headroom",
            Self::PodcastChill => "Ultra-cool Eco graphics, Neutral picture & silent fans",
            Self::HdrShowcase => "ArtCNN FP16 + SSIM + HDR Pop grade & balanced bt.2446a tone-map",
            Self::CoolBattery => "Coolest possible playback, lowest RAM, Neutral picture & max battery",
        }
    }

    /// Curated zero-cost Picture EQ preset paired with this Content Profile.
    /// Users can switch back to `PicturePreset::Neutral` (or `Custom`) at any time.
    pub const fn recommended_picture_preset(self) -> PicturePreset {
        match self {
            Self::Cinema24p => PicturePreset::Cinema,
            Self::HdrShowcase => PicturePreset::HdrPop,
            Self::Anime2x => PicturePreset::AnimeVivid,
            Self::CrispCode => PicturePreset::StudioCrisp,
            Self::Sports60p | Self::GamingFast => PicturePreset::NaturalEnhance,
            Self::PodcastChill | Self::CoolBattery => PicturePreset::Neutral,
        }
    }
}

/// Routing scope for the built-in proxy configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyScope {
    #[default]
    Both,
    AppOnly,
    MpvOnly,
}

impl ProxyScope {
    pub const fn next(self) -> Self {
        match self {
            Self::Both => Self::AppOnly,
            Self::AppOnly => Self::MpvOnly,
            Self::MpvOnly => Self::Both,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Both => "App + mpv",
            Self::AppOnly => "App Only",
            Self::MpvOnly => "mpv Only",
        }
    }

    pub const fn recommended_label(self) -> &'static str {
        match self {
            Self::Both => "App + mpv (Recommended)",
            Self::AppOnly => "App Only",
            Self::MpvOnly => "mpv Only",
        }
    }

    pub const fn includes_app(self) -> bool {
        matches!(self, Self::Both | Self::AppOnly)
    }

    pub const fn includes_mpv(self) -> bool {
        matches!(self, Self::Both | Self::MpvOnly)
    }
}

/// How `yt-dlp` extraction & download subprocesses should route traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum YtdlpProxyRoute {
    #[default]
    FollowApp,
    FollowMpv,
    Direct,
}

impl YtdlpProxyRoute {
    pub const fn next(self) -> Self {
        match self {
            Self::FollowApp => Self::FollowMpv,
            Self::FollowMpv => Self::Direct,
            Self::Direct => Self::FollowApp,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FollowApp => "Follow App",
            Self::FollowMpv => "Follow mpv",
            Self::Direct => "Direct (Bypass)",
        }
    }
}

/// Supported proxy URL schemes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProtocol {
    Socks5h,
    Socks5,
    Http,
    Https,
}

impl ProxyProtocol {
    pub const fn next(self) -> Self {
        match self {
            Self::Socks5h => Self::Socks5,
            Self::Socks5 => Self::Http,
            Self::Http => Self::Https,
            Self::Https => Self::Socks5h,
        }
    }

    pub const fn scheme(self) -> &'static str {
        match self {
            Self::Socks5h => "socks5h",
            Self::Socks5 => "socks5",
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Socks5h => "SOCKS5h (Remote DNS)",
            Self::Socks5 => "SOCKS5 (Local DNS)",
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Socks5h | Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
        }
    }

    pub const fn is_socks5(self) -> bool {
        matches!(self, Self::Socks5h | Self::Socks5)
    }

    pub const fn default_port(self) -> u16 {
        match self {
            Self::Socks5h | Self::Socks5 => 1080,
            Self::Http => 8080,
            Self::Https => 8443,
        }
    }

    pub fn from_scheme(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "socks5h" | "socks5-hostname" => Some(Self::Socks5h),
            "socks5" | "socks" => Some(Self::Socks5),
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            _ => None,
        }
    }
}

/// Parsed representation of a proxy URL for structured editing and safe redaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProxyUrl {
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

fn percent_encode_userinfo(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode_userinfo(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl ParsedProxyUrl {
    pub fn to_uri(&self, include_auth: bool) -> String {
        let host_fmt = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if include_auth {
            if let Some(ref user) = self.username {
                if !user.is_empty() {
                    let enc_user = percent_encode_userinfo(user);
                    let enc_pass = percent_encode_userinfo(self.password.as_deref().unwrap_or(""));
                    return format!(
                        "{}://{}:{}@{}:{}",
                        self.protocol.scheme(),
                        enc_user,
                        enc_pass,
                        host_fmt,
                        self.port
                    );
                }
            }
        }
        format!("{}://{}:{}", self.protocol.scheme(), host_fmt, self.port)
    }
}

pub fn default_no_proxy() -> String {
    "localhost,127.0.0.1,::1,*.local".to_string()
}

pub const fn default_proxy_timeout_ms() -> u64 {
    6000
}

/// Persistent proxy & tunnel settings (`[proxy]` in `config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub scope: ProxyScope,
    #[serde(default = "default_true")]
    pub remote_dns: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub mpv_url: String,
    #[serde(default)]
    pub ytdlp_route: YtdlpProxyRoute,
    #[serde(default = "default_no_proxy")]
    pub no_proxy: String,
    #[serde(default)]
    pub bridge_port: u16,
    #[serde(default = "default_proxy_timeout_ms")]
    pub connect_timeout_ms: u64,
    #[serde(default)]
    pub follow_system_env: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            scope: ProxyScope::Both,
            remote_dns: true,
            username: String::new(),
            password: String::new(),
            mpv_url: String::new(),
            ytdlp_route: YtdlpProxyRoute::FollowApp,
            no_proxy: default_no_proxy(),
            bridge_port: 0,
            connect_timeout_ms: default_proxy_timeout_ms(),
            follow_system_env: false,
        }
    }
}

/// Popular local proxy client presets for one-key selection.
#[derive(Debug, Clone, Copy)]
pub struct ProxyPreset {
    pub name: &'static str,
    pub short_label: &'static str,
    pub url: &'static str,
}

pub const PROXY_PRESETS: &[ProxyPreset] = &[
    ProxyPreset {
        name: "V2Ray / Xray / v2rayN",
        short_label: "V2Ray :10808",
        url: "socks5h://127.0.0.1:10808",
    },
    ProxyPreset {
        name: "Clash / Mihomo / Clash Verge",
        short_label: "Clash :7890",
        url: "socks5h://127.0.0.1:7890",
    },
    ProxyPreset {
        name: "Sing-box / Nekoray / Nekobox",
        short_label: "Sing-box :2080",
        url: "socks5h://127.0.0.1:2080",
    },
    ProxyPreset {
        name: "Hiddify",
        short_label: "Hiddify :12334",
        url: "socks5h://127.0.0.1:12334",
    },
    ProxyPreset {
        name: "Tor Daemon",
        short_label: "Tor :9050",
        url: "socks5h://127.0.0.1:9050",
    },
    ProxyPreset {
        name: "SSH Tunnel / Shadowsocks",
        short_label: "SSH/SOCKS :1080",
        url: "socks5h://127.0.0.1:1080",
    },
    ProxyPreset {
        name: "Local HTTP Proxy",
        short_label: "HTTP :8080",
        url: "http://127.0.0.1:8080",
    },
];

/// Parse and normalize a proxy string (`socks5://...`, `socks5h://...`, `http://...`, `https://...`, or bare `host:port`).
pub fn parse_proxy_url(raw: &str, remote_dns: bool) -> std::result::Result<ParsedProxyUrl, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Proxy address is empty".to_string());
    }
    let (mut protocol, rest) = if let Some((scheme, after)) = trimmed.split_once("://") {
        let proto = ProxyProtocol::from_scheme(scheme).ok_or_else(|| {
            format!("Unsupported proxy scheme '{scheme}' (use socks5h, socks5, http, or https)")
        })?;
        (proto, after)
    } else {
        let default_proto = if remote_dns {
            ProxyProtocol::Socks5h
        } else {
            ProxyProtocol::Socks5
        };
        (default_proto, trimmed)
    };

    if protocol == ProxyProtocol::Socks5 && remote_dns {
        protocol = ProxyProtocol::Socks5h;
    } else if protocol == ProxyProtocol::Socks5h && !remote_dns {
        protocol = ProxyProtocol::Socks5;
    }

    // Strip any trailing path component (e.g. if user pasted a URL with trailing slash/path)
    let authority = rest.split('/').next().unwrap_or(rest);
    let (auth_part, host_port) = match authority.rsplit_once('@') {
        Some((auth, hp)) => (Some(auth), hp),
        None => (None, authority),
    };

    let (username, password) = if let Some(auth) = auth_part {
        if let Some((u, p)) = auth.split_once(':') {
            (
                Some(percent_decode_userinfo(u)),
                Some(percent_decode_userinfo(p)),
            )
        } else if !auth.is_empty() {
            (Some(percent_decode_userinfo(auth)), None)
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let (host, port_str) = if host_port.starts_with('[') {
        let end = host_port
            .find(']')
            .ok_or_else(|| "Invalid IPv6 host bracket in proxy URL".to_string())?;
        let h = &host_port[1..end];
        let after = &host_port[end + 1..];
        let p = after.strip_prefix(':');
        (h.to_string(), p)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        (h.to_string(), Some(p))
    } else {
        (host_port.to_string(), None)
    };

    let host = host.trim().to_string();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("Invalid proxy host".to_string());
    }

    let port = match port_str {
        Some(ps) => ps
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("Invalid proxy port '{ps}'"))?,
        None => protocol.default_port(),
    };
    if port == 0 {
        return Err("Proxy port must be between 1 and 65535".to_string());
    }

    Ok(ParsedProxyUrl {
        protocol,
        host,
        port,
        username,
        password,
    })
}

pub fn normalize_proxy_url(raw: &str, remote_dns: bool) -> std::result::Result<String, String> {
    parse_proxy_url(raw, remote_dns).map(|p| p.to_uri(true))
}

impl ProxyConfig {
    /// Parse the primary proxy URL merged with optional separate `username`/`password` fields.
    pub fn parsed_primary(&self) -> Option<ParsedProxyUrl> {
        let mut parsed = parse_proxy_url(&self.url, self.remote_dns).ok()?;
        if parsed.username.is_none() && !self.username.trim().is_empty() {
            parsed.username = Some(self.username.trim().to_string());
            if !self.password.is_empty() {
                parsed.password = Some(self.password.clone());
            }
        }
        Some(parsed)
    }

    /// Parse the effective `mpv` proxy URL (either `mpv_url` override or primary `url`).
    pub fn parsed_mpv(&self) -> Option<ParsedProxyUrl> {
        if !self.mpv_url.trim().is_empty() {
            parse_proxy_url(&self.mpv_url, self.remote_dns).ok()
        } else {
            self.parsed_primary()
        }
    }

    /// Resolve the active proxy URL for Phaenna's `reqwest` HTTP clients.
    pub fn effective_app_proxy_url(&self) -> Option<String> {
        if !self.enabled || !self.scope.includes_app() {
            return None;
        }
        self.parsed_primary().map(|p| p.to_uri(true))
    }

    /// Resolve the active proxy URL for `mpv` (before local HTTP-to-SOCKS5 bridging).
    pub fn effective_mpv_proxy_url(&self) -> Option<String> {
        if !self.enabled || !self.scope.includes_mpv() {
            return None;
        }
        self.parsed_mpv().map(|p| p.to_uri(true))
    }

    /// Resolve the active proxy URL for `yt-dlp` subprocesses (feeds, metadata, downloads).
    pub fn effective_ytdlp_proxy_url(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        match self.ytdlp_route {
            YtdlpProxyRoute::FollowApp => self.effective_app_proxy_url(),
            YtdlpProxyRoute::FollowMpv => self.effective_mpv_proxy_url(),
            YtdlpProxyRoute::Direct => None,
        }
    }

    /// Safe display URL with credentials stripped (never leaks password into UI/logs).
    pub fn redacted_display_url(&self) -> String {
        if let Some(p) = self.parsed_primary() {
            p.to_uri(false)
        } else if !self.url.trim().is_empty() {
            self.url.trim().to_string()
        } else {
            String::new()
        }
    }

    /// Safe display URL for `mpv_url` override with credentials stripped.
    pub fn redacted_mpv_display_url(&self) -> String {
        let trimmed = self.mpv_url.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if let Ok(p) = parse_proxy_url(trimmed, self.remote_dns) {
            let mut s = p.to_uri(false);
            if p.username.as_deref().is_some_and(|u| !u.is_empty()) {
                s.push_str("  [auth]");
            }
            s
        } else {
            trimmed.to_string()
        }
    }

    /// Short protocol badge for Settings Hub and top status bar (`SOCKS5` / `HTTP` / `HTTPS`).
    pub fn protocol_badge(&self) -> &'static str {
        self.parsed_primary()
            .or_else(|| self.parsed_mpv())
            .map(|p| p.protocol.short_badge())
            .unwrap_or("PROXY")
    }

    /// Structured protocol getter for Manual/Pro view.
    pub fn protocol(&self) -> ProxyProtocol {
        self.parsed_primary()
            .map(|p| p.protocol)
            .unwrap_or(if self.remote_dns {
                ProxyProtocol::Socks5h
            } else {
                ProxyProtocol::Socks5
            })
    }

    /// Structured host getter for Manual/Pro view.
    pub fn host(&self) -> String {
        self.parsed_primary()
            .map(|p| p.host)
            .unwrap_or_else(|| "127.0.0.1".to_string())
    }

    /// Structured port getter for Manual/Pro view.
    pub fn port(&self) -> u16 {
        self.parsed_primary()
            .map(|p| p.port)
            .unwrap_or(10808)
    }

    /// Update structured protocol/host/port while keeping `url` & `remote_dns` in sync.
    pub fn set_structured(&mut self, protocol: ProxyProtocol, host: &str, port: u16) {
        if protocol == ProxyProtocol::Socks5h {
            self.remote_dns = true;
        } else if protocol == ProxyProtocol::Socks5 {
            self.remote_dns = false;
        }
        let parsed = ParsedProxyUrl {
            protocol,
            host: host.trim().to_string(),
            port: if port == 0 {
                protocol.default_port()
            } else {
                port
            },
            username: None,
            password: None,
        };
        self.url = parsed.to_uri(false);
    }

    /// Apply a pasted/edited URI, pulling embedded credentials cleanly into `username`/`password`.
    /// Clears stale credentials whenever switching to a different host/port without embedded auth.
    pub fn apply_raw_url(&mut self, raw: &str) -> std::result::Result<(), String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.url.clear();
            self.username.clear();
            self.password.clear();
            return Ok(());
        }
        let prev_endpoint = self.parsed_primary().map(|p| (p.host, p.port));
        // Respect explicit socks5:// vs socks5h:// scheme if the user typed one
        if trimmed.to_ascii_lowercase().starts_with("socks5h://") {
            self.remote_dns = true;
        } else if trimmed.to_ascii_lowercase().starts_with("socks5://") {
            self.remote_dns = false;
        }
        let parsed = parse_proxy_url(trimmed, self.remote_dns)?;
        if let Some(u) = parsed.username.clone() {
            self.username = u;
            self.password = parsed.password.clone().unwrap_or_default();
        } else if prev_endpoint
            .as_ref()
            .is_some_and(|(h, p)| h != &parsed.host || *p != parsed.port)
        {
            // Never leak credentials from a previous proxy server onto a new host/port
            self.username.clear();
            self.password.clear();
        }
        self.url = parsed.to_uri(false);
        Ok(())
    }
}

pub const CURRENT_CONFIG_VERSION: u32 = 1;

/// Persistent GPU / Wayland backend preference for `mpv` playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GpuBackendPreference {
    /// Auto-select best GPU API for this host (Vulkan/D3D11/Metal) with automatic Wayland surface recovery.
    #[default]
    Auto,
    /// Explicitly request Vulkan (`--gpu-api=vulkan`).
    Vulkan,
    /// Explicitly request OpenGL (`--gpu-api=opengl`).
    OpenGl,
    /// Wayland-safe profile (`--force-window=yes`, `--target-colorspace-hint=no`, `--gpu-api=opengl`).
    SafeWayland,
}

impl GpuBackendPreference {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Vulkan, Self::OpenGl, Self::SafeWayland];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL",
            Self::SafeWayland => "Safe Wayland",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL",
            Self::SafeWayland => "Safe WL",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Vulkan,
            Self::Vulkan => Self::OpenGl,
            Self::OpenGl => Self::SafeWayland,
            Self::SafeWayland => Self::Auto,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Auto => "Recommended · Picks best GPU backend automatically with Wayland crash recovery",
            Self::Vulkan => "Force Vulkan (--gpu-api=vulkan) for modern GPU pipelines",
            Self::OpenGl => "Force OpenGL (--gpu-api=opengl) if Vulkan has driver or swapchain issues",
            Self::SafeWayland => "Hyprland/Wayland safe mode (--force-window=yes, no colorspace hint, OpenGL)",
        }
    }
}

/// Arabic & RTL text shaping mode for lyrics and TUI labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ArabicTextShaping {
    /// Connected HarfBuzz-shaped pixel rendering for Arabic/RTL lyrics & karaoke + built-in TUI BiDi.
    #[default]
    Connected,
    /// Pass raw logical Arabic to terminals with native BiDi + HarfBuzz (WezTerm, Konsole, Foot, WT).
    NativeTerminal,
    /// Pure monospace cell rendering via built-in Presentation Forms-B (no pixel canvas for lyrics).
    ClassicCells,
}

impl ArabicTextShaping {
    pub const ALL: [Self; 3] = [Self::Connected, Self::NativeTerminal, Self::ClassicCells];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected (HarfBuzz)",
            Self::NativeTerminal => "Native Terminal BiDi",
            Self::ClassicCells => "Classic TUI Cells",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Connected => Self::NativeTerminal,
            Self::NativeTerminal => Self::ClassicCells,
            Self::ClassicCells => Self::Connected,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Connected => "Recommended · True seamless connected Arabic in Lyrics & Karaoke via HarfBuzz graphics",
            Self::NativeTerminal => "Let BiDi-capable terminals (WezTerm, Konsole, Foot, WT) shape Arabic natively",
            Self::ClassicCells => "Pure text-cell Presentation Forms without inline graphics canvas",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub config_version: u32,
    #[serde(default)]
    pub quality: Quality,
    #[serde(default)]
    pub player: Player,
    #[serde(default)]
    pub subtitles_enabled: bool,
    #[serde(default = "default_sub_lang")]
    pub default_sub_lang: String,
    #[serde(default)]
    pub dub_preference: DubPreference,
    #[serde(default = "default_dub_lang")]
    pub dub_lang: String,
    #[serde(default = "default_true")]
    pub audio_multistreams: bool,
    #[serde(default)]
    pub audio_loudnorm: bool,
    #[serde(default)]
    pub sponsorblock_mode: SponsorBlockMode,
    #[serde(default)]
    pub skip_outro: bool,
    #[serde(default)]
    pub shader_mode: VideoShaderMode,
    #[serde(default)]
    pub performance_mode: PerformanceMode,
    #[serde(default)]
    pub active_content_profile: Option<ContentProfile>,
    #[serde(default)]
    pub manual_mastering: ManualMasteringConfig,
    #[serde(default)]
    pub motion_mode: MotionMode,
    #[serde(default)]
    pub live_mode: LiveStreamMode,
    #[serde(default = "default_true")]
    pub live_auto_catchup: bool,
    #[serde(default)]
    pub network_mode: NetworkMode,
    #[serde(default)]
    pub force_ipv4: bool,
    #[serde(default = "default_true")]
    pub auto_abr_downshift: bool,
    #[serde(default)]
    pub max_fps_cap: Option<u16>,
    #[serde(default)]
    pub audio_eq_preset: AudioEqPreset,
    #[serde(default)]
    pub audio_eq_custom_bands: [i8; 10],
    #[serde(default)]
    pub audio_eq_preamp_db: i8,
    #[serde(default)]
    pub audio_channel_mode: AudioChannelMode,
    #[serde(default)]
    pub audio_voice_highpass: bool,
    #[serde(default)]
    pub sponsor_rules: SponsorCategoryRules,
    #[serde(default)]
    pub sponsorblock_whitelist: Vec<String>,
    #[serde(default = "default_sb_min_secs")]
    pub sponsorblock_min_secs: u8,
    #[serde(default = "default_true")]
    pub sponsorblock_osd_toast: bool,
    #[serde(default)]
    pub auto_fullscreen: bool,
    #[serde(default)]
    pub auto_pip: bool,
    #[serde(default = "default_true")]
    pub ambilight_enabled: bool,
    #[serde(default = "default_theme_index")]
    pub theme_index: usize,
    #[serde(default)]
    pub grid_card_size: GridCardSize,
    #[serde(default)]
    pub modal_proportion: ModalProportion,
    #[serde(default)]
    pub show_members_only_videos: bool,
    #[serde(default)]
    pub thumbnail_style: ThumbnailStyle,
    #[serde(default)]
    pub terminal_graphics_protocol: TerminalGraphicsProtocol,
    #[serde(default)]
    pub video_display_mode: VideoDisplayMode,
    #[serde(default)]
    pub google_oauth: GoogleOAuthConfig,
    #[serde(default)]
    pub custom_cookies_path: Option<PathBuf>,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub remote: RemoteConfig,
    #[serde(default)]
    pub cast: CastConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub analysis: AnalysisConfig,
    #[serde(default)]
    pub subtitle_style: crate::services::substyler::SubtitleStyleConfig,
    #[serde(default)]
    pub ui_mode: UiMode,
    #[serde(default)]
    pub ui_mode_chosen: bool,
    #[serde(default)]
    pub picture: PictureConfig,
    #[serde(default)]
    pub music: MusicSettingsConfig,
    #[serde(default = "default_true")]
    pub os_media_controls: bool,
    #[serde(default)]
    pub gpu_backend: GpuBackendPreference,
    #[serde(default)]
    pub arabic_text_shaping: ArabicTextShaping,
    #[serde(default)]
    pub proxy: ProxyConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            quality: Quality::default(),
            player: Player::default(),
            subtitles_enabled: false,
            default_sub_lang: default_sub_lang(),
            dub_preference: DubPreference::default(),
            dub_lang: default_dub_lang(),
            audio_multistreams: true,
            audio_loudnorm: false,
            sponsorblock_mode: SponsorBlockMode::default(),
            skip_outro: false,
            shader_mode: VideoShaderMode::default(),
            performance_mode: PerformanceMode::default(),
            active_content_profile: None,
            manual_mastering: ManualMasteringConfig::default(),
            motion_mode: MotionMode::default(),
            live_mode: LiveStreamMode::default(),
            live_auto_catchup: true,
            network_mode: NetworkMode::default(),
            force_ipv4: false,
            auto_abr_downshift: true,
            max_fps_cap: None,
            audio_eq_preset: AudioEqPreset::default(),
            audio_eq_custom_bands: [0; 10],
            audio_eq_preamp_db: 0,
            audio_channel_mode: AudioChannelMode::default(),
            audio_voice_highpass: false,
            sponsor_rules: SponsorCategoryRules::default(),
            sponsorblock_whitelist: Vec::new(),
            sponsorblock_min_secs: default_sb_min_secs(),
            sponsorblock_osd_toast: true,
            auto_fullscreen: false,
            auto_pip: false,
            ambilight_enabled: true,
            theme_index: default_theme_index(),
            grid_card_size: GridCardSize::default(),
            modal_proportion: ModalProportion::default(),
            show_members_only_videos: false,
            thumbnail_style: ThumbnailStyle::default(),
            terminal_graphics_protocol: TerminalGraphicsProtocol::default(),
            video_display_mode: VideoDisplayMode::default(),
            google_oauth: GoogleOAuthConfig::default(),
            custom_cookies_path: None,
            cache: CacheConfig::default(),
            remote: RemoteConfig::default(),
            cast: CastConfig::default(),
            update: UpdateConfig::default(),
            analysis: AnalysisConfig::default(),
            subtitle_style: crate::services::substyler::SubtitleStyleConfig::default(),
            ui_mode: UiMode::default(),
            ui_mode_chosen: false,
            picture: PictureConfig::default(),
            music: MusicSettingsConfig::default(),
            os_media_controls: true,
            gpu_backend: GpuBackendPreference::default(),
            arabic_text_shaping: ArabicTextShaping::default(),
            proxy: ProxyConfig::default(),
        }
    }
}

#[allow(dead_code)]
impl Config {
    pub fn active_audio_eq_bands(&self) -> [i8; 10] {
        let raw = if self.audio_eq_preset == AudioEqPreset::Custom {
            self.audio_eq_custom_bands
        } else {
            self.audio_eq_preset.band_gains_db()
        };
        raw.map(|v| v.clamp(-12, 12))
    }

    pub fn is_channel_whitelisted(&self, channel_name: &str) -> bool {
        let ch = channel_name.trim();
        !ch.is_empty()
            && self
                .sponsorblock_whitelist
                .iter()
                .any(|w| w.eq_ignore_ascii_case(ch))
    }

    pub fn effective_sponsor_policy(&self, category: &str) -> SponsorCategoryPolicy {
        self.sponsor_rules
            .effective_policy(self.sponsorblock_mode, self.skip_outro, category)
    }

    pub fn effective_mastering(&self) -> ManualMasteringConfig {
        let mut eff = if self.performance_mode == PerformanceMode::Manual {
            self.manual_mastering
        } else {
            ManualMasteringConfig::from_preset(self.performance_mode)
        };
        eff.hwdec = self.manual_mastering.hwdec;
        eff
    }

    pub fn effective_demuxer_max_bytes_num(&self) -> u64 {
        self.effective_mastering().demuxer_cache.max_bytes_num()
    }

    pub fn config_dir() -> Result<PathBuf> {
        let proj = ProjectDirs::from("", "", "phaenna")
            .ok_or_else(|| AppError::Config("Could not determine config directory".into()))?;
        Ok(proj.config_dir().to_path_buf())
    }

    pub fn cache_dir() -> Result<PathBuf> {
        ProjectDirs::from("", "", "phaenna")
            .map(|p| p.cache_dir().to_path_buf())
            .ok_or_else(|| AppError::Config("Could not determine cache directory".into()))
    }

    /// Directory holding rotating Phaenna and mpv diagnostic logs (`<cache_dir>/logs`).
    pub fn logs_dir() -> Result<PathBuf> {
        Ok(Self::cache_dir()?.join("logs"))
    }

    /// Active session debug log (`<cache_dir>/logs/phaenna.log`).
    pub fn app_log_path() -> Result<PathBuf> {
        Ok(Self::logs_dir()?.join("phaenna.log"))
    }

    /// Previous session debug log retained across restarts/crashes (`<cache_dir>/logs/phaenna-prev.log`).
    pub fn prev_app_log_path() -> Result<PathBuf> {
        Ok(Self::logs_dir()?.join("phaenna-prev.log"))
    }

    /// Full mpv log for the most recent playback session (`<cache_dir>/logs/mpv-last.log`).
    pub fn mpv_last_log_path() -> Result<PathBuf> {
        Ok(Self::logs_dir()?.join("mpv-last.log"))
    }

    pub fn config_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join("config.toml"))
    }

    pub fn db_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join("phaenna.db"))
    }

    /// Path to Phaenna's isolated OAuth & Google session vault (`<config_dir>/auth.json`).
    pub fn auth_vault_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join("auth.json"))
    }

    /// Resolve isolated Netscape cookie jar path for optional Flow A sessions or `--cookies` CLI:
    /// 1. Explicit `custom_cookies_path` when configured
    /// 2. Phaenna's own `<config_dir>/session_cookies.txt` (zero browser SQLite scraping)
    pub fn cookies_path(&self) -> Result<PathBuf> {
        if let Some(ref custom) = self.custom_cookies_path {
            if !custom.as_os_str().is_empty() {
                return Ok(custom.clone());
            }
        }
        Ok(Self::config_dir()?.join("session_cookies.txt"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::config_path()?;
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            let cfg = Self::default();
            let _ = cfg.save_to_path(path);
            return Ok(cfg);
        }
        let raw = std::fs::read_to_string(path)?;
        let mut cfg = toml::from_str::<Self>(&raw)
            .map_err(|e| AppError::Parse(format!("Invalid config.toml: {e}")))?;
        if cfg.migrate_legacy_defaults() {
            let _ = cfg.save_to_path(path);
        }
        Ok(cfg)
    }

    /// Upgrade legacy pre-v2.8.0 defaults once cleanly while preserving future explicit user choices.
    pub fn migrate_legacy_defaults(&mut self) -> bool {
        if self.config_version >= CURRENT_CONFIG_VERSION {
            return false;
        }
        if self.config_version == 0 && self.update.check_on_startup && !self.update.auto_install {
            self.update.auto_install = true;
        }
        self.config_version = CURRENT_CONFIG_VERSION;
        true
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let toml_str = toml::to_string_pretty(self)
            .map_err(|e| AppError::Config(format!("Failed to serialize config: {e}")))?;
        std::fs::write(path, toml_str)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_config_roundtrip_toml() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");

        let cfg = Config {
            quality: Quality::P1440,
            player: Player::Mpv,
            sponsorblock_mode: SponsorBlockMode::SponsorOnly,
            shader_mode: VideoShaderMode::Reference4K,
            theme_index: 4,
            ..Default::default()
        };
        cfg.save_to_path(&cfg_path).unwrap();

        let loaded = Config::load_from_path(&cfg_path).unwrap();
        assert_eq!(loaded.quality, Quality::P1440);
        assert_eq!(loaded.player, Player::Mpv);
        assert_eq!(loaded.sponsorblock_mode, SponsorBlockMode::SponsorOnly);
        assert_eq!(loaded.shader_mode, VideoShaderMode::Reference4K);
        assert_eq!(loaded.theme_index, 4);
        assert_eq!(loaded.config_version, CURRENT_CONFIG_VERSION);

        // Legacy pre-v2.8.0 config (missing config_version, auto_install = false) migrates once to auto_install = true.
        let legacy_path = dir.path().join("legacy_config.toml");
        std::fs::write(
            &legacy_path,
            "[update]\ncheck_on_startup = true\nauto_install = false\ncheck_interval = 0\n",
        )
        .unwrap();
        let mut migrated = Config::load_from_path(&legacy_path).unwrap();
        assert!(migrated.update.auto_install);
        assert_eq!(migrated.config_version, CURRENT_CONFIG_VERSION);
        // Subsequent explicit opt-out is preserved across future reloads.
        migrated.update.auto_install = false;
        migrated.save_to_path(&legacy_path).unwrap();
        let reloaded = Config::load_from_path(&legacy_path).unwrap();
        assert!(!reloaded.update.auto_install);

        // Legacy TOML alias compatibility (`"ultra"` -> `Reference4K`, old player names -> `Mpv`)
        for legacy_player in ["auto", "mpvnet", "mpv.net", "celluloid", "iina", "vlc", "browser"] {
            let toml_s = format!("shader_mode = \"ultra\"\nplayer = \"{legacy_player}\"\n");
            let legacy: Config = toml::from_str(&toml_s).unwrap();
            assert_eq!(legacy.shader_mode, VideoShaderMode::Reference4K);
            assert_eq!(legacy.player, Player::Mpv);
        }
    }

    #[test]
    fn test_player_host_filtering_and_cycling() {
        let supported = Player::host_supported();
        assert_eq!(supported, &[Player::Mpv]);
        assert!(Player::Mpv.is_supported_on_host());
        assert_eq!(Player::Mpv.next_for_host(), Player::Mpv);
        assert_eq!(Player::Mpv.resolve_supported_for_host(), Player::Mpv);
        assert_eq!(Player::Mpv.as_str(), "mpv");
    }

    #[test]
    fn test_grid_card_size_cycling_and_toml_roundtrip() {
        assert_eq!(GridCardSize::default(), GridCardSize::CinemaLarge);
        assert_eq!(GridCardSize::CinemaLarge.next(), GridCardSize::AdaptiveLarge);
        assert_eq!(GridCardSize::AdaptiveLarge.next(), GridCardSize::CinemaLarge);

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("grid_size.toml");
        let cfg = Config {
            grid_card_size: GridCardSize::AdaptiveLarge,
            ..Default::default()
        };
        cfg.save_to_path(&cfg_path).unwrap();
        let loaded = Config::load_from_path(&cfg_path).unwrap();
        assert_eq!(loaded.grid_card_size, GridCardSize::AdaptiveLarge);
    }

    #[test]
    fn test_modal_proportion_cycling_and_toml_roundtrip() {
        assert_eq!(ModalProportion::default(), ModalProportion::Fitted);
        assert_eq!(ModalProportion::Fitted.next(), ModalProportion::Balanced);
        assert_eq!(ModalProportion::Balanced.next(), ModalProportion::Classic);
        assert_eq!(ModalProportion::Classic.next(), ModalProportion::Fitted);
        assert_eq!(ModalProportion::all().len(), 3);

        // Legacy configs missing `modal_proportion` cleanly default to Fitted
        let legacy: Config = toml::from_str("quality = \"best\"\n").unwrap();
        assert_eq!(legacy.modal_proportion, ModalProportion::Fitted);

        // Aliases deserialize cleanly
        let alias_classic: Config = toml::from_str("modal_proportion = \"legacy\"\n").unwrap();
        assert_eq!(alias_classic.modal_proportion, ModalProportion::Classic);

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("modal_proportion.toml");
        for prop in ModalProportion::all() {
            let cfg = Config {
                modal_proportion: prop,
                ..Default::default()
            };
            cfg.save_to_path(&cfg_path).unwrap();
            let loaded = Config::load_from_path(&cfg_path).unwrap();
            assert_eq!(loaded.modal_proportion, prop);
        }
    }

    #[test]
    fn test_quality_format_selectors() {
        assert_eq!(Quality::all().len(), 8);
        assert!(Quality::Best.ytdl_format().contains("av01"));
        assert!(Quality::P1080.ytdl_format().contains("1080"));
        assert_eq!(Quality::AudioOnly.ytdl_format(), "bestaudio/best");
        assert_eq!(Quality::P2160.short_badge(), "4K60");
        let orig = Quality::Best.ytdl_format_with_dub(DubPreference::OriginalOnly, "en", true);
        assert!(orig.contains("format_note*=original"));
        assert!(orig.contains("language_preference>=0"));
        assert!(orig.contains("format_note!*=dubbed"));
        let dubbed = Quality::Best.ytdl_format_with_dub(DubPreference::PreferDubbed, "ar", true);
        assert!(dubbed.contains("format_note*=dubbed"));
        assert!(dubbed.contains("language^=ar"));
    }

    #[test]
    fn test_shader_and_sponsorblock_cycling() {
        let s = VideoShaderMode::Off.next();
        assert_eq!(s, VideoShaderMode::Balanced);
        assert_eq!(s.next(), VideoShaderMode::Reference4K);
        assert_eq!(s.next().next(), VideoShaderMode::NeuralCinema);
        assert_eq!(
            VideoShaderMode::Reference4K.recommended_picture_preset(),
            PicturePreset::NaturalEnhance
        );
        assert_eq!(
            VideoShaderMode::NeuralCinema.recommended_picture_preset(),
            PicturePreset::Cinema
        );
        assert_eq!(
            VideoShaderMode::Anime4K.recommended_picture_preset(),
            PicturePreset::AnimeVivid
        );
        assert_eq!(
            VideoShaderMode::Balanced.recommended_picture_preset(),
            PicturePreset::Neutral
        );
        assert_eq!(
            VideoShaderMode::Off.recommended_picture_preset(),
            PicturePreset::Neutral
        );
        assert_eq!(
            ContentProfile::Cinema24p.recommended_picture_preset(),
            PicturePreset::Cinema
        );
        assert_eq!(
            ContentProfile::CrispCode.recommended_picture_preset(),
            PicturePreset::StudioCrisp
        );
        assert_eq!(
            ContentProfile::CoolBattery.recommended_picture_preset(),
            PicturePreset::Neutral
        );
        // Host RAM safeguard caps non-Manual Medium160M to Small48M on <=8GB machines
        assert_eq!(
            DemuxerCachePreset::Medium160M.effective_for_host(PerformanceMode::Balanced, Some(8)),
            DemuxerCachePreset::Small48M
        );
        assert_eq!(
            DemuxerCachePreset::Medium160M.effective_for_host(PerformanceMode::Balanced, Some(16)),
            DemuxerCachePreset::Medium160M
        );
        assert_eq!(
            DemuxerCachePreset::Medium160M.effective_for_host(PerformanceMode::Manual, Some(8)),
            DemuxerCachePreset::Medium160M
        );
        assert_eq!(s.next().next().next(), VideoShaderMode::Anime4K);
        assert_eq!(s.next().next().next().next(), VideoShaderMode::Off);

        let sb = SponsorBlockMode::AutoSkipAll;
        assert!(sb.auto_skips_category("sponsor"));
        assert!(sb.auto_skips_category("intro"));
        assert!(!sb.auto_skips_category("outro"));
        assert!(sb.auto_skips_category_with_outro("outro", true));
        let sb2 = sb.next();
        assert_eq!(sb2, SponsorBlockMode::SponsorOnly);
        assert!(sb2.auto_skips_category("sponsor"));
        assert!(!sb2.auto_skips_category("intro"));
        assert!(!SponsorBlockMode::Off.auto_skips_category("sponsor"));

        assert_eq!(PerformanceMode::default(), PerformanceMode::Swift);
        assert!(PerformanceMode::Swift.is_swift());
        assert_eq!(PerformanceMode::Swift.short_badge(), "SWIFT");
        assert!(!PerformanceMode::Swift.loads_multistreams(true));
        assert_eq!(PerformanceMode::Swift.demuxer_limits(), ("48MiB", "16MiB"));
        assert_eq!(PerformanceMode::Swift.next(), PerformanceMode::Efficient);
        assert_eq!(PerformanceMode::Balanced.short_badge(), "BAL");
        assert_eq!(PerformanceMode::Efficient.demuxer_limits(), ("48MiB", "16MiB"));
        assert!(!PerformanceMode::Efficient.loads_multistreams(true));
        assert!(PerformanceMode::Quality.loads_multistreams(true));
        assert_eq!(MotionMode::Off.next(), MotionMode::Cadence);
        assert_eq!(MotionMode::Cadence.next(), MotionMode::Smooth120Hz);
    }

    #[test]
    fn test_custom_cookies_path_precedence() {
        let cfg = Config {
            custom_cookies_path: Some(PathBuf::from("/tmp/custom-yt-cookies.txt")),
            ..Default::default()
        };
        assert_eq!(cfg.cookies_path().unwrap(), PathBuf::from("/tmp/custom-yt-cookies.txt"));
    }

    #[test]
    fn test_live_stream_mode_and_format_selectors() {
        assert_eq!(LiveStreamMode::BalancedLive.short_badge(), "LIVE-BAL");
        assert_eq!(LiveStreamMode::LowLatency.next(), LiveStreamMode::BalancedLive);
        assert_eq!(LiveStreamMode::LowLatency.readahead_secs(), 3);
        assert!(!LiveStreamMode::LowLatency.cache_pause_initial());
        assert!(LiveStreamMode::BalancedLive.cache_pause_initial());
        assert!(LiveStreamMode::SmoothDvr.catchup_threshold_and_speed().is_none());

        let ll = Quality::Best.ytdl_format_for_live(
            LiveStreamMode::LowLatency,
            DubPreference::OriginalOnly,
            "en",
        );
        assert!(ll.contains("height<=?1080"));
        assert!(ll.contains("vcodec!^=av01"));
        assert!(ll.contains("m3u8"));
        assert!(!ll.contains("audio-multistreams"));

        let radio = Quality::AudioOnly.ytdl_format_for_live(
            LiveStreamMode::BalancedLive,
            DubPreference::OriginalOnly,
            "en",
        );
        assert!(radio.contains("bestaudio"));
    }

    #[test]
    fn test_manual_mastering_presets_and_cool_balanced() {
        assert_eq!(PerformanceMode::Quality.next(), PerformanceMode::Manual);
        assert_eq!(PerformanceMode::Manual.next(), PerformanceMode::Swift);
        assert_eq!(PerformanceMode::Manual.short_badge(), "MAN");

        // Swift preset: instant start, VP9 HW-first, zero shaders, 48M buffer, cool guard
        let swift = ManualMasteringConfig::from_preset(PerformanceMode::Swift);
        assert_eq!(swift.super_res, SuperResMode::Off);
        assert_eq!(swift.codec_priority, CodecPriority::Vp9HwFirst);
        assert_eq!(swift.hwdec, HwdecMode::AutoZeroCopy);
        assert!(!swift.hdr_compute_peak);
        assert_eq!(swift.glsl_stage, GlslStageMode::Off);
        assert_eq!(swift.deband, DebandTier::Off);
        assert_eq!(swift.gpu_scaler, GpuScalerMode::Spline36);
        assert_eq!(swift.demuxer_cache, DemuxerCachePreset::Small48M);
        assert_eq!(swift.organic_grain, OrganicGrainTier::Off);
        assert_eq!(swift.governor_mode, DynamicGovernorMode::CoolGuard);

        // Balanced preset is tuned cool with AutoSilicon + Subtle Organic Grain ON by default
        let bal = ManualMasteringConfig::from_preset(PerformanceMode::Balanced);
        assert_eq!(bal.super_res, SuperResMode::Off);
        assert_eq!(bal.codec_priority, CodecPriority::AutoSilicon);
        assert_eq!(bal.hwdec, HwdecMode::AutoZeroCopy);
        assert!(!bal.hdr_compute_peak);
        assert_eq!(bal.glsl_stage, GlslStageMode::Guided444);
        assert_eq!(bal.deband, DebandTier::OnePassCool);
        assert_eq!(bal.gpu_scaler, GpuScalerMode::Spline36);
        assert_eq!(bal.organic_grain, OrganicGrainTier::Subtle);
        assert_eq!(bal.governor_mode, DynamicGovernorMode::Auto);

        // Quality preset keeps full mastering + 1080p 2x upscale while using cooler Spline36, 1-pass deband, static HDR spline, and 160MiB cache
        let qual = ManualMasteringConfig::from_preset(PerformanceMode::Quality);
        assert_eq!(qual.super_res, SuperResMode::Auto1080p);
        assert_eq!(qual.codec_priority, CodecPriority::AutoSilicon);
        assert_eq!(qual.hwdec, HwdecMode::AutoZeroCopy);
        assert!(!qual.hdr_compute_peak);
        assert_eq!(qual.glsl_stage, GlslStageMode::FullMastering);
        assert_eq!(qual.deband, DebandTier::OnePassCool);
        assert_eq!(qual.gpu_scaler, GpuScalerMode::Spline36);
        assert_eq!(qual.demuxer_cache, DemuxerCachePreset::Medium160M);
        assert_eq!(qual.organic_grain, OrganicGrainTier::Subtle);
        assert_eq!(qual.governor_mode, DynamicGovernorMode::Auto);

        let vp9_fmt = Quality::Best.ytdl_format_with_dub_and_codec(
            DubPreference::OriginalOnly,
            "en",
            true,
            CodecPriority::Vp9HwFirst,
        );
        assert!(vp9_fmt.contains("[vcodec^=vp9]"));
        assert!(!vp9_fmt.contains("[vcodec^=av01]"));

        let mut cfg = Config {
            performance_mode: PerformanceMode::Manual,
            ..Default::default()
        };
        cfg.manual_mastering.super_res = SuperResMode::Auto1080p;
        cfg.manual_mastering.demuxer_cache = DemuxerCachePreset::Large512M;
        assert_eq!(cfg.effective_mastering().super_res, SuperResMode::Auto1080p);
        assert_eq!(cfg.effective_demuxer_max_bytes_num(), 512 * 1024 * 1024);
    }

    #[test]
    fn test_network_mode_and_congested_selectors() {
        assert_eq!(NetworkMode::ALL.len(), 3);
        assert_eq!(NetworkMode::Normal.next(), NetworkMode::CongestedWifi);
        assert_eq!(NetworkMode::CongestedWifi.next(), NetworkMode::UltraSaver);
        assert_eq!(NetworkMode::UltraSaver.next(), NetworkMode::Normal);
        assert!(!NetworkMode::Normal.is_congested());
        assert!(NetworkMode::CongestedWifi.is_congested());
        assert!(NetworkMode::UltraSaver.is_congested());
        assert_eq!(NetworkMode::Normal.short_badge(), "NET:FULL");
        assert_eq!(NetworkMode::CongestedWifi.short_badge(), "NET:WIFI");
        assert_eq!(NetworkMode::UltraSaver.short_badge(), "NET:ECO");
        assert_eq!(NetworkMode::CongestedWifi.max_height_cap(), Some(720));
        assert_eq!(NetworkMode::UltraSaver.max_height_cap(), Some(480));
        assert!(!NetworkMode::CongestedWifi.effective_multistreams(true, PerformanceMode::Quality));
        assert!(NetworkMode::Normal.effective_multistreams(true, PerformanceMode::Quality));

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("net_config.toml");
        let cfg = Config {
            network_mode: NetworkMode::CongestedWifi,
            force_ipv4: true,
            auto_abr_downshift: false,
            ..Default::default()
        };
        cfg.save_to_path(&cfg_path).unwrap();
        let loaded = Config::load_from_path(&cfg_path).unwrap();
        assert_eq!(loaded.network_mode, NetworkMode::CongestedWifi);
        assert!(loaded.force_ipv4);
        assert!(!loaded.auto_abr_downshift);

        let wifi_fmt = Quality::Best.ytdl_format_for_network(
            DubPreference::OriginalOnly,
            "en",
            true,
            CodecPriority::Vp9HwFirst,
            NetworkMode::CongestedWifi,
        );
        assert!(wifi_fmt.contains("height<=?720"));
        assert!(wifi_fmt.contains("fps<=?30"));
        assert!(wifi_fmt.contains("abr<=?128"));
        assert!(wifi_fmt.contains("vcodec^=av01"));

        let ultra_fmt = Quality::Best.ytdl_format_for_network(
            DubPreference::OriginalOnly,
            "en",
            true,
            CodecPriority::Av1First,
            NetworkMode::UltraSaver,
        );
        assert!(ultra_fmt.contains("height<=?480"));
        assert!(ultra_fmt.contains("fps<=?30"));
        assert!(ultra_fmt.contains("abr<=?72"));

        let low_cap_fmt = Quality::P360.ytdl_format_for_network(
            DubPreference::OriginalOnly,
            "en",
            false,
            CodecPriority::Av1First,
            NetworkMode::CongestedWifi,
        );
        assert!(low_cap_fmt.contains("height<=?360"));
        assert!(!low_cap_fmt.contains("height<=?720"));
    }

    #[test]
    fn test_picture_presets_and_toml_roundtrip() {
        assert_eq!(PicturePreset::PRESETS_12.len(), 12);
        assert_eq!(PicturePreset::ALL.len(), 13);
        assert!(PicturePreset::Neutral.grade().is_neutral());
        assert!(!PicturePreset::NaturalEnhance.grade().is_neutral());
        assert!(!PicturePreset::HdrPop.grade().is_neutral());
        assert!(!PicturePreset::AnimeVivid.grade().is_neutral());
        assert!(!PicturePreset::StudioCrisp.grade().is_neutral());
        assert!(!PicturePreset::WarmFilm.grade().is_neutral());
        assert!(!PicturePreset::ShadowBoost.grade().is_neutral());
        assert_eq!(PicturePreset::NoirBw.grade().saturation, -100);
        assert_eq!(PicturePreset::Neutral.next(), PicturePreset::NaturalEnhance);
        assert_eq!(PicturePreset::Cinema.next(), PicturePreset::OledPunch);

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("pic_config.toml");
        let mut cfg = Config::default();
        cfg.picture.preset = PicturePreset::AnimeVivid;
        cfg.save_to_path(&cfg_path).unwrap();
        let loaded_anime = Config::load_from_path(&cfg_path).unwrap();
        assert_eq!(loaded_anime.picture.preset, PicturePreset::AnimeVivid);
        assert_eq!(loaded_anime.picture.active_grade(), PicturePreset::AnimeVivid.grade());

        cfg.picture.preset = PicturePreset::Custom;
        cfg.picture.custom_grade = PictureGrade {
            brightness: 5,
            contrast: 12,
            saturation: -20,
            gamma: -4,
            hue: 8,
            sharpness: 15,
        };
        cfg.save_to_path(&cfg_path).unwrap();

        let loaded = Config::load_from_path(&cfg_path).unwrap();
        assert_eq!(loaded.picture.preset, PicturePreset::Custom);
        assert_eq!(loaded.picture.active_grade(), cfg.picture.custom_grade);
    }

    #[test]
    fn test_audio_eq_channel_and_fps_config_roundtrip() {
        assert_eq!(AudioEqPreset::PRESETS_12.len(), 12);
        assert_eq!(AudioEqPreset::AUDIOPHILE_PRESETS.len(), 18);
        assert_eq!(AudioEqPreset::ALL.len(), 19);
        assert_eq!(AudioEqPreset::Flat.band_gains_db(), [0; 10]);
        assert_eq!(
            AudioEqPreset::Harman.band_gains_db(),
            [4, 3, 1, 0, -1, -1, 1, 3, 2, 1]
        );
        assert_eq!(
            AudioEqPreset::VoiceClarity.band_gains_db(),
            [-1, -1, 0, -2, 0, 1, 3, 2, 1, 0]
        );
        assert_eq!(AudioEqPreset::LateNight.next(), AudioEqPreset::Flat);
        assert_eq!(AudioChannelMode::Stereo.next(), AudioChannelMode::Mono);
        assert_eq!(AudioChannelMode::Mono.next(), AudioChannelMode::Crossfeed);
        assert_eq!(AudioChannelMode::Crossfeed.next(), AudioChannelMode::WideStage);

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("audio_fps_config.toml");
        let cfg = Config {
            max_fps_cap: Some(30),
            audio_eq_preset: AudioEqPreset::Custom,
            audio_eq_custom_bands: [4, 2, 0, -2, 0, 3, 4, 2, 1, 0],
            audio_eq_preamp_db: -2,
            audio_channel_mode: AudioChannelMode::Crossfeed,
            audio_voice_highpass: true,
            sponsorblock_mode: SponsorBlockMode::Custom,
            sponsorblock_whitelist: vec!["Channel One".to_string()],
            sponsorblock_min_secs: 3,
            sponsorblock_osd_toast: false,
            auto_fullscreen: true,
            auto_pip: false,
            ..Default::default()
        };
        cfg.save_to_path(&cfg_path).unwrap();
        let loaded = Config::load_from_path(&cfg_path).unwrap();
        assert_eq!(loaded.max_fps_cap, Some(30));
        assert_eq!(loaded.audio_eq_preset, AudioEqPreset::Custom);
        assert_eq!(loaded.active_audio_eq_bands(), [4, 2, 0, -2, 0, 3, 4, 2, 1, 0]);
        assert_eq!(loaded.audio_eq_preamp_db, -2);
        assert_eq!(loaded.audio_channel_mode, AudioChannelMode::Crossfeed);
        assert!(loaded.audio_voice_highpass);
        assert!(loaded.is_channel_whitelisted("channel one"));
        assert_eq!(loaded.sponsorblock_min_secs, 3);
        assert!(!loaded.sponsorblock_osd_toast);
        assert!(loaded.auto_fullscreen);
        assert!(!loaded.auto_pip);

        let fps_sel = Quality::P1080.ytdl_format_for_network_and_fps(
            DubPreference::OriginalOnly,
            "en",
            false,
            CodecPriority::Av1First,
            NetworkMode::Normal,
            Some(30),
        );
        assert!(fps_sel.contains("fps<=?30"));

        let music_path = dir.path().join("music_settings_config.toml");
        let music_cfg = Config {
            music: MusicSettingsConfig {
                audio_quality: MusicAudioQuality::AacHigh,
                normalization: MusicNormMode::DynamicSoft,
                anti_clip_limiter: false,
                eq_preset: AudioEqPreset::Custom,
                custom_eq_bands: [3, 2, 0, -1, 0, 2, 3, 2, 1, 0],
                eq_bypass: false,
                active_saved_eq: Some("Warm HiFi".to_string()),
                saved_eq_presets: vec![SavedMusicEqPreset {
                    name: "Warm HiFi".to_string(),
                    bands: [3, 2, 0, -1, 0, 2, 3, 2, 1, 0],
                    preamp_db: -2,
                }],
                preamp_db: -4,
                channel_mode: AudioChannelMode::WideStage,
                show_right_drawer: false,
                gapless_audio: false,
                autoplay_mix: false,
                default_video_mode: true,
                grid_size: MusicGridSize::Compact,
            },
            ..Default::default()
        };
        music_cfg.save_to_path(&music_path).unwrap();
        let loaded_music = Config::load_from_path(&music_path).unwrap();
        assert_eq!(loaded_music.music.audio_quality, MusicAudioQuality::AacHigh);
        assert_eq!(loaded_music.music.normalization, MusicNormMode::DynamicSoft);
        assert!(!loaded_music.music.anti_clip_limiter);
        assert_eq!(loaded_music.music.eq_preset, AudioEqPreset::Custom);
        assert_eq!(
            loaded_music.music.active_eq_bands(),
            [3, 2, 0, -1, 0, 2, 3, 2, 1, 0]
        );
        assert_eq!(loaded_music.music.saved_eq_presets.len(), 1);
        assert_eq!(loaded_music.music.preamp_db, -4);
        assert_eq!(loaded_music.music.channel_mode, AudioChannelMode::WideStage);
        assert!(!loaded_music.music.show_right_drawer);
        assert!(!loaded_music.music.gapless_audio);
        assert!(!loaded_music.music.autoplay_mix);
        assert!(loaded_music.music.default_video_mode);
    }

    #[test]
    fn test_audio_selectors_prefer_stereo_opus_over_surround() {
        let vid_fmt = Quality::P1080.ytdl_format_with_dub_and_codec(
            DubPreference::OriginalOnly,
            "en",
            false,
            CodecPriority::Vp9HwFirst,
        );
        let stereo_opus_pos = vid_fmt
            .find("[audio_channels<=?2][acodec^=opus]")
            .expect("video selector must prioritize stereo opus");
        let fallback_pos = vid_fmt
            .rfind("+bestaudio")
            .expect("video selector must keep fallback");
        assert!(stereo_opus_pos < fallback_pos);

        let opus_fmt = MusicAudioQuality::HiFiOpus.ytdl_format();
        assert!(opus_fmt.starts_with("bestaudio[audio_channels<=?2]"));
        assert!(opus_fmt.contains("[acodec^=opus]"));

        let aac_fmt = MusicAudioQuality::AacHigh.ytdl_format();
        let mp4a_pos = aac_fmt
            .find("[audio_channels<=?2][acodec^=mp4a]")
            .expect("AacHigh must prefer stereo mp4a before ext=m4a");
        let m4a_pos = aac_fmt.find("[ext=m4a]").expect("AacHigh keeps m4a fallback");
        assert!(mp4a_pos < m4a_pos);

        let saver_fmt = MusicAudioQuality::DataSaver.ytdl_format();
        assert!(saver_fmt.starts_with("bestaudio[audio_channels<=?2][abr<=?96]"));
    }

    #[test]
    fn test_hwdec_recipes_serde_compat_and_sw_queue_safety_invariant() {
        use crate::services::platform::{
            parse_linux_profile, parse_macos_chip_profile, parse_windows_gpu_profile,
            PlayerCapabilities,
        };

        // Legacy macOS config.toml backward compatibility ("video_toolbox" -> FullGpu)
        let legacy_toml = "[manual_mastering]\nhwdec = \"video_toolbox\"\n";
        let parsed: Config = toml::from_str(legacy_toml).expect("legacy video_toolbox alias");
        assert_eq!(parsed.manual_mastering.hwdec, HwdecMode::FullGpu);

        let mut caps_full = PlayerCapabilities::conservative_fallback();
        caps_full.has_vulkan = true;
        caps_full.has_d3d11 = true;
        caps_full.has_vd_queue = true;

        let mac = parse_macos_chip_profile("Apple M2", Some(16 * 1024 * 1024 * 1024), true);
        let win = parse_windows_gpu_profile("NVIDIA GeForce RTX 4070", Some(32 * 1024 * 1024 * 1024), false);
        let linux_amd = parse_linux_profile(
            None,
            Some("0x1002"),
            Some("AMD Radeon 780M"),
            true,
            Some(16 * 1024 * 1024 * 1024),
            true,
        );
        let asahi_sw = parse_linux_profile(
            None,
            None,
            Some("Apple MacBook Air (13-inch, M2, 2022) (Asahi AGX)"),
            true,
            Some(16 * 1024 * 1024 * 1024),
            true,
        );
        let asahi_avd = parse_linux_profile(
            Some("VAProfileHEVCMain : VAEntrypointVLD\nVAProfileVP9Profile0 : VAEntrypointVLD\n"),
            None,
            Some("Apple MacBook Air (13-inch, M2, 2022) (Asahi AGX)"),
            true,
            Some(16 * 1024 * 1024 * 1024),
            true,
        );

        // CRITICAL SAFETY INVARIANT: vd-queue-enable is NEVER active when hwdec != "no"
        for dev in [&mac, &win, &linux_amd, &asahi_sw, &asahi_avd] {
            for mode in HwdecMode::ALL {
                let hw = mode.resolve_mpv_hwdec(dev, &caps_full);
                let q = mode.wants_sw_decode_queue(dev, &caps_full);
                if q {
                    assert_eq!(
                        hw, "no",
                        "vd-queue-enable must NEVER mix with active hwdec (mode={mode:?}, hw={hw})"
                    );
                }
            }
        }

        // Verify per-OS ordered chains & software-host auto-queue
        assert_eq!(HwdecMode::AutoZeroCopy.resolve_mpv_hwdec(&mac, &caps_full), "videotoolbox");
        assert!(!HwdecMode::AutoZeroCopy.wants_sw_decode_queue(&mac, &caps_full));
        assert_eq!(HwdecMode::FullGpu.resolve_mpv_hwdec(&win, &caps_full), "vulkan,d3d11va,auto-safe");
        assert_eq!(HwdecMode::FullGpu.resolve_mpv_hwdec(&linux_amd, &caps_full), "vulkan,vaapi,auto-safe");
        assert_eq!(HwdecMode::AutoZeroCopy.resolve_mpv_hwdec(&asahi_avd, &caps_full), "vaapi,auto-safe");
        assert_eq!(HwdecMode::FullGpu.resolve_mpv_hwdec(&asahi_avd, &caps_full), "vaapi,auto-safe");
        assert!(!HwdecMode::AutoZeroCopy.wants_sw_decode_queue(&asahi_avd, &caps_full));
        assert_eq!(HwdecMode::AutoZeroCopy.resolve_mpv_hwdec(&asahi_sw, &caps_full), "no");
        assert!(HwdecMode::AutoZeroCopy.wants_sw_decode_queue(&asahi_sw, &caps_full));
        assert!(HwdecMode::CpuSmoothQueue.wants_sw_decode_queue(&mac, &caps_full));
        assert!(!HwdecMode::Off.wants_sw_decode_queue(&asahi_sw, &caps_full));
        assert!(!HwdecMode::Off.wants_fast_sw_decode(&asahi_sw));
    }

    #[test]
    fn proxy_url_parsing_and_normalization() {
        // Bare host:port defaults to socks5h when remote_dns = true
        let p = parse_proxy_url("127.0.0.1:10808", true).unwrap();
        assert_eq!(p.protocol, ProxyProtocol::Socks5h);
        assert_eq!(p.host, "127.0.0.1");
        assert_eq!(p.port, 10808);
        assert_eq!(p.to_uri(false), "socks5h://127.0.0.1:10808");

        // Local DNS downgrades socks5h -> socks5
        let p2 = parse_proxy_url("socks5h://127.0.0.1:1080", false).unwrap();
        assert_eq!(p2.protocol, ProxyProtocol::Socks5);
        assert_eq!(p2.to_uri(false), "socks5://127.0.0.1:1080");

        // Credentials & HTTP scheme preserved and redacted cleanly
        let mut cfg = ProxyConfig::default();
        cfg.enabled = true;
        cfg.apply_raw_url("http://alice:s3cr3t@10.0.0.5:8080/").unwrap();
        assert_eq!(cfg.username, "alice");
        assert_eq!(cfg.password, "s3cr3t");
        assert_eq!(cfg.redacted_display_url(), "http://10.0.0.5:8080");
        assert_eq!(
            cfg.effective_app_proxy_url().as_deref(),
            Some("http://alice:s3cr3t@10.0.0.5:8080")
        );

        // Scope & mpv_url override & ytdlp_route
        cfg.mpv_url = "socks5h://127.0.0.1:7890".to_string();
        cfg.scope = ProxyScope::Both;
        assert_eq!(
            cfg.effective_mpv_proxy_url().as_deref(),
            Some("socks5h://127.0.0.1:7890")
        );
        cfg.ytdlp_route = YtdlpProxyRoute::FollowMpv;
        assert_eq!(
            cfg.effective_ytdlp_proxy_url().as_deref(),
            Some("socks5h://127.0.0.1:7890")
        );
        cfg.ytdlp_route = YtdlpProxyRoute::Direct;
        assert_eq!(cfg.effective_ytdlp_proxy_url(), None);

        cfg.scope = ProxyScope::AppOnly;
        assert!(cfg.effective_app_proxy_url().is_some());
        assert_eq!(cfg.effective_mpv_proxy_url(), None);

        cfg.scope = ProxyScope::MpvOnly;
        assert_eq!(cfg.effective_app_proxy_url(), None);
        assert!(cfg.effective_mpv_proxy_url().is_some());

        // IPv6 bracket handling
        let ipv6 = parse_proxy_url("socks5h://[::1]:1080", true).unwrap();
        assert_eq!(ipv6.host, "::1");
        assert_eq!(ipv6.port, 1080);
        assert_eq!(ipv6.to_uri(false), "socks5h://[::1]:1080");

        // Invalid inputs rejected
        assert!(parse_proxy_url("", true).is_err());
        assert!(parse_proxy_url("ftp://127.0.0.1:21", true).is_err());
        assert!(parse_proxy_url("127.0.0.1:0", true).is_err());

        // Special characters in credentials percent-encode & round-trip cleanly
        let mut special_cfg = ProxyConfig::default();
        special_cfg.enabled = true;
        special_cfg.url = "socks5h://127.0.0.1:1080".to_string();
        special_cfg.username = "u@ser:1".to_string();
        special_cfg.password = "p@ss:w#rd/1?".to_string();
        let encoded_uri = special_cfg.effective_app_proxy_url().unwrap();
        assert_eq!(
            encoded_uri,
            "socks5h://u%40ser%3A1:p%40ss%3Aw%23rd%2F1%3F@127.0.0.1:1080"
        );
        let reparsed = parse_proxy_url(&encoded_uri, true).unwrap();
        assert_eq!(reparsed.username.as_deref(), Some("u@ser:1"));
        assert_eq!(reparsed.password.as_deref(), Some("p@ss:w#rd/1?"));

        // Switching host/port without embedded auth must clear stale credentials
        special_cfg.apply_raw_url("socks5h://127.0.0.1:7890").unwrap();
        assert!(special_cfg.username.is_empty());
        assert!(special_cfg.password.is_empty());

        // mpv_url override redaction masks credentials
        special_cfg.mpv_url = "http://bob:topsecret@10.0.0.2:8080".to_string();
        let red_mpv = special_cfg.redacted_mpv_display_url();
        assert!(!red_mpv.contains("topsecret"));
        assert!(red_mpv.contains("http://10.0.0.2:8080"));
        assert!(red_mpv.contains("[auth]"));
    }

    #[test]
    fn test_terminal_graphics_protocol_cycling_and_toml_roundtrip() {
        let mut cur = TerminalGraphicsProtocol::Auto;
        let all = TerminalGraphicsProtocol::all();
        for expected in all {
            assert_eq!(cur, expected);
            cur = cur.next();
        }
        assert_eq!(cur, TerminalGraphicsProtocol::Auto);

        let cfg = Config {
            terminal_graphics_protocol: TerminalGraphicsProtocol::KonsoleIterm2,
            ..Default::default()
        };
        let toml_str = toml::to_string(&cfg).unwrap();
        let decoded: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(
            decoded.terminal_graphics_protocol,
            TerminalGraphicsProtocol::KonsoleIterm2
        );

        let alias_konsole: Config =
            toml::from_str("terminal_graphics_protocol = \"konsole\"").unwrap();
        assert_eq!(
            alias_konsole.terminal_graphics_protocol,
            TerminalGraphicsProtocol::KonsoleIterm2
        );
        let alias_halfblock: Config =
            toml::from_str("terminal_graphics_protocol = \"halfblock\"").unwrap();
        assert_eq!(
            alias_halfblock.terminal_graphics_protocol,
            TerminalGraphicsProtocol::Halfblocks
        );
        // Legacy configs missing the field default cleanly to Auto.
        let legacy: Config = toml::from_str("").unwrap();
        assert_eq!(
            legacy.terminal_graphics_protocol,
            TerminalGraphicsProtocol::Auto
        );
    }

    #[test]
    fn test_os_media_controls_default_and_toml_roundtrip() {
        assert!(Config::default().os_media_controls);
        let legacy: Config = toml::from_str("").unwrap();
        assert!(legacy.os_media_controls);

        let cfg = Config {
            os_media_controls: false,
            ..Default::default()
        };
        let toml_str = toml::to_string(&cfg).unwrap();
        let decoded: Config = toml::from_str(&toml_str).unwrap();
        assert!(!decoded.os_media_controls);
    }
}
