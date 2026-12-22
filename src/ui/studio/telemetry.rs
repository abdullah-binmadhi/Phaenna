//! Page 6 — `[6] Stream Health`: Consumer-first Stream Health, Connection Speed,
//! Live Broadcast Controls, and plain-English Recent Activity feed.

use crate::config::{LiveStreamMode, NetworkMode, Quality};
use crate::state::{AppState, EventLogFilter, PlayOptionsHit};
use crate::ui::studio::widgets::{
    format_hms, format_speed_bps, push_pane_hit, render_braille_dual_chart_lines,
    render_braille_standby_chart_lines, render_inline_pills, section_block, truncate_words,
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

pub fn render_telemetry_page(frame: &mut Frame, area: Rect, state: &mut AppState) {
    if area.width < 34 || area.height < 12 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),     // Top 3 glanceable Stream Health cards
            Constraint::Percentage(36), // Clean Live Connection Speed wave
            Constraint::Min(10),       // Bottom: Network Protection & Buffer + Recent Activity
        ])
        .split(area);

    render_health_cards(frame, rows[0], state);
    render_connection_speed_wave(frame, rows[1], state);

    let bot_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[2]);

    render_network_and_live_controls(frame, bot_cols[0], state);
    render_recent_activity(frame, bot_cols[1], state);
}

fn pill_style(active: bool, accent: Color, idle_fg: Color) -> Style {
    if active {
        Style::default()
            .fg(accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(idle_fg)
    }
}

fn render_health_cards(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = *state.base_theme();
    let live = state.has_live_ipc();
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(34),
            Constraint::Percentage(33),
            Constraint::Percentage(33),
        ])
        .split(area);

    let green = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);
    let red = Color::Rgb(248, 113, 113);
    let sky = Color::Rgb(56, 189, 248);

    // Card 1: Connection Health
    let (health_lbl, health_col, health_sub) = if !live {
        ("Ready to Play", theme.secondary, "Starts monitoring on play".to_string())
    } else if state.live_playback.paused_for_cache {
        (
            "Buffering...",
            amber,
            format!("Loading {}% · {}", state.live_playback.buffering_pct, format_speed_bps(state.live_playback.cache_speed_bps)),
        )
    } else if state.live_playback.stall_count >= 3 {
        (
            "Unstable Connection",
            red,
            format!("{} pauses · {}", state.live_playback.stall_count, format_speed_bps(state.live_playback.cache_speed_bps)),
        )
    } else {
        (
            "Smooth Playback",
            green,
            format!("{} · No interruptions", format_speed_bps(state.live_playback.cache_speed_bps)),
        )
    };
    render_simple_card(
        frame,
        cols[0],
        " Connection Health ",
        &format!("● {health_lbl}"),
        health_col,
        &health_sub,
        &theme,
    );

    // Card 2: Video Ready Ahead
    let ahead_secs = state.live_playback.cache_ahead_secs;
    let target_secs = state.config.network_mode.vod_readahead_secs().max(30) as f64;
    let fill_ratio = if live {
        (ahead_secs / target_secs).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar_w = cols[1].width.saturating_sub(6).clamp(6, 18) as usize;
    let filled = ((bar_w as f64) * fill_ratio).round() as usize;
    let bar = format!(
        "{}{}",
        "█".repeat(filled),
        "░".repeat(bar_w.saturating_sub(filled))
    );
    let buf_head = if live {
        format!("{:.0} sec ready ahead", ahead_secs)
    } else {
        format!("Up to {:.0}s buffer", target_secs)
    };
    render_simple_card(
        frame,
        cols[1],
        " Buffer Cushion ",
        &buf_head,
        sky,
        &bar,
        &theme,
    );

    // Card 3: Playback Quality
    let q = Quality::ALL
        .get(state.play_quality_idx)
        .copied()
        .unwrap_or(state.config.quality);
    let qual_head = if live && state.live_playback.current_stream_height > 0 {
        format!(
            "{}p · {:.0} fps",
            state.live_playback.current_stream_height,
            state.live_playback.current_stream_fps.max(30.0)
        )
    } else {
        format!("Target: {}", q.short_badge())
    };
    let hw_on = !state.live_playback.hwdec_current.is_empty()
        && state.live_playback.hwdec_current != "no";
    let qual_sub = if live {
        format!(
            "{} · {} drops",
            if hw_on { "GPU Accelerated" } else { "CPU Decode" },
            state.live_playback.dropped_frames
        )
    } else {
        format!("Player: {}", state.config.player.as_str())
    };
    render_simple_card(
        frame,
        cols[2],
        " Playback Quality ",
        &qual_head,
        theme.primary,
        &qual_sub,
        &theme,
    );
}

