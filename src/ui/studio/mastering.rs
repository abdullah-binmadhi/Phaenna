//! Page 2 — `[2] Quality & GPU`:
//! Left Pane: Target Resolution, Eco/Balanced/Quality/Custom mode pills, 8-preset Profiles dropdown,
//! stretched symmetrical Resource & Thermal Budget bars, and plain-English Picture Enhancement selector.
//! Right Pane: Streamlined 7-Point Picture & Performance Matrix (no overkill dials, no jargon, no Flags)
//! + plain-English Inspector.

use crate::config::{
    CodecPriority, Config, DebandTier, DemuxerCachePreset, DynamicGovernorMode, GlslStageMode,
    GpuScalerMode, HwdecMode, MotionMode, OrganicGrainTier, PerformanceMode, Quality,
    SuperResMode, ToneMapMode, VideoShaderMode,
};
use crate::state::{AppState, ContentProfile, ManualToggle, PlayOptionsHit};
use crate::ui::studio::widgets::{push_line_hit, push_pane_hit, render_inline_pills, section_block};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StudioImpactEstimate {
    pub gpu_pct: u8,
    pub ram_mb: u32,
    pub thermal_pct: u8,
}

/// Deterministic GPU / Unified RAM / Thermal load estimator from active mastering config.
pub fn estimate_mastering_impact(cfg: &Config) -> StudioImpactEstimate {
    let eff = cfg.effective_mastering();
    let is_swift = cfg.performance_mode.is_swift();
    let shader_active = !is_swift && cfg.shader_mode != VideoShaderMode::Off;

    let mut gpu: u16 = if is_swift { 8 } else { 12 };
    if shader_active {
        gpu += match eff.glsl_stage {
            GlslStageMode::Off => 0,
            GlslStageMode::LightCas => 6,
            GlslStageMode::Guided444 => 16,
            GlslStageMode::FullMastering => 26,
        };
        if eff.glsl_stage == GlslStageMode::FullMastering
            && !matches!(cfg.shader_mode, VideoShaderMode::Off | VideoShaderMode::Balanced)
        {
            gpu += match eff.super_res {
                SuperResMode::Off => 0,
                SuperResMode::Auto1080p => 18,
                SuperResMode::Always2x => 30,
            };
            if cfg.shader_mode == VideoShaderMode::NeuralCinema
                && eff.super_res != SuperResMode::Off
            {
                gpu += 6;
            }
        }
        if crate::services::shaders::ssim_downscaler_active_for(
            cfg.shader_mode,
            cfg.performance_mode,
            Some(eff),
        ) {
            gpu += 2;
        }
    }
    gpu += match eff.gpu_scaler {
        GpuScalerMode::Spline36 => 2,
        GpuScalerMode::EwaLanczos => 10,
        GpuScalerMode::EwaLanczosSharp => 16,
    };
    gpu += match eff.deband {
        DebandTier::Off => 0,
        DebandTier::OnePassCool => 6,
        DebandTier::ThreePassStudio => 14,
    };
    gpu += match cfg.motion_mode {
        MotionMode::Off => 0,
        MotionMode::Cadence => {
            if is_swift { 0 } else { 6 }
        }
        MotionMode::Smooth120Hz => {
            if is_swift { 0 } else { 16 }
        }
    };
    let gpu_pct = gpu.min(100) as u8;

    let mut ram_mb: u32 = if is_swift { 146 } else { 220 };
    ram_mb += match eff.demuxer_cache {
        DemuxerCachePreset::Small48M => 64,
        DemuxerCachePreset::Medium160M => 208,
        DemuxerCachePreset::Large512M => 640,
    };
    if shader_active
        && eff.glsl_stage == GlslStageMode::FullMastering
        && eff.super_res == SuperResMode::Always2x
    {
        ram_mb += 280;
    }
    if cfg.audio_multistreams
        && !matches!(
            cfg.performance_mode,
            PerformanceMode::Swift | PerformanceMode::Efficient
        )
    {
        ram_mb += 90;
    }
    if eff.hwdec == HwdecMode::CpuSmoothQueue {
        ram_mb += 128;
    }

    let mut therm: u16 = ((gpu_pct as u16) * 65) / 100;
    therm += match eff.codec_priority.resolve_for_host() {
        CodecPriority::Vp9HwFirst | CodecPriority::AutoSilicon => 4,
        CodecPriority::Av1First => 12,
    };
    match eff.hwdec {
        HwdecMode::Off => therm += 24,
        HwdecMode::CpuSmoothQueue => therm += 14,
        _ => {}
    }
    if eff.hdr_compute_peak {
        therm += 8;
    }
    let thermal_pct = therm.min(100) as u8;

    StudioImpactEstimate {
        gpu_pct,
        ram_mb,
        thermal_pct,
    }
}

