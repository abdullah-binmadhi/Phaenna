//! Modular Google Account Hub & Multi-Backend Sign-In Modal (`[L]`).
//!
//! Organised into 4 focused tabs to keep the modal spacious and uncluttered:
//!   [1] Accounts      — Active identity, capabilities matrix, linked accounts & Guest Mode
//!   [2] Browser Popup — Manual browser selector dropdown (major + indie + custom browsers)
//!   [3] Cookie Import — Human-friendly step-by-step Netscape `cookies.txt` import guide
//!   [4] OAuth PKCE    — Human-friendly step-by-step system-browser OAuth 2.0 PKCE guide

use crate::services::auth::{
    cached_browser_catalog, now_unix_secs, resolve_oauth_client, AuthCapabilities,
    BrowserCatalogEntry, BrowserSignInEngine, LoginStep, LoginTab,
    GOOGLE_YOUTUBE_SERVICE_LOGIN_URL,
};
use crate::state::{centered_rect, ActiveOverlay, AppState, LoginHit};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};

pub fn render_login_modal(frame: &mut Frame, state: &mut AppState) {
    state.login_hitboxes.clear();
    let theme = state.base_theme();
    let area = crate::state::active_modal_rect_for(
        frame.area(),
        ActiveOverlay::Login,
        state.config.modal_proportion,
        state.is_lite_mode(),
    )
    .unwrap_or_else(|| centered_rect(84, 78, frame.area()));
    frame.render_widget(Clear, area);

    let step = state.login_ui.step;
    let tab = state.login_ui.tab;
    let status_pill = if state.login_ui.busy
        || matches!(
            step,
            LoginStep::AwaitingBrowserPopup | LoginStep::AwaitingOAuthPkce
        ) {
        " SIGNING IN "
    } else if state.auth_vault.is_authenticated() {
        " SIGNED IN "
    } else {
        " ○ GUEST "
    };

    let outer = Block::default()
        .title(Span::styled(
            format!(" PHAENNA — GOOGLE ACCOUNT ·{status_pill}"),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 36 || inner.height < 12 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // 0: Clean 4-tab pill bar
            Constraint::Min(9),    // 1: Single focused panel for active tab/step
            Constraint::Length(3), // 2: Live status / error banner
        ])
        .split(inner);

    render_tab_bar(frame, chunks[0], state);

    match step {
        LoginStep::AwaitingBrowserPopup => render_awaiting_browser_popup(frame, chunks[1], state),
        LoginStep::AwaitingOAuthPkce => render_awaiting_oauth_pkce(frame, chunks[1], state),
        LoginStep::Hub => match tab {
            LoginTab::Accounts => render_accounts_tab(frame, chunks[1], state),
            LoginTab::BrowserPopup => render_browser_popup_tab(frame, chunks[1], state),
            LoginTab::CookieImport => render_cookie_import_tab(frame, chunks[1], state),
            LoginTab::OAuthPkce => render_oauth_pkce_tab(frame, chunks[1], state),
        },
    }

    render_status_banner(frame, chunks[2], state);
}

fn render_tab_bar(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = state.base_theme();
    let active_tab = state.login_ui.tab;
    let compact = area.width < 82;
    let locked = state.login_ui.step != LoginStep::Hub;

    let mut spans = Vec::new();
    let mut cur_x = area.x;
    for (idx, tab) in LoginTab::ALL.iter().enumerate() {
        let is_active = *tab == active_tab;
        let lbl = if compact {
            format!(" [{}] {} ", tab.shortcut(), tab.short_label())
        } else {
            format!(" [{}] {} ", tab.shortcut(), tab.label())
        };
        let w = lbl.chars().count() as u16;
        if !locked && cur_x < area.x + area.width {
            let clamped_w = w.min((area.x + area.width).saturating_sub(cur_x));
            if clamped_w > 0 {
                state.login_hitboxes.push((
                    Rect::new(cur_x, area.y, clamped_w, 1),
                    LoginHit::Tab(idx),
                ));
            }
        }
        cur_x = cur_x.saturating_add(w);
        let st = if is_active {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if locked {
            Style::default().fg(theme.divider)
        } else {
            Style::default().fg(theme.text_dim)
        };
        spans.push(Span::styled(lbl, st));
        if idx + 1 < LoginTab::ALL.len() {
            spans.push(Span::styled("│", Style::default().fg(theme.divider)));
            cur_x = cur_x.saturating_add(1);
        }
    }

    if !compact && area.width >= 92 {
        let hint = if locked {
            "  [Esc] Cancel"
        } else {
            "  [Tab] Switch"
        };
        spans.push(Span::styled(hint, Style::default().fg(theme.text_dim)));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn capability_spans(caps: AuthCapabilities, dim_color: Color) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let pills = caps.summary_pills();
    for (idx, (name, enabled)) in pills.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(dim_color)));
        }
        if *enabled {
            spans.push(Span::styled(
                format!("✓ {name}"),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!("○ {name}"),
                Style::default().fg(dim_color),
            ));
        }
    }
    spans
}