fn render_simple_card(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    headline: &str,
    accent: Color,
    subtitle: &str,
    theme: &crate::ui::theme::ThemePalette,
) {
    let blk = Block::default()
        .title(Span::styled(
            title,
            Style::default().fg(theme.text_dim),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    if inner.width < 8 || inner.height == 0 {
        return;
    }
    let w = inner.width.saturating_sub(2) as usize;
    let lines = vec![
        Line::from(Span::styled(
            format!(" {}", truncate_words(headline, w)),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!(" {}", truncate_words(subtitle, w)),
            Style::default().fg(theme.text_dim),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_connection_speed_wave(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = *state.base_theme();
    let blk = section_block(" Live Connection Speed ", false, &theme);
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    if inner.width < 22 || inner.height < 4 {
        return;
    }

    let net_mbps: Vec<f64> = state
        .live_playback
        .telemetry_history
        .cache_speed_kbps
        .iter()
        .map(|k| k / 1000.0)
        .collect();

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);

    let sky = Color::Rgb(56, 189, 248);
    let green = Color::Rgb(52, 211, 153);

    if net_mbps.is_empty() {
        let lines = render_braille_standby_chart_lines(
            rows[0].width as usize,
            rows[0].height as usize,
            20.0,
            8.0,
            " Mbps",
            "Play any video to see your live connection speed wave",
            sky,
            &theme,
        );
        frame.render_widget(Paragraph::new(lines), rows[0]);
        frame.render_widget(
            Paragraph::new(Span::styled(
                " Waiting for playback to start...",
                Style::default().fg(theme.text_dim),
            )),
            rows[1],
        );
        return;
    }

    let cur = net_mbps.last().copied().unwrap_or(0.0);
    let avg = net_mbps.iter().sum::<f64>() / net_mbps.len().max(1) as f64;
    let peak = net_mbps.iter().copied().fold(0.0_f64, f64::max);
    let headroom = if state.live_playback.paused_for_cache {
        "Catching up..."
    } else if avg >= 5.0 {
        "Plenty of headroom"
    } else {
        "Steady stream"
    };

    let lines = render_braille_dual_chart_lines(
        &net_mbps,
        None,
        None,
        rows[0].width as usize,
        rows[0].height as usize,
        10.0,
        "M",
        sky,
        green,
        &theme,
    );
    frame.render_widget(Paragraph::new(lines), rows[0]);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" Current: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{cur:.1} Mbps  "),
                Style::default().fg(sky).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("Average: {avg:.1} Mbps  "), Style::default().fg(theme.text)),
            Span::styled(format!("Peak: {peak:.1} Mbps  ·  "), Style::default().fg(theme.text_dim)),
            Span::styled(headroom, Style::default().fg(green)),
        ])),
        rows[1],
    );
}

