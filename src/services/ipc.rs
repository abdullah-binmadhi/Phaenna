//! Non-blocking mpv JSON-RPC IPC socket monitor.
//! Tracks live `time-pos` & `duration`, persists playback resume state every 4s,
//! triggers 85% completion watch logging, and performs automatic SponsorBlock segment skipping.

use crate::api::innertube::YouTubeWatchSession;
use crate::api::sponsorblock::{
    category_label, fetch_sponsor_segments, filter_segments_for_mode_with_outro, from_db_rows,
    SponsorSegment,
};
use crate::config::{
    DebandTier, GpuScalerMode, ManualMasteringConfig, MotionMode, NetworkMode, PerformanceMode,
    PictureGrade, SponsorBlockMode, VideoShaderMode,
};
use crate::db;
use crate::messages::AppMessage;
use crate::services::auth::GoogleAccountSession;
use crate::services::playback_recovery::{Observation, ProfileKey, RenderProfile, VideoProgress};
use crate::services::shaders::{
    prepare_video_shaders_with_mastering, ssim_downscaler_active_for, VideoMasteringProfile,
};
use crate::services::substyler::SubtitleStyleConfig;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::path::Path;
use std::sync::{atomic::Ordering, Arc};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{
    mpsc::{self, Sender},
    oneshot,
};

#[cfg(unix)]
type IpcStream = tokio::net::UnixStream;

#[cfg(windows)]
type IpcStream = tokio::net::windows::named_pipe::NamedPipeClient;

#[cfg(not(any(unix, windows)))]
type IpcStream = tokio::io::DuplexStream;

async fn connect_ipc(sock_path: &str) -> Option<IpcStream> {
    #[cfg(unix)]
    {
        if Path::new(sock_path).exists() {
            tokio::net::UnixStream::connect(sock_path).await.ok()
        } else {
            None
        }
    }
    #[cfg(windows)]
    {
        tokio::net::windows::named_pipe::ClientOptions::new()
            .open(sock_path)
            .ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = sock_path;
        None
    }
}