fn symmetrical_budget_line(
    label: &str,
    pct: u8,
    bar_w: usize,
    fill_color: Color,
    right_text: &str,
    dim_color: Color,
) -> Line<'static> {
    let clamped = (pct as usize).min(100);
    let filled = ((clamped * bar_w) + 50) / 100;
    let empty = bar_w.saturating_sub(filled);
    Line::from(vec![
        Span::styled(format!(" {label:<13} "), Style::default().fg(dim_color)),
        Span::styled("█".repeat(filled), Style::default().fg(fill_color)),
        Span::styled("░".repeat(empty), Style::default().fg(Color::Rgb(54, 62, 82))),
        Span::styled(
            format!("  {right_text}"),
            Style::default().fg(fill_color).add_modifier(Modifier::BOLD),
        ),
    ])
}

pub fn render_mastering_page(frame: &mut Frame, area: Rect, state: &mut AppState) {
    if area.width < 34 || area.height < 12 {
        return;
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(area);

    render_quality_and_mode_pane(frame, cols[0], state);
    render_tuning_matrix_pane(frame, cols[1], state);

    if state.studio.profile_dropdown_open {
        render_profile_dropdown(frame, area, cols[0], state);
    }
    if state.studio.hwdec_dropdown_open {
        render_hwdec_dropdown(frame, area, cols[0], state);
    }
    if state.studio.hwdec_guide_open {
        render_hwdec_guide_popup(frame, area, state);
    }
}

fn render_quality_and_mode_pane(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let focused = state.studio.pane_focus == 0;
    let blk = section_block(" Quality, Mode & Enhancement ", focused, &theme);
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    push_pane_hit(&mut state.live_playback.play_hitboxes, area, 0);
    if inner.width < 22 || inner.height < 10 {
        return;
    }

    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);
    let coral = Color::Rgb(248, 113, 113);
    let cyan = Color::Rgb(56, 189, 248);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // 0: Target Resolution
            Constraint::Length(1), // 1: Spacer
            Constraint::Length(1), // 2: Mode pills (Eco / Balanced / Quality / Custom)
            Constraint::Length(1), // 3: Profiles Dropdown trigger
            Constraint::Length(1), // 4: Decode Recipe Dropdown + [ ! ] Guide button
            Constraint::Length(1), // 5: GPU Backend / Wayland Safety pills
            Constraint::Length(4), // 6: Stretched symmetrical Resource & Thermal Budget
            Constraint::Length(1), // 7: Spacer
            Constraint::Min(5),    // 8: Picture Enhancement (Shaders)
        ])
        .split(inner);

    let hits = &mut state.live_playback.play_hitboxes;
    let is_swift = state.config.performance_mode.is_swift();
    let swift_col = Color::Rgb(34, 211, 238);
    let active_h = if state.live_playback.current_stream_height > 0 {
        state.live_playback.current_stream_height
    } else {
        state.live_playback.swift_target_height
    };
    let buffering_alert =
        state.live_playback.paused_for_cache || state.live_playback.stall_count > 0;
    let at_swift_floor = is_swift && active_h > 0 && active_h <= 720;

    // 0: Target Resolution
    let res_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(rows[0]);
    if is_swift || buffering_alert {
        let cap_lbl = if is_swift {
            format!(" Target Resolution (Swift: {active_h}p) ")
        } else {
            " Target Resolution ".to_string()
        };
        let btn_lbl = if res_rows[0].width >= 50 {
            "[ Reduce Resolution ]"
        } else {
            "[ Reduce Res ]"
        };
        let btn_style = if at_swift_floor {
            Style::default().fg(theme.text_dim)
        } else if buffering_alert {
            Style::default().fg(amber).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(swift_col).add_modifier(Modifier::BOLD)
        };
        let prefix_len = cap_lbl.chars().count() as u16;
        let btn_len = btn_lbl.chars().count() as u16;
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    cap_lbl,
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(btn_lbl, btn_style),
            ])),
            res_rows[0],
        );
        if prefix_len < res_rows[0].width {
            hits.push((
                Rect::new(
                    res_rows[0].x + prefix_len,
                    res_rows[0].y,
                    btn_len.min(res_rows[0].width - prefix_len),
                    1,
                ),
                PlayOptionsHit::ReduceResolution,
            ));
        }
    } else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Target Resolution",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ))),
            res_rows[0],
        );
    }
    let q_pills: Vec<(String, Style, PlayOptionsHit)> = Quality::ALL
        .iter()
        .enumerate()
        .map(|(idx, q)| {
            let active = if is_swift {
                *q == Quality::Best
            } else {
                state.play_quality_idx == idx
            };
            let lbl = match q {
                Quality::Best => "Auto",
                Quality::P2160 => "4K",
                Quality::P1440 => "1440p",
                Quality::P1080 => "1080p",
                Quality::P720 => "720p",
                Quality::P480 => "480p",
                Quality::P360 => "360p",
                Quality::AudioOnly => "Audio",
            };
            (
                if active { format!("[{lbl}]") } else { format!(" {lbl} ") },
                if active {
                    Style::default()
                        .fg(if is_swift { swift_col } else { emerald })
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                },
                PlayOptionsHit::SelectQuality(idx),
            )
        })
        .collect();
    render_inline_pills(frame, res_rows[1], Some((" ", Style::default())), &q_pills, hits);

    // 2: Performance Mode pills
    let modes = [
        (PerformanceMode::Swift, "Swift", swift_col),
        (PerformanceMode::Efficient, "Eco", emerald),
        (PerformanceMode::Balanced, "Balanced", cyan),
        (PerformanceMode::Quality, "Quality", amber),
        (PerformanceMode::Manual, "Custom", theme.primary),
    ];
    let mode_pills: Vec<(String, Style, PlayOptionsHit)> = modes
        .iter()
        .map(|(m, lbl, col)| {
            let active = state.config.performance_mode == *m;
            (
                if active { format!("[{lbl}]") } else { format!(" {lbl} ") },
                if active {
                    Style::default().fg(*col).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                },
                PlayOptionsHit::SetPerformanceMode(*m),
            )
        })
        .collect();
    render_inline_pills(
        frame,
        rows[2],
        Some((" Mode:    ", Style::default().fg(theme.text_dim))),
        &mode_pills,
        hits,
    );

    // 3: Profiles Dropdown trigger
    let prof_pills = if is_swift {
        [(
            "[ Locked by Swift ]".to_string(),
            Style::default().fg(theme.text_dim),
            PlayOptionsHit::ToggleProfileDropdown,
        )]
    } else {
        let prof_label = state
            .studio
            .active_profile
            .map(|p| p.label())
            .unwrap_or("Choose a Content Profile");
        let prof_arrow = if state.studio.profile_dropdown_open { "▴" } else { "▾" };
        [(
            format!("[ {prof_label} {prof_arrow} ]"),
            Style::default()
                .fg(if state.studio.profile_dropdown_open { emerald } else { cyan })
                .add_modifier(Modifier::BOLD),
            PlayOptionsHit::ToggleProfileDropdown,
        )]
    };
    render_inline_pills(
        frame,
        rows[3],
        Some((" Profile: ", Style::default().fg(theme.text_dim))),
        &prof_pills,
        hits,
    );

    // 4: Decode Recipe Dropdown + [ ! ] Plain-English Guide button
    let dec_pills = if is_swift {
        [
            (
                "[ Auto Zero-Copy (Swift) ]".to_string(),
                Style::default().fg(theme.text_dim),
                PlayOptionsHit::ToggleHwdecDropdown,
            ),
            (
                "[ ! ]".to_string(),
                Style::default()
                    .fg(if state.studio.hwdec_guide_open { emerald } else { amber })
                    .add_modifier(Modifier::BOLD),
                PlayOptionsHit::ToggleHwdecGuide,
            ),
        ]
    } else {
        let active_hwdec = state.config.effective_mastering().hwdec;
        let dec_arrow = if state.studio.hwdec_dropdown_open { "▴" } else { "▾" };
        [
            (
                format!("[ {} {dec_arrow} ]", active_hwdec.label()),
                Style::default()
                    .fg(if state.studio.hwdec_dropdown_open { emerald } else { cyan })
                    .add_modifier(Modifier::BOLD),
                PlayOptionsHit::ToggleHwdecDropdown,
            ),
            (
                "[ ! ]".to_string(),
                Style::default()
                    .fg(if state.studio.hwdec_guide_open { emerald } else { amber })
                    .add_modifier(Modifier::BOLD),
                PlayOptionsHit::ToggleHwdecGuide,
            ),
        ]
    };
    render_inline_pills(
        frame,
        rows[4],
        Some((" Decode:  ", Style::default().fg(theme.text_dim))),
        &dec_pills,
        hits,
    );

    // 5: GPU Backend / Wayland Safety pills (persistent in config.toml)
    let gpu_pills: Vec<(String, Style, PlayOptionsHit)> =
        crate::config::GpuBackendPreference::ALL
            .iter()
            .map(|pref| {
                let active = state.config.gpu_backend == *pref;
                let lbl = if rows[5].width >= 56 {
                    pref.label()
                } else {
                    pref.short_label()
                };
                (
                    if active {
                        format!("[{lbl}]")
                    } else {
                        format!(" {lbl} ")
                    },
                    if active {
                        Style::default()
                            .fg(if *pref == crate::config::GpuBackendPreference::SafeWayland {
                                amber
                            } else {
                                emerald
                            })
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                    PlayOptionsHit::SetGpuBackend(*pref),
                )
            })
            .collect();
    render_inline_pills(
        frame,
        rows[5],
        Some((" GPU API: ", Style::default().fg(theme.text_dim))),
        &gpu_pills,
        hits,
    );

    // 6: Stretched Symmetrical Resource & Thermal Budget
    let impact = estimate_mastering_impact(&state.config);
    let b_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(rows[6]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " Resource & Thermal Budget",
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        ))),
        b_rows[0],
    );
    let bar_w = (rows[6].width as usize).saturating_sub(33).max(10);
    let gpu_col = if impact.gpu_pct >= 75 {
        coral
    } else if impact.gpu_pct >= 45 {
        amber
    } else {
        emerald
    };
    let ram_pct = ((impact.ram_mb as f32 / 1024.0) * 100.0).clamp(6.0, 100.0) as u8;
    let ram_col = if impact.ram_mb >= 700 { amber } else { cyan };
    let (therm_lbl, therm_col) = if impact.thermal_pct <= 25 {
        ("Cool", emerald)
    } else if impact.thermal_pct <= 55 {
        ("Balanced", amber)
    } else {
        ("Warm", coral)
    };
    frame.render_widget(
        Paragraph::new(symmetrical_budget_line(
            "Graphics Load",
            impact.gpu_pct,
            bar_w,
            gpu_col,
            &format!("{}%", impact.gpu_pct),
            theme.text_dim,
        )),
        b_rows[1],
    );
    frame.render_widget(
        Paragraph::new(symmetrical_budget_line(
            "Memory Usage",
            ram_pct,
            bar_w,
            ram_col,
            &format!("~{} MB", impact.ram_mb),
            theme.text_dim,
        )),
        b_rows[2],
    );
    frame.render_widget(
        Paragraph::new(symmetrical_budget_line(
            "Heat & Fans",
            impact.thermal_pct,
            bar_w,
            therm_col,
            &format!("{}% · {}", impact.thermal_pct, therm_lbl),
            theme.text_dim,
        )),
        b_rows[3],
    );

    // 8: Picture Enhancement (Shaders)
    let sh_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(4)])
        .split(rows[8]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            if is_swift {
                " Picture Enhancement (Locked by Swift)"
            } else {
                " Picture Enhancement (Live)"
            },
            Style::default()
                .fg(if is_swift { theme.text_dim } else { theme.accent })
                .add_modifier(Modifier::BOLD),
        ))),
        sh_rows[0],
    );
    let shaders = [
        (VideoShaderMode::Reference4K, "Reference 4K", "Crisp 4K + SSIM · Natural EQ"),
        (VideoShaderMode::NeuralCinema, "Neural Upscale", "ArtCNN FP16 + SSIM · Cinema EQ"),
        (VideoShaderMode::Anime4K, "Anime Clarity", "Line restore + SSIM · Vivid EQ"),
        (VideoShaderMode::Balanced, "Balanced Clean", "Deblock + SSIM · Neutral EQ"),
        (VideoShaderMode::Off, "Original (Off)", "Unprocessed native · Neutral"),
    ];
    let mut sh_lines = Vec::new();
    for (idx, (mode, name, desc)) in shaders.iter().enumerate() {
        if idx >= sh_rows[1].height as usize {
            break;
        }
        let active = if is_swift {
            *mode == VideoShaderMode::Off
        } else {
            state.config.shader_mode == *mode
        };
        let name_st = if active {
            Style::default()
                .fg(if is_swift { swift_col } else { theme.primary })
                .add_modifier(Modifier::BOLD)
        } else if is_swift {
            Style::default().fg(theme.text_dim)
        } else {
            Style::default().fg(theme.text)
        };
        push_line_hit(hits, sh_rows[1], idx as u16, PlayOptionsHit::SelectShader(*mode));
        sh_lines.push(Line::from(vec![
            Span::styled(if active { " ▸ " } else { "   " }, name_st),
            Span::styled(format!("{name:<16}"), name_st),
            Span::styled("│ ", Style::default().fg(theme.divider)),
            Span::styled(*desc, Style::default().fg(theme.text_dim)),
        ]));
    }
    frame.render_widget(Paragraph::new(sh_lines), sh_rows[1]);
}