fn render_network_and_live_controls(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let focused = state.studio.pane_focus == 0;
    let blk = section_block(" Network Protection & Buffer ", focused, &theme);
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    push_pane_hit(&mut state.live_playback.play_hitboxes, area, 0);
    if inner.width < 22 || inner.height < 6 {
        return;
    }

    let is_live_stream = state.live_playback.is_live_stream
        || state
            .active_selected_video()
            .is_some_and(|v| v.is_live_stream());
    let live_mode = state.config.live_mode;
    let net_mode = state.config.network_mode;

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // 0: Connection Mode pills
            Constraint::Length(1), // 1: Auto Quality Drop on Stall
            Constraint::Length(1), // 2: IPv4 Route Fix
            Constraint::Length(1), // 3: Compact Buffer Summary
            Constraint::Length(1), // 4: Spacer
            Constraint::Length(1), // 5: Live Latency Mode pills
            Constraint::Length(1), // 6: Jump to Live / Watch From Start
            Constraint::Min(0),
        ])
        .split(inner);

    let lag = state.live_playback.live_edge_lag_secs(state.active_playback_pos);
    let stalls = state.live_playback.stall_count;
    let hits = &mut state.live_playback.play_hitboxes;
    let green = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);
    let sky = Color::Rgb(56, 189, 248);

    // 0: Connection Mode pills
    let net_pills = [
        (NetworkMode::Normal, "Full Speed", green),
        (NetworkMode::CongestedWifi, "Slow Wi-Fi", amber),
        (NetworkMode::UltraSaver, "Data Saver", sky),
    ]
    .into_iter()
    .map(|(m, lbl, col)| {
        let active = m == net_mode;
        (
            if active { format!("[{lbl}]") } else { format!(" {lbl} ") },
            pill_style(active, col, theme.text_dim),
            PlayOptionsHit::SetNetworkMode(m),
        )
    })
    .collect::<Vec<_>>();
    render_inline_pills(
        frame,
        rows[0],
        Some((" Wi-Fi:   ", Style::default().fg(theme.text_dim))),
        &net_pills,
        hits,
    );

    // 1: Auto Quality Drop on Buffer
    let abr_on = state.config.auto_abr_downshift;
    render_inline_pills(
        frame,
        rows[1],
        Some((" Guard:   ", Style::default().fg(theme.text_dim))),
        &[(
            if abr_on {
                "[Auto-Lower Quality on Stall: ON]".to_string()
            } else {
                "[Auto-Lower Quality on Stall: OFF]".to_string()
            },
            pill_style(abr_on, green, theme.text_dim),
            PlayOptionsHit::ToggleAutoAbr,
        )],
        hits,
    );

    // 2: IPv4 Route Fix
    let ipv4_on = state.config.force_ipv4;
    render_inline_pills(
        frame,
        rows[2],
        Some((" Routing: ", Style::default().fg(theme.text_dim))),
        &[(
            if ipv4_on {
                "[IPv4 Route Fix: ON]".to_string()
            } else {
                "[IPv4 Route Fix: OFF]".to_string()
            },
            pill_style(ipv4_on, amber, theme.text_dim),
            PlayOptionsHit::ToggleForceIpv4,
        )],
        hits,
    );

    // 3: Clean 1-line Buffer Summary
    let cache_mode = if net_mode.use_disk_cache() { "Disk + RAM" } else { "RAM" };
    let readahead = net_mode.vod_readahead_secs();
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" Buffer:  ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{readahead}s ahead · {cache_mode} · Stalls: {stalls}"),
                Style::default().fg(theme.text),
            ),
        ])),
        rows[3],
    );

    // 5: Live Stream Mode pills
    let live_modes = [
        (LiveStreamMode::Off, "Standard"),
        (LiveStreamMode::BalancedLive, "Balanced"),
        (LiveStreamMode::LowLatency, "Low Lag"),
        (LiveStreamMode::SmoothDvr, "Smooth DVR"),
    ];
    let lat_pills = live_modes
        .into_iter()
        .map(|(m, friendly)| {
            let active = m == live_mode;
            (
                if active { format!("[{friendly}]") } else { format!(" {friendly} ") },
                pill_style(active, theme.primary, theme.text_dim),
                PlayOptionsHit::SetLiveMode(m),
            )
        })
        .collect::<Vec<_>>();
    render_inline_pills(
        frame,
        rows[5],
        Some((" Live:    ", Style::default().fg(theme.text_dim))),
        &lat_pills,
        hits,
    );

    // 6: Live Actions (shown cleanly when watching a livestream or ready)
    let jump_lbl = if is_live_stream {
        format!("[Jump to Live (-{lag:.0}s)]")
    } else {
        "[Jump to Live]".to_string()
    };
    render_inline_pills(
        frame,
        rows[6],
        Some((" Actions: ", Style::default().fg(theme.text_dim))),
        &[
            (
                jump_lbl,
                Style::default().fg(green).add_modifier(Modifier::BOLD),
                PlayOptionsHit::JumpToLiveEdge,
            ),
            (
                "[Watch From Start]".to_string(),
                Style::default().fg(sky),
                PlayOptionsHit::PlayLiveFromStart,
            ),
        ],
        hits,
    );
}

fn render_recent_activity(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let focused = state.studio.pane_focus == 1;
    let blk = section_block(" Recent Activity ", focused, &theme);
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    if inner.width < 22 || inner.height < 4 {
        return;
    }

    let filter = state.studio.event_log_filter;
    let events: Vec<_> = state
        .live_playback
        .telemetry_history
        .events
        .iter()
        .rev()
        .filter(|e| filter.matches(e.kind))
        .cloned()
        .collect();

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(2)])
        .split(inner);

    let hits = &mut state.live_playback.play_hitboxes;
    let mut filter_pills = EventLogFilter::ALL
        .iter()
        .map(|f| {
            let active = *f == filter;
            (
                if active {
                    format!("[{}]", f.label())
                } else {
                    format!(" {} ", f.label())
                },
                pill_style(active, theme.accent, theme.text_dim),
                PlayOptionsHit::SetEventLogFilter(*f),
            )
        })
        .collect::<Vec<_>>();
    filter_pills.push((
        "[ Report Issue ]".to_string(),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
        PlayOptionsHit::ReportIssue,
    ));
    render_inline_pills(
        frame,
        rows[0],
        Some((" Show: ", Style::default().fg(theme.text_dim))),
        &filter_pills,
        hits,
    );

    let log_area = rows[1];
    let mut lines = Vec::new();
    if events.is_empty() {
        lines.push(Line::from(Span::styled(
            "   No playback events yet — activity appears here as you watch.",
            Style::default().fg(theme.text_dim),
        )));
    } else {
        let cap = log_area.height as usize;
        let max_w = log_area.width.saturating_sub(12) as usize;
        for ev in events.iter().take(cap) {
            let tag_col = match ev.kind {
                "SKIP" => Color::Rgb(52, 211, 153),
                "ERR" | "WARN" => Color::Rgb(248, 113, 113),
                _ => theme.secondary,
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {} ", format_hms(ev.media_pos_secs)),
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    truncate_words(&ev.summary, max_w),
                    Style::default().fg(if ev.kind == "SKIP" { tag_col } else { theme.text }),
                ),
            ]));
        }
    }
    frame.render_widget(Paragraph::new(lines), log_area);
    push_pane_hit(hits, area, 1);
}
