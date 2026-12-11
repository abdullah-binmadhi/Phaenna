//! Phaenna Pulse — Readable Personal Viewing & Listening Dashboard (`[A]`).
//! Designed for clarity at a glance: snug dynamic framing (zero dead space),
//! plain-English telemetry, clean visual charts, and transparent Ink & Frame styling.

use crate::db::user::{sort_channels_by, AnalysisRange, AnalysisTab, UserAnalytics};
use crate::state::{AnalysisHit, AppState};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

fn truncate_words(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if crate::ui::bidi::display_width(trimmed) <= max_chars {
        return crate::ui::bidi::shape_tui_line(trimmed);
    }
    if max_chars <= 3 {
        return crate::ui::bidi::truncate_to_width(trimmed, max_chars);
    }
    let limit = max_chars - 3;
    let mut byte_end = 0usize;
    let mut used = 0usize;
    let mut last_space = None;
    for (b_idx, ch) in trimmed.char_indices() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > limit {
            break;
        }
        used += cw;
        byte_end = b_idx + ch.len_utf8();
        if ch.is_whitespace() {
            last_space = Some(b_idx);
        }
    }
    let cut = last_space.filter(|&p| p >= byte_end / 2).unwrap_or(byte_end);
    crate::ui::bidi::shape_tui_line(&format!("{}...", trimmed[..cut].trim_end()))
}

fn format_mins_human(mins: f64) -> String {
    let m = mins.max(0.0).round() as u64;
    if m >= 60 {
        format!("{}h {:02}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

fn format_secs_human(secs: u64) -> String {
    format_mins_human(secs as f64 / 60.0)
}

fn format_clock_local(unix_ts: i64, tz_offset_secs: i64) -> String {
    if unix_ts <= 0 {
        return "Synced".to_string();
    }
    let local = unix_ts + tz_offset_secs;
    let day_secs = local.rem_euclid(86_400);
    let hh = day_secs / 3600;
    let mm = (day_secs % 3600) / 60;
    let days = local.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    format!("{m:02}/{d:02} {hh:02}:{mm:02}")
}

fn render_smooth_bar<'a>(
    frac: f64,
    width: usize,
    fill_color: Color,
    track_color: Color,
) -> Vec<Span<'a>> {
    let w = width.max(4);
    let filled = ((frac.clamp(0.0, 1.0) * w as f64).round() as usize).min(w);
    let empty = w.saturating_sub(filled);
    vec![
        Span::styled("━".repeat(filled), Style::default().fg(fill_color)),
        Span::styled("─".repeat(empty), Style::default().fg(track_color)),
    ]
}

fn viewer_persona_label(a: &UserAnalytics) -> &'static str {
    match a.peak_hour {
        0..=5 => "Late-Night Viewer (12 AM - 6 AM)",
        6..=11 => "Morning Viewer (6 AM - 12 PM)",
        12..=17 => "Afternoon Viewer (12 PM - 6 PM)",
        _ => "Evening Viewer (6 PM - 12 AM)",
    }
}

/// Computes a snug, centered modal rectangle tailored to the active tab's exact
/// row budget so there is zero dead vertical or horizontal void.
fn snug_analysis_rect(frame_area: Rect, tab: AnalysisTab, a: &UserAnalytics) -> Rect {
    let max_w = frame_area.width.saturating_sub(4).max(40);
    let max_h = frame_area.height.saturating_sub(2).max(16);

    let ideal_w: u16 = 116.min(max_w);
    let ideal_h: u16 = match tab {
        AnalysisTab::Overview => {
            // Outer(2) + ControlStrip(2) + HeroKPI(4) + Mid(8) + Bottom(8) = 24
            let mid_rows = a.top_channels.len().clamp(3, 6) as u16 + 2;
            (2 + 2 + 4 + mid_rows + 8).clamp(22, 26)
        }
        AnalysisTab::Channels => {
            // Outer(2) + ControlStrip(2) + TopCharts(7) + Leaderboard(6..12)
            let lb_rows = a.top_channels.len().clamp(4, 10) as u16 + 3;
            (2 + 2 + 7 + lb_rows).clamp(21, 26)
        }
        AnalysisTab::Habits => {
            // Outer(2) + ControlStrip(2) + 24hChart(8) + Log(5..12)
            let log_rows = a.recent_watch_log.len().clamp(4, 11) as u16 + 3;
            (2 + 2 + 8 + log_rows).clamp(20, 26)
        }
    }
    .min(max_h);

    let x = frame_area.x + frame_area.width.saturating_sub(ideal_w) / 2;
    let y = frame_area.y + frame_area.height.saturating_sub(ideal_h) / 2;
    Rect::new(x, y, ideal_w, ideal_h)
}

