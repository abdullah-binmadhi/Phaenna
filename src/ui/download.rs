//! 2-Step Offline Vault Downloader Modal (`D`) for both Videos and YouTube Music.

use crate::config::Quality;
use crate::services::downloader::{get_music_vault_dir, get_vault_dir};
use crate::state::{
    active_modal_rect, ActiveOverlay, AppState, DownloadMediaKind, DownloadModalStep,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap},
    Frame,
};

pub fn render_download_modal(frame: &mut Frame, state: &AppState) {
    let theme = state.base_theme();
    let area = active_modal_rect(frame.area(), ActiveOverlay::Download)
        .unwrap_or_else(|| crate::state::centered_rect(72, 58, frame.area()));
    frame.render_widget(Clear, area);

    let dm = &state.download_modal;
    let is_music = dm.kind == DownloadMediaKind::Music;
    let title = match (dm.step, is_music) {
        (DownloadModalStep::Configure, false) => " [DL] DOWNLOAD VIDEO & OFFLINE VAULT ",
        (DownloadModalStep::Configure, true) => " [DL] DOWNLOAD MUSIC & OFFLINE VAULT ",
        (DownloadModalStep::Progress, false) => " [DL] DOWNLOAD QUEUE & OFFLINE LIBRARY ",
        (DownloadModalStep::Progress, true) => " [DL] MUSIC DOWNLOAD QUEUE & LIBRARY ",
    };

    let outer = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.height < 6 || inner.width < 20 {
        return;
    }
    let tab_area = ratatui::layout::Rect::new(inner.x, inner.y, inner.width, 1);
    let body_area = ratatui::layout::Rect::new(
        inner.x,
        inner.y + 1,
        inner.width,
        inner.height.saturating_sub(1),
    );
    let q_count = state.download_queue.len()
        + usize::from(
            state
                .active_download
                .as_ref()
                .is_some_and(|j| j.done_path.is_none() && j.error.is_none()),
        );
    let lib_count = state.offline_library_entries().len();
    let t0_active = state.download_modal_tab == 0;
    let t0 = if t0_active {
        format!("[1] Download & Queue ({q_count})")
    } else {
        format!(" 1  Download & Queue ({q_count}) ")
    };
    let t1 = if !t0_active {
        format!("[2] Offline Library ({lib_count})")
    } else {
        format!(" 2  Offline Library ({lib_count}) ")
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                t0,
                Style::default()
                    .fg(if t0_active { theme.primary } else { theme.text_dim })
                    .add_modifier(if t0_active { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::raw("   "),
            Span::styled(
                t1,
                Style::default()
                    .fg(if !t0_active { theme.primary } else { theme.text_dim })
                    .add_modifier(if !t0_active { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled("   [Tab] Switch", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        tab_area,
    );

    if state.download_modal_tab == 1 {
        render_offline_library_tab(frame, body_area, state);
    } else if dm.step == DownloadModalStep::Configure && !dm.video_id.is_empty() {
        render_configure_step(frame, body_area, state);
    } else {
        render_progress_step(frame, body_area, state);
    }
}

fn render_offline_library_tab(
    frame: &mut Frame,
    inner: ratatui::layout::Rect,
    state: &AppState,
) {
    let theme = state.base_theme();
    let emerald = Color::Rgb(52, 211, 153);
    let entries = state.offline_library_entries();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([Constraint::Min(4), Constraint::Length(1)])
        .split(inner);

    if entries.is_empty() {
        frame.render_widget(
            Paragraph::new("No offline files downloaded yet.\nPress [Tab] to configure and queue a download.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim)),
            rows[0],
        );
    } else {
        let cur = state.download_library_cursor.min(entries.len().saturating_sub(1));
        let vis_h = rows[0].height as usize;
        let scroll = if cur >= vis_h { cur + 1 - vis_h } else { 0 };
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (idx, (_, path)) in entries.iter().enumerate().skip(scroll).take(vis_h) {
            let sel = idx == cur;
            let fname = std::path::Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path.as_str());
            let size_mb = std::fs::metadata(path)
                .map(|m| format!("{:.1} MB", m.len() as f64 / (1024.0 * 1024.0)))
                .unwrap_or_else(|_| "? MB".to_string());
            let max_name = rows[0].width.saturating_sub(22) as usize;
            lines.push(Line::from(vec![
                Span::styled(
                    if sel { "▸ " } else { "  " },
                    Style::default()
                        .fg(if sel { theme.primary } else { theme.text_dim })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("[OK] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
                Span::styled(
                    crate::ui::bidi::truncate_to_width(fname, max_name),
                    Style::default()
                        .fg(if sel { theme.primary } else { theme.text })
                        .add_modifier(if sel { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(format!("  ({size_mb})"), Style::default().fg(theme.text_dim)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), rows[0]);
    }

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[Enter] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("Play Offline · ", Style::default().fg(theme.text_dim)),
            Span::styled("[x] ", Style::default().fg(Color::Rgb(248, 113, 113)).add_modifier(Modifier::BOLD)),
            Span::styled("Delete File · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Tab] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Queue · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Close", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[1],
    );
}

fn render_configure_step(frame: &mut Frame, inner: ratatui::layout::Rect, state: &AppState) {
    let theme = state.base_theme();
    let dm = &state.download_modal;
    let is_music = dm.kind == DownloadMediaKind::Music;
    let emerald = Color::Rgb(52, 211, 153);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3), // 0: Target title + channel
            Constraint::Min(8),    // 1: Options list
            Constraint::Length(2), // 2: Save path preview
            Constraint::Length(2), // 3: Footer hints
        ])
        .split(inner);

    let badge = if is_music { "[MUSIC]" } else { "[VIDEO]" };
    let target_title = crate::ui::bidi::truncate_to_width(
        &dm.title,
        rows[0].width.saturating_sub(14) as usize,
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    format!("{badge} "),
                    Style::default().fg(emerald).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    target_title,
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    if is_music { "Artist : " } else { "Channel: " },
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(&dm.channel_name, Style::default().fg(theme.secondary)),
            ]),
        ]),
        rows[0],
    );

    let mut opt_lines: Vec<Line<'static>> = Vec::new();
    let make_row = |idx: usize, label: &str, value: String, focused: bool| -> Line<'static> {
        let marker = if focused { " ▸ " } else { "   " };
        let lbl_style = if focused {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let val_style = if focused {
            Style::default().fg(emerald).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let _ = idx;
        Line::from(vec![
            Span::styled(marker.to_string(), lbl_style),
            Span::styled(format!("{label:<18}"), lbl_style),
            Span::styled(format!("◀  {value}  ▶"), val_style),
        ])
    };

    if is_music {
        opt_lines.push(make_row(
            0,
            "Audio Format",
            dm.music_format.label().to_string(),
            dm.cursor == 0,
        ));
        opt_lines.push(Line::from(""));
        opt_lines.push(make_row(
            1,
            "Audio Quality",
            dm.music_bitrate.label().to_string(),
            dm.cursor == 1,
        ));
        opt_lines.push(Line::from(""));
        opt_lines.push(make_row(
            2,
            "Cover Art & Tags",
            if dm.embed_metadata { "ON" } else { "OFF" }.to_string(),
            dm.cursor == 2,
        ));
        opt_lines.push(Line::from(""));
        let start_focused = dm.cursor == 3;
        opt_lines.push(Line::from(Span::styled(
            if start_focused {
                "   ▶ [ Start Music Download ] ◀"
            } else {
                "     [ Start Music Download ]"
            },
            Style::default()
                .fg(if start_focused { emerald } else { theme.primary })
                .add_modifier(Modifier::BOLD),
        )));
    } else {
        let q = Quality::ALL
            .get(dm.video_quality_idx)
            .copied()
            .unwrap_or(Quality::P1080);
        opt_lines.push(make_row(
            0,
            "Resolution",
            q.label().to_string(),
            dm.cursor == 0,
        ));
        opt_lines.push(Line::from(""));
        opt_lines.push(make_row(
            1,
            "File Format",
            dm.video_format.label().to_string(),
            dm.cursor == 1,
        ));
        opt_lines.push(Line::from(""));
        opt_lines.push(make_row(
            2,
            "Embed Subtitles",
            if dm.embed_subtitles { "ON" } else { "OFF" }.to_string(),
            dm.cursor == 2,
        ));
        opt_lines.push(Line::from(""));
        opt_lines.push(make_row(
            3,
            "Embed Chapters",
            if dm.embed_chapters { "ON" } else { "OFF" }.to_string(),
            dm.cursor == 3,
        ));
        opt_lines.push(Line::from(""));
        let start_focused = dm.cursor == 4;
        opt_lines.push(Line::from(Span::styled(
            if start_focused {
                "   ▶ [ Start Video Download ] ◀"
            } else {
                "     [ Start Video Download ]"
            },
            Style::default()
                .fg(if start_focused { emerald } else { theme.primary })
                .add_modifier(Modifier::BOLD),
        )));
    }

    frame.render_widget(Paragraph::new(opt_lines), rows[1]);

    let dest = if is_music {
        get_music_vault_dir(&dm.channel_name)
    } else {
        get_vault_dir(&dm.channel_name)
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Save to: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                dest.to_string_lossy().into_owned(),
                Style::default().fg(theme.secondary),
            ),
        ]))
        .wrap(Wrap { trim: true }),
        rows[2],
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[Up/Down] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Move · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Left/Right] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Change · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Enter] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("Start Download · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Cancel", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[3],
    );
}

fn render_progress_step(frame: &mut Frame, inner: ratatui::layout::Rect, state: &AppState) {
    let theme = state.base_theme();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(4),
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(inner);

    if let Some(ref job) = state.active_download {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(vec![
                    Span::styled("Target : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        &job.title,
                        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("Vault  : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        format!(
                            "Speed: {} · Saved entries: {}",
                            if job.speed.is_empty() {
                                "processing..."
                            } else {
                                &job.speed
                            },
                            state.offline_paths.len()
                        ),
                        Style::default().fg(theme.secondary),
                    ),
                ]),
            ]),
            rows[0],
        );

        let ratio = (job.percent / 100.0).clamp(0.0, 1.0) as f64;
        let gauge = Gauge::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded),
            )
            .gauge_style(Style::default().fg(theme.accent).bg(Color::Reset))
            .ratio(ratio)
            .label(format!("{:.1}%", job.percent));
        frame.render_widget(gauge, rows[1]);

        let status = if let Some(ref p) = job.done_path {
            Span::styled(format!("[OK] Saved to {}", p), Style::default().fg(theme.accent))
        } else if let Some(ref e) = job.error {
            Span::styled(
                format!("✕ Failed: {}", e),
                Style::default().fg(Color::Rgb(247, 118, 142)),
            )
        } else {
            Span::styled(
                "Downloading & packaging in background...",
                Style::default().fg(theme.text_dim),
            )
        };
        let mut status_lines = vec![Line::from(status)];
        if !state.download_queue.is_empty() {
            status_lines.push(Line::from(""));
            status_lines.push(Line::from(Span::styled(
                format!("Pending Queue ({}) — [c] Clear Queue:", state.download_queue.len()),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )));
            for (qi, item) in state.download_queue.iter().take(4).enumerate() {
                status_lines.push(Line::from(vec![
                    Span::styled(
                        format!("  [WAIT #{}] ", qi + 1),
                        Style::default().fg(Color::Rgb(251, 191, 36)),
                    ),
                    Span::styled(
                        crate::ui::bidi::truncate_to_width(
                            &item.title,
                            rows[2].width.saturating_sub(14) as usize,
                        ),
                        Style::default().fg(theme.text),
                    ),
                ]));
            }
        }
        frame.render_widget(Paragraph::new(status_lines).wrap(Wrap { trim: true }), rows[2]);
    } else {
        frame.render_widget(
            Paragraph::new("Select any video or song and press [D] to choose quality & format and download.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim))
                .wrap(Wrap { trim: true }),
            rows[2],
        );
    }

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " [Esc] Minimize to background & continue browsing ",
            Style::default().fg(theme.primary),
        )))
        .alignment(Alignment::Center),
        rows[3],
    );
}