fn render_tuning_matrix_pane(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let focused = state.studio.pane_focus == 1;
    let blk = section_block(" Picture & Performance Tuning ", focused, &theme);
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    push_pane_hit(&mut state.live_playback.play_hitboxes, area, 1);
    if inner.width < 24 || inner.height < 10 {
        return;
    }

    let eff = state.config.effective_mastering();
    let toggles = ManualToggle::STREAMLINED_7;
    let cur = state.manual_mastering_cursor.min(toggles.len().saturating_sub(1));

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(toggles.len() as u16 + 1), // 0: 7-point matrix
            Constraint::Length(1),                        // 1: Divider
            Constraint::Min(4),                           // 2: Plain-English Inspector
        ])
        .split(inner);

    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);
    let cyan = Color::Rgb(56, 189, 248);
    let hits = &mut state.live_playback.play_hitboxes;

    let mut m_lines = Vec::new();
    for (idx, toggle) in toggles.iter().enumerate() {
        let is_sel = focused && idx == cur;
        let (name, val, val_col, load_dots) = match toggle {
            ManualToggle::SuperRes => {
                let (v, c, d) = match eff.super_res {
                    SuperResMode::Off => ("Off (Native)", theme.text_dim, 0),
                    SuperResMode::Auto1080p => ("Smart (≤1080p only)", emerald, 1),
                    SuperResMode::Always2x => ("Always On (Heavy)", amber, 2),
                };
                ("1080p Upscaling", v, c, d)
            }
            ManualToggle::GovernorMode => {
                let (v, c, d) = match eff.governor_mode {
                    DynamicGovernorMode::CoolGuard => ("Always Cool", emerald, 0),
                    DynamicGovernorMode::Auto => ("Auto (Battery Aware)", cyan, 1),
                    DynamicGovernorMode::MaxLocked | DynamicGovernorMode::Off => {
                        ("Off (Full Speed)", amber, 2)
                    }
                };
                ("Auto Cool Guard", v, c, d)
            }
            ManualToggle::GlslStage => {
                let (v, c, d) = match eff.glsl_stage {
                    GlslStageMode::Off => ("Off", theme.text_dim, 0),
                    GlslStageMode::LightCas => ("Light Sharpen", emerald, 1),
                    GlslStageMode::Guided444 => ("Clean Color + Anti-Banding", cyan, 1),
                    GlslStageMode::FullMastering => ("Full Clarity + Anti-Banding", amber, 2),
                };
                ("Color & Banding", v, c, d)
            }
            ManualToggle::ToneMap => {
                let (v, c) = match eff.tone_map {
                    ToneMapMode::Spline => ("Natural (Spline)", emerald),
                    ToneMapMode::Bt2446a => ("Vivid Cinema", cyan),
                    ToneMapMode::St2094_40 => ("Dynamic HDR", amber),
                };
                ("HDR Tone Mapping", v, c, 1)
            }
            ManualToggle::Motion => {
                let (v, c, d) = match state.config.motion_mode {
                    MotionMode::Off => ("Off (Native FPS)", theme.text_dim, 0),
                    MotionMode::Cadence => ("Match Display", emerald, 1),
                    MotionMode::Smooth120Hz => ("Ultra Smooth 120Hz", amber, 2),
                };
                ("Smooth Motion", v, c, d)
            }
            ManualToggle::OrganicGrain => {
                let (v, c, d) = match eff.organic_grain {
                    OrganicGrainTier::Off => ("Off", theme.text_dim, 0),
                    OrganicGrainTier::Subtle => ("Subtle Texture", emerald, 1),
                    OrganicGrainTier::Cinema => ("Cinema Texture", cyan, 1),
                };
                ("Film Texture", v, c, d)
            }
            ManualToggle::DemuxerCache => {
                let (v, c, d) = match eff.demuxer_cache {
                    DemuxerCachePreset::Small48M => ("Light (48 MB)", emerald, 0),
                    DemuxerCachePreset::Medium160M => ("Balanced (160 MB)", cyan, 1),
                    DemuxerCachePreset::Large512M => ("Large (512 MB)", amber, 2),
                };
                ("Video Buffer", v, c, d)
            }
            _ => ("Setting", "Auto", theme.text_dim, 0),
        };

        push_line_hit(hits, rows[0], idx as u16, PlayOptionsHit::ToggleManual(*toggle));

        let name_st = if is_sel {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let dots = match load_dots {
            0 => ("●○○", emerald),
            1 => ("●●○", cyan),
            _ => ("●●●", amber),
        };
        let val_w = (rows[0].width as usize).saturating_sub(28).max(12);
        m_lines.push(Line::from(vec![
            Span::styled(if is_sel { " ▸ " } else { "   " }, name_st),
            Span::styled(format!("{name:<17}"), name_st),
            Span::styled("│ ", Style::default().fg(theme.divider)),
            Span::styled(
                format!("{:<width$}", crate::ui::bidi::truncate_to_width(val, val_w), width = val_w),
                Style::default().fg(val_col).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {}", dots.0), Style::default().fg(dots.1)),
        ]));
    }
    frame.render_widget(Paragraph::new(m_lines), rows[0]);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(rows[1].width as usize),
            Style::default().fg(theme.divider),
        ))),
        rows[1],
    );

    // Plain-English Inspector
    let active_toggle = toggles[cur];
    let (insp_title, insp_body) = match active_toggle {
        ManualToggle::SuperRes => (
            "1080p Upscaling",
            "Sharpens 720p and 1080p videos to look crisp on 2K/4K screens without wasting GPU power on native 4K streams.",
        ),
        ManualToggle::GovernorMode => (
            "Auto Cool Guard",
            "Automatically dials back heavy picture effects when running on battery or if your laptop gets warm.",
        ),
        ManualToggle::GlslStage => (
            "Color & Anti-Banding",
            "Cleans up YouTube color compression and removes blocky banding in dark scenes using a fast single-pass filter.",
        ),
        ManualToggle::ToneMap => (
            "HDR Tone Mapping",
            "Controls how bright HDR highlights and dark shadows map onto your monitor. Natural is balanced for most screens.",
        ),
        ManualToggle::Motion => (
            "Smooth Motion",
            "Match Display eliminates 24fps film judder on 60Hz/120Hz screens. Ultra Smooth blends extra frames at higher GPU load.",
        ),
        ManualToggle::OrganicGrain => (
            "Film Texture",
            "Adds ultra-subtle natural grain to mask flat YouTube compression blocks in dark gradients.",
        ),
        ManualToggle::DemuxerCache => (
            "Video Buffer Size",
            "How much video stays cached in memory for instant rewinding and smooth playback on bumpy Wi-Fi.",
        ),
        _ => ("Tuning", "Click any setting above to adjust."),
    };
    let insp_lines = vec![
        Line::from(Span::styled(
            format!(" {insp_title}"),
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            format!(" {insp_body}"),
            Style::default().fg(theme.text),
        )),
        Line::from(""),
        Line::from(Span::styled(
            format!(
                " Active Decoding: {} — click [ ! ] next to Decode for a plain-English guide.",
                eff.hwdec.label()
            ),
            Style::default().fg(theme.text_dim),
        )),
    ];
    frame.render_widget(Paragraph::new(insp_lines).wrap(Wrap { trim: false }), rows[2]);
}