pub fn render_analytics_modal(frame: &mut Frame, state: &mut AppState) {
    state.analysis_hitboxes.clear();

    let theme = state.base_theme();
    let area = if state.config.modal_proportion == crate::config::ModalProportion::Fitted {
        snug_analysis_rect(frame.area(), state.analysis_tab, &state.analytics)
    } else {
        crate::state::active_modal_rect_for(
            frame.area(),
            crate::state::ActiveOverlay::Analytics,
            state.config.modal_proportion,
            state.is_lite_mode(),
        )
        .unwrap_or_else(|| snug_analysis_rect(frame.area(), state.analysis_tab, &state.analytics))
    };
    frame.render_widget(Clear, area);

    let outer = Block::default()
        .title(Span::styled(
            " ◈ PHAENNA PULSE — PERSONAL INSIGHTS ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 40 || inner.height < 14 {
        frame.render_widget(
            Paragraph::new("Expand terminal slightly to view Phaenna Pulse (>= 40x14)")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim)),
            inner,
        );
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(1)
        .constraints([
            Constraint::Length(2), // Compact top strip: Tabs + Time Range + Source
            Constraint::Min(10),   // Main content canvas (zero bottom keybind bar)
        ])
        .split(inner);

    render_control_strip(frame, state, rows[0]);

    match state.analysis_tab {
        AnalysisTab::Overview => render_pulse_tab(frame, state, rows[1]),
        AnalysisTab::Channels => render_creators_and_taste_tab(frame, state, rows[1]),
        AnalysisTab::Habits => render_watch_log_tab(frame, state, rows[1]),
    }
}

fn render_control_strip(frame: &mut Frame, state: &mut AppState, area: Rect) {
    let theme = state.base_theme();

    let push_pill = |spans: &mut Vec<Span>,
                     hitboxes: &mut Vec<(Rect, AnalysisHit)>,
                     x: &mut u16,
                     y: u16,
                     max_x: u16,
                     label: String,
                     style: Style,
                     hit: AnalysisHit| {
        let w = label.chars().count() as u16;
        if *x + w <= max_x {
            hitboxes.push((Rect::new(*x, y, w, 1), hit));
            spans.push(Span::styled(label, style));
            *x += w;
        }
    };

    // Row 0: Tabs on left, Source toggle on right (transparent Ink & Frame — no solid bg)
    let mut row0: Vec<Span> = Vec::new();
    let mut x0 = area.x;
    for tab in AnalysisTab::ALL {
        let active = state.analysis_tab == tab;
        let label = if active {
            format!("[ {} ]", tab.label())
        } else {
            format!("  {}  ", tab.label())
        };
        let style = if active {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        push_pill(
            &mut row0,
            &mut state.analysis_hitboxes,
            &mut x0,
            area.y,
            area.x + area.width,
            label,
            style,
            AnalysisHit::SelectTab(tab),
        );
        if x0 + 1 < area.x + area.width {
            row0.push(Span::raw(" "));
            x0 += 1;
        }
    }

    let src_text = if state.analysis_include_yt_sync {
        "[o] Data: Live + YT History"
    } else {
        "[o] Data: Live Sessions"
    };
    let src_w = src_text.chars().count() as u16;
    if area.x + area.width > x0 + src_w + 1 {
        let pad = (area.x + area.width - x0 - src_w) as usize;
        row0.push(Span::raw(" ".repeat(pad)));
        x0 += pad as u16;
        let src_style = if state.analysis_include_yt_sync {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.secondary)
        };
        push_pill(
            &mut row0,
            &mut state.analysis_hitboxes,
            &mut x0,
            area.y,
            area.x + area.width,
            src_text.to_string(),
            src_style,
            AnalysisHit::ToggleYtSync,
        );
    }

    // Row 1: Time window pills on left, helpful status/sync indicator on right
    let mut row1: Vec<Span> = Vec::new();
    let mut x1 = area.x;
    let lbl = "Period: ";
    row1.push(Span::styled(lbl, Style::default().fg(theme.text_dim)));
    x1 += lbl.len() as u16;

    for r in AnalysisRange::ALL {
        let active = state.analysis_range == r;
        let text = if active {
            format!("[{}]", r.label())
        } else {
            format!(" {} ", r.label())
        };
        let style = if active {
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        push_pill(
            &mut row1,
            &mut state.analysis_hitboxes,
            &mut x1,
            area.y + 1,
            area.x + area.width,
            text,
            style,
            AnalysisHit::SelectRange(r),
        );
        if x1 + 1 < area.x + area.width {
            row1.push(Span::raw(" "));
            x1 += 1;
        }
    }

    if state.analytics.has_yt_backlog_only && !state.analytics.include_yt_sync {
        let hint = "Tip: press [o] to include synced YouTube history";
        let hw = hint.chars().count() as u16;
        if area.x + area.width > x1 + hw + 2 {
            let pad = (area.x + area.width - x1 - hw) as usize;
            row1.push(Span::raw(" ".repeat(pad)));
            row1.push(Span::styled(hint, Style::default().fg(Color::Rgb(251, 191, 36))));
        }
    }

    frame.render_widget(Paragraph::new(vec![Line::from(row0), Line::from(row1)]), area);
}

fn render_pulse_tab(frame: &mut Frame, state: &mut AppState, area: Rect) {
    let theme = state.base_theme();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4), // 3 Clean Headline KPI Cards
            Constraint::Min(6),    // Top Creators + Pick Back Up
            Constraint::Length(8), // Last 7 Days Chart + Library & Karaoke
        ])
        .split(area);

    render_kpi_cards(frame, &state.analytics, theme, rows[0]);

    let mid = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
        .split(rows[1]);
    render_top_creators_chart(frame, state, mid[0]);
    render_pick_back_up_panel(frame, state, mid[1]);

    let bot = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
        .split(rows[2]);
    render_seven_day_chart(frame, &state.analytics, theme, bot[0]);
    render_library_snapshot(frame, &state.analytics, theme, bot[1]);
}