fn render_accounts_tab(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = state.base_theme();
    let identity_h = if state.auth_vault.is_authenticated() {
        10
    } else {
        8
    };
    let vchunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(identity_h), Constraint::Min(4)])
        .split(area);

    if let Some(active) = state.auth_vault.active_account().cloned() {
        let ttl_str = match active.token_ttl_secs(now_unix_secs()) {
            Some(secs) if secs > 60 => format!("Valid ~{}m (Auto-refreshing)", secs / 60),
            Some(_) => "Refreshing soon (auto)".to_string(),
            None => "Session cookie jar active".to_string(),
        };
        let vault_str = crate::config::Config::auth_vault_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "~/.config/phaenna/auth.json".to_string());

        let profile_blk = Block::default()
            .title(Span::styled(
                " ACTIVE GOOGLE IDENTITY ",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Green));
        let card_inner = profile_blk.inner(vchunks[0]);

        let mut cap_line = vec![Span::styled(
            "  Access    : ",
            Style::default().fg(theme.text_dim),
        )];
        cap_line.extend(capability_spans(active.capabilities(), theme.text_dim));

        let channel_prefix = "  Channel   : ";
        let (channel_value, channel_color) = if let Some(profile) = active.active_profile() {
            let label = match profile.handle.as_deref() {
                Some(h) if !h.is_empty() && h != profile.name => {
                    format!("{} ({h}) · Brand", profile.name)
                }
                _ => format!("{} · Brand", profile.name),
            };
            (label, theme.primary)
        } else if !active.profiles.is_empty() {
            (
                format!("Personal ({} brand available)", active.profiles.len()),
                theme.text,
            )
        } else {
            ("Personal".to_string(), theme.text)
        };
        let switch_btn = " [Switch Profile (m)] ";
        let sync_btn = " [Sync (r)] ";
        let guest_btn = " [Guest (g)] ";

        // Register clickable buttons on line index 1 of card_inner ("Channel : ...")
        if card_inner.height >= 2 {
            let btn_y = card_inner.y + 1;
            let mut bx = card_inner
                .x
                .saturating_add(channel_prefix.chars().count() as u16)
                .saturating_add(channel_value.chars().count() as u16)
                .saturating_add(2);
            let max_x = card_inner.x.saturating_add(card_inner.width);
            if bx < max_x {
                let sw = (switch_btn.chars().count() as u16).min(max_x.saturating_sub(bx));
                if sw > 0 {
                    state
                        .login_hitboxes
                        .push((Rect::new(bx, btn_y, sw, 1), LoginHit::CycleProfile));
                }
                bx = bx.saturating_add(switch_btn.chars().count() as u16 + 1);
            }
            if bx < max_x {
                let syw = (sync_btn.chars().count() as u16).min(max_x.saturating_sub(bx));
                if syw > 0 {
                    state
                        .login_hitboxes
                        .push((Rect::new(bx, btn_y, syw, 1), LoginHit::SyncProfiles));
                }
                bx = bx.saturating_add(sync_btn.chars().count() as u16 + 1);
            }
            if bx < max_x {
                let gw = (guest_btn.chars().count() as u16).min(max_x.saturating_sub(bx));
                if gw > 0 {
                    state
                        .login_hitboxes
                        .push((Rect::new(bx, btn_y, gw, 1), LoginHit::GuestMode));
                }
            }
        }

        let profile_lines = vec![
            Line::from(vec![
                Span::styled("  Account   : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    active.display_name.clone(),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    active
                        .channel_handle
                        .as_deref()
                        .map(|h| format!(" ({h})"))
                        .unwrap_or_default(),
                    Style::default().fg(theme.secondary),
                ),
            ]),
            Line::from(vec![
                Span::styled(channel_prefix, Style::default().fg(theme.text_dim)),
                Span::styled(
                    channel_value,
                    Style::default()
                        .fg(channel_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    switch_btn,
                    Style::default()
                        .fg(if active.profiles.is_empty() {
                            theme.text_dim
                        } else {
                            theme.secondary
                        })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(sync_btn, Style::default().fg(theme.accent)),
                Span::raw(" "),
                Span::styled(guest_btn, Style::default().fg(theme.text_dim)),
            ]),
            Line::from(vec![
                Span::styled("  Email     : ", Style::default().fg(theme.text_dim)),
                Span::styled(active.email.clone(), Style::default().fg(theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  Method    : ", Style::default().fg(theme.text_dim)),
                Span::styled(active.auth_kind.label(), Style::default().fg(theme.primary)),
            ]),
            Line::from(vec![
                Span::styled("  Token TTL : ", Style::default().fg(theme.text_dim)),
                Span::styled(ttl_str, Style::default().fg(theme.accent)),
            ]),
            Line::from(vec![
                Span::styled("  Vault     : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{vault_str} (mode 0600)"),
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::from(cap_line),
        ];
        frame.render_widget(Paragraph::new(profile_lines).block(profile_blk), vchunks[0]);
    } else {
        let guest_blk = Block::default()
            .title(Span::styled(
                " GUEST MODE — PUBLIC BROWSING ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));

        let guest_lines = vec![
            Line::raw(""),
            Line::from(vec![
                Span::styled("  Session   : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    "Anonymous Guest (no account needed for public videos)",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Access    : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    "✓ Public Search · ✓ Video & Live Playback · ",
                    Style::default().fg(Color::Green),
                ),
                Span::styled(
                    "○ Personal Feeds / History",
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::raw(""),
            Line::from(Span::styled(
                "  Want to sign in? Pick [2] Browser Popup, [3] Cookie Import, or [4] OAuth PKCE.",
                Style::default().fg(theme.text_dim),
            )),
        ];
        frame.render_widget(
            Paragraph::new(guest_lines)
                .block(guest_blk)
                .wrap(Wrap { trim: false }),
            vchunks[0],
        );
    }

    let compact_title = vchunks[1].width < 94;
    let accts_title = if compact_title {
        format!(
            " LINKED ({}) — [Enter] Switch · [m] Profile · [g] Guest · [+] Add · [x] Del ",
            state.auth_vault.accounts.len()
        )
    } else {
        format!(
            " LINKED ACCOUNTS ({}) — [↑/↓] Select · [Enter] Switch · [m] Profile · [g] Guest · [+] Sign In · [x] Remove ",
            state.auth_vault.accounts.len()
        )
    };

    let accts_blk = Block::default()
        .title(Span::styled(
            accts_title,
            Style::default().fg(theme.secondary),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let accts_inner = accts_blk.inner(vchunks[1]);

    let mut acct_lines = Vec::new();
    if state.auth_vault.accounts.is_empty() {
        acct_lines.push(Line::raw(""));
        acct_lines.push(Line::from(Span::styled(
            "  No linked accounts in vault yet. Press [+] or switch to [2] Popup / [3] Cookie Import.",
            Style::default().fg(theme.text_dim),
        )));
    } else {
        for (idx, acct) in state.auth_vault.accounts.iter().enumerate() {
            let is_selected = idx == state.login_ui.account_cursor;
            let is_active =
                state.auth_vault.active_account_id.as_deref() == Some(&acct.account_id);
            let marker = if is_active { "●" } else { "○" };
            let prefix = if is_selected { "▶ " } else { "  " };
            let st = if is_selected {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let mut spans = vec![
                Span::styled(format!(" {prefix}{marker} "), st),
                Span::styled(format!("{} <{}> ", acct.display_name, acct.email), st),
                Span::styled(
                    format!("[{}]", acct.auth_kind.short_badge()),
                    Style::default().fg(theme.accent),
                ),
            ];
            if !acct.profiles.is_empty() {
                let profile_label = acct
                    .active_profile()
                    .map(|p| p.name.as_str())
                    .unwrap_or("Personal");
                spans.push(Span::styled(
                    format!(" · profile: {} ({})", profile_label, acct.profiles.len()),
                    Style::default().fg(theme.secondary),
                ));
            }
            if (idx as u16) < accts_inner.height {
                state.login_hitboxes.push((
                    Rect::new(accts_inner.x, accts_inner.y + idx as u16, accts_inner.width, 1),
                    LoginHit::AccountRow(idx),
                ));
            }
            acct_lines.push(Line::from(spans));
        }
    }
    frame.render_widget(Paragraph::new(acct_lines).block(accts_blk), vchunks[1]);
}

fn selected_browser_entry(state: &AppState) -> &'static BrowserCatalogEntry {
    let catalog = cached_browser_catalog();
    let idx = state
        .login_ui
        .browser_selected_idx
        .min(catalog.len().saturating_sub(1));
    &catalog[idx]
}

fn render_browser_popup_tab(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let catalog = cached_browser_catalog();
    let selected = selected_browser_entry(state);
    let is_custom = selected.engine == BrowserSignInEngine::CustomBinary;
    let dropdown_open = state.login_ui.browser_dropdown_open;
    let dropdown_cursor = state.login_ui.browser_dropdown_cursor;
    let selected_idx = state.login_ui.browser_selected_idx;
    let custom_focused = state.login_ui.custom_browser_focused;
    let custom_input = state.login_ui.custom_browser_input.clone();

    let installed_count = catalog
        .iter()
        .filter(|e| {
            !matches!(
                e.engine,
                BrowserSignInEngine::AutoDetect | BrowserSignInEngine::CustomBinary
            ) && e.detected_path.is_some()
        })
        .count();

    let constraints = if dropdown_open {
        vec![
            Constraint::Length(3), // Selector header
            Constraint::Min(7),    // Scrollable dropdown menu
        ]
    } else if is_custom {
        vec![
            Constraint::Length(3), // Selector bar
            Constraint::Length(3), // Custom binary input
            Constraint::Min(5),    // Details card
        ]
    } else {
        vec![
            Constraint::Length(3), // Selector bar
            Constraint::Min(7),    // Details card
        ]
    };

    let vchunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    // --- 1. Browser Selector Dropdown Bar ---
    let arrow = if dropdown_open { "▴" } else { "▾" };
    let (status_dot, status_text, status_col) = match selected.engine {
        BrowserSignInEngine::AutoDetect => {
            if selected.detected_path.is_some() {
                ("●", "Ready", Color::Green)
            } else {
                ("○", "No popup browser found", Color::Yellow)
            }
        }
        BrowserSignInEngine::CustomBinary => ("★", "Any Chromium browser", theme.accent),
        _ => {
            if selected.detected_path.is_some() {
                ("●", "Installed", Color::Green)
            } else {
                ("○", "Not found on system", Color::Yellow)
            }
        }
    };

    let selector_title = if dropdown_open {
        format!(
            " BROWSER MENU ({}/{}) — Click or [↑/↓] Browse · [Enter] Choose · [Esc] Close ",
            dropdown_cursor + 1,
            catalog.len()
        )
    } else {
        format!(
            " BROWSER DROPDOWN ({installed_count} detected · {} total) — Click or [Space]/[b] to Open ",
            catalog.len()
        )
    };

    let selector_border = if dropdown_open {
        theme.primary
    } else {
        theme.secondary
    };

    let selector_blk = Block::default()
        .title(Span::styled(
            selector_title,
            Style::default()
                .fg(selector_border)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(selector_border));

    let badge_col = match selected.engine {
        BrowserSignInEngine::ExternalBrowserHelper => theme.secondary,
        BrowserSignInEngine::CustomBinary => theme.accent,
        _ => Color::Green,
    };

    let dropdown_btn_label = if dropdown_open {
        "[ ▴ Close Menu ]".to_string()
    } else {
        format!("[ ▾ Select Browser ({}) ]", catalog.len())
    };
    let left_text = format!(
        " {arrow} {}  {status_dot} {status_text}  [{}]",
        selected.name,
        selected.engine.badge()
    );
    let inner_sel_w = vchunks[0].width.saturating_sub(2) as usize;
    let pad_len = inner_sel_w
        .saturating_sub(left_text.chars().count() + dropdown_btn_label.chars().count() + 1)
        .max(2);

    let selector_line = Line::from(vec![
        Span::styled(
            format!(" {arrow} {} ", selected.name),
            Style::default()
                .fg(theme.text)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {status_dot} {status_text} "),
            Style::default().fg(status_col),
        ),
        Span::styled(
            format!(" [{}]", selected.engine.badge()),
            Style::default().fg(badge_col).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ".repeat(pad_len)),
        Span::styled(
            dropdown_btn_label,
            Style::default()
                .fg(if dropdown_open {
                    theme.primary
                } else {
                    Color::Rgb(56, 189, 248)
                })
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(Paragraph::new(selector_line).block(selector_blk), vchunks[0]);
    state
        .login_hitboxes
        .push((vchunks[0], LoginHit::ToggleBrowserDropdown));

    // --- 2A. Open Dropdown List ---
    if dropdown_open {
        let list_blk = Block::default()
            .title(Span::styled(
                format!(
                    " ALL BROWSERS ({} detected on this machine · {} total · Click or [Enter]) ",
                    installed_count,
                    catalog.len()
                ),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));

        let list_inner = list_blk.inner(vchunks[1]);
        let inner_h = list_inner.height as usize;
        let compact_list = list_inner.width < 70;
        let visible_rows = inner_h.saturating_sub(0).max(1);
        let cursor = dropdown_cursor.min(catalog.len().saturating_sub(1));

        // Reserve 1 line if we show a scroll footer when list overflows
        let needs_scroll = catalog.len() > visible_rows;
        let item_slots = if needs_scroll {
            visible_rows.saturating_sub(1).max(1)
        } else {
            visible_rows
        };

        let start = if cursor >= item_slots {
            (cursor + 1 - item_slots).min(catalog.len().saturating_sub(item_slots))
        } else {
            0
        };
        let end = (start + item_slots).min(catalog.len());

        let mut rows: Vec<Line> = Vec::with_capacity(visible_rows);
        for (idx, entry) in catalog[start..end].iter().enumerate() {
            let abs_idx = start + idx;
            let is_cur = abs_idx == cursor;
            let is_picked = abs_idx == selected_idx;
            let row_y = list_inner.y + idx as u16;
            if row_y < list_inner.y + list_inner.height {
                state.login_hitboxes.push((
                    Rect::new(list_inner.x, row_y, list_inner.width, 1),
                    LoginHit::SelectBrowserRow(abs_idx),
                ));
            }

            let prefix = if is_cur { "▶ " } else { "  " };
            let (dot, dot_col) = match entry.engine {
                BrowserSignInEngine::AutoDetect => (
                    if entry.detected_path.is_some() { "★" } else { "☆" },
                    Color::Green,
                ),
                BrowserSignInEngine::CustomBinary => ("+", theme.accent),
                _ => {
                    if entry.detected_path.is_some() {
                        ("●", Color::Green)
                    } else {
                        ("○", theme.text_dim)
                    }
                }
            };

            let name_style = if is_cur {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else if entry.detected_path.is_some()
                || matches!(
                    entry.engine,
                    BrowserSignInEngine::AutoDetect | BrowserSignInEngine::CustomBinary
                )
            {
                Style::default().fg(theme.text)
            } else {
                Style::default().fg(theme.text_dim)
            };

            let eng_col = match entry.engine {
                BrowserSignInEngine::ExternalBrowserHelper => theme.secondary,
                BrowserSignInEngine::CustomBinary => theme.accent,
                _ if entry.detected_path.is_some() => Color::Green,
                _ => theme.text_dim,
            };

            let picked_tag = if is_picked { " ✓" } else { "" };
            let state_lbl = match entry.engine {
                BrowserSignInEngine::AutoDetect => {
                    if entry.detected_path.is_some() {
                        "ready"
                    } else {
                        "none"
                    }
                }
                BrowserSignInEngine::CustomBinary => "type path",
                _ if entry.detected_path.is_some() => "installed",
                _ => "not found",
            };

            let mut row_spans = vec![
                Span::styled(prefix, name_style),
                Span::styled(format!("{dot} "), Style::default().fg(dot_col)),
                Span::styled(
                    if compact_list {
                        let short: String = entry.name.chars().take(20).collect();
                        format!("{short:<20}")
                    } else {
                        format!("{:<26}", entry.name)
                    },
                    name_style,
                ),
            ];
            if !compact_list {
                row_spans.push(Span::styled(
                    format!(" {:<11}", entry.family),
                    Style::default().fg(theme.text_dim),
                ));
            }
            row_spans.push(Span::styled(
                format!(" {:<10}", state_lbl),
                Style::default().fg(if entry.detected_path.is_some() {
                    Color::Green
                } else {
                    theme.text_dim
                }),
            ));
            row_spans.push(Span::styled(
                format!(" [{}]", entry.engine.badge()),
                Style::default().fg(eng_col),
            ));
            row_spans.push(Span::styled(picked_tag, Style::default().fg(Color::Green)));
            rows.push(Line::from(row_spans));
        }

        if needs_scroll {
            let above = start;
            let below = catalog.len().saturating_sub(end);
            rows.push(Line::from(Span::styled(
                format!(
                    "  ▲ {above} above · ▼ {below} below — Chrome, Safari, Firefox, Edge, Opera, Zen, Arc, Helium, Thorium, Ladybird & more"
                ),
                Style::default().fg(theme.text_dim),
            )));
        }

        frame.render_widget(Paragraph::new(rows).block(list_blk), vchunks[1]);
        return;
    }

    // --- 2B. Optional Custom Binary Input Row ---
    let details_rect = if is_custom {
        let (c_title, c_border) = if custom_focused {
            (
                " CUSTOM BROWSER BINARY / PATH (TYPING · [Enter] Launch · [Esc] Done) ",
                theme.primary,
            )
        } else {
            (
                " CUSTOM BROWSER BINARY / PATH — Press [i] to Type Binary Name or Full Path ",
                theme.accent,
            )
        };
        let c_blk = Block::default()
            .title(Span::styled(
                c_title,
                Style::default().fg(c_border).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(c_border));

        let c_line = if custom_input.is_empty() && !custom_focused {
            Line::from(Span::styled(
                "  e.g. helium-browser  or  /Applications/MyBrowser.app/Contents/MacOS/MyBrowser",
                Style::default().fg(theme.text_dim),
            ))
        } else if custom_focused {
            Line::from(vec![
                Span::styled(
                    format!("  {custom_input}"),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled("▌", Style::default().fg(theme.primary)),
            ])
        } else {
            Line::from(Span::styled(
                format!("  {custom_input}"),
                Style::default().fg(theme.text),
            ))
        };
        frame.render_widget(Paragraph::new(c_line).block(c_blk), vchunks[1]);
        vchunks[2]
    } else {
        vchunks[1]
    };

    // --- 3. Calm, Context-Aware Details Card ---
    let (card_title, card_border, lines) = match selected.engine {
        BrowserSignInEngine::ExternalBrowserHelper => {
            let hint_line = if selected.detected_path.is_some() {
                format!(
                    "  ▶ Press [Enter] to open YouTube in {} and continue to Tab [3] Cookie Import",
                    selected.name
                )
            } else {
                "  ▶ Press [Enter] to open YouTube in your default browser and go to Tab [3] Cookie Import".to_string()
            };
            (
                format!(" {} — EASY COOKIE-IMPORT WORKFLOW ", selected.name.to_uppercase()),
                theme.secondary,
                vec![
                    Line::raw(""),
                    Line::from(vec![
                        Span::styled("  Why this flow : ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            format!(
                                "{} uses {} (not Chromium), so it can't auto-capture via CDP popups.",
                                selected.name, selected.family
                            ),
                            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::raw(""),
                    Line::from(Span::styled(
                        format!(
                            "  No problem! Pressing [Enter] opens YouTube Sign-In in {} and jumps you",
                            selected.name
                        ),
                        Style::default().fg(theme.text),
                    )),
                    Line::from(Span::styled(
                        "  straight to Tab [3] Cookie Import with a 3-step guide tailored for it.",
                        Style::default().fg(theme.text),
                    )),
                    Line::raw(""),
                    Line::from(vec![
                        Span::styled("  What you get  : ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            "Full Parity · ✓ Home · ✓ Subs · ✓ History · ✓ YouTube Music · ✓ yt-dlp",
                            Style::default().fg(Color::Green),
                        ),
                    ]),
                    Line::raw(""),
                    Line::from(Span::styled(
                        hint_line,
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    )),
                ],
            )
        }
        BrowserSignInEngine::CustomBinary => (
            " CUSTOM CHROMIUM-BASED BROWSER (ANY NEW RELEASE) ".to_string(),
            theme.accent,
            vec![
                Line::raw(""),
                Line::from(Span::styled(
                    "  Using a brand-new Chromium-based browser not listed in the dropdown yet?",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "  Press [i] to type its command name (if in PATH) or full path above, then press [Enter].",
                    Style::default().fg(theme.text),
                )),
                Line::raw(""),
                Line::from(Span::styled(
                    "  • Launches with an isolated temp profile + automatic CDP cookie capture",
                    Style::default().fg(theme.text_dim),
                )),
                Line::from(Span::styled(
                    "  • If your browser is Gecko/WebKit-based instead, use Tab [3] Cookie Import",
                    Style::default().fg(theme.text_dim),
                )),
            ],
        ),
        _ => {
            let ready = selected.detected_path.is_some();
            let col = if ready { Color::Green } else { Color::Yellow };
            let target_name = if selected.engine == BrowserSignInEngine::AutoDetect {
                cached_browser_catalog()
                    .iter()
                    .find(|e| {
                        matches!(
                            e.engine,
                            BrowserSignInEngine::ChromiumCdp
                                | BrowserSignInEngine::GeckoProfile
                                | BrowserSignInEngine::NativeWebKit
                                | BrowserSignInEngine::TerminalBrowserCdp
                        ) && e.detected_path.is_some()
                    })
                    .map(|e| e.name)
                    .unwrap_or("Chromium / Firefox")
            } else {
                selected.name
            };
            let cta = if ready {
                format!("  ▶ Press [Enter] to sign in with {target_name} popup")
            } else {
                format!(
                    "  ▶ {target_name} not installed — press [Space] to pick another browser or [3] Cookie Import"
                )
            };
            (
                " ISOLATED BROWSER POPUP (AUTO-CAPTURE) ".to_string(),
                col,
                vec![
                    Line::raw(""),
                    Line::from(vec![
                        Span::styled("  Access : ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            "Full Parity · ✓ Home · ✓ Subs · ✓ History · ✓ YouTube Music · ✓ yt-dlp",
                            Style::default().fg(Color::Green),
                        ),
                    ]),
                    Line::raw(""),
                    Line::from(Span::styled(
                        format!(
                            "  Opens a clean, temporary {target_name} sign-in window directly on Google."
                        ),
                        Style::default().fg(theme.text),
                    )),
                    Line::from(Span::styled(
                        "  Once YouTube loads, Phaenna saves your session to auth.json (0600) and closes it.",
                        Style::default().fg(theme.text),
                    )),
                    Line::raw(""),
                    Line::from(Span::styled(
                        "  • Passkeys, Touch ID, Security Keys & 2FA work natively",
                        Style::default().fg(theme.text_dim),
                    )),
                    Line::from(Span::styled(
                        "  • Uses a fresh temp profile — never touches your daily browser",
                        Style::default().fg(theme.text_dim),
                    )),
                    Line::raw(""),
                    Line::from(Span::styled(
                        cta,
                        Style::default().fg(col).add_modifier(Modifier::BOLD),
                    )),
                ],
            )
        }
    };

    let card = Block::default()
        .title(Span::styled(
            card_title,
            Style::default()
                .fg(card_border)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(card_border));

    let card_inner = card.inner(details_rect);
    let cta_idx = lines.len().saturating_sub(1);
    frame.render_widget(
        Paragraph::new(lines)
            .block(card)
            .wrap(Wrap { trim: false }),
        details_rect,
    );
    if !is_custom && card_inner.height > 0 {
        let cta_y = (card_inner.y + cta_idx as u16).min(card_inner.y + card_inner.height - 1);
        state.login_hitboxes.push((
            Rect::new(card_inner.x, cta_y, card_inner.width, 1),
            LoginHit::TriggerBrowserSignIn,
        ));
    }
}

fn render_cookie_import_tab(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.base_theme();
    let ui = &state.login_ui;

    let vchunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),    // Step-by-step human guide (scrollable on compact screens)
            Constraint::Length(3), // Path input box
            Constraint::Length(1), // Headless CLI tip
        ])
        .split(area);

    let browser_hint = ui
        .cookie_browser_hint
        .as_deref()
        .unwrap_or("firefox");

    let guide_blk = Block::default()
        .title(Span::styled(
            " COOKIE IMPORT — SIMPLE 3-STEP GUIDE ([↑/↓] Scroll) ",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Green));

    let guide_lines = vec![
        Line::from(vec![
            Span::styled("  Note: ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Best option for Firefox, Zen, Safari, NixOS, or SSH — gives you full YouTube",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(Span::styled(
            "  & YouTube Music access (Home, Subs, History, yt-dlp) without installing Chrome.",
            Style::default().fg(theme.text),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 1 — Export your YouTube cookies from your browser",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("    • Easiest (extension): ", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            Span::styled(
                "Log in at youtube.com, install \"Get cookies.txt LOCALLY\",",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(Span::styled(
            "      click the extension while on youtube.com, and press Export.",
            Style::default().fg(theme.text),
        )),
        Line::from(vec![
            Span::styled("    • Or via terminal: ", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(
                    "yt-dlp --cookies-from-browser {browser_hint} --cookies ~/cookies.txt --skip-download https://youtube.com"
                ),
                Style::default().fg(theme.accent),
            ),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 2 — Tell Phaenna where the file is",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "    Press [i] or [Enter] below, type or paste the path (e.g. ~/Downloads/cookies.txt),",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "    then press [Enter] to import.",
            Style::default().fg(theme.text),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 3 — Done! You can delete the exported file",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "    Phaenna copies your login into ~/.config/phaenna/auth.json (private mode 0600).",
            Style::default().fg(theme.text_dim),
        )),
    ];
    frame.render_widget(
        Paragraph::new(guide_lines)
            .block(guide_blk)
            .wrap(Wrap { trim: false })
            .scroll((ui.guide_scroll, 0)),
        vchunks[0],
    );

    let (input_title, input_border) = if ui.cookie_input_focused {
        (
            " COOKIES.TXT PATH (TYPING · [Enter] Import · [Esc] Stop Typing) ",
            theme.primary,
        )
    } else {
        (
            " COOKIES.TXT PATH — Press [i] or [Enter] to Type Path ",
            theme.secondary,
        )
    };

    let input_blk = Block::default()
        .title(Span::styled(
            input_title,
            Style::default()
                .fg(input_border)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(input_border));

    let input_line = if ui.cookie_path_input.is_empty() && !ui.cookie_input_focused {
        Line::from(Span::styled(
            "  ~/Downloads/cookies.txt",
            Style::default().fg(theme.text_dim),
        ))
    } else if ui.cookie_input_focused {
        Line::from(vec![
            Span::styled(
                format!("  {}", ui.cookie_path_input),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled("▌", Style::default().fg(theme.primary)),
        ])
    } else {
        Line::from(vec![
            Span::styled(
                format!("  {}", ui.cookie_path_input),
                Style::default().fg(theme.text),
            ),
            Span::styled(
                "   [Enter] Import now",
                Style::default().fg(Color::Green),
            ),
        ])
    };
    frame.render_widget(Paragraph::new(input_line).block(input_blk), vchunks[1]);

    let cli_hint = Paragraph::new(Line::from(vec![
        Span::styled("  Headless / NixOS shortcut: ", Style::default().fg(theme.text_dim)),
        Span::styled(
            "phaenna --import-cookies ~/Downloads/cookies.txt",
            Style::default().fg(theme.accent),
        ),
    ]));
    frame.render_widget(cli_hint, vchunks[2]);
}

fn render_oauth_pkce_tab(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.base_theme();
    let ui = &state.login_ui;
    let oauth_client = resolve_oauth_client(&state.config.google_oauth);
    let configured = oauth_client.is_some();
    let border_col = if configured {
        Color::Green
    } else {
        theme.secondary
    };

    let card = Block::default()
        .title(Span::styled(
            " OAUTH 2.0 PKCE — STEP-BY-STEP GUIDE ([↑/↓] Scroll) ",
            Style::default()
                .fg(border_col)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_col));

    let client_line = if let Some(ref c) = oauth_client {
        let masked = if c.client_id.len() > 18 {
            format!(
                "{}…{}",
                &c.client_id[..10],
                &c.client_id[c.client_id.len() - 6..]
            )
        } else {
            c.client_id.clone()
        };
        Line::from(vec![
            Span::styled("  Status : ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("● Ready — OAuth Client ID loaded ({masked})"),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("  Status : ", Style::default().fg(theme.text_dim)),
            Span::styled(
                "○ Not set up yet — follow the 4 quick steps below",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    };

    let mut lines = vec![
        client_line,
        Line::raw(""),
        Line::from(vec![
            Span::styled(
                "  Good to know: ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "OAuth uses your normal browser (no Chrome needed), but Google limits it",
                Style::default().fg(theme.text),
            ),
        ]),
        Line::from(Span::styled(
            "  to basic YouTube Data API features (no YouTube Music or yt-dlp cookies). For full",
            Style::default().fg(theme.text),
        )),
        Line::from(vec![
            Span::styled(
                "  YouTube access with less setup, we recommend ",
                Style::default().fg(theme.text),
            ),
            Span::styled(
                "Tab [3] Cookie Import",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(".", Style::default().fg(theme.text)),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 1 — Create a free Google Cloud project (one-time, ~2 mins)",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "    Go to console.cloud.google.com, create a project, and enable \"YouTube Data API v3\".",
            Style::default().fg(theme.text),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 2 — Make a Desktop App Client ID",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "    Open APIs & Services → Credentials → Create Credentials → OAuth client ID →",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "    choose \"Desktop app\", then copy your Client ID (and optional Client Secret).",
            Style::default().fg(theme.text),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 3 — Add it to ~/.config/phaenna/config.toml",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "    [google_oauth]",
            Style::default().fg(theme.accent),
        )),
        Line::from(Span::styled(
            "    client_id = \"YOUR_CLIENT_ID.apps.googleusercontent.com\"",
            Style::default().fg(theme.accent),
        )),
        Line::from(Span::styled(
            "    (Or set environment variable PHAENNA_GOOGLE_CLIENT_ID before running Phaenna.)",
            Style::default().fg(theme.text_dim),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  Step 4 — Sign in",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        )),
    ];

    if configured {
        lines.push(Line::from(Span::styled(
            "    ▶ Press [Enter] now — your default browser opens and Phaenna catches the login.",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "    Restart Phaenna (or press [Enter] once configured) to sign in via your default browser.",
            Style::default().fg(theme.text),
        )));
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(card)
            .wrap(Wrap { trim: false })
            .scroll((ui.guide_scroll, 0)),
        area,
    );
}

fn render_awaiting_browser_popup(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.base_theme();
    let launcher = state
        .login_ui
        .popup_launcher
        .as_deref()
        .unwrap_or("Browser popup");

    let blk = Block::default()
        .title(Span::styled(
            " BROWSER SIGN-IN POPUP ACTIVE ",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Green));

    let lines = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("  Launcher : ", Style::default().fg(theme.text_dim)),
            Span::styled(
                launcher,
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "  1. Complete Google Sign-In inside the popup window (Passkeys / 2FA supported).",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "  2. When YouTube finishes loading, Phaenna saves your session into",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "     ~/.config/phaenna/auth.json (0600) and closes the popup automatically.",
            Style::default().fg(theme.text_dim),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            format!("  Target   : {GOOGLE_YOUTUBE_SERVICE_LOGIN_URL}"),
            Style::default().fg(theme.text_dim),
        )),
    ];

    frame.render_widget(
        Paragraph::new(lines).block(blk).wrap(Wrap { trim: true }),
        area,
    );
}

fn render_awaiting_oauth_pkce(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.base_theme();
    let url = state
        .login_ui
        .oauth_auth_url
        .as_deref()
        .unwrap_or("Starting local 127.0.0.1 callback server...");

    let blk = Block::default()
        .title(Span::styled(
            " OAUTH 2.0 PKCE SIGN-IN ACTIVE ",
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.secondary));

    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            "  1. Complete Google approval in your default browser.",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "  2. Phaenna is listening locally on 127.0.0.1 and will finish automatically.",
            Style::default().fg(theme.text),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "  If your browser didn't open automatically, copy this link:",
            Style::default().fg(theme.text_dim),
        )),
        Line::from(Span::styled(
            format!("  {url}"),
            Style::default().fg(theme.accent),
        )),
    ];

    frame.render_widget(
        Paragraph::new(lines).block(blk).wrap(Wrap { trim: true }),
        area,
    );
}

fn render_status_banner(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.base_theme();
    let ui = &state.login_ui;
    let (msg, color) = if let Some(ref err) = ui.error_banner {
        (format!(" ✕ {err}"), Color::LightRed)
    } else if let Some(ref st) = ui.status_banner {
        (format!(" {st}"), Color::Green)
    } else {
        (
            " Vault is isolated inside ~/.config/phaenna — zero daily-browser scraping.".to_string(),
            theme.text_dim,
        )
    };

    let banner = Paragraph::new(msg)
        .alignment(Alignment::Center)
        .style(Style::default().fg(color))
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(theme.divider)),
        );
    frame.render_widget(banner, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::services::auth::{AuthKind, GoogleAccountSession};
    use ratatui::{backend::TestBackend, Terminal};
    use std::collections::HashMap;

    fn render_to_string(state: &mut AppState, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render_login_modal(f, state)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn test_login_modal_renders_all_four_tabs_dropdown_and_human_guides() {
        let mut state = AppState::new(Config::default());
        state.auth_vault = crate::services::auth::AuthVault::default();
        state.overlay = ActiveOverlay::Login;

        // 1. Tab [1] Accounts in Guest Mode
        state.login_ui.tab = LoginTab::Accounts;
        let guest_txt = render_to_string(&mut state, 110, 34);
        assert!(guest_txt.contains("GOOGLE ACCOUNT"));
        assert!(guest_txt.contains("[1] Accounts"));
        assert!(guest_txt.contains("[2] Browser Popup"));
        assert!(guest_txt.contains("[3] Cookie Import"));
        assert!(guest_txt.contains("[4] OAuth PKCE"));
        assert!(guest_txt.contains("GUEST MODE"));

        // 2. Tab [2] Browser Popup closed + open dropdown
        state.login_ui.tab = LoginTab::BrowserPopup;
        let popup_closed = render_to_string(&mut state, 110, 34);
        assert!(popup_closed.contains("Auto-Detect"));
        assert!(popup_closed.contains("Select Browser"));
        assert!(popup_closed.contains("BROWSER DROPDOWN"));
        assert!(state
            .login_hitboxes
            .iter()
            .any(|(_, h)| matches!(h, LoginHit::ToggleBrowserDropdown)));
        assert!(state
            .login_hitboxes
            .iter()
            .any(|(_, h)| matches!(h, LoginHit::TriggerBrowserSignIn)));

        state.login_ui.browser_dropdown_open = true;
        let popup_open = render_to_string(&mut state, 110, 34);
        assert!(popup_open.contains("BROWSER MENU"));
        assert!(popup_open.contains("Close Menu"));
        assert!(popup_open.contains("ALL BROWSERS"));
        assert!(state
            .login_hitboxes
            .iter()
            .any(|(_, h)| matches!(h, LoginHit::SelectBrowserRow(_))));
        state.login_ui.browser_dropdown_open = false;

        // 3. Awaiting Browser Popup watcher
        state.login_ui.step = LoginStep::AwaitingBrowserPopup;
        state.login_ui.popup_launcher = Some("Chromium popup".into());
        let popup_txt = render_to_string(&mut state, 110, 34);
        assert!(popup_txt.contains("BROWSER SIGN-IN POPUP ACTIVE"));
        assert!(popup_txt.contains("Chromium popup"));

        // 4. Tab [3] Cookie Import human step-by-step guide (wide + compact)
        state.login_ui.step = LoginStep::Hub;
        state.login_ui.tab = LoginTab::CookieImport;
        state.login_ui.cookie_path_input = "~/cookies.txt".into();
        state.login_ui.cookie_input_focused = true;
        let cookie_txt = render_to_string(&mut state, 110, 34);
        assert!(cookie_txt.contains("SIMPLE 3-STEP GUIDE"));
        assert!(cookie_txt.contains("Step 1"));
        assert!(cookie_txt.contains("Step 2"));
        assert!(cookie_txt.contains("~/cookies.txt"));
        assert!(cookie_txt.contains("--import-cookies"));

        let compact_cookie = render_to_string(&mut state, 84, 26);
        assert!(compact_cookie.contains("[3] Cookies"));
        assert!(compact_cookie.contains("~/cookies.txt"));

        // 5. Tab [4] OAuth PKCE human step-by-step guide + active watcher
        state.login_ui.tab = LoginTab::OAuthPkce;
        state.login_ui.cookie_input_focused = false;
        let oauth_txt = render_to_string(&mut state, 110, 34);
        assert!(oauth_txt.contains("STEP-BY-STEP GUIDE"));
        assert!(oauth_txt.contains("Good to know:"));
        assert!(oauth_txt.contains("Step 1"));
        assert!(oauth_txt.contains("Step 2"));

        state.login_ui.step = LoginStep::AwaitingOAuthPkce;
        state.login_ui.oauth_auth_url =
            Some("https://accounts.google.com/o/oauth2/v2/auth?test=1".into());
        let oauth_wait = render_to_string(&mut state, 110, 34);
        assert!(oauth_wait.contains("OAUTH 2.0 PKCE SIGN-IN ACTIVE"));
        assert!(oauth_wait.contains("accounts.google.com/o/oauth2/v2/auth"));

        // 6. Signed-In Accounts tab with capability badges & brand profile display
        state.login_ui.step = LoginStep::Hub;
        state.login_ui.tab = LoginTab::Accounts;
        state.auth_vault.upsert_session(GoogleAccountSession {
            account_id: "yt:captain@gmail.com".into(),
            email: "captain@gmail.com".into(),
            display_name: "Phaenna Captain".into(),
            channel_id: Some("UC999".into()),
            channel_handle: Some("@captain".into()),
            avatar_url: None,
            auth_kind: AuthKind::CookieImport,
            access_token: None,
            refresh_token: None,
            expires_at: None,
            cookies: HashMap::from([("SAPISID".into(), "sapi".into())]),
            netscape_cookies: None,
            added_at: 1,
            last_refreshed: 1,
            profiles: vec![crate::services::auth::YoutubeProfile {
                page_id: "PAGE_99".into(),
                name: "Captain Studio".into(),
                handle: Some("@captainstudio".into()),
            }],
            active_profile_page_id: Some("PAGE_99".into()),
            profiles_checked: true,
        });
        let signed_txt = render_to_string(&mut state, 110, 34);
        assert!(signed_txt.contains("Phaenna Captain"));
        assert!(signed_txt.contains("captain@gmail.com"));
        assert!(signed_txt.contains("SIGNED IN"));
        assert!(signed_txt.contains("✓ InnerTube"));
        assert!(signed_txt.contains("[COOKIES]"));
        assert!(signed_txt.contains("Captain Studio"));
        assert!(signed_txt.contains("Switch Profile (m)"));
        assert!(!state.login_hitboxes.is_empty());
    }
}