/// Interactive YouTube / YouTube Music Playlist Picker modal (`[P]` or right-click → Add to Playlist)
/// — synced directly with YouTube's servers so additions show up immediately on your phone.
pub fn render_playlist_picker_modal(frame: &mut Frame, state: &mut AppState) {
    state.playlist_picker.row_hitboxes.clear();
    state.playlist_picker.new_btn_hitbox = None;
    let theme = *state.base_theme();
    let area = crate::state::active_modal_rect_for(
        frame.area(),
        ActiveOverlay::PlaylistPicker,
        state.config.modal_proportion,
        state.is_lite_mode(),
    )
    .unwrap_or_else(|| crate::state::centered_rect(64, 62, frame.area()));
    frame.render_widget(Clear, area);

    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(251, 191, 36);

    let blk = Block::default()
        .title(Span::styled(
            " Save to YouTube Playlist ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_focus));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);
    if inner.width < 20 || inner.height < 8 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2), // Track / Video header
            Constraint::Min(5),    // Playlist checkboxes
            Constraint::Length(3), // Inline new playlist creator / status
            Constraint::Length(1), // Footer keybinds
        ])
        .split(inner);

    let vtitle = state
        .playlist_picker
        .video
        .as_ref()
        .map(|v| v.title.clone())
        .unwrap_or_else(|| "Selected Track".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Item: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                crate::ui::bidi::truncate_to_width(&vtitle, rows[0].width.saturating_sub(7) as usize),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
        ])),
        rows[0],
    );

    if state.playlist_picker.loading {
        frame.render_widget(
            Paragraph::new("Loading your YouTube playlists...")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim)),
            rows[1],
        );
    } else if state.playlist_picker.playlists.is_empty() {
        let msg = state
            .playlist_picker
            .status_msg
            .as_deref()
            .unwrap_or("No playlists found — click [+ New Playlist] or press [n] (or [L] to sign in).");
        frame.render_widget(
            Paragraph::new(msg)
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(theme.text_dim)),
            rows[1],
        );
    } else {
        let cur = state
            .playlist_picker
            .cursor
            .min(state.playlist_picker.playlists.len().saturating_sub(1));
        let vis_h = rows[1].height as usize;
        let scroll = if cur >= vis_h { cur + 1 - vis_h } else { 0 };
        let creating_new = state.playlist_picker.creating_new;
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (vis_idx, (idx, pl)) in state
            .playlist_picker
            .playlists
            .iter()
            .enumerate()
            .skip(scroll)
            .take(vis_h)
            .enumerate()
        {
            let sel = !creating_new && idx == cur;
            let mark = if sel { "▸ " } else { "  " };
            let box_str = if pl.contains_video { "[✓] " } else { "[ ] " };
            let priv_tag = format!("  ({})", pl.privacy.to_lowercase());
            let max_name = rows[1].width.saturating_sub(18) as usize;
            state.playlist_picker.row_hitboxes.push((
                ratatui::layout::Rect::new(rows[1].x, rows[1].y + vis_idx as u16, rows[1].width, 1),
                idx,
            ));
            lines.push(Line::from(vec![
                Span::styled(
                    mark,
                    Style::default()
                        .fg(if sel { theme.primary } else { theme.text_dim })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    box_str,
                    Style::default()
                        .fg(if pl.contains_video { emerald } else { theme.text_dim })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    crate::ui::bidi::truncate_to_width(&pl.title, max_name),
                    Style::default()
                        .fg(if sel { theme.primary } else { theme.text })
                        .add_modifier(if sel { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(priv_tag, Style::default().fg(theme.text_dim)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), rows[1]);
    }

    state.playlist_picker.new_btn_hitbox = Some(rows[2]);
    let pp = &state.playlist_picker;

    let create_blk = Block::default()
        .title(Span::styled(
            if pp.creating_new {
                format!(
                    " New Playlist [Tab: {}] (Enter Create · Esc Cancel) ",
                    pp.privacy_label()
                )
            } else {
                " [n] + New Playlist ".to_string()
            },
            Style::default()
                .fg(if pp.creating_new { amber } else { theme.text_dim })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if pp.creating_new {
            amber
        } else {
            theme.border_idle
        }));
    let c_inner = create_blk.inner(rows[2]);
    frame.render_widget(create_blk, rows[2]);
    if pp.creating_new {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(&pp.new_name_input, Style::default().fg(theme.text)),
                Span::styled("_", Style::default().fg(amber).add_modifier(Modifier::BOLD)),
            ])),
            c_inner,
        );
    } else if let Some(ref st_msg) = pp.status_msg {
        let lower = st_msg.to_lowercase();
        let is_err = lower.contains("failed")
            || lower.contains("error")
            || lower.contains("sign in")
            || lower.contains("import")
            || lower.contains("could not")
            || lower.contains("cannot");
        let col = if is_err {
            Color::Rgb(248, 113, 113)
        } else {
            emerald
        };
        frame.render_widget(
            Paragraph::new(st_msg.as_str()).style(Style::default().fg(col)),
            c_inner,
        );
    }

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[Space/Enter] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("Toggle · ", Style::default().fg(theme.text_dim)),
            Span::styled("[n] ", Style::default().fg(amber).add_modifier(Modifier::BOLD)),
            Span::styled("New · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Del] ", Style::default().fg(Color::Rgb(248, 113, 113)).add_modifier(Modifier::BOLD)),
            Span::styled("Delete · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Close", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[3],
    );
}