pub struct IpcMonitorConfig {
    pub observation: Arc<Observation>,
    pub startup_deadline: Option<tokio::time::Instant>,
    pub profile: RenderProfile,
    pub recovery_key: Option<ProfileKey>,
    pub tracking_session: Arc<tokio::sync::OnceCell<Option<YouTubeWatchSession>>>,
    pub session_id: u64,
    pub video_id: String,
    pub channel_id: Option<String>,
    pub channel_name: String,
    pub is_live: bool,
    pub duration_hint_secs: f64,
    pub initial_pos_secs: f64,
    pub sock_path: String,
    pub pool: SqlitePool,
    pub tx: Sender<AppMessage>,
    pub skip_segments: Vec<SponsorSegment>,
    pub sponsorblock_fetch: Option<(reqwest::Client, SponsorBlockMode, bool)>,
    pub sponsor_osd_toast: bool,
    pub youtube_tracking: Option<(reqwest::Client, GoogleAccountSession)>,
    pub mpv_pid: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Sub,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveMediaTrack {
    pub id: i64,
    pub kind: TrackKind,
    pub lang: Option<String>,
    pub title: Option<String>,
    pub is_dubbed: bool,
    pub is_original: bool,
    pub selected: bool,
}

impl LiveMediaTrack {
    pub fn display_label(&self) -> String {
        let lang = self.lang.as_deref().unwrap_or("und");
        let raw_title = self
            .title
            .as_deref()
            .map(str::trim)
            .unwrap_or("");
        // Strip verbose YouTube prefix/suffix like "251-drc - audio only (English (US) original)"
        let clean_title = if let Some(start) = raw_title.find("audio only (") {
            let inner = &raw_title[start + "audio only (".len()..];
            inner.trim_end_matches(')').trim()
        } else {
            raw_title
        };
        let is_url_junk = clean_title.contains("&ns=")
            || clean_title.contains("&rqh=")
            || clean_title.contains("mime=")
            || clean_title.contains("://")
            || clean_title.contains("videoplayback?");
        let role = if self.kind == TrackKind::Audio {
            if self.is_dubbed {
                " [DUB]"
            } else if self.is_original {
                " [ORIG]"
            } else {
                ""
            }
        } else {
            ""
        };
        let label = if clean_title.is_empty() || is_url_junk {
            if is_url_junk {
                let low = clean_title.to_lowercase();
                if low.contains("webm") {
                    if lang != "und" {
                        format!("{lang} · WebM Opus")
                    } else {
                        "WebM Opus".to_string()
                    }
                } else if low.contains("mp4") || low.contains("m4a") {
                    if lang != "und" {
                        format!("{lang} · AAC Audio")
                    } else {
                        "AAC Audio".to_string()
                    }
                } else if lang != "und" {
                    format!("{lang} · Stream")
                } else {
                    "Stream Audio".to_string()
                }
            } else {
                lang.to_string()
            }
        } else {
            clean_title.replace(" original", "").trim().to_string()
        };
        format!("[{}] {}{}", self.id, label, role)
    }
}

#[derive(Debug, Clone)]
pub enum LiveIpcEvent {
    Paused(bool),
    Volume(i64),
    Muted(bool),
    Speed(f64),
    AudioId(Option<i64>),
    SubId(Option<i64>),
    SubVisible(bool),
    SubDelay(f64),
    AudioDelay(f64),
    OnTop(bool),
    LoopVideo(bool),
    Brightness(i64),
    Contrast(i64),
    Saturation(i64),
    Gamma(i64),
    CacheBytes(u64),
    LiveCacheTelemetry {
        cache_ahead_secs: f64,
        seekable_end_secs: f64,
    },
    PausedForCache(bool),
    CacheSpeed(u64),
    BufferingPct(i64),
    DroppedFrames(i64),
    VfFps(f64),
    VideoBitrateBps(f64),
    AudioBitrateBps(f64),
    AvSyncSecs(f64),
    HwdecCurrent(String),
    VideoCodec(String),
    VideoWidth(u32),
    VideoHeight(u32),
    ColorMatrix(String),
    HdrSigPeak(f64),
    DelayedFrames(i64),
    AudioSampleRate(u32),
    AudioChannels(String),
    Hue(i64),
    Sharpness(i64),
    VideoZoom(f64),
    Panscan(f64),
    AspectOverride(String),
    VideoRotate(u16),
    MirrorX(bool),
    Fullscreen(bool),
    PitchCorrection(bool),
    AbLoopA(Option<f64>),
    AbLoopB(Option<f64>),
    Tracks {
        audio: Vec<LiveMediaTrack>,
        sub: Vec<LiveMediaTrack>,
    },
}

#[derive(Debug, Clone)]
pub enum PlayerCommand {
    TogglePause,
    SetPaused(bool),
    SeekRelative(f64),
    SeekAbsolute(f64),
    ChapterStep(i32),
    SetVolume(i64),
    ToggleMute,
    SetSpeed(f64),
    SetAudioTrack(i64),
    SetSubTrack(i64),
    SetSubVisible(bool),
    SetSubDelay(f64),
    SetAudioDelay(f64),
    SetAudioFilterChain(String),
    ApplySubtitleStyle(SubtitleStyleConfig),
    AddSubtitleTrack {
        url: String,
        title: String,
        lang: String,
        select: bool,
    },
    ReloadSubtitles,
    UpdateSkipSegments(Vec<SponsorSegment>),
    UndoLastSkip,
    SetHighlightTimestamp(Option<f64>),
    SetQualityMenuOptions(String),
    SetStoryboardOverlay(String),
    SetSponsorOsdToast(bool),
    SetShaderMode(VideoShaderMode, VideoMasteringProfile, PerformanceMode),
    SetPerformanceMode(PerformanceMode, VideoShaderMode, VideoMasteringProfile),
    ApplyManualMastering(ManualMasteringConfig, VideoShaderMode, VideoMasteringProfile),
    SetDecodeRecipe(crate::config::HwdecMode),
    SetMotionMode(MotionMode),
    SetPictureProp { prop: &'static str, value: i64 },
    SetSharpness(i64),
    SetFusedSharpness(i64),
    ApplyPictureGrade(PictureGrade),
    ResetPicture,
    FrameStep,
    FrameBackStep,
    SetPitchCorrection(bool),
    SetFullscreen(bool),
    SetPipMode(bool),
    ApplyPipCorner(usize),
    ToggleInfoHud,
    SetThermalHint {
        on_battery: bool,
        battery_pct: Option<u8>,
        thermal_tier: u8,
        temp_c: Option<f32>,
        mpv_cpu_pct: Option<f32>,
        mpv_rss_mb: Option<u32>,
        heatpipe_watts: Option<f32>,
    },
    SyncHudPresets {
        pic_preset: String,
        audio_preset: String,
        shader_preset: String,
        perf_badge: String,
        mode_lbl: String,
        profile_lbl: String,
        scaler_lbl: String,
        deband_lbl: String,
        pic_bypass: bool,
        ui_mode: String,
        sub_lbl: String,
        decode_lbl: String,
    },
    SetAbLoopPoint { is_b: bool, pos_secs: Option<f64> },
    ClearAbLoop,
    TakeScreenshot,
    SetVideoZoom(f64),
    SetPanscan(f64),
    SetAspectOverride(&'static str),
    SetVideoRotate(u16),
    SetMirrorX(bool),
    ResetGeometry,
    SetOnTop(bool),
    SetLoop(bool),
    JumpToLiveEdge,
    SetNetworkMode(NetworkMode),
    SetYtdlFormat(String),
    SetReplayGain(bool),
    SwitchAudioTrack {
        url: String,
        title: String,
        video_id: String,
        ytdl_format: Option<String>,
    },
    PushOverlayComments {
        payload_json: String,
    },
    PushOverlayLiveChatState {
        payload_json: String,
    },
    PushOverlayLiveChatBatch {
        payload_json: String,
    },
    PushOverlayCommentResult {
        ok: bool,
        status: String,
        parent_id: Option<String>,
        new_comment_json: String,
    },
    PushOverlayCommentTranslation {
        comment_id: String,
        translated_text: String,
    },
    PushOverlayCommentReplies {
        root_id: String,
        replies_json: String,
        continuation: Option<String>,
    },
    PushOverlayCommentMedia {
        media_json: String,
    },
    HotSwitchStream {
        primary_url: String,
        audio_url: Option<String>,
        user_agent: Option<String>,
        resume_pos: f64,
        osd_message: String,
    },
    Stop,
}

fn mastering_ipc_commands(
    perf: PerformanceMode,
    shader: VideoShaderMode,
    manual: ManualMasteringConfig,
    apply_hwdec: bool,
) -> Vec<String> {
    let mut eff = if perf == PerformanceMode::Manual {
        manual
    } else {
        ManualMasteringConfig::from_preset(perf)
    };
    eff.hwdec = manual.hwdec;
    let dev = crate::services::platform::detect_device_profile();
    let (max_b, back_b) = eff
        .demuxer_cache
        .effective_for_host(perf, dev.ram_gb)
        .limits();
    let ssim_active = ssim_downscaler_active_for(shader, perf, Some(eff));
    let dscale_algo = if ssim_active { "mitchell" } else { "hermite" };
    let linear_down = if ssim_active {
        "no"
    } else if perf == PerformanceMode::Quality {
        "yes"
    } else {
        "no"
    };
    let perf_tag = match perf {
        PerformanceMode::Swift => "SWIFT",
        PerformanceMode::Efficient => "ECO",
        PerformanceMode::Quality => "MAX",
        PerformanceMode::Balanced => "BAL",
        PerformanceMode::Manual => {
            if eff.glsl_stage == crate::config::GlslStageMode::FullMastering {
                "MAX"
            } else {
                "BAL"
            }
        }
    };
    let mut cmds = vec![
        json!({"command": ["set_property", "demuxer-max-bytes", max_b]}).to_string(),
        json!({"command": ["set_property", "demuxer-max-back-bytes", back_b]}).to_string(),
        json!({"command": ["set_property", "tone-mapping", eff.tone_map.mpv_value()]}).to_string(),
        json!({"command": ["set_property", "hdr-compute-peak", if eff.hdr_compute_peak { "yes" } else { "no" }]}).to_string(),
        json!({"command": ["set_property", "dscale", dscale_algo]}).to_string(),
        json!({"command": ["set_property", "linear-downscaling", linear_down]}).to_string(),
        json!({"command": ["script-message", "phaenna-set-perf", perf_tag]}).to_string(),
        json!({"command": ["script-message", "phaenna-set-governor", eff.governor_mode.mpv_opt_value()]}).to_string(),
        json!({"command": ["script-message", "phaenna-set-deband", if eff.deband != DebandTier::Off && shader != VideoShaderMode::Off { "1" } else { "0" }]}).to_string(),
        json!({"command": ["script-message", "phaenna-set-hdr-peak", if eff.hdr_compute_peak { "1" } else { "0" }]}).to_string(),
    ];
    if apply_hwdec {
        cmds.push(
            json!({"command": ["set_property", "hwdec", eff.hwdec.effective_mpv_value()]})
                .to_string(),
        );
    }

    if matches!(perf, PerformanceMode::Swift | PerformanceMode::Efficient) {
        cmds.extend([
            json!({"command": ["set_property", "scale", "spline36"]}).to_string(),
            json!({"command": ["set_property", "cscale", "bilinear"]}).to_string(),
            json!({"command": ["set_property", "deband", "no"]}).to_string(),
            json!({"command": ["set_property", "temporal-dither", "no"]}).to_string(),
            json!({"command": ["set_property", "interpolation", "no"]}).to_string(),
            json!({"command": ["set_property", "video-sync", "audio"]}).to_string(),
            json!({"command": ["set_property", "vd-lavc-fast", "yes"]}).to_string(),
        ]);
    } else {
        let chroma_444_active = shader != VideoShaderMode::Off
            && matches!(
                eff.glsl_stage,
                crate::config::GlslStageMode::Guided444 | crate::config::GlslStageMode::FullMastering
            );
        let (scale, cscale) = match eff.gpu_scaler {
            GpuScalerMode::Spline36 => ("spline36", if chroma_444_active { "bilinear" } else { "mitchell" }),
            GpuScalerMode::EwaLanczos => ("ewa_lanczos", if chroma_444_active { "bilinear" } else { "ewa_lanczos" }),
            GpuScalerMode::EwaLanczosSharp => ("ewa_lanczossharp", if chroma_444_active { "bilinear" } else { "ewa_lanczossharp" }),
        };
        cmds.push(json!({"command": ["set_property", "scale", scale]}).to_string());
        cmds.push(json!({"command": ["set_property", "cscale", cscale]}).to_string());
        match eff.deband {
            DebandTier::Off => {
                cmds.push(json!({"command": ["set_property", "deband", "no"]}).to_string());
                cmds.push(json!({"command": ["set_property", "temporal-dither", "no"]}).to_string());
            }
            DebandTier::OnePassCool => {
                cmds.push(json!({"command": ["set_property", "deband", "yes"]}).to_string());
                cmds.push(json!({"command": ["set_property", "deband-iterations", 1]}).to_string());
                cmds.push(json!({"command": ["set_property", "temporal-dither", "no"]}).to_string());
            }
            DebandTier::ThreePassStudio => {
                cmds.push(json!({"command": ["set_property", "deband", "yes"]}).to_string());
                cmds.push(json!({"command": ["set_property", "deband-iterations", 2]}).to_string());
                cmds.push(json!({"command": ["set_property", "temporal-dither", "yes"]}).to_string());
            }
        }
        let dev = crate::services::platform::detect_device_profile();
        let fast_sw = if eff.hwdec.wants_fast_sw_decode(dev) {
            "yes"
        } else {
            "no"
        };
        cmds.push(json!({"command": ["set_property", "vd-lavc-fast", fast_sw]}).to_string());
    }

    if let Some(shaders) = prepare_video_shaders_with_mastering(shader, perf, Some(eff)) {
        cmds.push(json!({"command": ["change-list", "glsl-shaders", "set", shaders]}).to_string());
    } else {
        cmds.push(json!({"command": ["change-list", "glsl-shaders", "clr", ""]}).to_string());
    }
    cmds.push(json!({"command": ["script-message", "phaenna-shaders-reset"]}).to_string());
    cmds
}

impl PlayerCommand {
    /// Serialize into newline-free `mpv` JSON-RPC command strings.
    pub fn to_mpv_json_commands(&self) -> Vec<String> {
        match self {
            Self::TogglePause => vec![json!({"command": ["cycle", "pause"]}).to_string()],
            Self::SetPaused(paused) => {
                vec![json!({"command": ["set_property", "pause", paused]}).to_string()]
            }
            Self::SeekRelative(sec) => {
                vec![json!({"command": ["seek", sec, "relative"]}).to_string()]
            }
            Self::SeekAbsolute(pos) => {
                vec![json!({"command": ["seek", pos.max(0.0), "absolute"]}).to_string()]
            }
            Self::ChapterStep(step) => {
                vec![json!({"command": ["add", "chapter", step]}).to_string()]
            }
            Self::SetVolume(vol) => {
                vec![json!({"command": ["set_property", "volume", (*vol).clamp(0, 150)]}).to_string()]
            }
            Self::ToggleMute => vec![json!({"command": ["cycle", "mute"]}).to_string()],
            Self::SetSpeed(spd) => {
                let s = (spd.clamp(0.25, 4.0) * 100.0).round() / 100.0;
                vec![json!({"command": ["set_property", "speed", s]}).to_string()]
            }
            Self::SetAudioTrack(aid) => {
                vec![json!({"command": ["set_property", "aid", aid]}).to_string()]
            }
            Self::SetSubTrack(sid) => vec![
                json!({"command": ["set_property", "sid", sid]}).to_string(),
                json!({"command": ["set_property", "sub-visibility", true]}).to_string(),
            ],
            Self::SetSubVisible(vis) => {
                vec![json!({"command": ["set_property", "sub-visibility", vis]}).to_string()]
            }
            Self::SetSubDelay(secs) => {
                vec![json!({"command": ["set_property", "sub-delay", secs]}).to_string()]
            }
            Self::SetAudioDelay(secs) => {
                vec![json!({"command": ["set_property", "audio-delay", secs]}).to_string()]
            }
            Self::SetAudioFilterChain(chain) => {
                vec![json!({"command": ["set_property", "af", chain]}).to_string()]
            }
            Self::ApplySubtitleStyle(cfg) => {
                let border = (cfg.border_size * 10.0).round() / 10.0;
                let shadow = (cfg.shadow_offset * 10.0).round() / 10.0;
                let (back_col, border_style) = if cfg.backdrop_opacity > 0.05 {
                    let alpha_u8 = (cfg.backdrop_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                    (format!("#{:02X}000000", alpha_u8), "background-box")
                } else {
                    ("#00000000".to_string(), "outline-and-shadow")
                };
                vec![
                    json!({"command": ["set_property", "sub-font", cfg.font_family]}).to_string(),
                    json!({"command": ["set_property", "sub-font-size", cfg.font_size]}).to_string(),
                    json!({"command": ["set_property", "sub-border-size", border]}).to_string(),
                    json!({"command": ["set_property", "sub-shadow-offset", shadow]}).to_string(),
                    json!({"command": ["set_property", "sub-margin-y", cfg.margin_y]}).to_string(),
                    json!({"command": ["set_property", "sub-color", cfg.primary_color]}).to_string(),
                    json!({"command": ["set_property", "sub-border-color", cfg.border_color]}).to_string(),
                    json!({"command": ["set_property", "sub-back-color", back_col]}).to_string(),
                    json!({"command": ["set_property", "sub-border-style", border_style]}).to_string(),
                ]
            }
            Self::SetShaderMode(mode, _profile, perf) => {
                let mut cmds = Vec::new();
                let ssim_active = ssim_downscaler_active_for(*mode, *perf, None);
                if let Some(shaders) = prepare_video_shaders_with_mastering(*mode, *perf, None) {
                    cmds.push(
                        json!({"command": ["change-list", "glsl-shaders", "set", shaders]})
                            .to_string(),
                    );
                    if !matches!(*perf, PerformanceMode::Swift | PerformanceMode::Efficient) {
                        let eff = ManualMasteringConfig::from_preset(*perf);
                        cmds.push(json!({"command": ["set_property", "deband", "yes"]}).to_string());
                        cmds.push(json!({"command": ["script-message", "phaenna-set-deband", "1"]}).to_string());
                        cmds.push(
                            json!({"command": ["set_property", "tone-mapping", eff.tone_map.mpv_value()]}).to_string(),
                        );
                    } else {
                        cmds.push(json!({"command": ["script-message", "phaenna-set-deband", "0"]}).to_string());
                    }
                } else {
                    cmds.push(
                        json!({"command": ["change-list", "glsl-shaders", "clr", ""]})
                            .to_string(),
                    );
                    cmds.push(json!({"command": ["set_property", "deband", "no"]}).to_string());
                    cmds.push(json!({"command": ["script-message", "phaenna-set-deband", "0"]}).to_string());
                }
                cmds.push(
                    json!({"command": ["set_property", "dscale", if ssim_active { "mitchell" } else { "hermite" }]})
                        .to_string(),
                );
                cmds.push(
                    json!({"command": ["set_property", "linear-downscaling", if ssim_active { "no" } else if *perf == PerformanceMode::Quality { "yes" } else { "no" }]})
                        .to_string(),
                );
                cmds.push(json!({"command": ["script-message", "phaenna-shaders-reset"]}).to_string());
                cmds
            }
            Self::SetPerformanceMode(perf, shader, _profile) => {
                mastering_ipc_commands(*perf, *shader, ManualMasteringConfig::from_preset(*perf), false)
            }
            Self::ApplyManualMastering(manual, shader, _profile) => {
                mastering_ipc_commands(PerformanceMode::Manual, *shader, *manual, true)
            }
            Self::SetDecodeRecipe(mode) => {
                let dev = crate::services::platform::detect_device_profile();
                let caps = crate::services::platform::detect_player_capabilities();
                let hw_val = mode.resolve_mpv_hwdec(dev, caps);
                let fast_sw = if mode.wants_fast_sw_decode(dev) {
                    "yes"
                } else {
                    "no"
                };
                vec![
                    json!({"command": ["set_property", "hwdec", hw_val]}).to_string(),
                    json!({"command": ["set_property", "vd-lavc-fast", fast_sw]}).to_string(),
                ]
            }
            Self::SetMotionMode(motion) => match motion {
                MotionMode::Off => vec![
                    json!({"command": ["set_property", "override-display-fps", 0]}).to_string(),
                    json!({"command": ["set_property", "interpolation", "no"]}).to_string(),
                    json!({"command": ["set_property", "video-sync", "audio"]}).to_string(),
                    json!({"command": ["script-message", "phaenna-set-motion", "off"]}).to_string(),
                ],
                MotionMode::Cadence => vec![
                    json!({"command": ["set_property", "override-display-fps", 0]}).to_string(),
                    json!({"command": ["set_property", "video-sync", "display-resample"]})
                        .to_string(),
                    json!({"command": ["set_property", "video-sync-max-video-change", 5]})
                        .to_string(),
                    json!({"command": ["set_property", "tscale", "oversample"]}).to_string(),
                    json!({"command": ["script-message", "phaenna-set-motion", "cadence"]})
                        .to_string(),
                ],
                MotionMode::Smooth120Hz => vec![
                    json!({"command": ["set_property", "override-display-fps", 0]}).to_string(),
                    json!({"command": ["set_property", "video-sync", "display-resample"]})
                        .to_string(),
                    json!({"command": ["set_property", "video-sync-max-video-change", 5]})
                        .to_string(),
                    json!({"command": ["set_property", "interpolation-threshold", 0.01]})
                        .to_string(),
                    json!({"command": ["set_property", "tscale", "oversample"]}).to_string(),
                    json!({"command": ["script-message", "phaenna-set-motion", "smooth120"]})
                        .to_string(),
                ],
            },
            Self::SetPictureProp { prop, value } => {
                if *prop == "saturation" {
                    vec![json!({"command": ["set_property", prop, (*value).clamp(-100, 100)]}).to_string()]
                } else {
                    vec![json!({"command": ["set_property", prop, (*value).clamp(-50, 50)]}).to_string()]
                }
            }
            Self::SetSharpness(val) => {
                let s = ((*val).clamp(-50, 50) as f64 / 50.0 * 100.0).round() / 100.0;
                vec![json!({"command": ["set_property", "sharpen", s]}).to_string()]
            }
            Self::SetFusedSharpness(val) => {
                let eq_s = (((*val).clamp(-50, 50) as f64 / 50.0) * 0.55).clamp(-0.50, 0.55);
                vec![json!({
                    "command": ["script-message", "phaenna-set-eq-sharp", format!("{eq_s:.2}"), val.to_string()]
                })
                .to_string()]
            }
            Self::ApplyPictureGrade(grade) => {
                let g = grade.clamped();
                let sharpen = ((g.sharpness as f64 / 50.0) * 100.0).round() / 100.0;
                vec![
                    json!({"command": ["set_property", "brightness", g.brightness]}).to_string(),
                    json!({"command": ["set_property", "contrast", g.contrast]}).to_string(),
                    json!({"command": ["set_property", "saturation", g.saturation]}).to_string(),
                    json!({"command": ["set_property", "gamma", g.gamma]}).to_string(),
                    json!({"command": ["set_property", "hue", g.hue]}).to_string(),
                    json!({"command": ["set_property", "sharpen", sharpen]}).to_string(),
                ]
            }
            Self::ResetPicture => vec![
                json!({"command": ["set_property", "brightness", 0]}).to_string(),
                json!({"command": ["set_property", "contrast", 0]}).to_string(),
                json!({"command": ["set_property", "saturation", 0]}).to_string(),
                json!({"command": ["set_property", "gamma", 0]}).to_string(),
                json!({"command": ["set_property", "hue", 0]}).to_string(),
                json!({"command": ["set_property", "sharpen", 0.0]}).to_string(),
            ],
            Self::FrameStep => vec![json!({"command": ["frame-step"]}).to_string()],
            Self::FrameBackStep => vec![json!({"command": ["frame-back-step"]}).to_string()],
            Self::SetPitchCorrection(on) => {
                vec![json!({"command": ["set_property", "audio-pitch-correction", on]}).to_string()]
            }
            Self::SetFullscreen(on) => {
                if *on {
                    vec![
                        json!({"command": ["set_property", "ontop", false]}).to_string(),
                        json!({"command": ["set_property", "border", true]}).to_string(),
                        json!({"command": ["set_property", "window-scale", 1.0]}).to_string(),
                        json!({"command": ["script-message", "phaenna-pip-sync", "0", "0"]}).to_string(),
                        json!({"command": ["set_property", "fullscreen", true]}).to_string(),
                    ]
                } else {
                    vec![json!({"command": ["set_property", "fullscreen", false]}).to_string()]
                }
            }
            Self::SetPipMode(on) => {
                if *on {
                    let pr = crate::services::pip::pip_preset(0);
                    vec![
                        json!({"command": ["set_property", "fullscreen", false]}).to_string(),
                        json!({"command": ["set_property", "ontop", true]}).to_string(),
                        json!({"command": ["set_property", "border", false]}).to_string(),
                        json!({"command": ["set_property", "keepaspect-window", true]}).to_string(),
                        json!({"command": ["set_property", "window-scale", pr.scale]}).to_string(),
                        json!({"command": ["set_property", "geometry", pr.mpv_geometry]}).to_string(),
                        json!({"command": ["script-message", "phaenna-pip-sync", "1", "0"]}).to_string(),
                        json!({"command": ["show-text", "◈ Picture-in-Picture: ON ([p] toggle, [P] corner)", 2400]}).to_string(),
                    ]
                } else {
                    vec![
                        json!({"command": ["set_property", "ontop", false]}).to_string(),
                        json!({"command": ["set_property", "border", true]}).to_string(),
                        json!({"command": ["set_property", "window-scale", 1.0]}).to_string(),
                        json!({"command": ["set_property", "geometry", "50%:50%"]}).to_string(),
                        json!({"command": ["script-message", "phaenna-pip-sync", "0", "0"]}).to_string(),
                        json!({"command": ["show-text", "◈ Picture-in-Picture: OFF (Standard Window)", 2000]}).to_string(),
                    ]
                }
            }
            Self::ApplyPipCorner(corner_idx) => {
                let idx = *corner_idx % crate::services::pip::PIP_PRESETS.len();
                let pr = crate::services::pip::pip_preset(idx);
                vec![
                    json!({"command": ["set_property", "fullscreen", false]}).to_string(),
                    json!({"command": ["set_property", "ontop", true]}).to_string(),
                    json!({"command": ["set_property", "border", false]}).to_string(),
                    json!({"command": ["set_property", "keepaspect-window", true]}).to_string(),
                    json!({"command": ["set_property", "window-scale", pr.scale]}).to_string(),
                    json!({"command": ["set_property", "geometry", pr.mpv_geometry]}).to_string(),
                    json!({"command": ["script-message", "phaenna-pip-sync", "1", idx.to_string()]}).to_string(),
                    json!({"command": ["show-text", format!("◈ PiP Floating: {} ([P] corner, [p] exit)", pr.label), 2200]}).to_string(),
                ]
            }
            Self::ToggleInfoHud => {
                vec![json!({"command": ["script-binding", "phaenna-toggle-hud"]}).to_string()]
            }
            Self::SetThermalHint {
                on_battery,
                battery_pct,
                thermal_tier,
                temp_c,
                mpv_cpu_pct,
                mpv_rss_mb,
                heatpipe_watts,
            } => {
                let batt_s = if *on_battery { "1" } else { "0" };
                let pct_s = battery_pct.map(|p| p.to_string()).unwrap_or_default();
                let tier_s = thermal_tier.to_string();
                let temp_s = temp_c.map(|c| format!("{c:.1}")).unwrap_or_default();
                let cpu_s = mpv_cpu_pct.map(|c| format!("{c:.1}")).unwrap_or_default();
                let rss_s = mpv_rss_mb.map(|m| m.to_string()).unwrap_or_default();
                let watts_s = heatpipe_watts.map(|w| format!("{w:.1}")).unwrap_or_default();
                vec![json!({
                    "command": ["script-message", "phaenna-host-thermal", batt_s, pct_s, tier_s, temp_s, cpu_s, rss_s, watts_s]
                })
                .to_string()]
            }
            Self::SyncHudPresets {
                pic_preset,
                audio_preset,
                shader_preset,
                perf_badge,
                mode_lbl,
                profile_lbl,
                scaler_lbl,
                deband_lbl,
                pic_bypass,
                ui_mode,
                sub_lbl,
                decode_lbl,
            } => {
                vec![json!({
                    "command": [
                        "script-message",
                        "phaenna-set-presets",
                        pic_preset,
                        audio_preset,
                        shader_preset,
                        perf_badge,
                        scaler_lbl,
                        deband_lbl,
                        if *pic_bypass { "1" } else { "0" },
                        mode_lbl,
                        profile_lbl,
                        ui_mode,
                        sub_lbl,
                        decode_lbl
                    ]
                })
                .to_string()]
            }
            Self::SetAbLoopPoint { is_b, pos_secs } => {
                let prop = if *is_b { "ab-loop-b" } else { "ab-loop-a" };
                match pos_secs {
                    Some(pos) => vec![json!({"command": ["set_property", prop, pos.max(0.0)]}).to_string()],
                    None => vec![json!({"command": ["set_property", prop, "no"]}).to_string()],
                }
            }
            Self::ClearAbLoop => vec![
                json!({"command": ["set_property", "ab-loop-a", "no"]}).to_string(),
                json!({"command": ["set_property", "ab-loop-b", "no"]}).to_string(),
            ],
            Self::TakeScreenshot => vec![json!({"command": ["screenshot", "video"]}).to_string()],
            Self::SetVideoZoom(zoom) => {
                let z = (zoom.clamp(-1.0, 1.5) * 100.0).round() / 100.0;
                vec![json!({"command": ["set_property", "video-zoom", z]}).to_string()]
            }
            Self::SetPanscan(val) => {
                let p = (val.clamp(0.0, 1.0) * 100.0).round() / 100.0;
                vec![json!({"command": ["set_property", "panscan", p]}).to_string()]
            }
            Self::SetAspectOverride(aspect) => {
                vec![json!({"command": ["set_property", "video-aspect-override", aspect]}).to_string()]
            }
            Self::SetVideoRotate(deg) => {
                let d = match deg % 360 {
                    90 => 90,
                    180 => 180,
                    270 => 270,
                    _ => 0,
                };
                vec![json!({"command": ["set_property", "video-rotate", d]}).to_string()]
            }
            Self::SetMirrorX(mirror) => {
                let scale = if *mirror { -1.0 } else { 1.0 };
                vec![json!({"command": ["set_property", "video-scale-x", scale]}).to_string()]
            }
            Self::ResetGeometry => vec![
                json!({"command": ["set_property", "video-zoom", 0.0]}).to_string(),
                json!({"command": ["set_property", "panscan", 0.0]}).to_string(),
                json!({"command": ["set_property", "video-aspect-override", "-1"]}).to_string(),
                json!({"command": ["set_property", "video-rotate", 0]}).to_string(),
                json!({"command": ["set_property", "video-scale-x", 1.0]}).to_string(),
            ],
            Self::SetOnTop(on) => {
                vec![json!({"command": ["set_property", "ontop", on]}).to_string()]
            }
            Self::SetLoop(on) => {
                let v = if *on { "inf" } else { "no" };
                vec![json!({"command": ["set_property", "loop-file", v]}).to_string()]
            }
            Self::JumpToLiveEdge => vec![
                json!({"command": ["script-binding", "phaenna-snap-live-edge"]}).to_string(),
                json!({"command": ["set_property", "speed", 1.0]}).to_string(),
            ],
            Self::SetNetworkMode(mode) => vec![
                json!({"command": ["set_property", "cache-pause-wait", mode.vod_cache_pause_wait_secs()]}).to_string(),
                json!({"command": ["set_property", "demuxer-readahead-secs", mode.vod_readahead_secs()]}).to_string(),
                json!({"command": ["set_property", "network-timeout", mode.network_timeout_secs()]}).to_string(),
                json!({"command": ["show-text", format!("Phaenna Network: {}", mode.label()), 2500]}).to_string(),
            ],
            Self::HotSwitchStream {
                primary_url,
                audio_url,
                user_agent,
                resume_pos,
                osd_message,
            } => {
                let mut cmds = Vec::new();
                if *resume_pos > 1.0 {
                    cmds.push(
                        json!({"command": ["set_property", "start", format!("{:.2}", resume_pos)]})
                            .to_string(),
                    );
                }
                if let Some(ref ua) = user_agent {
                    if !ua.trim().is_empty() {
                        cmds.push(json!({"command": ["set_property", "user-agent", ua]}).to_string());
                    }
                }
                if let Some(ref aurl) = audio_url {
                    cmds.push(json!({"command": ["set_property", "audio-files", [aurl]]}).to_string());
                } else {
                    cmds.push(json!({"command": ["set_property", "audio-files", []]}).to_string());
                }
                cmds.push(json!({"command": ["loadfile", primary_url, "replace"]}).to_string());
                cmds.push(json!({"command": ["show-text", osd_message, 3500]}).to_string());
                cmds
            }
            Self::AddSubtitleTrack {
                url,
                title,
                lang,
                select,
            } => {
                let flags = if *select { "select" } else { "auto" };
                vec![json!({"command": ["sub-add", url, flags, title, lang]}).to_string()]
            }
            Self::ReloadSubtitles => {
                vec![json!({"command": ["rescan-external-files"]}).to_string()]
            }
            Self::SetYtdlFormat(fmt) => {
                vec![json!({"command": ["set_property", "ytdl-format", fmt]}).to_string()]
            }
            Self::SetReplayGain(enabled) => {
                let mode = if *enabled { "track" } else { "no" };
                vec![json!({"command": ["set_property", "replaygain", mode]}).to_string()]
            }
            Self::SwitchAudioTrack {
                url,
                title,
                ytdl_format,
                ..
            } => {
                let mut cmds = Vec::with_capacity(5);
                if let Some(fmt) = ytdl_format {
                    if !fmt.trim().is_empty() {
                        cmds.push(
                            json!({"command": ["set_property", "ytdl-format", fmt]}).to_string(),
                        );
                    }
                }
                cmds.push(json!({"command": ["set_property", "start", "none"]}).to_string());
                cmds.push(
                    json!({"command": ["set_property", "force-media-title", title]}).to_string(),
                );
                cmds.push(json!({"command": ["loadfile", url, "replace"]}).to_string());
                cmds.push(json!({"command": ["set_property", "pause", false]}).to_string());
                cmds
            }
            Self::PushOverlayComments { payload_json } => {
                vec![json!({"command": ["script-message", "phaenna-overlay-comments-data", payload_json]}).to_string()]
            }
            Self::PushOverlayLiveChatState { payload_json } => {
                vec![json!({"command": ["script-message", "phaenna-overlay-live-chat-state", payload_json]}).to_string()]
            }
            Self::PushOverlayLiveChatBatch { payload_json } => {
                vec![json!({"command": ["script-message", "phaenna-overlay-live-chat-batch", payload_json]}).to_string()]
            }
            Self::PushOverlayCommentResult {
                ok,
                status,
                parent_id,
                new_comment_json,
            } => {
                let res_json = json!({
                    "ok": ok,
                    "status": status,
                    "parent_id": parent_id,
                    "new_comment_json": new_comment_json,
                })
                .to_string();
                vec![json!({"command": ["script-message", "phaenna-overlay-comment-result", res_json]}).to_string()]
            }
            Self::PushOverlayCommentTranslation {
                comment_id,
                translated_text,
            } => {
                let tr_json = json!({
                    "comment_id": comment_id,
                    "translated_text": translated_text,
                })
                .to_string();
                vec![json!({"command": ["script-message", "phaenna-overlay-comment-translation", tr_json]}).to_string()]
            }
            Self::PushOverlayCommentReplies {
                root_id,
                replies_json,
                continuation,
            } => {
                let rep_json = json!({
                    "root_id": root_id,
                    "replies_json": replies_json,
                    "continuation": continuation,
                })
                .to_string();
                vec![json!({"command": ["script-message", "phaenna-overlay-comment-replies", rep_json]}).to_string()]
            }
            Self::PushOverlayCommentMedia { media_json } => {
                vec![json!({"command": ["script-message", "phaenna-overlay-comment-media", media_json]}).to_string()]
            }
            Self::SetHighlightTimestamp(ts) => {
                let val = ts.map(|t| format!("{t:.2}")).unwrap_or_default();
                vec![json!({ "command": ["script-message", "phaenna-set-highlight", val] }).to_string()]
            }
            Self::SetQualityMenuOptions(payload) => {
                vec![json!({ "command": ["script-message", "phaenna-set-quality-menu", payload] }).to_string()]
            }
            Self::SetStoryboardOverlay(payload) => {
                vec![json!({ "command": ["script-message", "phaenna-set-storyboard", payload] }).to_string()]
            }
            Self::UpdateSkipSegments(_) | Self::UndoLastSkip | Self::SetSponsorOsdToast(_) => {
                Vec::new()
            }
            Self::Stop => vec![json!({"command": ["quit"]}).to_string()],
        }
    }
}

/// Parse `mpv` JSON `track-list` array into `(audio_tracks, sub_tracks)`.
pub fn parse_track_list(val: &Value) -> (Vec<LiveMediaTrack>, Vec<LiveMediaTrack>) {
    let Some(arr) = val.as_array() else {
        return (Vec::new(), Vec::new());
    };
    struct RawAudio {
        id: i64,
        lang: Option<String>,
        title: Option<String>,
        selected: bool,
        explicit_dub: bool,
        explicit_orig: bool,
    }
    let mut raw_audio = Vec::new();
    let mut sub = Vec::new();
    for item in arr {
        let Some(kind_s) = item.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(id) = item.get("id").and_then(Value::as_i64) else {
            continue;
        };
        let lang = item.get("lang").and_then(Value::as_str).map(ToOwned::to_owned);
        let title = item.get("title").and_then(Value::as_str).map(ToOwned::to_owned);
        let selected = item.get("selected").and_then(Value::as_bool).unwrap_or(false);
        let title_low = title.as_deref().unwrap_or("").to_lowercase();

        match kind_s {
            "audio" => {
                let explicit_dub = title_low.contains("dub") || title_low.contains("auto-dub");
                let explicit_orig = !explicit_dub
                    && (title_low.contains("original")
                        || item.get("default").and_then(Value::as_bool).unwrap_or(false));
                raw_audio.push(RawAudio {
                    id,
                    lang,
                    title,
                    selected,
                    explicit_dub,
                    explicit_orig,
                });
            }
            "sub" => {
                sub.push(LiveMediaTrack {
                    id,
                    kind: TrackKind::Sub,
                    lang,
                    title,
                    is_dubbed: false,
                    is_original: false,
                    selected,
                });
            }
            _ => {}
        }
    }

    let any_explicit_orig = raw_audio.iter().any(|t| t.explicit_orig);
    let audio = raw_audio
        .into_iter()
        .enumerate()
        .map(|(idx, t)| {
            let is_original = t.explicit_orig || (!any_explicit_orig && !t.explicit_dub && idx == 0);
            let is_dubbed = t.explicit_dub || (any_explicit_orig && !is_original);
            LiveMediaTrack {
                id: t.id,
                kind: TrackKind::Audio,
                lang: t.lang,
                title: t.title,
                is_dubbed,
                is_original,
                selected: t.selected,
            }
        })
        .collect();
    (audio, sub)
}

/// Parse mpv JSON-RPC `property-change` event line -> `(property_name, float_value)`.
pub fn parse_property_change(line: &str) -> Option<(String, f64)> {
    let parsed: Value = serde_json::from_str(line).ok()?;
    if parsed.get("event")?.as_str()? == "property-change" {
        let name = parsed.get("name")?.as_str()?.to_string();
        let data = parsed.get("data")?.as_f64()?;
        return Some((name, data));
    }
    None
}

/// Parse mpv JSON-RPC `client-message` event line -> `(message_name, args)`.
pub fn parse_client_message(line: &str) -> Option<(String, Vec<String>)> {
    let parsed: Value = serde_json::from_str(line).ok()?;
    if parsed.get("event")?.as_str()? != "client-message" {
        return None;
    }
    let arr = parsed.get("args")?.as_array()?;
    let cmd = arr.first()?.as_str()?.to_string();
    let args = arr
        .iter()
        .skip(1)
        .filter_map(|v| {
            v.as_str()
                .map(ToOwned::to_owned)
                .or_else(|| v.as_f64().map(|n| n.to_string()))
                .or_else(|| v.as_bool().map(|b| b.to_string()))
        })
        .collect();
    Some((cmd, args))
}

/// Parse any observed mpv property-change line into a typed `LiveIpcEvent`.
pub fn parse_live_ipc_event(line: &str) -> Option<LiveIpcEvent> {
    let parsed: Value = serde_json::from_str(line).ok()?;
    if parsed.get("event")?.as_str()? != "property-change" {
        return None;
    }
    let name = parsed.get("name")?.as_str()?;
    let data = parsed.get("data")?;
    match name {
        "pause" => Some(LiveIpcEvent::Paused(data.as_bool()?)),
        "volume" => Some(LiveIpcEvent::Volume(data.as_f64()?.round() as i64)),
        "mute" => Some(LiveIpcEvent::Muted(data.as_bool()?)),
        "speed" => Some(LiveIpcEvent::Speed(data.as_f64()?)),
        "aid" => Some(LiveIpcEvent::AudioId(data.as_i64())),
        "sid" => Some(LiveIpcEvent::SubId(data.as_i64())),
        "sub-visibility" => Some(LiveIpcEvent::SubVisible(data.as_bool()?)),
        "sub-delay" => Some(LiveIpcEvent::SubDelay(data.as_f64()?)),
        "audio-delay" => Some(LiveIpcEvent::AudioDelay(data.as_f64()?)),
        "ontop" => Some(LiveIpcEvent::OnTop(data.as_bool()?)),
        "loop-file" => {
            let on = data.as_bool().unwrap_or_else(|| {
                data.as_str()
                    .map(|s| s == "inf" || s == "yes")
                    .unwrap_or(false)
            });
            Some(LiveIpcEvent::LoopVideo(on))
        }
        "brightness" => Some(LiveIpcEvent::Brightness(data.as_f64()?.round() as i64)),
        "contrast" => Some(LiveIpcEvent::Contrast(data.as_f64()?.round() as i64)),
        "saturation" => Some(LiveIpcEvent::Saturation(data.as_f64()?.round() as i64)),
        "gamma" => Some(LiveIpcEvent::Gamma(data.as_f64()?.round() as i64)),
        "hue" => Some(LiveIpcEvent::Hue(data.as_f64()?.round() as i64)),
        "sharpen" => Some(LiveIpcEvent::Sharpness(
            (data.as_f64()?.clamp(-1.0, 1.0) * 50.0).round() as i64,
        )),
        "video-zoom" => Some(LiveIpcEvent::VideoZoom(data.as_f64()?)),
        "panscan" => Some(LiveIpcEvent::Panscan(data.as_f64()?)),
        "video-aspect-override" => {
            if let Some(s) = data.as_str() {
                Some(LiveIpcEvent::AspectOverride(s.to_string()))
            } else {
                data.as_f64().map(|n| {
                    LiveIpcEvent::AspectOverride(if n < 0.0 {
                        "-1".to_string()
                    } else {
                        format!("{n:.2}")
                    })
                })
            }
        }
        "video-rotate" => Some(LiveIpcEvent::VideoRotate((data.as_i64()? % 360) as u16)),
        "video-scale-x" => Some(LiveIpcEvent::MirrorX(data.as_f64()? < 0.0)),
        "fullscreen" => Some(LiveIpcEvent::Fullscreen(data.as_bool()?)),
        "audio-pitch-correction" => Some(LiveIpcEvent::PitchCorrection(data.as_bool()?)),
        "ab-loop-a" => Some(LiveIpcEvent::AbLoopA(data.as_f64())),
        "ab-loop-b" => Some(LiveIpcEvent::AbLoopB(data.as_f64())),
        "frame-drop-count" => Some(LiveIpcEvent::DroppedFrames(data.as_i64()?)),
        "paused-for-cache" => Some(LiveIpcEvent::PausedForCache(data.as_bool()?)),
        "cache-speed" => Some(LiveIpcEvent::CacheSpeed(data.as_f64()?.max(0.0).round() as u64)),
        "cache-buffering-state" => Some(LiveIpcEvent::BufferingPct(data.as_f64()?.round() as i64)),
        "estimated-vf-fps" => Some(LiveIpcEvent::VfFps(data.as_f64()?.max(0.0))),
        "video-bitrate" => Some(LiveIpcEvent::VideoBitrateBps(data.as_f64()?.max(0.0))),
        "audio-bitrate" => Some(LiveIpcEvent::AudioBitrateBps(data.as_f64()?.max(0.0))),
        "avsync" => Some(LiveIpcEvent::AvSyncSecs(data.as_f64()?)),
        "hwdec-current" => {
            let s = data.as_str()?.trim();
            (!s.is_empty()).then(|| LiveIpcEvent::HwdecCurrent(s.to_string()))
        }
        "video-codec" => {
            let s = data.as_str()?.trim();
            (!s.is_empty()).then(|| LiveIpcEvent::VideoCodec(s.to_string()))
        }
        "video-params/w" => Some(LiveIpcEvent::VideoWidth(data.as_u64()? as u32)),
        "video-params/h" => Some(LiveIpcEvent::VideoHeight(data.as_u64()? as u32)),
        "video-params/colormatrix" => {
            let s = data.as_str()?.trim();
            (!s.is_empty()).then(|| LiveIpcEvent::ColorMatrix(s.to_string()))
        }
        "video-params/sig-peak" => Some(LiveIpcEvent::HdrSigPeak(data.as_f64()?.max(0.0))),
        "vo-delayed-frame-count" => Some(LiveIpcEvent::DelayedFrames(data.as_i64()?)),
        "audio-params/samplerate" => Some(LiveIpcEvent::AudioSampleRate(data.as_u64()? as u32)),
        "audio-params/hr-channels" => {
            let s = data.as_str()?.trim();
            (!s.is_empty()).then(|| LiveIpcEvent::AudioChannels(s.to_string()))
        }
        "demuxer-cache-state" => {
            let bytes = data
                .get("fw-bytes")
                .or_else(|| data.get("total-bytes"))
                .and_then(Value::as_u64)?;
            Some(LiveIpcEvent::CacheBytes(bytes))
        }
        "track-list" => {
            let (mut audio, sub) = parse_track_list(data);
            // Put selected and Original tracks at the top ahead of secondary languages
            audio.sort_by_key(|t| (!t.selected, !t.is_original, t.is_dubbed, t.id));
            Some(LiveIpcEvent::Tracks { audio, sub })
        }
        _ => None,
    }
}

/// Parse optional buffer-duration & seekable-ranges end seconds from `demuxer-cache-state`.
pub fn parse_live_cache_telemetry(line: &str) -> Option<(f64, f64)> {
    let parsed: Value = serde_json::from_str(line).ok()?;
    if parsed.get("event")?.as_str()? != "property-change" {
        return None;
    }
    if parsed.get("name")?.as_str()? != "demuxer-cache-state" {
        return None;
    }
    let data = parsed.get("data")?;
    let ahead = data
        .get("cache-duration")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let end = data
        .get("seekable-ranges")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().filter_map(|r| r.get("end").and_then(Value::as_f64)).reduce(f64::max))
        .or_else(|| data.get("cache-end").and_then(Value::as_f64))
        .unwrap_or(0.0)
        .max(0.0);
    (ahead > 0.0 || end > 0.0).then_some((ahead, end))
}

/// EOF-safe SponsorBlock matcher: never seeks past `duration - 2.0s` so video endings aren't cut short.
pub fn check_skip_interval_with_duration<'a>(
    pos: f64,
    duration: f64,
    segments: &'a [SponsorSegment],
    skipped_uuids: &HashSet<String>,
) -> Option<&'a SponsorSegment> {
    if duration <= 0.0 {
        return None;
    }
    for seg in segments {
        if skipped_uuids.contains(&seg.uuid) {
            continue;
        }
        if seg.end_time >= (duration - 2.0).max(0.0) {
            continue;
        }
        if pos >= seg.start_time - 0.35 && pos < seg.end_time - 0.8 {
            return Some(seg);
        }
    }
    None
}

/// Return true once watched fraction reaches 85% (for videos >= 60s).
pub fn is_completion_threshold_reached(pos: f64, duration: f64) -> bool {
    if duration < 60.0 {
        return false;
    }
    (pos / duration) >= 0.85
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn is_file_loaded_event(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| {
            v.get("event")
                .and_then(Value::as_str)
                .map(|e| e == "file-loaded")
        })
        .unwrap_or(false)
}

fn parse_seekable_property(line: &str) -> Option<bool> {
    if !line.contains("\"seekable\"") {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
    if parsed.get("event").and_then(|v| v.as_str()) != Some("property-change") {
        return None;
    }
    if parsed.get("name").and_then(|v| v.as_str()) != Some("seekable") {
        return None;
    }
    parsed.get("data").and_then(|v| v.as_bool())
}

fn parse_end_file_reason(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("event").and_then(Value::as_str)? != "end-file" {
        return None;
    }
    Some(
        v.get("reason")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
    )
}

fn allowed_in_profile(profile: RenderProfile, cmd: &PlayerCommand) -> bool {
    if profile == RenderProfile::Normal {
        return true;
    }
    !matches!(
        cmd,
        PlayerCommand::SetShaderMode(..)
            | PlayerCommand::SetPerformanceMode(..)
            | PlayerCommand::ApplyManualMastering(..)
            | PlayerCommand::SetFusedSharpness(..)
    ) && !(matches!(profile, RenderProfile::Independent(_))
        && matches!(
            cmd,
            PlayerCommand::SetDecodeRecipe(..) | PlayerCommand::SetMotionMode(..)
        ))
}

pub fn spawn_mpv_ipc_monitor(config: IpcMonitorConfig, mut retry: oneshot::Receiver<bool>) {
    tokio::spawn(async move {
        let mut stream = None;
        for _ in 0..45 {
            tokio::select! {
                result = &mut retry => {
                    if !result.unwrap_or(false) {
                        let _ = config.tx.send(AppMessage::PlaybackDone(config.session_id)).await;
                    }
                    return;
                }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            if let Some(s) = connect_ipc(&config.sock_path).await {
                stream = Some(s);
                break;
            }
        }

        let Some(s) = stream else {
            if let Some(deadline) = config.startup_deadline {
                if matches!(tokio::time::timeout_at(deadline, retry).await, Ok(Ok(true))) {
                    return;
                }
            }
            let _ = config.tx.send(AppMessage::PlaybackDone(config.session_id)).await;
            return;
        };

        let (reader, mut writer) = tokio::io::split(s);
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<PlayerCommand>();
        let _ = config
            .tx
            .send(AppMessage::PlaybackCommandReady {
                session_id: config.session_id,
                cmd_tx,
            })
            .await;

        let mut observe_props = vec![
            (1, "time-pos"),
            (2, "duration"),
            (3, "pause"),
            (4, "volume"),
            (5, "mute"),
            (6, "speed"),
            (7, "aid"),
            (8, "sid"),
            (9, "sub-visibility"),
            (10, "sub-delay"),
            (11, "audio-delay"),
            (12, "ontop"),
            (13, "loop-file"),
            (14, "brightness"),
            (15, "contrast"),
            (16, "saturation"),
            (17, "gamma"),
            (18, "track-list"),
            (19, "demuxer-cache-state"),
            (20, "frame-drop-count"),
            (21, "paused-for-cache"),
            (22, "cache-speed"),
            (23, "cache-buffering-state"),
            (24, "estimated-vf-fps"),
            (25, "video-bitrate"),
            (26, "audio-bitrate"),
            (27, "avsync"),
            (28, "hwdec-current"),
            (29, "video-codec"),
            (30, "video-params/w"),
            (31, "video-params/h"),
            (32, "video-params/colormatrix"),
            (33, "video-params/sig-peak"),
            (34, "vo-delayed-frame-count"),
            (35, "audio-params/samplerate"),
            (36, "audio-params/hr-channels"),
            (37, "hue"),
            (38, "sharpen"),
            (39, "video-zoom"),
            (40, "panscan"),
            (41, "video-aspect-override"),
            (42, "video-rotate"),
            (43, "video-scale-x"),
            (44, "fullscreen"),
            (45, "audio-pitch-correction"),
            (46, "ab-loop-a"),
            (47, "ab-loop-b"),
            (48, "seekable"),
        ];
        if config.startup_deadline.is_some() {
            observe_props.extend([(49, "video-out-params"), (50, "seeking")]);
        }
        for (id, prop) in observe_props {
            let msg = format!("{{\"command\":[\"observe_property\",{id},\"{prop}\"]}}\n");
            let _ = writer.write_all(msg.as_bytes()).await;
        }

        struct SessionTracker {
            started_at: i64,
            watched_wall_secs: f64,
            watched_media_secs: f64,
            current_speed: f64,
            is_paused: bool,
            sb_skipped_session: f64,
            sb_cats: HashMap<String, f64>,
        }

        impl SessionTracker {
            async fn flush(
                &self,
                config: &IpcMonitorConfig,
                last_pos: f64,
                last_dur: f64,
                completed: bool,
            ) {
                if self.watched_wall_secs < 4.0 && !completed {
                    return;
                }
                let cats_json = if self.sb_cats.is_empty() {
                    "{}".to_string()
                } else {
                    serde_json::to_string(&self.sb_cats).unwrap_or_else(|_| "{}".into())
                };
                let _ = db::user::upsert_watch_session(
                    &config.pool,
                    &db::user::WatchSessionWrite {
                        video_id: &config.video_id,
                        channel_id: config.channel_id.as_deref(),
                        channel_name: &config.channel_name,
                        source: "local_ipc",
                        started_at: self.started_at,
                        ended_at: now_unix().max(self.started_at),
                        watched_secs: self.watched_wall_secs,
                        media_secs: self.watched_media_secs,
                        start_pos_secs: config.initial_pos_secs,
                        end_pos_secs: last_pos,
                        video_duration_secs: last_dur,
                        playback_speed: self.current_speed,
                        sb_skipped_secs: self.sb_skipped_session,
                        sb_categories_json: &cats_json,
                        player: "mpv",
                        completed,
                    },
                )
                .await;
            }
        }

        let mut lines = BufReader::new(reader).lines();
        let mut progress = VideoProgress::default();
        let mut recovery_key = config.recovery_key.clone();
        let mut last_pos = config.initial_pos_secs;
        let mut prev_pos = config.initial_pos_secs;
        let mut last_dur = config.duration_hint_secs;
        let mut tracker = SessionTracker {
            started_at: now_unix(),
            watched_wall_secs: 0.0,
            watched_media_secs: 0.0,
            current_speed: 1.0,
            is_paused: false,
            sb_skipped_session: 0.0,
            sb_cats: HashMap::new(),
        };
        let mut last_save = std::time::Instant::now();
        let mut last_session_save = std::time::Instant::now();
        let mut last_ui_tick = std::time::Instant::now();
        let mut skipped_uuids: HashSet<String> = HashSet::new();
        let mut last_skipped: Option<(String, f64, String)> = None;
        let mut sponsor_osd_toast = config.sponsor_osd_toast;
        let mut marked_watched = false;
        let mut skip_segments = config.skip_segments.clone();
        let mut pending_reset_start = false;
        let mut pending_unpause = false;
        let mut file_loaded = false;
        let mut is_seekable = false;
        let mut sb_rx: Option<oneshot::Receiver<(Vec<SponsorSegment>, Option<f64>)>> = None;

        // Persistent YouTube playback + watchtime tracking session (one cpn/plid for entire watch)
        let mut yt_watch_rx: Option<oneshot::Receiver<Option<YouTubeWatchSession>>> = None;
        let mut yt_watch: Option<YouTubeWatchSession> = None;
        let mut yt_heartbeat_count: usize = 0;
        let mut last_yt_flush = std::time::Instant::now();
        if let Some((yt_client, yt_sess)) = config.youtube_tracking.clone() {
            let (y_tx, y_rx) = oneshot::channel();
            let y_vid = config.video_id.clone();
            let y_init_pos = config.initial_pos_secs;
            let y_dur_hint = (config.duration_hint_secs > 0.0).then_some(config.duration_hint_secs);
            let tracking_session = config.tracking_session.clone();
            tokio::spawn(async move {
                let res = tracking_session
                    .get_or_init(|| {
                        YouTubeWatchSession::start(
                            yt_client, yt_sess, &y_vid, y_init_pos, y_dur_hint,
                        )
                    })
                    .await
                    .clone();
                let _ = y_tx.send(res);
            });
            yt_watch_rx = Some(y_rx);
        }

        if skip_segments.is_empty() && !config.is_live {
            if let Some((sb_client, sb_mode, skip_outro)) = config.sponsorblock_fetch.clone() {
                if sb_mode != SponsorBlockMode::Off {
                    let (sb_tx, rx) = oneshot::channel();
                    let sb_vid = config.video_id.clone();
                    let sb_pool = config.pool.clone();
                    tokio::spawn(async move {
                        let raw = match db::user::get_sponsorblock_segments(&sb_pool, &sb_vid).await {
                            Ok(cached) if !cached.is_empty() => from_db_rows(&cached),
                            _ => fetch_sponsor_segments(&sb_client, &sb_vid)
                                .await
                                .unwrap_or_default(),
                        };
                        if !raw.is_empty() {
                            let hl_ts = crate::api::sponsorblock::find_highlight_timestamp(&raw);
                            let filtered =
                                filter_segments_for_mode_with_outro(&raw, sb_mode, skip_outro);
                            let _ = sb_tx.send((filtered, hl_ts));
                        }
                    });
                    sb_rx = Some(rx);
                }
            }
        }

        let mut thermal_interval = tokio::time::interval(std::time::Duration::from_secs(3));
        thermal_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut proc_sampler = crate::services::platform::ProcessResourceSampler::new();

        loop {
            tokio::select! {
                _ = thermal_interval.tick() => {
                    let snap = crate::services::platform::poll_host_power_thermal().await;
                    let proc_res = match config.mpv_pid {
                        Some(pid) => proc_sampler.sample(pid).await,
                        None => crate::services::platform::ProcessResourceSnapshot::default(),
                    };
                    let cmd = PlayerCommand::SetThermalHint {
                        on_battery: snap.on_battery,
                        battery_pct: snap.battery_pct,
                        thermal_tier: snap.effective_thermal_tier(),
                        temp_c: snap.temp_celsius,
                        mpv_cpu_pct: proc_res.cpu_pct,
                        mpv_rss_mb: proc_res.rss_mb,
                        heatpipe_watts: snap.heatpipe_watts,
                    };
                    for raw in cmd.to_mpv_json_commands() {
                        let line = format!("{raw}\n");
                        let _ = writer.write_all(line.as_bytes()).await;
                    }
                }
                sb_res = async {
                    match sb_rx.as_mut() {
                        Some(rx) => rx.await.ok(),
                        None => std::future::pending().await,
                    }
                }, if sb_rx.is_some() => {
                    sb_rx = None;
                    if let Some((segs, hl_ts)) = sb_res {
                        skip_segments = segs;
                        if hl_ts.is_some() {
                            for raw in PlayerCommand::SetHighlightTimestamp(hl_ts).to_mpv_json_commands() {
                                let line = format!("{raw}\n");
                                let _ = writer.write_all(line.as_bytes()).await;
                            }
                        }
                    }
                }
                yt_res = async {
                    match yt_watch_rx.as_mut() {
                        Some(rx) => rx.await.ok().flatten(),
                        None => std::future::pending().await,
                    }
                }, if yt_watch_rx.is_some() => {
                    yt_watch_rx = None;
                    if let Some(mut sess) = yt_res {
                        sess.update_duration_hint(last_dur);
                        yt_watch = Some(sess);
                        last_yt_flush = std::time::Instant::now();
                    }
                }
                maybe_cmd = cmd_rx.recv() => {
                    match maybe_cmd {
                        Some(PlayerCommand::UpdateSkipSegments(new_segs)) => {
                            skip_segments = new_segs;
                        }
                        Some(PlayerCommand::SetSponsorOsdToast(enabled)) => {
                            sponsor_osd_toast = enabled;
                        }
                        Some(PlayerCommand::UndoLastSkip) => {
                            if let Some((uuid, start_secs, cat_lbl)) = last_skipped.take() {
                                skipped_uuids.insert(uuid);
                                let seek_cmd = json!({"command": ["set_property", "time-pos", start_secs.max(0.0)]}).to_string();
                                let _ = writer.write_all(format!("{seek_cmd}\n").as_bytes()).await;
                                if sponsor_osd_toast {
                                    let msg = format!("SponsorBlock: Restored skipped {cat_lbl}");
                                    let osd = json!({"command": ["show-text", msg, 2200]}).to_string();
                                    let _ = writer.write_all(format!("{osd}\n").as_bytes()).await;
                                }
                            }
                        }
                        Some(cmd) => {
                            if !allowed_in_profile(config.profile, &cmd) {
                                continue;
                            }
                            if matches!(cmd, PlayerCommand::HotSwitchStream { .. }) {
                                pending_reset_start = true;
                                file_loaded = false;
                                is_seekable = false;
                                last_dur = 0.0;
                            } else if let PlayerCommand::SwitchAudioTrack { ref video_id, .. } = cmd
                            {
                                last_pos = 0.0;
                                prev_pos = 0.0;
                                last_dur = 0.0;
                                marked_watched = false;
                                pending_reset_start = true;
                                pending_unpause = true;
                                file_loaded = false;
                                is_seekable = false;
                                tracker.is_paused = false;
                                let _ = video_id;
                            }
                            for raw in cmd.to_mpv_json_commands() {
                                let line = format!("{raw}\n");
                                if writer.write_all(line.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                        }
                        None => break,
                    }
                }
                next_line = lines.next_line() => {
                    let Ok(Some(line)) = next_line else {
                        break;
                    };

                    if line.contains("video-out-params") || line.contains("\"seeking\"") {
                        if let Ok(value) = serde_json::from_str::<Value>(&line) {
                            match value["name"].as_str() {
                                Some("video-out-params") => {
                                    progress.configured = value["data"]["w"].as_u64().is_some_and(|w| w > 0);
                                    progress.reset();
                                }
                                Some("seeking") => {
                                    progress.seeking = value["data"].as_bool().unwrap_or(false);
                                    progress.reset();
                                }
                                _ => {}
                            }
                        }
                    }
                    if let Some(reason) = parse_end_file_reason(&line) {
                        if matches!(reason.as_str(), "quit" | "stop" | "eof") {
                            config.observation.ended.store(true, Ordering::Release);
                        }
                        file_loaded = false;
                        is_seekable = false;
                        last_dur = 0.0;
                        if reason == "eof" {
                            let _ = config
                                .tx
                                .send(AppMessage::MusicTrackEof {
                                    session_id: config.session_id,
                                })
                                .await;
                        }
                    }

                    if is_file_loaded_event(&line) {
                        file_loaded = true;
                        if pending_reset_start {
                            pending_reset_start = false;
                            let _ = writer
                                .write_all(b"{\"command\":[\"set_property\",\"start\",\"none\"]}\n")
                                .await;
                        }
                        if pending_unpause {
                            pending_unpause = false;
                            tracker.is_paused = false;
                            let _ = writer
                                .write_all(b"{\"command\":[\"set_property\",\"pause\",false]}\n")
                                .await;
                        }
                    }

                    if let Some(seekable) = parse_seekable_property(&line) {
                        is_seekable = seekable;
                    }

                    if let Some((cmd_name, args)) = parse_client_message(&line) {
                        match cmd_name.as_str() {
                            "phaenna-ipc-toggle-pip" => {
                                let enabled = args
                                    .first()
                                    .is_some_and(|s| s == "1" || s == "true");
                                let corner_idx = args
                                    .get(1)
                                    .and_then(|s| s.parse::<usize>().ok());
                                let _ = config
                                    .tx
                                    .send(AppMessage::PipToggleFromPlayer {
                                        enabled,
                                        corner_idx,
                                    })
                                    .await;
                                continue;
                            }
                            "phaenna-ipc-cycle-pip" => {
                                let corner_idx = args
                                    .first()
                                    .and_then(|s| s.parse::<usize>().ok())
                                    .unwrap_or(0);
                                let _ = config
                                    .tx
                                    .send(AppMessage::PipCornerFromPlayer { corner_idx })
                                    .await;
                                continue;
                            }
                            "phaenna-ipc-toggle-fullscreen" => {
                                let enabled = args
                                    .first()
                                    .is_some_and(|s| s == "1" || s == "true");
                                let _ = config
                                    .tx
                                    .send(AppMessage::FullscreenToggleFromPlayer { enabled })
                                    .await;
                                continue;
                            }
                            "phaenna-ipc-reduce-resolution" => {
                                let _ = config
                                    .tx
                                    .send(AppMessage::ReduceResolutionFromPlayer)
                                    .await;
                                continue;
                            }
                            "phaenna-ipc-select-quality" => {
                                let height = args
                                    .first()
                                    .and_then(|s| s.parse::<u16>().ok())
                                    .unwrap_or(0);
                                let target_fps = args
                                    .get(1)
                                    .and_then(|s| s.parse::<u16>().ok())
                                    .unwrap_or(0);
                                if height > 0 {
                                    let _ = config
                                        .tx
                                        .send(AppMessage::SelectQualityFromPlayer {
                                            height,
                                            target_fps,
                                        })
                                        .await;
                                }
                                continue;
                            }
                            "phaenna-ipc-request-comments" => {
                                let sort_newest = args
                                    .first()
                                    .is_some_and(|s| s.eq_ignore_ascii_case("newest"));
                                let force_refresh = args
                                    .get(1)
                                    .is_some_and(|s| s.eq_ignore_ascii_case("refresh") || s == "1");
                                let _ = config
                                    .tx
                                    .send(AppMessage::OverlayCommentsRequested {
                                        session_id: config.session_id,
                                        video_id: config.video_id.clone(),
                                        sort_newest,
                                        force_refresh,
                                    })
                                    .await;
                                continue;
                            }
                            "phaenna-ipc-toggle-live-chat-mode" => {
                                let _ = config
                                    .tx
                                    .send(AppMessage::OverlayLiveChatToggleMode {
                                        session_id: config.session_id,
                                        video_id: config.video_id.clone(),
                                    })
                                    .await;
                                continue;
                            }
                            "phaenna-ipc-post-comment" => {
                                let parent_id = args
                                    .first()
                                    .map(|s| s.trim())
                                    .filter(|s| !s.is_empty())
                                    .map(ToOwned::to_owned);
                                let text = args.get(1).map(|s| s.trim().to_string()).unwrap_or_default();
                                if !text.is_empty() {
                                    let _ = config
                                        .tx
                                        .send(AppMessage::OverlayPostComment {
                                            session_id: config.session_id,
                                            video_id: config.video_id.clone(),
                                            parent_id,
                                            text,
                                        })
                                        .await;
                                }
                                continue;
                            }
                            "phaenna-ipc-translate-comment" => {
                                let comment_id = args.first().cloned().unwrap_or_default();
                                let text = args.get(1).cloned().unwrap_or_default();
                                if !comment_id.is_empty() && !text.trim().is_empty() {
                                    let _ = config
                                        .tx
                                        .send(AppMessage::OverlayTranslateComment {
                                            session_id: config.session_id,
                                            comment_id,
                                            text,
                                        })
                                        .await;
                                }
                                continue;
                            }
                            "phaenna-ipc-request-replies" => {
                                let root_id = args.first().cloned().unwrap_or_default();
                                let continuation = args
                                    .get(1)
                                    .map(|s| s.trim())
                                    .filter(|s| !s.is_empty())
                                    .map(ToOwned::to_owned);
                                if !root_id.is_empty() {
                                    let _ = config
                                        .tx
                                        .send(AppMessage::OverlayRepliesRequested {
                                            session_id: config.session_id,
                                            video_id: config.video_id.clone(),
                                            root_id,
                                            continuation,
                                        })
                                        .await;
                                }
                                continue;
                            }
                            _ => {}
                        }
                    }

                    if let Some((name, val)) = parse_property_change(&line) {
                        match name.as_str() {
                            "duration" => {
                                if val > 0.0 {
                                    last_dur = val;
                                    if let Some(ref mut yw) = yt_watch {
                                        yw.update_duration_hint(val);
                                    }
                                }
                            }
                            "time-pos" => {
                                let advancing = progress.sample(std::time::Instant::now(), val, tracker.is_paused, tracker.current_speed);
                                if advancing.as_secs() >= 3 {
                                    config.observation.sustained.store(true, Ordering::Release);
                                }
                                if advancing.as_secs() >= 10 {
                                    if let Some(key) = recovery_key.take() {
                                        let _ = config.tx.send(AppMessage::PlaybackRecovered {
                                            session_id: config.session_id, key,
                                        }).await;
                                    }
                                }
                                if !tracker.is_paused && prev_pos > 0.0 {
                                    let dt = val - prev_pos;
                                    if dt > 0.0 && dt <= 6.0 {
                                        tracker.watched_media_secs += dt;
                                        tracker.watched_wall_secs +=
                                            dt / tracker.current_speed.clamp(0.25, 4.0);
                                    }
                                }
                                prev_pos = val;
                                last_pos = val;

                                if is_seekable && last_dur > 0.0 && (file_loaded || val > 0.1) {
                                    if let Some(seg) = check_skip_interval_with_duration(
                                        val,
                                        last_dur,
                                        &skip_segments,
                                        &skipped_uuids,
                                    ) {
                                        progress.reset();
                                        skipped_uuids.insert(seg.uuid.clone());
                                        let target_end = if last_dur > 2.5 {
                                            seg.end_time.min(last_dur - 2.0)
                                        } else {
                                            seg.end_time
                                        };
                                        let seek_cmd = format!(
                                            "{{\"command\":[\"set_property\",\"time-pos\",{:.2}]}}\n",
                                            target_end
                                        );
                                        if writer.write_all(seek_cmd.as_bytes()).await.is_ok() {
                                            let saved = (target_end - seg.start_time).max(0.0);
                                            let cat_lbl = category_label(&seg.category).to_string();
                                            last_skipped = Some((seg.uuid.clone(), seg.start_time, cat_lbl.clone()));
                                            if sponsor_osd_toast {
                                                let msg = format!("SponsorBlock: Skipped {cat_lbl} (+{saved:.0}s)");
                                                let osd = json!({"command": ["show-text", msg, 2200]}).to_string();
                                                let _ = writer.write_all(format!("{osd}\n").as_bytes()).await;
                                            }
                                            tracker.sb_skipped_session += saved;
                                            *tracker.sb_cats.entry(seg.category.clone()).or_insert(0.0) +=
                                                saved;
                                            let _ = db::user::add_sponsorblock_saved_secs(&config.pool, saved).await;
                                            let _ = config
                                                .tx
                                                .send(AppMessage::SponsorSkipped {
                                                    video_id: config.video_id.clone(),
                                                    category: cat_lbl,
                                                    saved_secs: saved,
                                                })
                                                .await;
                                        }
                                    }
                                }

                                if !config.is_live
                                    && !marked_watched
                                    && is_completion_threshold_reached(last_pos, last_dur)
                                {
                                    marked_watched = true;
                                    tracker.flush(&config, last_pos, last_dur, true).await;
                                    let _ = db::user::record_watched(
                                        &config.pool,
                                        None,
                                        &config.video_id,
                                        now_unix(),
                                    )
                                    .await;
                                    if let Some(ref mut yw) = yt_watch {
                                        yw.flush_progress(last_pos, false, true, true).await;
                                        last_yt_flush = std::time::Instant::now();
                                    }
                                    let _ = config
                                        .tx
                                        .send(AppMessage::VideoAutoCompleted {
                                            video_id: config.video_id.clone(),
                                        })
                                        .await;
                                }

                                // Periodic YouTube watchtime heartbeat matching official [10s, 20s, 30s, then 30s] cadence
                                let next_yt_gap = if yt_heartbeat_count < 3 { 10 } else { 30 };
                                if last_yt_flush.elapsed() >= Duration::from_secs(next_yt_gap)
                                    && last_pos > 1.0
                                    && !tracker.is_paused
                                {
                                    if let Some(ref mut yw) = yt_watch {
                                        last_yt_flush = std::time::Instant::now();
                                        yt_heartbeat_count += 1;
                                        yw.flush_progress(last_pos, false, false, false).await;
                                    }
                                }

                                if last_ui_tick.elapsed() >= Duration::from_millis(150) {
                                    last_ui_tick = std::time::Instant::now();
                                    let _ = config
                                        .tx
                                        .send(AppMessage::PlaybackProgressUpdated {
                                            session_id: config.session_id,
                                            video_id: config.video_id.clone(),
                                            pos: last_pos,
                                            duration: last_dur,
                                        })
                                        .await;
                                }

                                if last_save.elapsed() >= Duration::from_secs(4) && last_pos > 1.0 {
                                    last_save = std::time::Instant::now();
                                    let _ = db::user::save_playback_progress(
                                        &config.pool,
                                        &config.video_id,
                                        last_pos,
                                        last_dur,
                                        now_unix(),
                                    )
                                    .await;
                                }

                                if last_session_save.elapsed() >= Duration::from_secs(10) {
                                    last_session_save = std::time::Instant::now();
                                    tracker
                                        .flush(&config, last_pos, last_dur, marked_watched)
                                        .await;
                                }
                            }
                            _ => {}
                        }
                    }

                    if let Some(ev) = parse_live_ipc_event(&line) {
                        match ev {
                            LiveIpcEvent::Paused(p) => {
                                progress.reset();
                                tracker.is_paused = p;
                            }
                            LiveIpcEvent::Speed(s) => tracker.current_speed = s.clamp(0.25, 4.0),
                            _ => {}
                        }
                        let _ = config
                            .tx
                            .send(AppMessage::PlaybackTelemetryUpdated {
                                session_id: config.session_id,
                                event: ev,
                            })
                            .await;
                    }
                    if let Some((cache_ahead_secs, seekable_end_secs)) =
                        parse_live_cache_telemetry(&line)
                    {
                        let _ = config
                            .tx
                            .send(AppMessage::PlaybackTelemetryUpdated {
                                session_id: config.session_id,
                                event: LiveIpcEvent::LiveCacheTelemetry {
                                    cache_ahead_secs,
                                    seekable_end_secs,
                                },
                            })
                            .await;
                    }
                }
            }
        }

        config.observation.disconnected.notify_one();
        // Let the child watcher consume the last end-file event before committing
        // final progress or clearing UI state for a failed startup.
        #[cfg(unix)]
        let _ = std::fs::remove_file(&config.sock_path);
        let deadline = config
            .startup_deadline
            .filter(|_| {
                !config.observation.ended.load(Ordering::Acquire)
                    && !config.observation.cancelled()
                    && !config.observation.sustained.load(Ordering::Acquire)
            })
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(1));
        if matches!(tokio::time::timeout_at(deadline, retry).await, Ok(Ok(true))) {
            return;
        }

        // Persist final position and session telemetry when mpv closes
        let completed_at_exit = marked_watched
            || (!config.is_live
                && (is_completion_threshold_reached(last_pos, last_dur)
                    || (last_dur > 0.0 && last_pos >= (last_dur - 4.0).max(last_dur * 0.85))));
        if !config.is_live && last_pos > 3.0 {
            let _ = db::user::save_playback_progress(
                &config.pool,
                &config.video_id,
                last_pos,
                last_dur,
                now_unix(),
            )
            .await;
        }
        if let Some(mut yw) = yt_watch {
            if !yw.completed_flushed && (last_pos > 3.0 || completed_at_exit) {
                yw.flush_progress(last_pos, true, true, completed_at_exit).await;
            }
        }
        tracker
            .flush(&config, last_pos, last_dur, completed_at_exit)
            .await;

        let _ = config.tx.send(AppMessage::PlaybackDone(config.session_id)).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_prevents_ipc_from_restoring_render_options() {
        use crate::services::playback_recovery::Output;
        let shaders = PlayerCommand::SetShaderMode(
            VideoShaderMode::Balanced,
            VideoMasteringProfile::StandardHd,
            PerformanceMode::Balanced,
        );
        let decode = PlayerCommand::SetDecodeRecipe(crate::config::HwdecMode::FullGpu);
        assert!(allowed_in_profile(RenderProfile::Normal, &shaders));
        assert!(!allowed_in_profile(RenderProfile::ShaderFree, &shaders));
        assert!(allowed_in_profile(RenderProfile::ShaderFree, &decode));
        let legacy = RenderProfile::Independent(Output::OpenGl);
        assert!(!allowed_in_profile(legacy, &decode));
        assert!(!allowed_in_profile(
            legacy,
            &PlayerCommand::SetMotionMode(MotionMode::Smooth120Hz)
        ));
        assert!(allowed_in_profile(legacy, &PlayerCommand::TogglePause));
        assert!(allowed_in_profile(legacy, &PlayerCommand::Stop));
    }

    #[test]
    fn test_ipc_property_parse_skip_and_completion() {
        let line = r#"{"event":"property-change","id":1,"name":"time-pos","data":45.25}"#;
        let parsed = parse_property_change(line).unwrap();
        assert_eq!(parsed.0, "time-pos");
        assert!((parsed.1 - 45.25).abs() < 0.001);

        let segs = vec![SponsorSegment {
            uuid: "seg-1".to_string(),
            category: "sponsor".to_string(),
            action_type: "skip".to_string(),
            start_time: 40.0,
            end_time: 75.0,
            video_duration: 600.0,
        }];
        let mut skipped = HashSet::new();
        assert_eq!(
            check_skip_interval_with_duration(45.25, 600.0, &segs, &skipped).map(|s| s.uuid.as_str()),
            Some("seg-1")
        );
        skipped.insert("seg-1".to_string());
        assert!(check_skip_interval_with_duration(45.25, 600.0, &segs, &skipped).is_none());

        // End-of-video SponsorBlock outro/selfpromo near EOF must NOT trigger premature exit
        let ending_segs = vec![SponsorSegment {
            uuid: "seg-outro".to_string(),
            category: "outro".to_string(),
            action_type: "skip".to_string(),
            start_time: 585.0,
            end_time: 599.5,
            video_duration: 600.0,
        }];
        assert!(check_skip_interval_with_duration(586.0, 600.0, &ending_segs, &HashSet::new()).is_none());

        // 0s intro segment must NOT trigger before duration is known (prevents seeking past EOF on uninitialized stream)
        let intro_segs = vec![SponsorSegment {
            uuid: "seg-intro".to_string(),
            category: "intro".to_string(),
            action_type: "skip".to_string(),
            start_time: 0.0,
            end_time: 24.0,
            video_duration: 982.0,
        }];
        assert!(check_skip_interval_with_duration(0.0, 0.0, &intro_segs, &HashSet::new()).is_none());
        assert_eq!(
            check_skip_interval_with_duration(0.2, 982.0, &intro_segs, &HashSet::new())
                .map(|s| s.uuid.as_str()),
            Some("seg-intro")
        );

        assert_eq!(
            parse_seekable_property(r#"{"event":"property-change","id":48,"name":"seekable","data":true}"#),
            Some(true)
        );
        assert_eq!(
            parse_seekable_property(r#"{"event":"property-change","id":48,"name":"seekable","data":false}"#),
            Some(false)
        );
        assert_eq!(
            parse_seekable_property(r#"{"event":"property-change","id":1,"name":"time-pos","data":1.0}"#),
            None
        );

        let track_json = serde_json::json!([
            {"id": 1, "type": "video", "selected": true},
            {"id": 1, "type": "audio", "lang": "it", "title": "Italian, medium", "selected": false},
            {"id": 2, "type": "audio", "lang": "en-US", "title": "English (US) original (default), medium", "selected": true, "default": true},
            {"id": 3, "type": "audio", "lang": "ar", "title": "Arabic - dubbed-auto", "selected": false},
            {"id": 4, "type": "sub", "lang": "en", "title": "English CC", "selected": true}
        ]);
        let (aud, subs) = parse_track_list(&track_json);
        assert_eq!(aud.len(), 3);
        assert!(aud[0].is_dubbed);
        assert!(!aud[0].is_original);
        assert!(aud[1].is_original);
        assert!(!aud[1].is_dubbed);
        assert!(aud[2].is_dubbed);
        assert_eq!(subs.len(), 1);

        let cmds = PlayerCommand::SetAudioTrack(2).to_mpv_json_commands();
        assert!(cmds[0].contains("\"aid\""));
        let pause_cmds = PlayerCommand::SetPaused(true).to_mpv_json_commands();
        assert_eq!(pause_cmds, vec![r#"{"command":["set_property","pause",true]}"#]);
        let play_cmds = PlayerCommand::SetPaused(false).to_mpv_json_commands();
        assert_eq!(play_cmds, vec![r#"{"command":["set_property","pause",false]}"#]);
        let shader_cmds = PlayerCommand::SetShaderMode(
            VideoShaderMode::Off,
            VideoMasteringProfile::StandardHd,
            PerformanceMode::Balanced,
        )
        .to_mpv_json_commands();
        assert!(shader_cmds[0].contains("\"clr\""));

        let eco_cmds = PlayerCommand::SetPerformanceMode(
            PerformanceMode::Efficient,
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
        )
        .to_mpv_json_commands();
        assert!(eco_cmds.iter().any(|c| c.contains("\"48MiB\"")));
        assert!(eco_cmds.iter().any(|c| c.contains("00_light_cas.glsl")));

        let mut custom = ManualMasteringConfig::from_preset(PerformanceMode::Balanced);
        custom.hdr_compute_peak = false;
        custom.tone_map = crate::config::ToneMapMode::St2094_40;
        let man_cmds = PlayerCommand::ApplyManualMastering(
            custom,
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
        )
        .to_mpv_json_commands();
        assert!(man_cmds.iter().any(|c| c.contains("\"st2094-40\"")));
        assert!(man_cmds.iter().any(|c| c.contains("\"hdr-compute-peak\",\"no\"")));

        let cache_line = r#"{"event":"property-change","id":19,"name":"demuxer-cache-state","data":{"fw-bytes":52428800,"cache-duration":6.25,"seekable-ranges":[{"start":120.0,"end":485.5}]}}"#;
        assert!(matches!(parse_live_ipc_event(cache_line), Some(LiveIpcEvent::CacheBytes(52428800))));
        let (ahead, seek_end) = parse_live_cache_telemetry(cache_line).unwrap();
        assert!((ahead - 6.25).abs() < 0.01);
        assert!((seek_end - 485.5).abs() < 0.01);
        let jump = PlayerCommand::JumpToLiveEdge.to_mpv_json_commands();
        assert!(jump[0].contains("phaenna-snap-live-edge"));

        assert!(!is_completion_threshold_reached(40.0, 45.0));
        assert!(!is_completion_threshold_reached(80.0, 100.0));
        assert!(is_completion_threshold_reached(86.0, 100.0));
    }

    #[test]
    fn test_buffer_telemetry_and_abr_hot_switch_commands() {
        let pfc_line = r#"{"event":"property-change","id":21,"name":"paused-for-cache","data":true}"#;
        assert!(matches!(
            parse_live_ipc_event(pfc_line),
            Some(LiveIpcEvent::PausedForCache(true))
        ));

        let spd_line = r#"{"event":"property-change","id":22,"name":"cache-speed","data":524288.4}"#;
        assert!(matches!(
            parse_live_ipc_event(spd_line),
            Some(LiveIpcEvent::CacheSpeed(524288))
        ));

        let pct_line = r#"{"event":"property-change","id":23,"name":"cache-buffering-state","data":67.8}"#;
        assert!(matches!(
            parse_live_ipc_event(pct_line),
            Some(LiveIpcEvent::BufferingPct(68))
        ));

        let net_cmds = PlayerCommand::SetNetworkMode(NetworkMode::CongestedWifi).to_mpv_json_commands();
        assert!(net_cmds.iter().any(|c| c.contains("\"cache-pause-wait\",4.5")));
        assert!(net_cmds.iter().any(|c| c.contains("\"demuxer-readahead-secs\",120")));
        assert!(net_cmds.iter().any(|c| c.contains("\"network-timeout\",12")));

        let sw_cmds = PlayerCommand::HotSwitchStream {
            primary_url: "https://cdn.example.com/v480.webm".to_string(),
            audio_url: Some("https://cdn.example.com/a96.webm".to_string()),
            user_agent: Some("PhaennaTest/1.0".to_string()),
            resume_pos: 142.35,
            osd_message: "Auto-ABR -> 480p30".to_string(),
        }
        .to_mpv_json_commands();
        assert!(sw_cmds.iter().any(|c| c.contains("\"start\",\"142.35\"")));
        assert!(sw_cmds.iter().any(|c| c.contains("\"audio-files\",[\"https://cdn.example.com/a96.webm\"]")));
        assert!(sw_cmds.iter().any(|c| c.contains("\"loadfile\",\"https://cdn.example.com/v480.webm\",\"replace\"")));
        assert!(is_file_loaded_event(r#"{"event":"file-loaded"}"#));
        assert!(!is_file_loaded_event(r#"{"event":"end-file"}"#));

        let sw_audio = PlayerCommand::SwitchAudioTrack {
            url: "https://www.youtube.com/watch?v=Pgum6OT_VH8".to_string(),
            title: "Starlight".to_string(),
            video_id: "Pgum6OT_VH8".to_string(),
            ytdl_format: Some("bestaudio[audio_channels<=?2][acodec^=opus]/bestaudio".to_string()),
        }
        .to_mpv_json_commands();
        assert!(sw_audio[0].contains("\"ytdl-format\""));
        assert!(sw_audio.iter().any(|c| c.contains("\"start\",\"none\"")));
        assert!(sw_audio.iter().any(|c| c.contains("\"pause\",false")));
        assert!(sw_audio.iter().any(|c| c.contains("\"loadfile\",")));

        let ytdl_cmd = PlayerCommand::SetYtdlFormat("bestaudio[acodec^=mp4a]".to_string())
            .to_mpv_json_commands();
        assert_eq!(ytdl_cmd.len(), 1);
        assert!(ytdl_cmd[0].contains("\"set_property\",\"ytdl-format\",\"bestaudio[acodec^=mp4a]\""));
        let rg_off = PlayerCommand::SetReplayGain(false).to_mpv_json_commands();
        assert!(rg_off[0].contains("\"set_property\",\"replaygain\",\"no\""));
        let rg_on = PlayerCommand::SetReplayGain(true).to_mpv_json_commands();
        assert!(rg_on[0].contains("\"set_property\",\"replaygain\",\"track\""));

        let thermal_cmds = PlayerCommand::SetThermalHint {
            on_battery: false,
            battery_pct: Some(80),
            thermal_tier: 0,
            temp_c: Some(41.5),
            mpv_cpu_pct: Some(23.4),
            mpv_rss_mb: Some(312),
            heatpipe_watts: Some(7.2),
        }
        .to_mpv_json_commands();
        assert_eq!(thermal_cmds.len(), 1);
        assert!(thermal_cmds[0].contains("phaenna-host-thermal"));
        assert!(thermal_cmds[0].contains("\"41.5\""));
        assert!(thermal_cmds[0].contains("\"23.4\""));
        assert!(thermal_cmds[0].contains("\"312\""));
        assert!(thermal_cmds[0].contains("\"7.2\""));

        let fused_sh = PlayerCommand::SetFusedSharpness(16).to_mpv_json_commands();
        assert!(fused_sh[0].contains("phaenna-set-eq-sharp"));

        let preset_cmds = PlayerCommand::SyncHudPresets {
            pic_preset: "Studio Crisp".into(),
            audio_preset: "Bass Boost".into(),
            shader_preset: "Reference 4K".into(),
            perf_badge: "MAN".into(),
            mode_lbl: "Custom".into(),
            profile_lbl: "Gaming & Fast Motion".into(),
            scaler_lbl: "Spline36".into(),
            deband_lbl: "OFF".into(),
            pic_bypass: false,
            ui_mode: "savage".into(),
            sub_lbl: "English".into(),
            decode_lbl: "Smooth CPU Queue".into(),
        }
        .to_mpv_json_commands();
        assert_eq!(preset_cmds.len(), 1);
        assert!(preset_cmds[0].contains("phaenna-set-presets"));
        assert!(preset_cmds[0].contains("Studio Crisp"));
        assert!(preset_cmds[0].contains("Bass Boost"));
        assert!(preset_cmds[0].contains("Gaming & Fast Motion"));
        assert!(preset_cmds[0].contains("savage"));
        assert!(preset_cmds[0].contains("English"));
        assert!(preset_cmds[0].contains("Smooth CPU Queue"));

        // Verify SetPerformanceMode preserves user's Decode Recipe (never overwrites hwdec)
        let perf_cmds = PlayerCommand::SetPerformanceMode(
            PerformanceMode::Quality,
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
        )
        .to_mpv_json_commands();
        assert!(!perf_cmds.iter().any(|c| c.contains("\"hwdec\"")));

        // Verify SetDecodeRecipe only updates hwdec + vd-lavc-fast without touching shaders or launch-only queue
        let dec_cmds =
            PlayerCommand::SetDecodeRecipe(crate::config::HwdecMode::Off).to_mpv_json_commands();
        assert!(dec_cmds.iter().any(|c| c.contains("\"hwdec\"") && c.contains("\"no\"")));
        assert!(dec_cmds.iter().any(|c| c.contains("\"vd-lavc-fast\"") && c.contains("\"no\"")));
        assert!(!dec_cmds.iter().any(|c| c.contains("glsl-shaders")));
        assert!(!dec_cmds.iter().any(|c| c.contains("vd-queue-enable")));

        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":24,"name":"estimated-vf-fps","data":59.94}"#),
            Some(LiveIpcEvent::VfFps(f)) if (f - 59.94).abs() < 0.01
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":25,"name":"video-bitrate","data":12800000.0}"#),
            Some(LiveIpcEvent::VideoBitrateBps(b)) if (b - 12_800_000.0).abs() < 1.0
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":27,"name":"avsync","data":-0.0042}"#),
            Some(LiveIpcEvent::AvSyncSecs(s)) if (s + 0.0042).abs() < 0.0001
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":28,"name":"hwdec-current","data":"videotoolbox"}"#),
            Some(LiveIpcEvent::HwdecCurrent(ref s)) if s == "videotoolbox"
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":29,"name":"video-codec","data":"av1"}"#),
            Some(LiveIpcEvent::VideoCodec(ref s)) if s == "av1"
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":32,"name":"video-params/colormatrix","data":"bt.709"}"#),
            Some(LiveIpcEvent::ColorMatrix(ref s)) if s == "bt.709"
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":34,"name":"vo-delayed-frame-count","data":2}"#),
            Some(LiveIpcEvent::DelayedFrames(2))
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":36,"name":"audio-params/hr-channels","data":"stereo"}"#),
            Some(LiveIpcEvent::AudioChannels(ref s)) if s == "stereo"
        ));
        assert!(parse_live_ipc_event(r#"{"event":"property-change","id":28,"name":"hwdec-current","data":null}"#).is_none());

        let grade_cmds = PlayerCommand::ApplyPictureGrade(PictureGrade {
            brightness: -2,
            contrast: 6,
            saturation: -100,
            gamma: -4,
            hue: 5,
            sharpness: 10,
        })
        .to_mpv_json_commands();
        assert!(grade_cmds.iter().any(|c| c.contains("\"saturation\",-100")));
        assert!(grade_cmds.iter().any(|c| c.contains("\"sharpen\",0.2")));

        let mirror_cmds = PlayerCommand::SetMirrorX(true).to_mpv_json_commands();
        assert!(mirror_cmds[0].contains("\"video-scale-x\",-1.0"));
        let zoom_cmds = PlayerCommand::SetVideoZoom(0.32).to_mpv_json_commands();
        assert!(zoom_cmds[0].contains("\"video-zoom\",0.32"));
        let ab_cmds = PlayerCommand::SetAbLoopPoint {
            is_b: false,
            pos_secs: Some(42.5),
        }
        .to_mpv_json_commands();
        assert!(ab_cmds[0].contains("\"ab-loop-a\",42.5"));
        assert!(PlayerCommand::TakeScreenshot.to_mpv_json_commands()[0].contains("\"screenshot\""));
        assert_eq!(PlayerCommand::ResetGeometry.to_mpv_json_commands().len(), 5);

        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":38,"name":"sharpen","data":0.4}"#),
            Some(LiveIpcEvent::Sharpness(20))
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":43,"name":"video-scale-x","data":-1.0}"#),
            Some(LiveIpcEvent::MirrorX(true))
        ));
        assert!(matches!(
            parse_live_ipc_event(r#"{"event":"property-change","id":46,"name":"ab-loop-a","data":"no"}"#),
            Some(LiveIpcEvent::AbLoopA(None))
        ));

        let af_cmds = PlayerCommand::SetAudioFilterChain(
            "lavfi=[highpass=f=80,dynaudnorm=f=150:g=15:p=0.9]".to_string(),
        )
        .to_mpv_json_commands();
        assert!(af_cmds[0].contains("\"set_property\",\"af\",\"lavfi=[highpass=f=80"));

        let sub_cmds =
            PlayerCommand::ApplySubtitleStyle(SubtitleStyleConfig::from_preset(
                crate::services::substyler::SubtitlePreset::OledPlate,
            ))
            .to_mpv_json_commands();
        assert!(sub_cmds.iter().any(|c| c.contains("\"sub-font-size\",44")));
        assert!(sub_cmds.iter().any(|c| c.contains("\"background-box\"")));

        let add_sub_sel = PlayerCommand::AddSubtitleTrack {
            url: "https://example.com/ja.vtt".to_string(),
            title: "Japanese".to_string(),
            lang: "ja".to_string(),
            select: true,
        }
        .to_mpv_json_commands();
        assert_eq!(add_sub_sel.len(), 1);
        assert!(add_sub_sel[0].contains("\"sub-add\",\"https://example.com/ja.vtt\",\"select\",\"Japanese\",\"ja\""));

        let add_sub_auto = PlayerCommand::AddSubtitleTrack {
            url: "https://example.com/ar.vtt".to_string(),
            title: "Arabic (Auto)".to_string(),
            lang: "ar".to_string(),
            select: false,
        }
        .to_mpv_json_commands();
        assert!(add_sub_auto[0].contains("\"sub-add\",\"https://example.com/ar.vtt\",\"auto\",\"Arabic (Auto)\",\"ar\""));

        let leaky_track = LiveMediaTrack {
            id: 1,
            kind: TrackKind::Audio,
            lang: Some("eng".into()),
            title: Some("webm&ns=EhCPxqFzc0jGmBsdxM2Chdca&rqh=1&gir=yes".into()),
            is_dubbed: false,
            is_original: true,
            selected: true,
        };
        let clean = leaky_track.display_label();
        assert!(!clean.contains("ns=EhC"), "CDN URL params leaked: {clean}");

        let (msg_name, msg_args) = parse_client_message(
            r#"{"event":"client-message","args":["phaenna-ipc-toggle-pip","1","2"]}"#,
        )
        .unwrap();
        assert_eq!(msg_name, "phaenna-ipc-toggle-pip");
        assert_eq!(msg_args, vec!["1", "2"]);

        let (fs_name, fs_args) = parse_client_message(
            r#"{"event":"client-message","args":["phaenna-ipc-toggle-fullscreen","1"]}"#,
        )
        .unwrap();
        assert_eq!(fs_name, "phaenna-ipc-toggle-fullscreen");
        assert_eq!(fs_args, vec!["1"]);

        let (rr_name, rr_args) = parse_client_message(
            r#"{"event":"client-message","args":["phaenna-ipc-reduce-resolution"]}"#,
        )
        .unwrap();
        assert_eq!(rr_name, "phaenna-ipc-reduce-resolution");
        assert!(rr_args.is_empty());

        let (sq_name, sq_args) = parse_client_message(
            r#"{"event":"client-message","args":["phaenna-ipc-select-quality","1080","60"]}"#,
        )
        .unwrap();
        assert_eq!(sq_name, "phaenna-ipc-select-quality");
        assert_eq!(sq_args, vec!["1080", "60"]);
        assert!(clean.contains("WebM Opus"));

        assert_eq!(parse_comment_timestamp_secs("Look at 4:12 lol"), Some(252.0));
        assert_eq!(parse_comment_timestamp_secs("(1:02:05) clutch!"), Some(3725.0));
        assert_eq!(parse_comment_timestamp_secs("no timestamp here"), None);

        let sample_c = vec![crate::api::innertube::VideoComment {
            id: "c1".into(),
            author: "@Tester".into(),
            published_text: "2h ago".into(),
            text: "Wait 01:30 that jump!".into(),
            like_count_text: "42".into(),
            reply_count: 1,
            is_pinned: true,
            is_self: false,
            ..Default::default()
        }];
        let payload = build_overlay_chat_payload(&sample_c, Some("Tester"), "Top", true, true);
        let parsed: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(parsed["items"][0]["creator"], true);
        assert_eq!(parsed["items"][0]["ts"], 90.0);
        assert_eq!(parsed["items"][0]["pinned"], true);
    }
}

/// Extract the first `M:SS` or `H:MM:SS` timestamp in a comment string (used for VOD live replay).
pub fn parse_comment_timestamp_secs(text: &str) -> Option<f64> {
    for raw in text.split_whitespace() {
        let tok = raw.trim_matches(|c: char| !c.is_ascii_digit() && c != ':');
        if !tok.contains(':') {
            continue;
        }
        let parts: Vec<&str> = tok.split(':').collect();
        match parts.as_slice() {
            [m, s] if !m.is_empty() && s.len() == 2 => {
                if let (Ok(mm), Ok(ss)) = (m.parse::<u64>(), s.parse::<u64>()) {
                    if ss < 60 && mm <= 600 {
                        return Some((mm * 60 + ss) as f64);
                    }
                }
            }
            [h, m, s] if !h.is_empty() && m.len() == 2 && s.len() == 2 => {
                if let (Ok(hh), Ok(mm), Ok(ss)) =
                    (h.parse::<u64>(), m.parse::<u64>(), s.parse::<u64>())
                {
                    if mm < 60 && ss < 60 && hh <= 48 {
                        return Some((hh * 3600 + mm * 60 + ss) as f64);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn normalize_overlay_comment_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn overlay_node_json_value(
    c: &crate::api::innertube::VideoComment,
    uploader_hint: Option<&str>,
    include_replies: bool,
) -> Value {
    let clean_upl = uploader_hint
        .unwrap_or("")
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase();
    let clean_auth = c.author.trim().trim_start_matches('@').to_ascii_lowercase();
    let is_creator = !clean_upl.is_empty() && !clean_auth.is_empty() && clean_auth == clean_upl;
    let media_arr: Vec<Value> = c
        .media
        .iter()
        .take(3)
        .map(|m| {
            json!({
                "key": m.key,
                "label": m.label,
                "url": m.url,
                "animated": m.is_animated,
            })
        })
        .collect();
    let replies: Vec<Value> = if include_replies {
        c.replies
            .iter()
            .take(35)
            .map(|r| overlay_node_json_value(r, uploader_hint, false))
            .collect()
    } else {
        Vec::new()
    };

    json!({
        "id": c.id,
        "parent_id": c.parent_id,
        "author": c.author,
        "published": c.published_text,
        "text": normalize_overlay_comment_text(&c.text),
        "likes": c.like_count_text,
        "replies_count": c.reply_count,
        "replies_cont": c.replies_continuation,
        "can_reply": c.create_reply_params.is_some(),
        "pinned": c.is_pinned,
        "creator": is_creator,
        "self_msg": c.is_self,
        "ts": parse_comment_timestamp_secs(&c.text),
        "media": media_arr,
        "replies": replies,
    })
}

/// Serialize one comment entry into compact overlay chat JSON (also used on optimistic post).
pub fn overlay_comment_json_value(
    c: &crate::api::innertube::VideoComment,
    uploader_hint: Option<&str>,
) -> Value {
    overlay_node_json_value(c, uploader_hint, true)
}

/// Serialize a list of fetched subcomments into JSON for `PushOverlayCommentReplies`.
pub fn overlay_replies_json_value(
    replies: &[crate::api::innertube::VideoComment],
    uploader_hint: Option<&str>,
) -> String {
    let arr: Vec<Value> = replies
        .iter()
        .take(50)
        .map(|r| overlay_node_json_value(r, uploader_hint, false))
        .collect();
    Value::Array(arr).to_string()
}

/// Build the full compact JSON payload pushed to the `mpv` fullscreen comment overlay.
pub fn build_overlay_chat_payload(
    comments: &[crate::api::innertube::VideoComment],
    uploader_hint: Option<&str>,
    sort_label: &str,
    can_post: bool,
    is_signed_in: bool,
) -> String {
    let items: Vec<Value> = comments
        .iter()
        .take(75)
        .map(|c| overlay_comment_json_value(c, uploader_hint))
        .collect();
    json!({
        "sort": sort_label,
        "can_post": can_post,
        "signed_in": is_signed_in,
        "items": items,
    })
    .to_string()
}
