//! Lite Playback Studio (`p` in Lite mode):
//! Single-page, jargon-free presets (Eco / Balanced / Quality) with stretched symmetrical
//! Thermal & Resource Budget bars, Resolution selector, Subtitles, and an EQ Presets dropdown.

use crate::api::subtitles::subtitle_language_name;
use crate::config::{AudioEqPreset, PerformanceMode, Quality};
use crate::state::{play_options_modal_rect_for, AppState, PlayOptionsHit};
use crate::ui::studio::captions::render_sub_lang_dropdown;
use crate::ui::studio::mastering::estimate_mastering_impact;
use crate::ui::studio::widgets::{push_line_hit, render_inline_pills};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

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
        Span::styled(format!(" {label:<14} "), Style::default().fg(dim_color)),
        Span::styled("█".repeat(filled), Style::default().fg(fill_color)),
        Span::styled("░".repeat(empty), Style::default().fg(Color::Rgb(54, 62, 82))),
        Span::styled(
            format!("  {right_text}"),
            Style::default().fg(fill_color).add_modifier(Modifier::BOLD),
        ),
    ])
}

fn plain_eq_desc(preset: AudioEqPreset) -> &'static str {
    match preset {
        AudioEqPreset::Flat => "Natural original sound",
        AudioEqPreset::VoiceClarity => "Clearer speech & dialogue",
        AudioEqPreset::Podcast => "Warm, upfront voices",
        AudioEqPreset::BassBoost => "Deeper punchy bass",
        AudioEqPreset::DeepSub => "Extra low-end rumble",
        AudioEqPreset::TrebleCrisp => "Brighter, sharper detail",
        AudioEqPreset::Rock => "Punchy guitars & drums",
        AudioEqPreset::Electronic => "Tight bass & crisp highs",
        AudioEqPreset::Acoustic => "Natural instruments & vocals",
        AudioEqPreset::Jazz => "Smooth mids & warm tone",
        AudioEqPreset::Cinema => "Rich movie theatre sound",
        AudioEqPreset::LateNight => "Gentle, balanced volume",
        _ => "Custom sound profile",
    }
}