fn render_profile_dropdown(frame: &mut Frame, canvas: Rect, pane: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let profiles = ContentProfile::ALL;
    let pop_w = 30u16.min(pane.width.saturating_sub(2)).max(24);
    let pop_h = (profiles.len() as u16 + 2)
        .min(canvas.height.saturating_sub(2))
        .max(6);
    let max_x = canvas.x + canvas.width.saturating_sub(pop_w);
    let max_y = canvas.y + canvas.height.saturating_sub(pop_h);
    let pop_x = (pane.x + 10).min(max_x);
    let pop_y = (pane.y + 6).min(max_y);
    let pop_rect = Rect::new(pop_x, pop_y, pop_w, pop_h);

    frame.render_widget(Clear, pop_rect);
    let blk = Block::default()
        .title(Span::styled(
            " ◈ Content Profiles ",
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

    state
        .live_playback
        .play_hitboxes
        .push((canvas, PlayOptionsHit::CloseProfileDropdown));
    state
        .live_playback
        .play_hitboxes
        .push((pop_rect, PlayOptionsHit::SubLangDropdownNoop));

    let visible = inner.height as usize;
    let cur = state.studio.profile_dropdown_cursor.min(profiles.len().saturating_sub(1));
    let scroll = if cur >= visible && visible > 0 {
        cur + 1 - visible
    } else {
        0
    };
    let mut lines = Vec::new();
    for (vis_idx, (i, prof)) in profiles
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible)
        .enumerate()
    {
        let is_cur = i == cur;
        let is_active = state.studio.active_profile == Some(*prof);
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
        state.live_playback.play_hitboxes.push((
            Rect::new(inner.x, row_y, inner.width, 1),
            PlayOptionsHit::ApplyContentProfile(*prof),
        ));
        lines.push(Line::from(vec![
            Span::styled(marker, style),
            Span::styled(prof.label(), style),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_hwdec_dropdown(frame: &mut Frame, canvas: Rect, pane: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let recipes = HwdecMode::ALL;
    let active_mode = state.config.effective_mastering().hwdec;
    let pop_w = 30u16.min(pane.width.saturating_sub(2)).max(24);
    let pop_h = (recipes.len() as u16 + 2)
        .min(canvas.height.saturating_sub(2))
        .max(5);
    let max_x = canvas.x + canvas.width.saturating_sub(pop_w);
    let max_y = canvas.y + canvas.height.saturating_sub(pop_h);
    let pop_x = (pane.x + 10).min(max_x);
    let pop_y = (pane.y + 7).min(max_y);
    let pop_rect = Rect::new(pop_x, pop_y, pop_w, pop_h);

    frame.render_widget(Clear, pop_rect);
    let blk = Block::default()
        .title(Span::styled(
            " ◈ Decoding Recipes ",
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

    state
        .live_playback
        .play_hitboxes
        .push((canvas, PlayOptionsHit::CloseHwdecDropdown));
    state
        .live_playback
        .play_hitboxes
        .push((pop_rect, PlayOptionsHit::SubLangDropdownNoop));

    let visible = inner.height as usize;
    let cur = state.studio.hwdec_dropdown_cursor.min(recipes.len().saturating_sub(1));
    let mut lines = Vec::new();
    for (vis_idx, (i, mode)) in recipes.iter().enumerate().take(visible).enumerate() {
        let is_cur = i == cur;
        let is_active = active_mode == *mode;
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
        state.live_playback.play_hitboxes.push((
            Rect::new(inner.x, row_y, inner.width, 1),
            PlayOptionsHit::ApplyHwdecMode(*mode),
        ));
        lines.push(Line::from(vec![
            Span::styled(marker, style),
            Span::styled(mode.label(), style),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_hwdec_guide_popup(frame: &mut Frame, canvas: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);
    let coral = Color::Rgb(248, 113, 113);
    let cyan = Color::Rgb(56, 189, 248);

    let max_w = canvas.width.saturating_sub(4).max(canvas.width.min(16));
    let pop_w = 72u16.min(max_w).max(36u16.min(max_w)).min(canvas.width);
    let max_h = canvas.height.saturating_sub(2).max(canvas.height.min(6));
    let pop_h = 24u16.min(max_h).max(12u16.min(max_h)).min(canvas.height);
    if pop_w < 12 || pop_h < 4 {
        return;
    }
    let pop_x = canvas.x + canvas.width.saturating_sub(pop_w) / 2;
    let pop_y = canvas.y + canvas.height.saturating_sub(pop_h) / 2;
    let pop_rect = Rect::new(pop_x, pop_y, pop_w, pop_h);

    frame.render_widget(Clear, pop_rect);
    let blk = Block::default()
        .title(Span::styled(
            " ! Video Decoding Guide ",
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(amber));
    let inner = blk.inner(pop_rect);
    frame.render_widget(blk, pop_rect);

    state
        .live_playback
        .play_hitboxes
        .push((canvas, PlayOptionsHit::CloseHwdecGuide));
    state
        .live_playback
        .play_hitboxes
        .push((pop_rect, PlayOptionsHit::SubLangDropdownNoop));

    let body_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(1)])
        .split(inner);

    let guide_lines = vec![
        Line::from(Span::styled(
            " What Each Option Does:",
            Style::default().fg(cyan).add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("  • Auto Optimal: ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Best for almost everyone. Picks your built-in video chip for cool battery life, or a smooth pre-load buffer if your computer plays video on its main processor.",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(vec![
            Span::styled("  • Full GPU (Vulkan First): ", Style::default().fg(cyan).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Tries your graphics card's newest video engine first. Great on modern desktop PCs; safely falls back if not supported.",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(vec![
            Span::styled("  • Safe Compatibility: ", Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Uses a strict, well-tested safe mode. Pick this if you ever see green flashes, black screens, or glitches.",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(vec![
            Span::styled("  • Smooth CPU Queue: ", Style::default().fg(amber).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Plays video on your main processor while quietly preparing a few frames ahead so busy scenes do not stutter.",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(vec![
            Span::styled("  • Exact CPU (Reference): ", Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Zero-shortcut processor playback for exact reference viewing. Uses the most battery and heat.",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            " What NOT To Do (Prevent Problems):",
            Style::default().fg(coral).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "  ✗ Don't leave Exact CPU on while on battery — 4K videos will warm up fans and drain battery faster.",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "  ✗ Don't keep Full GPU on if a video flickers or turns green — switch back to Auto Optimal or Safe Compatibility.",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "  ✗ If Auto Optimal already plays smoothly, leave it alone — it adjusts automatically to your computer.",
            Style::default().fg(theme.text),
        )),
    ];
    frame.render_widget(
        Paragraph::new(guide_lines).wrap(Wrap { trim: false }),
        body_rows[0],
    );

    let close_rect = body_rows[1];
    state
        .live_playback
        .play_hitboxes
        .push((close_rect, PlayOptionsHit::CloseHwdecGuide));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "[ Close ]",
                Style::default().fg(amber).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  Press Esc or click anywhere outside to dismiss",
                Style::default().fg(theme.text_dim),
            ),
        ]))
        .alignment(Alignment::Center),
        close_rect,
    );
}
