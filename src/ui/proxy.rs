//! Dual-Mode Proxy & Tunnel Modal (`ActiveOverlay::Proxy`):
//! - Quick Tab (Casual / Sprout): One-click Auto-Detect & Connect, single URI, Scope, Remote DNS, Quick Presets
//! - Manual Tab (Pro / Savage): Full structured Protocol, Host, Port, masked Auth, Scope, mpv Override,
//!   yt-dlp Routing, no_proxy Bypass, Bridge Port, Timeout, and System Env controls

use crate::config::PROXY_PRESETS;
use crate::state::{
    active_modal_rect_for, centered_rect, ActiveOverlay, AppState, ProxyHealthStatus, ProxyHit,
    ProxyModalTab,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};

pub fn render_proxy_modal(frame: &mut Frame, state: &mut AppState) {
    state.proxy_modal.hitboxes.clear();
    let theme = state.base_theme();
    let area = active_modal_rect_for(
        frame.area(),
        ActiveOverlay::Proxy,
        state.config.modal_proportion,
        state.is_lite_mode(),
    )
    .unwrap_or_else(|| centered_rect(76, 72, frame.area()));
    frame.render_widget(Clear, area);

    let tab = state.proxy_modal.tab;
    let tab_title = match tab {
        ProxyModalTab::Quick => " ◈ PROXY & TUNNEL   [ Quick ]  Manual ",
        ProxyModalTab::Manual => " ◈ PROXY & TUNNEL    Quick  [ Manual ] ",
    };

    // Clickable Quick / Manual tabs on top border title bar
    let title_x = area.x.saturating_add(1);
    let quick_x = title_x.saturating_add(20);
    let manual_x = quick_x.saturating_add(10);
    if area.width > 38 {
        state
            .proxy_modal
            .hitboxes
            .push((Rect::new(quick_x, area.y, 9, 1), ProxyHit::Tab(ProxyModalTab::Quick)));
        state
            .proxy_modal
            .hitboxes
            .push((Rect::new(manual_x, area.y, 10, 1), ProxyHit::Tab(ProxyModalTab::Manual)));
    }

    let pm = &state.proxy_modal;
    let cfg = &state.config.proxy;

    let outer = Block::default()
        .title(Span::styled(
            tab_title,
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.secondary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2), // Live status & mpv bridge banner
            Constraint::Min(10),   // Quick or Manual body
            Constraint::Length(2), // Footer keybinds
        ])
        .split(inner);

    // 1. Live Status & Bridge Banner
    let (status_dot, status_color, status_text) = if pm.is_detecting {
        (
            "●",
            theme.accent,
            "Scanning OS proxy, env vars, and local ports (V2Ray, Clash, Sing-box, Tor, SSH)..."
                .to_string(),
        )
    } else if pm.is_testing {
        (
            "●",
            theme.accent,
            "Testing YouTube reachability through configured proxy...".to_string(),
        )
    } else if !cfg.enabled {
        (
            "○",
            theme.text_dim,
            "Direct Connection (Proxy OFF)".to_string(),
        )
    } else {
        match &pm.health {
            ProxyHealthStatus::Connected { latency_ms, detail } => (
                "●",
                Color::Rgb(52, 211, 153),
                format!(
                    "Connected · {} · {}ms · {}",
                    cfg.protocol().label(),
                    latency_ms,
                    detail
                ),
            ),
            ProxyHealthStatus::Error(err) => (
                "●",
                Color::Rgb(248, 113, 113),
                format!("Error · {err}"),
            ),
            ProxyHealthStatus::Idle => {
                let target = if !cfg.redacted_display_url().is_empty() {
                    cfg.redacted_display_url()
                } else if cfg.follow_system_env {
                    "System / Env Proxy".to_string()
                } else {
                    "(no address set)".to_string()
                };
                (
                    "●",
                    theme.accent,
                    format!(
                        "Active (untested) · {} · {} · press [t] to test",
                        cfg.scope.label(),
                        target
                    ),
                )
            }
        }
    };

    let bridge_line = if cfg.enabled && cfg.scope.includes_mpv() {
        if let Some(ref baddr) = pm.bridge_addr {
            format!("mpv Bridge: Active on {baddr} (automatic SOCKS5 -> HTTP tunnel)")
        } else if cfg
            .parsed_mpv()
            .map(|p| p.protocol.is_socks5())
            .unwrap_or(false)
        {
            "mpv Bridge: Waiting to bind local tunnel...".to_string()
        } else if cfg.effective_mpv_proxy_url().is_some() {
            "mpv Route: Direct HTTP proxy (--http-proxy)".to_string()
        } else {
            "mpv Route: No proxy address configured".to_string()
        }
    } else if cfg.enabled {
        "mpv Route: Direct (Scope set to App Only)".to_string()
    } else {
        "mpv Route: Direct · Press [a] for 1-click auto-setup".to_string()
    };

    let status_lines = vec![
        Line::from(vec![
            Span::styled(" Status: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{status_dot} "),
                Style::default()
                    .fg(status_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                status_text,
                Style::default()
                    .fg(status_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("         ", Style::default().fg(theme.text_dim)),
            Span::styled(bridge_line, Style::default().fg(theme.text_dim)),
        ]),
    ];
    frame.render_widget(Paragraph::new(status_lines), chunks[0]);

    // 2. Body: Quick (Casual) or Manual (Pro)
    let editing = state.proxy_modal.editing;
    let pm_tab = state.proxy_modal.tab;
    match pm_tab {
        ProxyModalTab::Quick => render_quick_body(frame, chunks[1], state),
        ProxyModalTab::Manual => render_manual_body(frame, chunks[1], state),
    }

    // 3. Footer Keybinds
    let footer_spans = if editing {
        vec![
            Span::styled(" [Enter] Save ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(" · ", Style::default().fg(theme.divider)),
            Span::styled("[Esc] Cancel Edit ", Style::default().fg(theme.text_dim)),
            Span::styled(" · ", Style::default().fg(theme.divider)),
            Span::styled("[Ctrl+U] Clear ", Style::default().fg(theme.text_dim)),
        ]
    } else {
        match pm_tab {
            ProxyModalTab::Quick => vec![
                Span::styled(" [a] Auto-Setup ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Enter] Toggle/Edit ", Style::default().fg(theme.accent)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[v] Paste ", Style::default().fg(theme.secondary)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[p] Preset ", Style::default().fg(theme.secondary)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[t] Test ", Style::default().fg(theme.accent)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Tab] Manual (Pro) ", Style::default().fg(theme.text)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Esc] Close ", Style::default().fg(theme.text_dim)),
            ],
            ProxyModalTab::Manual => vec![
                Span::styled(" [Enter] Edit/Cycle ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[a] Auto-Detect ", Style::default().fg(theme.primary)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[v] Paste URI ", Style::default().fg(theme.secondary)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[t] Test ", Style::default().fg(theme.accent)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[r] Reset ", Style::default().fg(theme.text_dim)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Tab] Quick ", Style::default().fg(theme.text)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Esc] Close ", Style::default().fg(theme.text_dim)),
            ],
        }
    };

    frame.render_widget(
        Paragraph::new(Line::from(footer_spans))
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        chunks[2],
    );
}

fn render_quick_body(frame: &mut Frame, area: ratatui::layout::Rect, state: &mut AppState) {
    let theme = state.base_theme();

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4), // Hero One-Click Auto-Detect card
            Constraint::Length(1), // Spacer
            Constraint::Min(5),    // 4 clean Casual rows
            Constraint::Length(3), // Quick Presets strip
        ])
        .split(area);

    state
        .proxy_modal
        .hitboxes
        .push((sections[0], ProxyHit::AutoDetect));

    let pm = &state.proxy_modal;
    let cfg = &state.config.proxy;

    // Hero One-Click Auto-Detect Card
    let hero_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if pm.is_detecting {
            theme.accent
        } else {
            theme.primary
        }));
    let hero_inner = hero_block.inner(sections[0]);
    frame.render_widget(hero_block, sections[0]);

    let hero_lines = vec![
        Line::from(vec![
            Span::styled(
                " [a] ◈ ONE-CLICK AUTO-DETECT & CONNECT ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            if let Some(ref src) = pm.last_detected_source {
                Span::styled(format!(" ({src})"), Style::default().fg(theme.text_dim))
            } else {
                Span::raw("")
            },
        ]),
        Line::from(Span::styled(
            "     Scans OS & local apps (V2Ray, Clash, Sing-box, Tor, SSH) & wires App + mpv.",
            Style::default().fg(theme.text_dim),
        )),
    ];
    frame.render_widget(Paragraph::new(hero_lines).wrap(Wrap { trim: false }), hero_inner);

    // 4 Quick Setting Rows
    let display_url = if pm.editing && pm.quick_cursor == 2 {
        format!("{}▎", pm.edit_buf)
    } else if !cfg.redacted_display_url().is_empty() {
        let mut s = cfg.redacted_display_url();
        if !cfg.username.trim().is_empty() {
            s.push_str("  [auth]");
        }
        s
    } else {
        "(empty — press [a] Auto-Detect, [v] Paste, or [Enter] to type)".to_string()
    };

    let rows: [(&str, String, &str); 4] = [
        (
            "Enable Proxy",
            if cfg.enabled { "[ ON ]" } else { "[ OFF ]" }.to_string(),
            "Master switch for proxy routing",
        ),
        (
            "Route Scope",
            format!("[ {} ▾ ]", cfg.scope.recommended_label()),
            "Apply to App + mpv, App Only, or mpv Only",
        ),
        (
            "Proxy Address",
            display_url,
            "socks5h://, socks5://, http://, https:// or host:port",
        ),
        (
            "Remote DNS (Leak Guard)",
            if cfg.remote_dns { "[ ON ]" } else { "[ OFF ]" }.to_string(),
            "Resolves YouTube DNS through SOCKS5 proxy (socks5h://)",
        ),
    ];

    let mut row_lines = Vec::with_capacity(rows.len());
    for (idx, (label, value, hint)) in rows.iter().enumerate() {
        let sel = idx == pm.quick_cursor;
        let is_editing_this = sel && pm.editing;
        let marker = if sel { " ▸ " } else { "   " };
        let label_st = if sel {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let val_st = if is_editing_this {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if idx == 0 {
            Style::default()
                .fg(if cfg.enabled {
                    Color::Rgb(52, 211, 153)
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD)
        } else if sel {
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        row_lines.push(Line::from(vec![
            Span::styled(marker, Style::default().fg(theme.primary)),
            Span::styled(format!("{label:<24}"), label_st),
            Span::styled(value.clone(), val_st),
            if sel && !is_editing_this && sections[2].width > 74 {
                Span::styled(format!("   {hint}"), Style::default().fg(theme.text_dim))
            } else {
                Span::raw("")
            },
        ]));
    }
    frame.render_widget(Paragraph::new(row_lines), sections[2]);

    // Quick Presets Strip
    let mut preset_spans = vec![Span::styled(
        " Quick Presets ([p]): ",
        Style::default()
            .fg(theme.secondary)
            .add_modifier(Modifier::BOLD),
    )];
    let mut preset_hitboxes: Vec<(Rect, ProxyHit)> = Vec::new();
    let preset_y = sections[3].y.saturating_add(1); // below top border
    let mut preset_x = sections[3].x.saturating_add(" Quick Presets ([p]): ".chars().count() as u16);
    for (i, preset) in PROXY_PRESETS.iter().enumerate() {
        let active = cfg.redacted_display_url().eq_ignore_ascii_case(preset.url);
        let style = if active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if i == pm.preset_idx % PROXY_PRESETS.len() {
            Style::default().fg(theme.text)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let rendered_lbl = if active {
            format!("[{}]", preset.short_label)
        } else {
            preset.short_label.to_string()
        };
        let w = rendered_lbl.chars().count() as u16;
        if preset_x.saturating_add(w) <= sections[3].right() && preset_y < sections[3].bottom() {
            preset_hitboxes.push((Rect::new(preset_x, preset_y, w, 1), ProxyHit::Preset(i)));
        }
        preset_x = preset_x.saturating_add(w + 3);
        preset_spans.push(Span::styled(rendered_lbl, style));
        if i + 1 < PROXY_PRESETS.len() {
            preset_spans.push(Span::styled(" · ", Style::default().fg(theme.divider)));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(preset_spans))
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .borders(Borders::TOP)
                    .border_style(Style::default().fg(theme.divider)),
            ),
        sections[3],
    );

    for idx in 0..rows.len() {
        let ry = sections[2].y.saturating_add(idx as u16);
        if ry < sections[2].bottom() {
            state
                .proxy_modal
                .hitboxes
                .push((Rect::new(sections[2].x, ry, sections[2].width, 1), ProxyHit::QuickRow(idx)));
        }
    }
    state.proxy_modal.hitboxes.extend(preset_hitboxes);
}

fn render_manual_body(frame: &mut Frame, area: ratatui::layout::Rect, state: &mut AppState) {
    let theme = state.base_theme();
    let pm = &state.proxy_modal;
    let cfg = &state.config.proxy;

    let masked_pass = if cfg.password.is_empty() {
        "(none)".to_string()
    } else {
        "•".repeat(cfg.password.chars().count().clamp(4, 14))
    };

    let row_val = |idx: usize, fallback: String| -> String {
        if pm.editing && pm.manual_cursor == idx {
            if idx == 5 {
                // Mask password even while typing
                format!("{}▎", "•".repeat(pm.edit_buf.chars().count()))
            } else {
                format!("{}▎", pm.edit_buf)
            }
        } else {
            fallback
        }
    };

    let rows: Vec<(&str, String, &str)> = vec![
        (
            "Enable Proxy",
            if cfg.enabled { "[ ON ]" } else { "[ OFF ]" }.to_string(),
            "Master toggle",
        ),
        (
            "Protocol",
            format!("[ {} ▾ ]", cfg.protocol().label()),
            "Cycle SOCKS5h / SOCKS5 / HTTP / HTTPS",
        ),
        (
            "Host",
            row_val(2, cfg.host()),
            "IPv4, IPv6, or hostname (e.g. 127.0.0.1)",
        ),
        (
            "Port",
            row_val(3, cfg.port().to_string()),
            "1 - 65535 (e.g. 10808, 7890, 9050)",
        ),
        (
            "Username",
            row_val(
                4,
                if cfg.username.trim().is_empty() {
                    "(none)".to_string()
                } else {
                    cfg.username.clone()
                },
            ),
            "Optional RFC 1929 / HTTP Basic auth user",
        ),
        (
            "Password",
            row_val(5, masked_pass),
            "Optional auth password (masked)",
        ),
        (
            "Route Scope",
            format!("[ {} ▾ ]", cfg.scope.label()),
            "App + mpv, App Only, or mpv Only",
        ),
        (
            "mpv Proxy Override",
            row_val(
                7,
                if cfg.mpv_url.trim().is_empty() {
                    "(inherit primary)".to_string()
                } else {
                    cfg.redacted_mpv_display_url()
                },
            ),
            "Optional separate proxy URI for mpv only",
        ),
        (
            "yt-dlp Routing",
            format!("[ {} ▾ ]", cfg.ytdlp_route.label()),
            "Feeds, extractor metadata & vault downloads",
        ),
        (
            "Bypass (no_proxy)",
            row_val(9, cfg.no_proxy.clone()),
            "Comma-separated hosts bypassing proxy",
        ),
        (
            "Local Bridge Port",
            row_val(
                10,
                if cfg.bridge_port == 0 {
                    "0 (Auto)".to_string()
                } else {
                    cfg.bridge_port.to_string()
                },
            ),
            "127.0.0.1 port for mpv SOCKS5 bridge (0=auto)",
        ),
        (
            "Connect Timeout",
            row_val(11, format!("{} ms", cfg.connect_timeout_ms)),
            "Probe & handshake timeout (1500-30000 ms)",
        ),
        (
            "Follow System Env",
            if cfg.follow_system_env { "[ ON ]" } else { "[ OFF ]" }.to_string(),
            "Inherit ALL_PROXY / HTTPS_PROXY when URL empty",
        ),
    ];

    let inner = area.inner(Margin {
        horizontal: 0,
        vertical: 0,
    });
    let visible = inner.height as usize;
    let cursor = pm.manual_cursor.min(rows.len().saturating_sub(1));
    let scroll_top = if visible == 0 || cursor < visible {
        0
    } else {
        cursor + 1 - visible
    };

    let mut lines = Vec::with_capacity(visible.min(rows.len()));
    for (idx, (label, value, hint)) in rows
        .iter()
        .enumerate()
        .skip(scroll_top)
        .take(visible.max(1))
    {
        let sel = idx == cursor;
        let is_editing_this = sel && pm.editing;
        let marker = if sel { " ▸ " } else { "   " };
        let label_st = if sel {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let val_st = if is_editing_this {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if idx == 0 {
            Style::default()
                .fg(if cfg.enabled {
                    Color::Rgb(52, 211, 153)
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD)
        } else if sel {
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD)
        } else if value.starts_with('(') {
            Style::default().fg(theme.text_dim)
        } else {
            Style::default().fg(theme.text)
        };

        let mut spans = vec![
            Span::styled(marker, Style::default().fg(theme.primary)),
            Span::styled(format!("{label:<22}"), label_st),
            Span::styled(value.clone(), val_st),
        ];
        if sel && !is_editing_this && inner.width > 72 {
            spans.push(Span::styled(
                format!("   · {hint}"),
                Style::default().fg(theme.text_dim),
            ));
        }
        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(lines), inner);

    for (vis_idx, idx) in (scroll_top..rows.len()).take(visible.max(1)).enumerate() {
        let ry = inner.y.saturating_add(vis_idx as u16);
        if ry < inner.bottom() {
            state
                .proxy_modal
                .hitboxes
                .push((Rect::new(inner.x, ry, inner.width, 1), ProxyHit::ManualRow(idx)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_proxy_modal_renders_quick_and_manual_tabs_without_emoji() {
        let mut st = AppState::new(Config::default());
        st.overlay = ActiveOverlay::Proxy;
        st.config.proxy.enabled = true;
        st.config.proxy.url = "socks5h://127.0.0.1:10808".to_string();
        st.config.proxy.username = "prouser".to_string();
        st.config.proxy.password = "supersecret".to_string();
        st.proxy_modal.bridge_addr = Some("127.0.0.1:54321".to_string());
        st.proxy_modal.health = ProxyHealthStatus::Connected {
            latency_ms: 42,
            detail: "YouTube reachable in 42ms".to_string(),
        };

        // Quick tab
        st.proxy_modal.tab = ProxyModalTab::Quick;
        let mut term = Terminal::new(TestBackend::new(110, 34)).unwrap();
        term.draw(|f| render_proxy_modal(f, &mut st)).unwrap();
        let quick_txt: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(quick_txt.contains("ONE-CLICK AUTO-DETECT & CONNECT"));
        assert!(quick_txt.contains("socks5h://127.0.0.1:10808"));
        assert!(quick_txt.contains("127.0.0.1:54321"));
        assert!(!quick_txt.contains("supersecret"), "password must never leak in UI");
        assert!(!quick_txt.contains('⚡'));
        assert!(!quick_txt.contains('🛡'));
        assert!(!st.proxy_modal.hitboxes.is_empty());

        // Manual (Pro) tab (including redacted mpv_url with credentials)
        st.config.proxy.mpv_url = "http://alice:mpvsecret@10.0.0.2:8080".to_string();
        st.proxy_modal.tab = ProxyModalTab::Manual;
        let mut term_m = Terminal::new(TestBackend::new(110, 34)).unwrap();
        term_m.draw(|f| render_proxy_modal(f, &mut st)).unwrap();
        let manual_txt: String = term_m
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(manual_txt.contains("Protocol"));
        assert!(manual_txt.contains("mpv Proxy Override"));
        assert!(manual_txt.contains("yt-dlp Routing"));
        assert!(manual_txt.contains("Bypass (no_proxy)"));
        assert!(manual_txt.contains("Local Bridge Port"));
        assert!(manual_txt.contains("Follow System Env"));
        assert!(!manual_txt.contains("supersecret"), "password must be masked in Manual tab");
        assert!(!manual_txt.contains("mpvsecret"), "mpv_url password must be redacted in Manual tab");
    }
}