pub fn render_lite_studio_modal(frame: &mut Frame, state: &mut AppState) {
    state.live_playback.play_hitboxes.clear();
    let theme = *state.base_theme();
    let frame_area = frame.area();
    let area = play_options_modal_rect_for(frame_area, state.config.modal_proportion, true);

    frame.render_widget(Clear, area);

    let outer = Block::default()
        .title(Span::styled(
            " ◈ PLAYBACK PRESETS (SPROUT) ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    let inner = outer.inner(area).inner(Margin {
        horizontal: 2,
        vertical: if area.height >= 23 { 1 } else { 0 },
    });
    frame.render_widget(outer, area);
    if inner.width < 20 || inner.height < 10 {
        return;
    }

    let compact_v = inner.height <= 21;
    let sec_h = if compact_v { 2 } else { 3 };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(sec_h), // 0: Performance presets
            Constraint::Length(5),     // 1: Stretched symmetrical Thermal & Resource Budget
            Constraint::Length(sec_h), // 2: Resolution selector
            Constraint::Length(sec_h), // 3: Subtitles
            Constraint::Length(3),     // 4: Sound & EQ Presets
            Constraint::Length(2),     // 5: Video Backend (GPU API / Safe Wayland)
            Constraint::Min(0),        // 6: Spacer
            Constraint::Length(1),     // 7: Footer hints
        ])
        .split(inner);

    let pill_style = |active: bool, accent: Color| -> Style {
        if active {
            Style::default().fg(accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        }
    };
    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);
    let coral = Color::Rgb(248, 113, 113);
    let cyan = Color::Rgb(56, 189, 248);
    let mut hits: Vec<(Rect, PlayOptionsHit)> = Vec::new();

    // 1. Performance Preset Row (Eco / Balanced / Quality)
    let preset_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)])
        .split(rows[0]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Playback Mode",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ))),
        preset_rows[0],
    );
    let swift_col = Color::Rgb(34, 211, 238);
    let is_swift = state.config.performance_mode.is_swift();
    let mode_pills = [
        (
            "[0 Swift (Fastest)]".to_string(),
            pill_style(is_swift, swift_col),
            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Swift),
        ),
        (
            "[1 Eco (Cool)]".to_string(),
            pill_style(state.config.performance_mode == PerformanceMode::Efficient, emerald),
            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Efficient),
        ),
        (
            "[2 Balanced]".to_string(),
            pill_style(
                matches!(
                    state.config.performance_mode,
                    PerformanceMode::Balanced | PerformanceMode::Manual
                ),
                theme.primary,
            ),
            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Balanced),
        ),
        (
            "[3 Quality]".to_string(),
            pill_style(state.config.performance_mode == PerformanceMode::Quality, amber),
            PlayOptionsHit::SetPerformanceMode(PerformanceMode::Quality),
        ),
    ];
    render_inline_pills(frame, preset_rows[1], None, &mode_pills, &mut hits);

    // 2. Stretched Symmetrical Thermal & Resource Budget Graph
    let impact = estimate_mastering_impact(&state.config);
    let budget_blk = Block::default()
        .title(Span::styled(
            " Thermal & Resource Budget ",
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let budget_inner = budget_blk.inner(rows[1]);
    frame.render_widget(budget_blk, rows[1]);

    let b_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(budget_inner);

    // Fixed identical bar width across all 3 rows so left & right edges align symmetrically
    // 16 cols left label + 2 cols gap + 18 cols right readout = 36 cols reserved
    let bar_w = (budget_inner.width as usize).saturating_sub(36).max(12);

    let gpu_color = if impact.gpu_pct >= 75 {
        coral
    } else if impact.gpu_pct >= 45 {
        amber
    } else {
        emerald
    };
    let ram_pct = ((impact.ram_mb as f32 / 1024.0) * 100.0).clamp(6.0, 100.0) as u8;
    let ram_color = if impact.ram_mb >= 700 { amber } else { cyan };
    let (therm_label, therm_color) = if impact.thermal_pct <= 25 {
        ("Cool & Quiet", emerald)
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
            gpu_color,
            &format!("{}%", impact.gpu_pct),
            theme.text_dim,
        )),
        b_rows[0],
    );
    frame.render_widget(
        Paragraph::new(symmetrical_budget_line(
            "Memory Usage",
            ram_pct,
            bar_w,
            ram_color,
            &format!("~{} MB", impact.ram_mb),
            theme.text_dim,
        )),
        b_rows[1],
    );
    frame.render_widget(
        Paragraph::new(symmetrical_budget_line(
            "Heat & Fans",
            impact.thermal_pct,
            bar_w,
            therm_color,
            &format!("{}% · {}", impact.thermal_pct, therm_label),
            theme.text_dim,
        )),
        b_rows[2],
    );

    // 3. Resolution Selector
    let res_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)])
        .split(rows[2]);
    let active_h = if state.live_playback.current_stream_height > 0 {
        state.live_playback.current_stream_height
    } else {
        state.live_playback.swift_target_height
    };
    let buffering_alert =
        state.live_playback.paused_for_cache || state.live_playback.stall_count > 0;
    let at_swift_floor = is_swift && active_h > 0 && active_h <= 720;
    if is_swift || buffering_alert {
        let hdr = if is_swift {
            format!("Video Resolution (Swift: {active_h}p) ")
        } else {
            "Video Resolution ".to_string()
        };
        let btn_lbl = "[ Reduce Resolution ]";
        let btn_style = if at_swift_floor {
            Style::default().fg(theme.text_dim)
        } else if buffering_alert {
            Style::default().fg(amber).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(swift_col).add_modifier(Modifier::BOLD)
        };
        let prefix_len = hdr.chars().count() as u16;
        let btn_len = btn_lbl.chars().count() as u16;
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    hdr,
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
                "Video Resolution",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ))),
            res_rows[0],
        );
    }
    let q_pills: Vec<(String, Style, PlayOptionsHit)> = Quality::ALL
        .iter()
        .enumerate()
        .map(|(idx, q)| {
            let lbl = match q {
                Quality::Best => "[Auto]",
                Quality::P2160 => "[4K]",
                Quality::P1440 => "[1440p]",
                Quality::P1080 => "[1080p]",
                Quality::P720 => "[720p]",
                Quality::P480 => "[480p]",
                Quality::P360 => "[360p]",
                Quality::AudioOnly => "[Audio]",
            };
            let active = if is_swift {
                *q == Quality::Best
            } else {
                state.play_quality_idx == idx
            };
            (
                lbl.to_string(),
                pill_style(active, if is_swift { swift_col } else { emerald }),
                PlayOptionsHit::SelectQuality(idx),
            )
        })
        .collect();
    render_inline_pills(frame, res_rows[1], None, &q_pills, &mut hits);

    // 4. Subtitles
    let sub_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)])
        .split(rows[3]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Subtitles",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ))),
        sub_rows[0],
    );
    let sub_lang_name = subtitle_language_name(&state.config.default_sub_lang);
    let sub_pills = [
        (
            if state.config.subtitles_enabled {
                "[Subtitles: ON]".to_string()
            } else {
                "[Subtitles: OFF]".to_string()
            },
            pill_style(state.config.subtitles_enabled, emerald),
            PlayOptionsHit::ToggleSubtitles,
        ),
        (
            format!("[Language: {sub_lang_name} ▾]"),
            pill_style(state.studio.sub_lang_dropdown_open, theme.primary),
            PlayOptionsHit::ToggleSubLangDropdown,
        ),
    ];
    render_inline_pills(frame, sub_rows[1], None, &sub_pills, &mut hits);

    // 5. Sound & EQ Presets
    let eq_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)])
        .split(rows[4]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Sound & EQ Presets",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ))),
        eq_rows[0],
    );
    let eq_pills = [
        (
            format!("[EQ Preset: {} ▾]", state.config.audio_eq_preset.label()),
            pill_style(
                state.studio.eq_dropdown_open || state.config.audio_eq_preset != AudioEqPreset::Flat,
                cyan,
            ),
            PlayOptionsHit::ToggleEqDropdown,
        ),
        (
            if state.config.audio_loudnorm {
                "[Night Audio: ON]".to_string()
            } else {
                "[Night Audio: OFF]".to_string()
            },
            pill_style(state.config.audio_loudnorm, emerald),
            PlayOptionsHit::ToggleLoudnorm,
        ),
    ];
    render_inline_pills(frame, eq_rows[1], None, &eq_pills, &mut hits);
    push_line_hit(&mut hits, eq_rows[2], 0, PlayOptionsHit::ToggleEqDropdown);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(
                "{} · Night Audio evens out loud effects & quiet voices.",
                plain_eq_desc(state.config.audio_eq_preset)
            ),
            Style::default().fg(theme.text_dim),
        ))),
        eq_rows[2],
    );

    // 6. Video Backend (GPU API / Wayland Safety)
    let gpu_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(rows[5]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Video Backend (GPU API)",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ))),
        gpu_rows[0],
    );
    let gpu_pills: Vec<(String, Style, PlayOptionsHit)> =
        crate::config::GpuBackendPreference::ALL
            .iter()
            .map(|pref| {
                let active = state.config.gpu_backend == *pref;
                let lbl = if gpu_rows[1].width >= 44 {
                    pref.label()
                } else {
                    pref.short_label()
                };
                (
                    format!("[{lbl}]"),
                    pill_style(
                        active,
                        if *pref == crate::config::GpuBackendPreference::SafeWayland {
                            amber
                        } else {
                            emerald
                        },
                    ),
                    PlayOptionsHit::SetGpuBackend(*pref),
                )
            })
            .collect();
    render_inline_pills(frame, gpu_rows[1], None, &gpu_pills, &mut hits);

    // 7. Footer (auto-fits width so [Esc] Close is never clipped)
    let footer_spans = if rows[7].width >= 76 {
        vec![
            Span::styled("[0-3] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Mode · ", Style::default().fg(theme.text_dim)),
            Span::styled("[←/→] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Res · ", Style::default().fg(theme.text_dim)),
            Span::styled("[c] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Subs · ", Style::default().fg(theme.text_dim)),
            Span::styled("[e] ", Style::default().fg(cyan).add_modifier(Modifier::BOLD)),
            Span::styled("EQ · ", Style::default().fg(theme.text_dim)),
            Span::styled("[n] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Night · ", Style::default().fg(theme.text_dim)),
            Span::styled("[G] ", Style::default().fg(amber).add_modifier(Modifier::BOLD)),
            Span::styled("GPU · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Close", Style::default().fg(theme.text_dim)),
        ]
    } else {
        vec![
            Span::styled("[0-3] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Mode · ", Style::default().fg(theme.text_dim)),
            Span::styled("[←/→] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Res · ", Style::default().fg(theme.text_dim)),
            Span::styled("[c] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Subs · ", Style::default().fg(theme.text_dim)),
            Span::styled("[e] ", Style::default().fg(cyan).add_modifier(Modifier::BOLD)),
            Span::styled("EQ · ", Style::default().fg(theme.text_dim)),
            Span::styled("[G] ", Style::default().fg(amber).add_modifier(Modifier::BOLD)),
            Span::styled("GPU · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        ]
    };
    frame.render_widget(
        Paragraph::new(Line::from(footer_spans)).alignment(Alignment::Center),
        rows[7],
    );

    state.live_playback.play_hitboxes = hits;

    if state.studio.sub_lang_dropdown_open {
        render_sub_lang_dropdown(frame, area, state);
    } else if state.studio.eq_dropdown_open {
        render_eq_preset_dropdown(frame, area, state);
    }
}

pub(crate) fn render_eq_preset_dropdown(frame: &mut Frame, anchor: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let mut presets: Vec<AudioEqPreset> = AudioEqPreset::PRESETS_12.to_vec();
    presets.push(AudioEqPreset::Custom);
    let max_w = anchor.width.saturating_sub(2).min(58);
    let pop_w = anchor
        .width
        .saturating_sub(14)
        .clamp(44u16.min(max_w), max_w)
        .min(anchor.width);
    let pop_h = (presets.len() as u16 + 2)
        .min(anchor.height.saturating_sub(2))
        .max(anchor.height.min(6))
        .min(anchor.height);
    if pop_w < 10 || pop_h < 3 {
        return;
    }
    let pop_x = anchor.x + anchor.width.saturating_sub(pop_w) / 2;
    let pop_y = anchor.y + anchor.height.saturating_sub(pop_h) / 2;
    let pop_rect = Rect::new(pop_x, pop_y, pop_w, pop_h);

    frame.render_widget(Clear, pop_rect);
    let blk = Block::default()
        .title(Span::styled(
            " ♫ Sound & EQ Presets ",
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

    // Clicking outside closes the dropdown
    state
        .live_playback
        .play_hitboxes
        .push((anchor, PlayOptionsHit::CloseEqDropdown));
    state
        .live_playback
        .play_hitboxes
        .push((pop_rect, PlayOptionsHit::SubLangDropdownNoop));

    let visible = inner.height as usize;
    let cur = state.studio.eq_dropdown_cursor.min(presets.len().saturating_sub(1));
    let scroll = if cur >= visible && visible > 0 {
        cur + 1 - visible
    } else {
        0
    };
    let mut lines = Vec::new();
    for (vis_idx, (i, preset)) in presets
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible)
        .enumerate()
    {
        let selected = i == cur;
        let active = *preset == state.config.audio_eq_preset;
        let marker = if selected {
            " ▸ "
        } else if active {
            " ● "
        } else {
            "   "
        };
        let name_style = if selected {
            Style::default()
                .fg(Color::Rgb(52, 211, 153))
                .add_modifier(Modifier::BOLD)
        } else if active {
            Style::default()
                .fg(Color::Rgb(56, 189, 248))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let row_y = inner.y + vis_idx as u16;
        state.live_playback.play_hitboxes.push((
            Rect::new(inner.x, row_y, inner.width, 1),
            PlayOptionsHit::SelectAudioEq(*preset),
        ));
        lines.push(Line::from(vec![
            Span::styled(marker, name_style),
            Span::styled(format!("{:<15}", preset.label()), name_style),
            Span::styled(plain_eq_desc(*preset), Style::default().fg(theme.text_dim)),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}