fn render_kpi_cards(
    frame: &mut Frame,
    a: &UserAnalytics,
    theme: &crate::ui::theme::ThemePalette,
    area: Rect,
) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(34),
            Constraint::Percentage(33),
            Constraint::Percentage(33),
        ])
        .split(area);

    let delta_line = match a.period_delta_pct {
        Some(d) if d > 2.0 => format!("Up {:.0}% vs prior · Avg {}/day", d, format_mins_human(a.avg_daily_mins)),
        Some(d) if d < -2.0 => format!("Down {:.0}% vs prior · Avg {}/day", d.abs(), format_mins_human(a.avg_daily_mins)),
        _ => format!("Today {} · Avg {}/day", format_mins_human(a.today_watch_mins), format_mins_human(a.avg_daily_mins)),
    };

    let sb_mins = a.sponsorblock_saved_secs / 60.0;
    let total_saved = sb_mins + a.speed_saved_mins;
    let saved_detail = if total_saved >= 0.5 {
        format!(
            "{} ads skipped · {} via {:.2}x",
            format_mins_human(sb_mins),
            format_mins_human(a.speed_saved_mins),
            a.weighted_avg_speed
        )
    } else {
        format!("Avg playback speed {:.2}x", a.weighted_avg_speed)
    };

    let streak_detail = format!(
        "{}-day streak (best {}d) · {:.0}% finished",
        a.active_streak_days, a.longest_streak_days, a.completion_rate
    );

    let cards = [
        (
            " WATCHED ",
            format!("{:.1} hrs  ·  {} videos", a.total_hours_watched, a.total_videos_watched),
            delta_line,
            theme.primary,
        ),
        (
            " TIME SAVED BY PHAENNA ",
            format!("{} reclaimed", format_mins_human(total_saved)),
            saved_detail,
            theme.accent,
        ),
        (
            " YOUR RHYTHM ",
            viewer_persona_label(a).to_string(),
            streak_detail,
            theme.secondary,
        ),
    ];

    for (idx, (title, headline, sub, col)) in cards.iter().enumerate() {
        let blk = Block::default()
            .title(Span::styled(
                *title,
                Style::default().fg(*col).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border_idle));
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    format!(" {headline}"),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!(" {sub}"),
                    Style::default().fg(theme.text_dim),
                )),
            ])
            .block(blk),
            cols[idx],
        );
    }
}

fn render_top_creators_chart(frame: &mut Frame, state: &mut AppState, area: Rect) {
    let theme = state.base_theme();
    let a = &state.analytics;
    let blk = Block::default()
        .title(Span::styled(
            " Top Creators (Enter to Open) ",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);

    let sorted = sort_channels_by(&a.top_channels, state.analysis_channel_sort);
    if sorted.is_empty() {
        frame.render_widget(
            Paragraph::new(" Watch a few videos to see your favorite creators ranked here.")
                .style(Style::default().fg(theme.text_dim)),
            inner,
        );
        return;
    }

    let max_rows = inner.height as usize;
    let cursor = state.analysis_cursor.min(sorted.len().saturating_sub(1));
    let max_hrs = sorted
        .first()
        .map(|c| c.total_hours)
        .unwrap_or(1.0)
        .max(0.01);

    let bar_w = (inner.width as usize).saturating_sub(36).clamp(6, 18);
    let name_w = (inner.width as usize).saturating_sub(bar_w + 22).clamp(10, 22);
    let mut lines: Vec<Line> = Vec::new();

    for (idx, c) in sorted.iter().take(max_rows).enumerate() {
        let selected = idx == cursor;
        let row_y = inner.y + idx as u16;
        state.analysis_hitboxes.push((
            Rect::new(inner.x, row_y, inner.width, 1),
            AnalysisHit::SelectChannel(idx),
        ));
        let marker = if selected { "▸ " } else { "  " };
        let name_style = if selected {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let mut spans = vec![
            Span::styled(
                format!("{}{}. ", marker, idx + 1),
                Style::default()
                    .fg(if selected { theme.primary } else { theme.accent })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:<w$} ", truncate_words(&c.channel_name, name_w), w = name_w),
                name_style,
            ),
        ];
        spans.extend(render_smooth_bar(
            c.total_hours / max_hrs,
            bar_w,
            if selected { theme.primary } else { theme.secondary },
            Color::Rgb(54, 60, 78),
        ));
        spans.push(Span::styled(
            format!(" {:>4.1}h ({:>2.0}%)", c.total_hours, c.share_pct),
            Style::default().fg(if selected { theme.text } else { theme.text_dim }),
        ));
        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_pick_back_up_panel(frame: &mut Frame, state: &mut AppState, area: Rect) {
    let theme = state.base_theme();
    let a = &state.analytics;
    let has_resume = !a.resume_items.is_empty();
    let title = if has_resume {
        " Pick Back Up (Click to Open) "
    } else {
        " Most Rewatched Favorites "
    };

    let blk = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);

    let max_rows = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();

    if has_resume {
        let title_w = (inner.width as usize).saturating_sub(20).clamp(12, 34);
        for (idx, item) in a.resume_items.iter().take(max_rows).enumerate() {
            let row_y = inner.y + idx as u16;
            state.analysis_hitboxes.push((
                Rect::new(inner.x, row_y, inner.width, 1),
                AnalysisHit::SelectResume(idx),
            ));
            let mut spans = vec![
                Span::styled(" ▸ ", Style::default().fg(theme.accent)),
                Span::styled(
                    format!("{:<w$} ", truncate_words(&item.title, title_w), w = title_w),
                    Style::default().fg(theme.text),
                ),
            ];
            spans.extend(render_smooth_bar(
                item.progress_pct / 100.0,
                8,
                theme.primary,
                Color::Rgb(54, 60, 78),
            ));
            spans.push(Span::styled(
                format!(" {:>2.0}%", item.progress_pct),
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::from(spans));
        }
    } else if !a.most_rewatched.is_empty() {
        let title_w = (inner.width as usize).saturating_sub(14).clamp(12, 36);
        for item in a.most_rewatched.iter().take(max_rows) {
            lines.push(Line::from(vec![
                Span::styled(" ★ ", Style::default().fg(theme.accent)),
                Span::styled(
                    format!("{:<w$} ", truncate_words(&item.title, title_w), w = title_w),
                    Style::default().fg(theme.text),
                ),
                Span::styled(
                    format!("{}x plays", item.play_count),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }
    } else {
        lines.push(Line::from(Span::styled(
            " All caught up! Half-watched videos appear here so you can jump right back in.",
            Style::default().fg(theme.text_dim),
        )));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_seven_day_chart(
    frame: &mut Frame,
    a: &UserAnalytics,
    theme: &crate::ui::theme::ThemePalette,
    area: Rect,
) {
    let blk = Block::default()
        .title(Span::styled(
            " Last 7 Days (Minutes Watched) ",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);

    if inner.height < 4 || inner.width < 26 || a.daily_pace.is_empty() {
        frame.render_widget(
            Paragraph::new(" Watch activity over the last 7 days will chart here.")
                .style(Style::default().fg(theme.text_dim)),
            inner,
        );
        return;
    }

    let chart_rows = (inner.height as usize).saturating_sub(2).clamp(2, 4);
    let max_m = a
        .daily_pace
        .iter()
        .map(|p| p.watch_mins)
        .fold(10.0f64, f64::max);
    let col_w = ((inner.width.saturating_sub(8)) as usize / a.daily_pace.len().max(1)).clamp(4, 8);

    let mut lines: Vec<Line> = Vec::new();
    for r in (0..chart_rows).rev() {
        let tick = ((r + 1) as f64 / chart_rows as f64) * max_m;
        let mut spans = vec![Span::styled(
            format!("{:>4.0}m │", tick),
            Style::default().fg(theme.text_dim),
        )];
        for pt in &a.daily_pace {
            let ratio = (pt.watch_mins / max_m).clamp(0.0, 1.0) * (chart_rows as f64);
            let fill = ratio - (r as f64);
            let glyph = if fill >= 0.80 {
                "██"
            } else if fill >= 0.45 {
                "▄▄"
            } else if fill > 0.05 {
                "▁▁"
            } else {
                "  "
            };
            let color = if pt.is_today {
                theme.primary
            } else if pt.watch_mins >= max_m * 0.85 {
                theme.accent
            } else {
                theme.secondary
            };
            let pad_l = col_w.saturating_sub(2) / 2;
            let pad_r = col_w.saturating_sub(2 + pad_l);
            spans.push(Span::styled(
                format!("{}{}{}", " ".repeat(pad_l), glyph, " ".repeat(pad_r)),
                Style::default().fg(color),
            ));
        }
        lines.push(Line::from(spans));
    }

    let mut axis = vec![Span::styled("   0m └", Style::default().fg(theme.text_dim))];
    for pt in &a.daily_pace {
        let lbl: String = pt.day_label.chars().take(3).collect();
        let pad_l = col_w.saturating_sub(lbl.len()) / 2;
        let pad_r = col_w.saturating_sub(lbl.len() + pad_l);
        let st = if pt.is_today {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        axis.push(Span::styled(
            format!("{}{}{}", " ".repeat(pad_l), lbl, " ".repeat(pad_r)),
            st,
        ));
    }
    lines.push(Line::from(axis));

    let peak_txt = a
        .daily_pace
        .iter()
        .max_by(|x, y| x.watch_mins.total_cmp(&y.watch_mins))
        .filter(|p| p.watch_mins > 0.0)
        .map(|p| format!("Busiest day: {} ({})", p.day_label, format_mins_human(p.watch_mins)))
        .unwrap_or_else(|| "No sessions logged in the last 7 days".to_string());
    lines.push(Line::from(Span::styled(
        format!(" {peak_txt}"),
        Style::default().fg(theme.text_dim),
    )));

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_library_snapshot(
    frame: &mut Frame,
    a: &UserAnalytics,
    theme: &crate::ui::theme::ThemePalette,
    area: Rect,
) {
    let blk = Block::default()
        .title(Span::styled(
            " Library, Vault & Karaoke ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);

    let wl_time = if a.watch_later_total_secs > 0 {
        format!(" (~{} to clear)", format_secs_human(a.watch_later_total_secs))
    } else {
        String::new()
    };
    let mb = a.offline_cached_bytes as f64 / 1_048_576.0;
    let lines = vec![
        Line::from(vec![
            Span::styled(" Watch Later    ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{} videos", a.watch_later_count),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(wl_time, Style::default().fg(theme.secondary)),
        ]),
        Line::from(vec![
            Span::styled(" Queue          ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{} in Continue Watching", a.in_progress_videos),
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Offline Vault  ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{} saved ({:.1} MB)", a.offline_cached_videos, mb),
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Karaoke        ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{} playlists · {} songs", a.karaoke_playlists_count, a.karaoke_tracks_count),
                Style::default().fg(theme.primary),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Avg Video Pace ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!(
                    "{:.2}x speed · {} avg session",
                    a.weighted_avg_speed,
                    format_mins_human(a.avg_session_mins)
                ),
                Style::default().fg(theme.text),
            ),
        ]),
    ];

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_creators_and_taste_tab(frame: &mut Frame, state: &mut AppState, area: Rect) {
    let theme = state.base_theme();
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7), // Top: Video Length Mix + SponsorBlock Impact
            Constraint::Min(7),    // Bottom: Full Interactive Creator Leaderboard
        ])
        .split(area);

    let top = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
        .split(sections[0]);

    // Left: Video Length Mix (Plain-English horizontal bar chart)
    let fmt_blk = Block::default()
        .title(Span::styled(
            " What Lengths You Watch ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let fmt_inner = fmt_blk.inner(top[0]);
    frame.render_widget(fmt_blk, top[0]);

    let a = &state.analytics;
    let bar_w = (fmt_inner.width as usize).saturating_sub(36).clamp(6, 18);
    let max_share = a
        .format_buckets
        .iter()
        .map(|b| b.share_pct)
        .fold(1.0f64, f64::max);
    let colors = [
        theme.accent,
        theme.secondary,
        theme.primary,
        Color::Rgb(251, 191, 36),
    ];
    let mut fmt_lines: Vec<Line> = Vec::new();
    for (i, b) in a.format_buckets.iter().enumerate() {
        let mut sp = vec![Span::styled(
            format!(" {:<18} ", b.label),
            Style::default().fg(theme.text),
        )];
        sp.extend(render_smooth_bar(
            b.share_pct / max_share,
            bar_w,
            colors[i % colors.len()],
            Color::Rgb(54, 60, 78),
        ));
        sp.push(Span::styled(
            format!(" {:>3.0}% ({:.1}h)", b.share_pct, b.actual_hours),
            Style::default().fg(theme.text_dim),
        ));
        fmt_lines.push(Line::from(sp));
    }
    let dominant = a
        .format_buckets
        .iter()
        .max_by(|x, y| x.share_pct.total_cmp(&y.share_pct))
        .filter(|b| b.share_pct > 0.0)
        .map(|b| format!(" Most of your time goes to {} videos", b.label))
        .unwrap_or_else(|| " Watch videos to discover your preferred length".to_string());
    fmt_lines.push(Line::from(Span::styled(
        dominant,
        Style::default().fg(theme.secondary),
    )));
    frame.render_widget(Paragraph::new(fmt_lines), fmt_inner);

    // Right: SponsorBlock Impact Breakdown
    let sb_blk = Block::default()
        .title(Span::styled(
            " Ads & Sponsors Skipped ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let sb_inner = sb_blk.inner(top[1]);
    frame.render_widget(sb_blk, top[1]);

    let sb_bar_w = (sb_inner.width as usize).saturating_sub(26).clamp(6, 16);
    let mut sb_lines: Vec<Line> = Vec::new();
    if a.sb_categories.is_empty() {
        sb_lines.push(Line::from(Span::styled(
            format!(
                " Total skipped: {} (per-category stats fill in as you watch).",
                format_mins_human(a.sponsorblock_saved_secs / 60.0)
            ),
            Style::default().fg(theme.text_dim),
        )));
    } else {
        let max_sb = a
            .sb_categories
            .first()
            .map(|c| c.saved_secs)
            .unwrap_or(1.0)
            .max(1.0);
        for cat in a.sb_categories.iter().take(sb_inner.height as usize) {
            let mut sp = vec![Span::styled(
                format!(" {:<11} ", truncate_words(&cat.label, 11)),
                Style::default().fg(theme.text),
            )];
            sp.extend(render_smooth_bar(
                cat.saved_secs / max_sb,
                sb_bar_w,
                theme.accent,
                Color::Rgb(54, 60, 78),
            ));
            sp.push(Span::styled(
                format!(" {:>4.1}m ({:>2.0}%)", cat.saved_secs / 60.0, cat.share_pct),
                Style::default().fg(theme.text_dim),
            ));
            sb_lines.push(Line::from(sp));
        }
    }
    frame.render_widget(Paragraph::new(sb_lines), sb_inner);

    // Bottom: Full Interactive Creator Leaderboard
    let sort_lbl = format!("[s] Sort: {}", state.analysis_channel_sort.label());
    let lb_blk = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " Creator Leaderboard (Enter to Open)  ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{sort_lbl} "),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    // Register sort pill hitbox on the top border line
    let sort_w = sort_lbl.chars().count() as u16;
    state.analysis_hitboxes.push((
        Rect::new(sections[1].x + 38, sections[1].y, sort_w, 1),
        AnalysisHit::CycleChannelSort,
    ));
    let lb_inner = lb_blk.inner(sections[1]);
    frame.render_widget(lb_blk, sections[1]);

    let sorted = sort_channels_by(&state.analytics.top_channels, state.analysis_channel_sort);
    if sorted.is_empty() {
        frame.render_widget(
            Paragraph::new(" No creator watch history in this period yet.")
                .style(Style::default().fg(theme.text_dim)),
            lb_inner,
        );
        return;
    }

    let max_hrs = sorted
        .iter()
        .map(|c| c.total_hours)
        .fold(0.01f64, f64::max);
    let lb_bar_w = 14usize.min((lb_inner.width as usize).saturating_sub(48).max(6));
    let name_w = (lb_inner.width as usize)
        .saturating_sub(lb_bar_w + 35)
        .clamp(14, 34);
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        format!(
            "  #  {:<w$}  {:<bw$}  {:>5}  {:>6}  {:>5}  {:>6}",
            "Creator",
            "Share",
            "Vids",
            "Time",
            "Part",
            "Finish",
            w = name_w,
            bw = lb_bar_w
        ),
        Style::default()
            .fg(theme.text_dim)
            .add_modifier(Modifier::BOLD),
    ))];

    let max_rows = (lb_inner.height as usize).saturating_sub(1);
    let cursor = state.analysis_cursor.min(sorted.len().saturating_sub(1));
    let start = cursor.saturating_sub(max_rows.saturating_sub(1));

    for (vis_idx, (idx, c)) in sorted
        .iter()
        .enumerate()
        .skip(start)
        .take(max_rows)
        .enumerate()
    {
        let selected = idx == cursor;
        let row_y = lb_inner.y + 1 + vis_idx as u16;
        state.analysis_hitboxes.push((
            Rect::new(lb_inner.x, row_y, lb_inner.width, 1),
            AnalysisHit::SelectChannel(idx),
        ));
        let mut sp = vec![
            Span::styled(
                format!("{}{:>2}. ", if selected { "▸" } else { " " }, idx + 1),
                Style::default()
                    .fg(if selected { theme.primary } else { theme.accent })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:<w$}  ", truncate_words(&c.channel_name, name_w), w = name_w),
                Style::default()
                    .fg(if selected { theme.primary } else { theme.text })
                    .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
            ),
        ];
        sp.extend(render_smooth_bar(
            c.total_hours / max_hrs,
            lb_bar_w,
            if selected { theme.primary } else { theme.secondary },
            Color::Rgb(54, 60, 78),
        ));
        sp.push(Span::styled(
            format!(
                "  {:>4}v  {:>5.1}h  {:>4.0}%  {:>5.0}%",
                c.video_count, c.total_hours, c.share_pct, c.finish_rate_pct
            ),
            Style::default().fg(if selected { theme.text } else { theme.text_dim }),
        ));
        lines.push(Line::from(sp));
    }

    frame.render_widget(Paragraph::new(lines), lb_inner);
}

fn render_watch_log_tab(frame: &mut Frame, state: &mut AppState, area: Rect) {
    let theme = state.base_theme();
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8), // Top: 24-Hour Listening & Watching Rhythm
            Constraint::Min(6),    // Bottom: Clean Interactive Recent Watch History
        ])
        .split(area);

    // Top: Readable 24-Hour Time-of-Day Chart
    let circ_blk = Block::default()
        .title(Span::styled(
            " When You Watch (By Hour of Day) ",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let circ_inner = circ_blk.inner(sections[0]);
    frame.render_widget(circ_blk, sections[0]);

    let a = &state.analytics;
    if circ_inner.height >= 4 && circ_inner.width >= 36 {
        let rows_h = (circ_inner.height as usize).saturating_sub(2).clamp(2, 4);
        let max_hr = a.hourly_minutes.iter().copied().fold(5.0f64, f64::max);
        let step = ((circ_inner.width.saturating_sub(9)) as usize / 24).clamp(1, 3);
        let mut h_lines: Vec<Line> = Vec::new();
        for r in (0..rows_h).rev() {
            let tick = ((r + 1) as f64 / rows_h as f64) * max_hr;
            let mut sp = vec![Span::styled(
                format!("{:>4.0}m │ ", tick),
                Style::default().fg(theme.text_dim),
            )];
            for hr in 0..24 {
                let ratio = (a.hourly_minutes[hr] / max_hr).clamp(0.0, 1.0) * (rows_h as f64);
                let fill = ratio - (r as f64);
                let ch = if fill >= 0.80 {
                    "█"
                } else if fill >= 0.40 {
                    "▄"
                } else if fill > 0.05 {
                    "▁"
                } else {
                    " "
                };
                let col = match hr {
                    0..=5 => Color::Rgb(167, 139, 250),
                    6..=11 => Color::Rgb(56, 189, 248),
                    12..=17 => theme.primary,
                    _ => theme.accent,
                };
                sp.push(Span::styled(
                    format!("{}{}", ch, " ".repeat(step.saturating_sub(1))),
                    Style::default().fg(col),
                ));
            }
            h_lines.push(Line::from(sp));
        }

        let mut x_axis = String::from("   0m └ ");
        for hr in 0..24 {
            let lbl = match hr {
                0 => "12a",
                6 => "6a ",
                12 => "12p",
                18 => "6p ",
                _ => "",
            };
            if !lbl.is_empty() && step >= 3 {
                x_axis.push_str(lbl);
            } else if hr % 6 == 0 && step == 2 {
                x_axis.push_str(&format!("{:02}", hr));
            } else if hr % 6 == 0 && step == 1 {
                x_axis.push_str(&format!("{}", hr / 10));
            } else {
                x_axis.push_str(&" ".repeat(step));
            }
        }
        h_lines.push(Line::from(Span::styled(
            x_axis,
            Style::default().fg(theme.text_dim),
        )));
        h_lines.push(Line::from(vec![
            Span::styled(" Peak: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                viewer_persona_label(a),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  ·  Weekdays {}/d  vs  Weekends {}/d",
                    format_mins_human(a.weekday_avg_mins),
                    format_mins_human(a.weekend_avg_mins)
                ),
                Style::default().fg(theme.text_dim),
            ),
        ]));
        frame.render_widget(Paragraph::new(h_lines), circ_inner);
    }

    // Bottom: Interactive Recent Watch History
    let log_blk = Block::default()
        .title(Span::styled(
            " Recent Watch History (Enter to Open Video) ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let log_inner = log_blk.inner(sections[1]);
    frame.render_widget(log_blk, sections[1]);

    if a.recent_watch_log.is_empty() {
        frame.render_widget(
            Paragraph::new(" No watch sessions recorded in this period yet.")
                .style(Style::default().fg(theme.text_dim)),
            log_inner,
        );
        return;
    }

    let cursor = state
        .analysis_cursor
        .min(a.recent_watch_log.len().saturating_sub(1));
    let ch_w = 18usize;
    let fixed_cols = 13 + 22 + ch_w;
    let title_w = (log_inner.width as usize)
        .saturating_sub(fixed_cols)
        .clamp(16, 48);
    let mut rows_out: Vec<Line> = vec![Line::from(Span::styled(
        format!(
            "  {:<11}  {:<tw$}  {:<cw$} {:<11} {:>5}",
            "When",
            "Video",
            "Creator",
            "Progress",
            "Speed",
            tw = title_w,
            cw = ch_w
        ),
        Style::default()
            .fg(theme.text_dim)
            .add_modifier(Modifier::BOLD),
    ))];

    let tz = state.calendar_tz_offset;
    let max_vis = (log_inner.height as usize).saturating_sub(1);
    let start_idx = cursor.saturating_sub(max_vis.saturating_sub(1));
    for (vis_row, (idx, item)) in a
        .recent_watch_log
        .iter()
        .enumerate()
        .skip(start_idx)
        .take(max_vis)
        .enumerate()
    {
        let selected = idx == cursor;
        let row_y = log_inner.y + 1 + vis_row as u16;
        state.analysis_hitboxes.push((
            Rect::new(log_inner.x, row_y, log_inner.width, 1),
            AnalysisHit::SelectSession(idx),
        ));
        let ts_txt = format_clock_local(item.watched_at, tz);
        let fin_pct = if item.completed {
            100
        } else if item.video_duration_secs > 1.0 {
            ((item.end_pos_secs / item.video_duration_secs) * 100.0).clamp(0.0, 99.0) as u64
        } else {
            0
        };

        let mut sp = vec![
            Span::styled(
                format!("{}{:<11}  ", if selected { "▸" } else { " " }, ts_txt),
                Style::default()
                    .fg(if selected { theme.primary } else { theme.accent })
                    .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled(
                format!("{:<tw$}  ", truncate_words(&item.title, title_w), tw = title_w),
                Style::default()
                    .fg(if selected { theme.primary } else { theme.text })
                    .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled(
                format!("{:<cw$} ", truncate_words(&item.channel_name, ch_w), cw = ch_w),
                Style::default().fg(theme.text_dim),
            ),
        ];
        sp.extend(render_smooth_bar(
            fin_pct as f64 / 100.0,
            6,
            if fin_pct >= 90 { theme.primary } else { theme.secondary },
            Color::Rgb(54, 60, 78),
        ));
        sp.push(Span::styled(
            format!(" {:>3}% {:>4.2}x", fin_pct, item.playback_speed),
            Style::default().fg(if selected { theme.text } else { theme.text_dim }),
        ));
        rows_out.push(Line::from(sp));
    }

    frame.render_widget(Paragraph::new(rows_out), log_inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::db::user::{DailyPacePoint, ResumeItem, TopChannelEntry};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_analytics_dashboard_renders_cleanly_all_tabs() {
        let mut st = AppState::new(Config::default());
        st.analytics.total_videos_watched = 28;
        st.analytics.total_sessions = 31;
        st.analytics.total_hours_watched = 11.4;
        st.analytics.today_watch_mins = 44.0;
        st.analytics.hourly_minutes[20] = 65.0;
        st.analytics.daily_pace = vec![
            DailyPacePoint { day_label: "Mon".into(), watch_mins: 35.0, is_today: false },
            DailyPacePoint { day_label: "Tue".into(), watch_mins: 55.0, is_today: true },
        ];
        st.analytics.format_buckets[2].video_count = 9;
        st.analytics.format_buckets[2].actual_hours = 5.4;
        st.analytics.format_buckets[2].share_pct = 47.4;
        st.analytics.format_buckets[2].finish_rate_pct = 82.0;
        st.analytics.top_channels.push(TopChannelEntry {
            channel_id: Some("UC123".into()),
            channel_name: "Fireship".into(),
            video_count: 4,
            total_hours: 1.9,
            share_pct: 17.0,
            finish_rate_pct: 85.0,
        });
        st.analytics.resume_items.push(ResumeItem {
            video_id: "vid1".into(),
            title: "Rust Async Deep Dive".into(),
            channel_id: Some("UC123".into()),
            channel_name: "Fireship".into(),
            position_secs: 420.0,
            duration_secs: 1000.0,
            progress_pct: 42.0,
        });

        for tab in AnalysisTab::ALL {
            st.analysis_tab = tab;
            let backend = TestBackend::new(124, 38);
            let mut term = Terminal::new(backend).unwrap();
            term.draw(|f| render_analytics_modal(f, &mut st)).unwrap();
            let buf = term.backend().buffer();
            let txt: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(txt.contains("PHAENNA PULSE"));
            assert!(!txt.contains('◐'));
            assert!(!txt.contains('⬛'));
            // Ink & Frame transparency invariant: zero colored backgrounds anywhere in the dashboard
            for cell in buf.content() {
                assert_eq!(cell.bg, Color::Reset, "unexpected solid bg {:?} on '{}'", cell.bg, cell.symbol());
            }
        }
    }

    #[test]
    fn test_word_boundary_truncation_no_midword_cut() {
        let out = truncate_words("Why Microsoft couldn't fix performance today", 24);
        assert_eq!(out, "Why Microsoft...");
        assert!(!out.ends_with("fi..."));
    }
}
