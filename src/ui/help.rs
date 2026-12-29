//! Minimalist, Consumer-Friendly Scrollable Shortcut Guide (`?`) & Non-Blocking Toast.

use crate::state::{
    active_modal_rect, centered_rect, help_modal_rect, ActiveOverlay, AppState, ContextMenuAction,
    HelpCategory, HelpHit, MusicContextAction, MusicContextTarget,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

struct ShortcutSection {
    category: HelpCategory,
    heading: &'static str,
    entries: &'static [(&'static str, &'static str)],
}

const SHORTCUT_SECTIONS: &[ShortcutSection] = &[
    ShortcutSection {
        category: HelpCategory::Browsing,
        heading: "BROWSING & FEEDS",
        entries: &[
            ("Arrows / h j k l", "Move around video grids, playlists, and menus"),
            ("Enter / Space", "Open video details (Enter) or play the video right away (Space)"),
            ("1 - 7 / Tab", "Switch top tabs (Continue Watching, Home, Shorts, Subscriptions, History, Watch Later, Music)"),
            ("PgDn / PgUp", "Scroll down a full page and automatically load more videos"),
            ("x / X / u", "Home Feed & Shorts: not interested (x), don't recommend channel (X), or undo last hide (u)"),
            ("n / ] / g / G", "Load more videos (n or ]) or jump to the top (g) or bottom (G) of the feed"),
            ("f", "Open Filter & Sort options (All, Longform, Shorts, newest, most viewed)"),
            ("S", "Switch Shorts between Algorithm Suggested and Subscribed channels"),
            ("r", "Refresh your feeds to check for newly uploaded videos"),
            ("a / w / D", "Add to Continue Watching (a), toggle Watch Later (w), or Download offline (D)"),
            ("y / Y", "Copy clean video link (y) or open Share & QR Code modal with timestamps (Y)"),
            ("v / x / X", "Continue Watching / Watch Later: Grid view (v), remove item (x), clear finished (X)"),
        ],
    },
    ShortcutSection {
        category: HelpCategory::Playback,
        heading: "VIDEO PLAYBACK & STUDIO (p)",
        entries: &[
            ("p", "Open Playback Studio to adjust quality, 4K shaders, speed, audio, and captions"),
            ("Space / k", "Play or pause video playback"),
            ("j / l", "Skip backward 10 seconds (j) or forward 10 seconds (l)"),
            ("Left / Right", "Step backward or forward 5 seconds inside the video player"),
            ("- / +", "Lower or raise playback volume in 5% steps"),
            ("d", "Switch between the creator's original voice and an AI-dubbed audio track"),
            ("c", "Toggle video subtitles / captions on or off"),
            ("f / Esc", "Toggle fullscreen video playback"),
            ("p / P (in mpv)", "Float video in Picture-in-Picture (p) or cycle corner & size (P)"),
            ("i / I (in mpv)", "Show the video info overlay for 6 seconds (i) or pin it live (I)"),
        ],
    },
    ShortcutSection {
        category: HelpCategory::Music,
        heading: "YOUTUBE MUSIC (Tab 7)",
        entries: &[
            ("Click / Double-Click", "Single-click previews a song or album; double-click (or Enter) plays or opens it"),
            ("Space", "Play or pause the current track"),
            ("< / >", "Jump to the previous or next song in your music queue"),
            ("K", "Send the selected song straight into your Karaoke playlist"),
            ("Y", "Copy YouTube Music link (or right-click for YouTube link & QR Code share)"),
            ("e", "Open the 10-Band Audio Equalizer with 18 curated sound profiles"),
            ("s / ,", "Open Music Settings (audio quality, loudness, stereo mode)"),
            ("d", "Show or hide the right-side Up Next & Synced Lyrics drawer"),
            ("/", "Search YouTube Music for songs, albums, artists, and playlists"),
        ],
    },
    ShortcutSection {
        category: HelpCategory::Karaoke,
        heading: "KARAOKE STAGE",
        entries: &[
            ("Enter / Click", "Start singing any song in your Karaoke queue immediately"),
            ("z", "Change lyric size between Normal (1x), Large (2x), and Jumbo (3x)"),
            ("w / W", "Slow down (w) or speed up (W) the green word-coloring sweep (saved per song)"),
            ("[ / ]", "Nudge lyric timing earlier ([) or later (]) if lyrics feel slightly off-beat"),
            ("v", "Cycle vocal reduction mode (Original, Reduced Vocals, Instrumental)"),
            ("F / f", "Toggle Fullscreen Karaoke Stage for maximum lyric space"),
            ("Tab", "Show or hide the floating song queue while in Fullscreen"),
            ("Left / Right", "Highlight the 4 stage controls with brackets and press Enter to adjust"),
            ("/ / d", "Search and add a song to Karaoke (/) or remove the selected song (d)"),
        ],
    },
    ShortcutSection {
        category: HelpCategory::Detail,
        heading: "VIDEO DETAILS & COMMENTS",
        entries: &[
            ("Tab / Shift+Tab", "Switch focus between Video Info, Chapters, and Comments"),
            ("u / v", "Like (u) or Dislike (v) the current video"),
            ("y / Y", "Copy video/chapter link (y) or open Share & QR Code modal with timestamps (Y)"),
            ("c", "Open the creator's full Channel page"),
            ("Enter / h / l", "Expand or collapse a comment thread and jump between replies"),
            ("m / r", "Write a new comment (m) or reply directly to the selected comment (r)"),
            ("t / T / g", "Translate a comment (t), an entire thread (T), or pick target language (g)"),
        ],
    },
    ShortcutSection {
        category: HelpCategory::Tools,
        heading: "SEARCH, PULSE, SYSTEM & MOUSE",
        entries: &[
            ("/", "Open Search Studio (paste any YouTube link or search with live suggestions)"),
            ("A", "Open Phaenna Pulse (your watch stats, time saved, top creators & unfinished videos)"),
            ("c", "Open the 7-Day Upload Radar calendar for your subscribed channels"),
            ("s / ,", "Open the Settings & Command Hub"),
            ("L / T / U", "Manage Google Sign-In (L), switch color theme (T), or check for updates (U)"),
            ("m / C", "Open the Mobile Phone QR Remote (m) or Cast to a Smart TV (C)"),
            ("Left-Click", "Click any tab, button, video card, progress bar, or queue item"),
            ("Right-Click", "Close the open popup or step back to the previous screen"),
            ("Mouse Wheel", "Scroll smoothly through feeds, playlists, comments, and this guide"),
        ],
    },
];

enum GuideRow {
    Heading(&'static str),
    Entry(&'static str, &'static str),
    Spacer,
}

fn build_guide_rows(category: HelpCategory) -> Vec<GuideRow> {
    let mut rows = Vec::new();
    for sec in SHORTCUT_SECTIONS {
        if category != HelpCategory::All && sec.category != category {
            continue;
        }
        if !rows.is_empty() {
            rows.push(GuideRow::Spacer);
        }
        rows.push(GuideRow::Heading(sec.heading));
        for &(k, desc) in sec.entries {
            rows.push(GuideRow::Entry(k, desc));
        }
    }
    rows
}

fn wrap_description(text: &str, max_w: usize) -> Vec<String> {
    let w = max_w.max(16);
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let wlen = word.chars().count();
        let clen = cur.chars().count();
        if cur.is_empty() {
            cur.push_str(word);
        } else if clen + 1 + wlen <= w {
            cur.push(' ');
            cur.push_str(word);
        } else {
            out.push(cur);
            cur = word.to_string();
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn render_help_modal(frame: &mut Frame, state: &mut AppState) {
    state.help_hitboxes.clear();
    let theme = state.base_theme();
    let area = active_modal_rect(frame.area(), ActiveOverlay::Help)
        .unwrap_or_else(|| help_modal_rect(frame.area()));
    frame.render_widget(Clear, area);

    let inner_w_est = area.width.saturating_sub(4) as usize;
    let key_col_w: usize = if inner_w_est >= 84 { 21 } else { 17 };
    let desc_col_w = inner_w_est.saturating_sub(key_col_w + 6).max(20);

    // Pre-build rendered lines so we know exact total height for clean scrollbar + header counter
    let raw_rows = build_guide_rows(state.help_category);
    let mut rendered_lines: Vec<Line<'static>> = Vec::new();
    for row in raw_rows {
        match row {
            GuideRow::Spacer => rendered_lines.push(Line::raw("")),
            GuideRow::Heading(h) => {
                rendered_lines.push(Line::from(Span::styled(
                    format!(" {h}"),
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                )));
            }
            GuideRow::Entry(k, desc) => {
                let wrapped = wrap_description(desc, desc_col_w);
                for (wi, seg) in wrapped.into_iter().enumerate() {
                    let key_txt = if wi == 0 {
                        format!("  {k:<w$} ", w = key_col_w)
                    } else {
                        format!("  {:<w$} ", "", w = key_col_w)
                    };
                    rendered_lines.push(Line::from(vec![
                        Span::styled(
                            key_txt,
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled("│ ", Style::default().fg(theme.divider)),
                        Span::styled(seg, Style::default().fg(theme.text)),
                    ]));
                }
            }
        }
    }

    let list_h = area.height.saturating_sub(7) as usize;
    let total_lines = rendered_lines.len();
    let max_scroll = total_lines.saturating_sub(list_h.max(1));
    state.help_max_scroll = max_scroll;
    state.help_scroll = state.help_scroll.min(max_scroll);

    let title_right = if total_lines > list_h.max(1) {
        let start = state.help_scroll + 1;
        let end = (state.help_scroll + list_h).min(total_lines);
        format!(" {start}-{end} of {total_lines} · Scroll ↑/↓ ")
    } else {
        format!(" {total_lines} shortcuts ")
    };

    let outer = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " ◈ PHAENNA SHORTCUT GUIDE ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("·", Style::default().fg(theme.divider)),
            Span::styled(title_right, Style::default().fg(theme.text_dim)),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 34 || inner.height < 10 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(1)
        .constraints([
            Constraint::Length(1), // 0: Category Filter Tabs
            Constraint::Length(1), // 1: Thin horizontal divider
            Constraint::Min(4),    // 2: Scrollable Shortcut List + Scrollbar
            Constraint::Length(1), // 3: Thin horizontal divider
            Constraint::Length(1), // 4: Quick Open bar
        ])
        .split(inner);

    // 0. Category Filter Tabs (clickable, transparent Ink & Frame with `[ ... ]` on active)
    let mut tab_spans: Vec<Span> = Vec::new();
    let mut tx = chunks[0].x;
    let max_tx = chunks[0].x + chunks[0].width;
    for cat in HelpCategory::ALL {
        let active = state.help_category == cat;
        let label = if active {
            format!("[ {} ]", cat.label())
        } else {
            format!("  {}  ", cat.label())
        };
        let w = label.chars().count() as u16;
        if tx + w > max_tx {
            break;
        }
        state
            .help_hitboxes
            .push((Rect::new(tx, chunks[0].y, w, 1), HelpHit::SelectCategory(cat)));
        tab_spans.push(Span::styled(
            label,
            if active {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            },
        ));
        tx += w;
        if tx + 1 <= max_tx {
            tab_spans.push(Span::raw(" "));
            tx += 1;
        }
    }
    frame.render_widget(Paragraph::new(Line::from(tab_spans)), chunks[0]);

    // 1. Divider
    let div_str = "─".repeat(chunks[1].width as usize);
    frame.render_widget(
        Paragraph::new(Span::styled(div_str.clone(), Style::default().fg(theme.divider))),
        chunks[1],
    );

    // 2. Scrollable Shortcut List + right-edge Scrollbar
    let list_area = chunks[2];
    let has_sb = total_lines > list_area.height as usize && list_area.width >= 20;
    let text_area = Rect::new(
        list_area.x,
        list_area.y,
        list_area.width.saturating_sub(if has_sb { 2 } else { 0 }),
        list_area.height,
    );
    let visible: Vec<Line> = rendered_lines
        .into_iter()
        .skip(state.help_scroll)
        .take(list_area.height as usize)
        .collect();
    frame.render_widget(Paragraph::new(visible), text_area);

    if has_sb && list_area.height >= 2 {
        let sb_x = list_area.x + list_area.width - 1;
        let sb_h = list_area.height as usize;
        let thumb_h = ((sb_h * sb_h) / total_lines.max(1)).clamp(1, sb_h);
        let max_top = sb_h.saturating_sub(thumb_h);
        let thumb_top = if max_scroll > 0 {
            (state.help_scroll * max_top) / max_scroll
        } else {
            0
        };
        let mut sb_lines = Vec::with_capacity(sb_h);
        for row in 0..sb_h {
            if row >= thumb_top && row < thumb_top + thumb_h {
                sb_lines.push(Line::from(Span::styled("█", Style::default().fg(theme.primary))));
            } else {
                sb_lines.push(Line::from(Span::styled("│", Style::default().fg(theme.divider))));
            }
        }
        frame.render_widget(
            Paragraph::new(sb_lines),
            Rect::new(sb_x, list_area.y, 1, list_area.height),
        );
    }

    // 3. Divider
    frame.render_widget(
        Paragraph::new(Span::styled(div_str, Style::default().fg(theme.divider))),
        chunks[3],
    );

    // 4. Clean Clickable Quick Open Bar
    let footer_actions = [
        ("Settings (s)", HelpHit::OpenSettings, theme.primary),
        ("Search (/)", HelpHit::OpenSearch, theme.primary),
        ("Studio (p)", HelpHit::OpenStudio, theme.primary),
        ("Pulse (A)", HelpHit::OpenAnalytics, theme.secondary),
        ("Radar (c)", HelpHit::OpenCalendar, theme.secondary),
        ("Account (L)", HelpHit::OpenLogin, theme.accent),
        ("Theme (T)", HelpHit::CycleTheme, theme.accent),
        ("Close (Esc)", HelpHit::Close, theme.text_dim),
    ];
    let mut f_spans = vec![Span::styled(" Quick Open:  ", Style::default().fg(theme.text_dim))];
    let mut fx = chunks[4].x + 14;
    let max_fx = chunks[4].x + chunks[4].width;
    for (lbl, hit, col) in footer_actions {
        let w = lbl.chars().count() as u16;
        if fx + w > max_fx {
            break;
        }
        state
            .help_hitboxes
            .push((Rect::new(fx, chunks[4].y, w, 1), hit));
        f_spans.push(Span::styled(
            lbl,
            Style::default().fg(col).add_modifier(Modifier::BOLD),
        ));
        fx += w;
        if fx + 3 <= max_fx {
            f_spans.push(Span::raw("   "));
            fx += 3;
        }
    }
    frame.render_widget(Paragraph::new(Line::from(f_spans)), chunks[4]);
}

/// Renders the YouTube-style transparent Right-Click Context Menu anchored near the cursor.
pub fn render_video_context_menu(frame: &mut Frame, state: &mut AppState) {
    let Some(ref menu) = state.context_menu else {
        return;
    };
    let theme = state.base_theme().clone();
    let video = menu.video.clone();
    let anchor_x = menu.anchor_x;
    let anchor_y = menu.anchor_y;
    let cursor = menu.cursor;

    let in_cw = state.is_in_continue_watching(&video.id);
    let in_wl = state.watch_later_sources.contains_key(&video.id);
    let is_subbed = state.is_channel_subscribed(video.channel_id.as_deref(), video.display_uploader());
    let share_ts = (!video.is_live_stream())
        .then(|| state.video_share_timestamp_secs(&video.id))
        .flatten();

    let mut items: Vec<(Option<ContextMenuAction>, String, Color)> = vec![
        (Some(ContextMenuAction::PlayNow), "Play Now".to_string(), theme.primary),
        (Some(ContextMenuAction::OpenDetail), "Open Video Details".to_string(), theme.text),
        (
            Some(ContextMenuAction::ToggleContinueWatching),
            if in_cw { "Remove from Continue Watching".to_string() } else { "Add to Continue Watching".to_string() },
            theme.text,
        ),
        (
            Some(ContextMenuAction::ToggleWatchLater),
            if in_wl { "Remove from Watch Later".to_string() } else { "Save to Watch Later".to_string() },
            theme.text,
        ),
        (
            Some(ContextMenuAction::AddToPlaylist),
            "Add to Playlist... (P)".to_string(),
            theme.accent,
        ),
        (
            Some(ContextMenuAction::OpenChannel),
            format!("Open Channel ({})", {
                let n = video.display_uploader();
                if n.chars().count() > 16 { format!("{}...", n.chars().take(13).collect::<String>()) } else { n.to_string() }
            }),
            theme.secondary,
        ),
        (
            Some(ContextMenuAction::ToggleSubscribe),
            if is_subbed { "Subscribed ✓ (Unsubscribe)".to_string() } else { "Subscribe to Channel".to_string() },
            if is_subbed { theme.primary } else { theme.text_dim },
        ),
        (None, "──────────────────────────────".to_string(), theme.divider),
        (Some(ContextMenuAction::CopyLink), "Copy Link (y)".to_string(), theme.accent),
    ];
    if let Some(ts) = share_ts {
        items.push((
            Some(ContextMenuAction::CopyLinkAtTime),
            format!(
                "Copy Link at {}",
                crate::services::share::format_timestamp_mmss(ts)
            ),
            theme.secondary,
        ));
    }
    items.push((
        Some(ContextMenuAction::ShareQr),
        "Share / QR Code... (Y)".to_string(),
        theme.text,
    ));
    items.push((None, "──────────────────────────────".to_string(), theme.divider));
    items.push((
        Some(ContextMenuAction::NotInterested),
        "Not interested (x)".to_string(),
        Color::Rgb(248, 113, 113),
    ));
    items.push((
        Some(ContextMenuAction::DontRecommendChannel),
        "Don't recommend channel (X)".to_string(),
        Color::Rgb(248, 113, 113),
    ));

    let area = frame.area();
    let menu_w: u16 = 36.min(area.width.saturating_sub(2).max(20));
    let menu_h: u16 = (items.len() as u16 + 2).min(area.height.saturating_sub(2).max(5));
    let x = if anchor_x + menu_w <= area.x + area.width {
        anchor_x
    } else {
        (area.x + area.width).saturating_sub(menu_w)
    };
    let y = if anchor_y + menu_h <= area.y + area.height {
        anchor_y
    } else {
        (area.y + area.height).saturating_sub(menu_h)
    };
    let rect = Rect::new(x, y, menu_w, menu_h);
    frame.render_widget(Clear, rect);

    let blk = Block::default()
        .title(Span::styled(
            " ACTIONS ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    let inner = blk.inner(rect);
    frame.render_widget(blk, rect);

    let mut hitboxes: Vec<(Rect, ContextMenuAction)> = Vec::new();
    let mut lines: Vec<Line> = Vec::new();
    let mut action_idx = 0usize;
    let inner_w = inner.width as usize;

    for (row_offset, (act_opt, label, base_col)) in items.into_iter().enumerate() {
        if row_offset as u16 >= inner.height {
            break;
        }
        let row_y = inner.y + row_offset as u16;
        if let Some(act) = act_opt {
            let selected = action_idx == cursor;
            action_idx += 1;
            hitboxes.push((Rect::new(inner.x, row_y, inner.width, 1), act));
            let fit: String = label.chars().take(inner_w.saturating_sub(4)).collect();
            if selected {
                lines.push(Line::from(vec![
                    Span::styled(" [", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                    Span::styled(fit, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                    Span::styled("]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                ]));
            } else {
                lines.push(Line::from(Span::styled(
                    format!("  {fit}"),
                    Style::default().fg(base_col),
                )));
            }
        } else {
            let sep = "─".repeat(inner_w);
            lines.push(Line::from(Span::styled(sep, Style::default().fg(theme.divider))));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);

    if let Some(ref mut m) = state.context_menu {
        m.rect = rect;
        m.hitboxes = hitboxes;
    }
}

/// Renders the transparent Right-Click Context Menu for YouTube Music & Karaoke items.
pub fn render_music_context_menu(frame: &mut Frame, state: &mut AppState) {
    let Some(ref menu) = state.music_context_menu else {
        return;
    };
    let theme = state.base_theme().clone();
    let target = menu.target.clone();
    let anchor_x = menu.anchor_x;
    let anchor_y = menu.anchor_y;
    let cursor = menu.cursor;
    let spotify_green = Color::Rgb(30, 215, 96);

    let share_payload = crate::services::share::share_payload_for_music_target(&target, None);
    let push_music_share_items =
        |v: &mut Vec<(Option<MusicContextAction>, String, Color)>| {
            if let Some(ref payload) = share_payload {
                v.push((None, "────────────────────────────".to_string(), theme.divider));
                v.push((
                    Some(MusicContextAction::CopyMusicLink),
                    format!("Copy {} (Y)", payload.kind.primary_label()),
                    theme.accent,
                ));
                if let Some(ref alt_lbl) = payload.alt_label {
                    v.push((
                        Some(MusicContextAction::CopyYouTubeLink),
                        format!("Copy {alt_lbl}"),
                        theme.secondary,
                    ));
                }
                v.push((
                    Some(MusicContextAction::ShareQr),
                    "Share / QR Code...".to_string(),
                    theme.text,
                ));
            }
        };

    let items: Vec<(Option<MusicContextAction>, String, Color)> = match &target {
        MusicContextTarget::ShelfItem(_, it) => {
            use crate::api::ytmusic::YtmItemKind;
            match it.kind {
                YtmItemKind::Song | YtmItemKind::Video => {
                    let is_liked = it
                        .video_id
                        .as_deref()
                        .is_some_and(|v| state.music.liked_ids.contains(v));
                    let mut v = vec![
                        (Some(MusicContextAction::PlayNow), "Play Now".to_string(), spotify_green),
                        (Some(MusicContextAction::PlayNext), "Play Next (Up Next)".to_string(), theme.text),
                        (Some(MusicContextAction::StartRadio), "Start Radio Mix".to_string(), theme.text),
                        (Some(MusicContextAction::AddToKaraoke), "Add to Karaoke".to_string(), theme.primary),
                    ];
                    if it.video_id.is_some() {
                        v.push((Some(MusicContextAction::AddToPlaylist), "Add to Playlist...".to_string(), theme.accent));
                    }
                    v.push((
                        Some(MusicContextAction::ToggleLike),
                        if is_liked { "Remove from Liked".to_string() } else { "Add to Liked Songs".to_string() },
                        if is_liked { spotify_green } else { theme.text },
                    ));
                    if it.browse_id.is_some() {
                        v.push((Some(MusicContextAction::OpenAlbum), "Open Album / Page".to_string(), theme.secondary));
                    }
                    push_music_share_items(&mut v);
                    v
                }
                YtmItemKind::Album | YtmItemKind::Playlist | YtmItemKind::Radio => {
                    let mut v = vec![
                        (Some(MusicContextAction::OpenItem), "Open Collection".to_string(), spotify_green),
                        (Some(MusicContextAction::PlayNow), "Play All".to_string(), theme.text),
                        (Some(MusicContextAction::SendAllToKaraoke), "Send All to Karaoke".to_string(), theme.primary),
                    ];
                    push_music_share_items(&mut v);
                    v
                }
                YtmItemKind::Artist => {
                    let mut v = vec![
                        (Some(MusicContextAction::OpenItem), "Open Artist Profile".to_string(), spotify_green),
                    ];
                    push_music_share_items(&mut v);
                    v
                }
            }
        }
        MusicContextTarget::AlbumPopupTrack(_, tr) => {
            let is_liked = state.music.liked_ids.contains(&tr.video_id);
            let is_user_playlist = state
                .music
                .album_popup
                .browse_id
                .starts_with("VLPL");
            let mut v = vec![
                (Some(MusicContextAction::PlayNow), "Play Now".to_string(), spotify_green),
                (Some(MusicContextAction::PlayNext), "Play Next (Up Next)".to_string(), theme.text),
                (Some(MusicContextAction::AddToQueue), "Add to Queue".to_string(), theme.text),
                (Some(MusicContextAction::StartRadio), "Start Radio Mix".to_string(), theme.text),
                (Some(MusicContextAction::AddToKaraoke), "Add to Karaoke".to_string(), theme.primary),
                (Some(MusicContextAction::AddToPlaylist), "Add to Playlist...".to_string(), theme.accent),
                (
                    Some(MusicContextAction::ToggleLike),
                    if is_liked { "Remove from Liked".to_string() } else { "Add to Liked Songs".to_string() },
                    if is_liked { spotify_green } else { theme.text },
                ),
            ];
            push_music_share_items(&mut v);
            if is_user_playlist {
                v.push((None, "────────────────────────────".to_string(), theme.divider));
                v.push((
                    Some(MusicContextAction::RemoveFromPlaylist),
                    "Remove from Playlist".to_string(),
                    Color::Rgb(248, 113, 113),
                ));
            }
            v
        }
        MusicContextTarget::UpNextTrack(_, tr) => {
            let is_liked = state.music.liked_ids.contains(&tr.video_id);
            let mut v = vec![
                (Some(MusicContextAction::PlayNow), "Play Now".to_string(), spotify_green),
                (Some(MusicContextAction::AddToKaraoke), "Add to Karaoke".to_string(), theme.primary),
                (Some(MusicContextAction::AddToPlaylist), "Add to Playlist...".to_string(), theme.accent),
                (
                    Some(MusicContextAction::ToggleLike),
                    if is_liked { "Remove from Liked".to_string() } else { "Add to Liked Songs".to_string() },
                    if is_liked { spotify_green } else { theme.text },
                ),
            ];
            push_music_share_items(&mut v);
            v.push((None, "────────────────────────────".to_string(), theme.divider));
            v.push((
                Some(MusicContextAction::RemoveFromUpNext),
                "Remove from Up Next".to_string(),
                Color::Rgb(248, 113, 113),
            ));
            v
        }
        MusicContextTarget::KaraokeTrack(_, _) => {
            let mut v = vec![
                (Some(MusicContextAction::SingNow), "Sing Now".to_string(), spotify_green),
                (Some(MusicContextAction::AddToPlaylist), "Add to Playlist...".to_string(), theme.accent),
                (Some(MusicContextAction::KaraokeMoveUp), "Move Up in Queue".to_string(), theme.text),
                (Some(MusicContextAction::KaraokeMoveDown), "Move Down in Queue".to_string(), theme.text),
            ];
            push_music_share_items(&mut v);
            v.push((None, "────────────────────────────".to_string(), theme.divider));
            v.push((
                Some(MusicContextAction::RemoveFromKaraoke),
                "Remove from Karaoke".to_string(),
                Color::Rgb(248, 113, 113),
            ));
            v
        }
        MusicContextTarget::SidebarPlaylist(_, it) => {
            let is_user_pl = it
                .browse_id
                .as_deref()
                .is_some_and(|b| b.starts_with("VLPL"))
                || it
                    .playlist_id
                    .as_deref()
                    .is_some_and(|p| p.starts_with("PL"));
            let mut v = vec![
                (Some(MusicContextAction::OpenItem), "Open".to_string(), spotify_green),
                (Some(MusicContextAction::PlayNow), "Play All".to_string(), theme.text),
                (Some(MusicContextAction::ShufflePlay), "Shuffle Play".to_string(), theme.text),
                (Some(MusicContextAction::AddToQueue), "Add All to Queue".to_string(), theme.text),
                (Some(MusicContextAction::SendAllToKaraoke), "Send All to Karaoke".to_string(), theme.primary),
            ];
            push_music_share_items(&mut v);
            v.push((None, "────────────────────────────".to_string(), theme.divider));
            v.push((Some(MusicContextAction::CreatePlaylist), "Create New Playlist...".to_string(), theme.secondary));
            if is_user_pl {
                v.push((Some(MusicContextAction::RenamePlaylist), "Rename Playlist...".to_string(), theme.text));
                v.push((Some(MusicContextAction::DeletePlaylist), "Delete Playlist".to_string(), Color::Rgb(248, 113, 113)));
            }
            v.push((Some(MusicContextAction::RefreshLibrary), "Refresh Library".to_string(), theme.text_dim));
            v
        }
        MusicContextTarget::SidebarEmpty => vec![
            (Some(MusicContextAction::CreatePlaylist), "Create New Playlist...".to_string(), spotify_green),
            (Some(MusicContextAction::RefreshLibrary), "Refresh Library".to_string(), theme.text),
        ],
    };

    let area = frame.area();
    let menu_w: u16 = 34.min(area.width.saturating_sub(2).max(20));
    let menu_h: u16 = (items.len() as u16 + 2).min(area.height.saturating_sub(2).max(4));
    let x = if anchor_x + menu_w <= area.x + area.width {
        anchor_x
    } else {
        (area.x + area.width).saturating_sub(menu_w)
    };
    let y = if anchor_y + menu_h <= area.y + area.height {
        anchor_y
    } else {
        (area.y + area.height).saturating_sub(menu_h)
    };
    let rect = Rect::new(x, y, menu_w, menu_h);
    frame.render_widget(Clear, rect);

    let blk = Block::default()
        .title(Span::styled(
            " MUSIC ACTIONS ",
            Style::default()
                .fg(spotify_green)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(spotify_green));
    let inner = blk.inner(rect);
    frame.render_widget(blk, rect);

    let mut hitboxes: Vec<(Rect, MusicContextAction)> = Vec::new();
    let mut lines: Vec<Line> = Vec::new();
    let mut action_idx = 0usize;
    let inner_w = inner.width as usize;

    for (row_offset, (act_opt, label, base_col)) in items.into_iter().enumerate() {
        if row_offset as u16 >= inner.height {
            break;
        }
        let row_y = inner.y + row_offset as u16;
        if let Some(act) = act_opt {
            let selected = action_idx == cursor;
            action_idx += 1;
            hitboxes.push((Rect::new(inner.x, row_y, inner.width, 1), act));
            let fit: String = label.chars().take(inner_w.saturating_sub(4)).collect();
            if selected {
                lines.push(Line::from(vec![
                    Span::styled(" [", Style::default().fg(spotify_green).add_modifier(Modifier::BOLD)),
                    Span::styled(fit, Style::default().fg(spotify_green).add_modifier(Modifier::BOLD)),
                    Span::styled("]", Style::default().fg(spotify_green).add_modifier(Modifier::BOLD)),
                ]));
            } else {
                lines.push(Line::from(Span::styled(
                    format!("  {fit}"),
                    Style::default().fg(base_col),
                )));
            }
        } else {
            let sep = "─".repeat(inner_w);
            lines.push(Line::from(Span::styled(sep, Style::default().fg(theme.divider))));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);

    if let Some(ref mut m) = state.music_context_menu {
        m.rect = rect;
        m.hitboxes = hitboxes;
    }
}

/// Renders the clean transparent inline prompt for creating or renaming a YouTube Music playlist.
pub fn render_playlist_prompt_modal(frame: &mut Frame, state: &AppState) {
    let Some(ref prompt) = state.playlist_prompt else {
        return;
    };
    let theme = state.base_theme();
    let area = frame.area();
    let w = 52u16.min(area.width.saturating_sub(4).max(28));
    let is_create = matches!(prompt.kind, crate::state::PlaylistPromptKind::Create);
    let h = if is_create { 8u16 } else { 6u16 };
    let rect = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, rect);

    let title = if is_create {
        " CREATE NEW PLAYLIST "
    } else {
        " RENAME PLAYLIST "
    };
    let spotify_green = Color::Rgb(30, 215, 96);
    let blk = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(spotify_green)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(spotify_green));
    let inner = blk.inner(rect);
    frame.render_widget(blk, rect);

    let mut lines = vec![
        Line::from(Span::styled(
            " Playlist Name:",
            Style::default().fg(theme.text_dim),
        )),
        Line::from(vec![
            Span::styled(" > ", Style::default().fg(spotify_green).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("{}▏", prompt.input),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
        ]),
    ];
    if is_create {
        let privs = ["Private", "Unlisted", "Public"];
        let mut pspans = vec![Span::styled(" Visibility [Tab]: ", Style::default().fg(theme.text_dim))];
        for (i, lbl) in privs.iter().enumerate() {
            if i == prompt.privacy_idx {
                pspans.push(Span::styled(
                    format!("[{lbl}] "),
                    Style::default().fg(spotify_green).add_modifier(Modifier::BOLD),
                ));
            } else {
                pspans.push(Span::styled(
                    format!(" {lbl}  "),
                    Style::default().fg(theme.text_dim),
                ));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(pspans));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" [Enter] Save", Style::default().fg(spotify_green).add_modifier(Modifier::BOLD)),
        Span::styled("   ·   ", Style::default().fg(theme.divider)),
        Span::styled("[Esc] Cancel", Style::default().fg(theme.text_dim)),
    ]));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn wrap_toast_lines(msg: &str, max_inner_w: usize, max_lines: usize) -> Vec<String> {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    let max_w = max_inner_w.max(12);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;

    for word in msg.split_whitespace() {
        let word_w = UnicodeWidthStr::width(word);
        if current.is_empty() {
            if word_w <= max_w {
                current.push_str(word);
                current_w = word_w;
            } else {
                // Single token wider than toast box: trim cleanly with ellipsis instead of chopping mid-buffer.
                let mut acc = String::new();
                let mut acc_w = 0usize;
                for ch in word.chars() {
                    let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                    if acc_w + cw + 1 > max_w {
                        break;
                    }
                    acc.push(ch);
                    acc_w += cw;
                }
                acc.push('…');
                current = acc;
                current_w = UnicodeWidthStr::width(current.as_str());
            }
        } else if current_w + 1 + word_w <= max_w {
            current.push(' ');
            current.push_str(word);
            current_w += 1 + word_w;
        } else {
            lines.push(std::mem::take(&mut current));
            if lines.len() >= max_lines {
                if let Some(last) = lines.last_mut() {
                    while UnicodeWidthStr::width(last.as_str()) + 1 > max_w {
                        last.pop();
                    }
                    if !last.ends_with('…') {
                        last.push('…');
                    }
                }
                return lines;
            }
            if word_w <= max_w {
                current.push_str(word);
                current_w = word_w;
            } else {
                let mut acc = String::new();
                let mut acc_w = 0usize;
                for ch in word.chars() {
                    let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                    if acc_w + cw + 1 > max_w {
                        break;
                    }
                    acc.push(ch);
                    acc_w += cw;
                }
                acc.push('…');
                current = acc;
                current_w = UnicodeWidthStr::width(current.as_str());
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn render_toast(frame: &mut Frame, msg: &str, state: &AppState) {
    use unicode_width::UnicodeWidthStr;
    let theme = state.base_theme();
    let area = frame.area();
    let max_box_w = area.width.saturating_sub(4).clamp(24, 84);
    let max_inner_w = max_box_w.saturating_sub(4).max(16) as usize;
    let wrapped = wrap_toast_lines(msg, max_inner_w, 3);
    let longest_line_w = wrapped
        .iter()
        .map(|l| UnicodeWidthStr::width(l.as_str()))
        .max()
        .unwrap_or(0);
    let toast_w = ((longest_line_w as u16) + 6).clamp(28, max_box_w);
    let max_box_h = area.height.saturating_sub(2).max(3);
    let toast_h = ((wrapped.len() as u16) + 2).min(max_box_h);
    let rect = Rect {
        x: area.width.saturating_sub(toast_w + 2),
        y: area.height.saturating_sub(toast_h + 1),
        width: toast_w,
        height: toast_h,
    };
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    let text_lines: Vec<Line<'static>> = wrapped.into_iter().map(Line::from).collect();
    let p = Paragraph::new(text_lines)
        .alignment(Alignment::Center)
        .block(block)
        .style(Style::default().fg(theme.text).add_modifier(Modifier::BOLD));
    frame.render_widget(p, rect);
}

fn confirm_quit_rows(modal_area: Rect) -> [Rect; 3] {
    let inner = Rect::new(
        modal_area.x.saturating_add(1),
        modal_area.y.saturating_add(1),
        modal_area.width.saturating_sub(2),
        modal_area.height.saturating_sub(2),
    );
    let v_margin = if inner.height >= 8 { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(1)
        .vertical_margin(v_margin)
        .constraints([
            Constraint::Min(2),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(inner);
    [chunks[0], chunks[1], chunks[2]]
}

/// Deterministic hit-test rectangles `(exit_btn, cancel_btn)` for the quit confirmation modal.
pub fn confirm_quit_button_rects(frame_area: Rect) -> (Rect, Rect) {
    let modal = active_modal_rect(frame_area, ActiveOverlay::ConfirmQuit)
        .unwrap_or_else(|| centered_rect(50, 30, frame_area));
    let [_, btn_row, _] = confirm_quit_rows(modal);
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(8),
            Constraint::Percentage(39),
            Constraint::Percentage(6),
            Constraint::Percentage(39),
            Constraint::Percentage(8),
        ])
        .split(btn_row);
    (cols[1], cols[3])
}

pub fn render_confirm_quit_modal(frame: &mut Frame, state: &AppState) {
    let theme = state.base_theme();
    let area = active_modal_rect(frame.area(), ActiveOverlay::ConfirmQuit)
        .unwrap_or_else(|| centered_rect(50, 30, frame.area()));
    frame.render_widget(Clear, area);

    let outer = Block::default()
        .title(Span::styled(
            " CONFIRM EXIT ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    frame.render_widget(outer, area);

    let [msg_row, _, hint_row] = confirm_quit_rows(area);
    let (exit_rect, cancel_rect) = confirm_quit_button_rects(frame.area());

    let prompt = Paragraph::new(vec![
        Line::from(Span::styled(
            "Do you want to exit Phaenna?",
            Style::default()
                .fg(theme.text)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "Press Enter on your selection, [y] to exit, or [n / Esc] to cancel.",
            Style::default().fg(theme.text_dim),
        )),
    ])
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true });
    frame.render_widget(prompt, msg_row);

    let exit_active = state.quit_confirm_yes;
    let exit_color = Color::Rgb(239, 68, 68);
    let exit_style = if exit_active {
        Style::default()
            .fg(exit_color)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(exit_color).add_modifier(Modifier::BOLD)
    };
    let exit_btn = Paragraph::new("Exit Phaenna (y)")
        .alignment(Alignment::Center)
        .style(exit_style)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if exit_active {
                    exit_color
                } else {
                    theme.border_idle
                })),
        );
    frame.render_widget(exit_btn, exit_rect);

    let cancel_active = !state.quit_confirm_yes;
    let cancel_style = if cancel_active {
        Style::default()
            .fg(theme.primary)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text)
    };
    let cancel_btn = Paragraph::new("Cancel (n)")
        .alignment(Alignment::Center)
        .style(cancel_style)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if cancel_active {
                    theme.primary
                } else {
                    theme.border_idle
                })),
        );
    frame.render_widget(cancel_btn, cancel_rect);

    frame.render_widget(
        Paragraph::new("[Left/Right] Select · [y] Exit · [n / Esc / q] Cancel")
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme.text_dim)),
        hint_row,
    );
}

pub fn render_mode_picker_modal(frame: &mut Frame, state: &mut AppState) {
    let theme = state.base_theme();
    let area = active_modal_rect(frame.area(), ActiveOverlay::ModePicker)
        .unwrap_or_else(|| centered_rect(76, 56, frame.area()));
    frame.render_widget(Clear, area);

    let outer = Block::default()
        .title(Span::styled(
            " ◈ WELCOME TO PHAENNA — PICK YOUR VIBE ◈ ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(2)
        .vertical_margin(1)
        .constraints([
            Constraint::Length(2),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "Pick your vibe — you can switch anytime in ",
                Style::default().fg(theme.text_dim),
            ),
            Span::styled(
                "Settings ",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "[s]",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(".", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true }),
        rows[0],
    );

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Fill(1),
            Constraint::Length(2),
            Constraint::Fill(1),
        ])
        .split(rows[1]);
    let lite_rect = cols[0];
    let pro_rect = cols[2];
    state.mode_picker_hitboxes = [Some(lite_rect), Some(pro_rect)];

    let emerald = Color::Rgb(52, 211, 153);
    let sky = Color::Rgb(125, 211, 252);
    let gold = Color::Rgb(251, 191, 36);
    let dim = Style::default().fg(theme.text_dim);
    let rule_w = lite_rect.width.saturating_sub(6) as usize;
    let divider_str = "─".repeat(rule_w.max(12));

    // --- LEFT CARD: SPROUT MODE ---
    let lite_selected = state.mode_picker_lite;
    let lite_border = if lite_selected {
        emerald
    } else {
        theme.border_idle
    };
    let lite_blk = Block::default()
        .title(Span::styled(
            if lite_selected {
                " ★ SPROUT MODE (Recommended) "
            } else {
                " SPROUT MODE (Recommended) "
            },
            Style::default()
                .fg(if lite_selected { emerald } else { theme.text })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(lite_border))
        .padding(Padding::new(2, 2, 1, 1));

    let lite_kw = Style::default().fg(emerald).add_modifier(Modifier::BOLD);
    let lite_text = vec![
        Line::from(Span::styled(
            "Relaxed, clean & ready to watch.",
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            divider_str.clone(),
            Style::default().fg(if lite_selected {
                emerald
            } else {
                theme.divider
            }),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("◆ ", lite_kw),
            Span::styled("Bigger video grid", lite_kw),
            Span::styled(", less clutter", dim),
        ]),
        Line::from(vec![
            Span::styled("◆ ", lite_kw),
            Span::styled("One-click ", Style::default().fg(gold).add_modifier(Modifier::BOLD)),
            Span::styled("Eco, Balanced & Quality", Style::default().fg(theme.text)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", lite_kw),
            Span::styled("Easy ", dim),
            Span::styled("resolution, subs & EQ", Style::default().fg(sky).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", lite_kw),
            Span::styled("YT Music & Downloads", lite_kw),
            Span::styled(" included", dim),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Best for: ", lite_kw),
            Span::styled("chill everyday watching", dim),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lite_text).block(lite_blk).wrap(Wrap { trim: true }),
        lite_rect,
    );

    // --- RIGHT CARD: SAVAGE MODE ---
    let pro_selected = !state.mode_picker_lite;
    let pro_border = if pro_selected {
        theme.primary
    } else {
        theme.border_idle
    };
    let pro_blk = Block::default()
        .title(Span::styled(
            if pro_selected {
                " ★ SAVAGE MODE "
            } else {
                " SAVAGE MODE "
            },
            Style::default()
                .fg(if pro_selected {
                    theme.primary
                } else {
                    theme.text
                })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(pro_border))
        .padding(Padding::new(2, 2, 1, 1));

    let pro_kw = Style::default()
        .fg(theme.primary)
        .add_modifier(Modifier::BOLD);
    let pro_text = vec![
        Line::from(Span::styled(
            "Full control for tinkerers & pros.",
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            divider_str,
            Style::default().fg(if pro_selected {
                theme.primary
            } else {
                theme.divider
            }),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("◆ ", pro_kw),
            Span::styled("Spotlight Hero", pro_kw),
            Span::styled(" with ", dim),
            Span::styled("Ambilight", Style::default().fg(gold).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", pro_kw),
            Span::styled("Full ", dim),
            Span::styled("5-page Playback Studio", pro_kw),
        ]),
        Line::from(vec![
            Span::styled("◆ ", pro_kw),
            Span::styled(
                "Shaders, codecs",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" & ", dim),
            Span::styled("live stats", Style::default().fg(gold).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", pro_kw),
            Span::styled("YT Music & Downloads", pro_kw),
            Span::styled(" included", dim),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Best for: ", pro_kw),
            Span::styled("tweaking every detail", dim),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(pro_text).block(pro_blk).wrap(Wrap { trim: true }),
        pro_rect,
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "[Left / Right] ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Choose   ·   ", dim),
            Span::styled(
                "[Enter] ",
                Style::default().fg(emerald).add_modifier(Modifier::BOLD),
            ),
            Span::styled("Continue   ·   ", dim),
            Span::styled(
                "[1] ",
                Style::default().fg(emerald).add_modifier(Modifier::BOLD),
            ),
            Span::styled("Sprout   ", dim),
            Span::styled(
                "[2] ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Savage", dim),
        ]))
        .alignment(Alignment::Center),
        rows[3],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_help_and_toast_render() {
        let mut st = AppState::new(Config::default());
        let backend = TestBackend::new(110, 34);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| {
            render_help_modal(f, &mut st);
            render_toast(f, "Loaded 24 videos from SQLite WAL", &st);
        })
        .unwrap();

        // Long Shift+X toast must word-wrap cleanly without cutting or concatenating words.
        let mut narrow = Terminal::new(TestBackend::new(60, 18)).unwrap();
        let long_msg = "Muted Super Long Channel Name Here (synced to YouTube) · [u] Undo";
        narrow
            .draw(|f| render_toast(f, long_msg, &st))
            .unwrap();
        let buf = narrow.backend().buffer();
        let mut rows_text = Vec::new();
        for y in 0..18 {
            let row: String = (0..60).map(|x| buf[(x, y)].symbol()).collect();
            let trimmed = row.trim().trim_matches(['╭', '╮', '╰', '╯', '─', '│']).trim();
            if !trimmed.is_empty() {
                rows_text.push(trimmed.to_string());
            }
        }
        let joined = rows_text.join(" ");
        assert!(joined.contains("Muted Super Long Channel Name Here"), "toast cut channel name: {joined}");
        assert!(joined.contains("(synced to YouTube)"), "toast cut sync tag: {joined}");
        assert!(joined.contains("[u] Undo"), "toast cut undo hint: {joined}");
        assert!(!joined.contains("Here(synced"), "toast concatenated words: {joined}");
    }

    #[test]
    fn test_help_modal_zero_dead_space_no_word_concat_and_hitboxes() {
        let mut st = AppState::new(Config::default());
        st.overlay = ActiveOverlay::Help;
        let full_area = Rect::new(0, 0, 170, 48);
        let modal = help_modal_rect(full_area);
        assert_eq!(modal.width, 126);
        assert_eq!(modal.height, 36);
        assert_eq!(active_modal_rect(full_area, ActiveOverlay::Help), Some(modal));

        let backend = TestBackend::new(170, 48);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_help_modal(f, &mut st)).unwrap();

        let buf = term.backend().buffer();
        let mut rows_text = Vec::new();
        for y in modal.y..modal.y + modal.height {
            let line: String = (modal.x..modal.x + modal.width)
                .map(|x| buf.cell((x, y)).map(|c| c.symbol()).unwrap_or(" "))
                .collect();
            rows_text.push(line);
        }
        // Strictly transparent Ink & Frame across entire Shortcut Guide
        for cell in buf.content() {
            assert_eq!(cell.bg, Color::Reset, "unexpected solid bg {:?} on '{}'", cell.bg, cell.symbol());
        }

        let joined = rows_text.join("\n");
        assert!(joined.contains("PHAENNA SHORTCUT GUIDE"));
        assert!(joined.contains("BROWSING & FEEDS"));
        assert!(st.help_max_scroll > 0, "All-category guide should be scrollable");
        assert!(st.help_hitboxes.iter().any(|(_, h)| *h == HelpHit::SelectCategory(HelpCategory::Karaoke)));
        assert!(st.help_hitboxes.iter().any(|(_, h)| *h == HelpHit::OpenSettings));

        // Filter to Karaoke category and verify plain-English Karaoke entries render cleanly
        st.help_category = HelpCategory::Karaoke;
        st.help_scroll = 0;
        term.draw(|f| render_help_modal(f, &mut st)).unwrap();
        let k_text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(k_text.contains("KARAOKE STAGE"));
        assert!(k_text.contains("Normal (1x), Large (2x), and Jumbo (3x)"));

        // Verify compact terminal fallback fits cleanly without panicking
        st.help_category = HelpCategory::All;
        let compact_backend = TestBackend::new(96, 25);
        let mut compact_term = Terminal::new(compact_backend).unwrap();
        compact_term.draw(|f| render_help_modal(f, &mut st)).unwrap();
    }

    #[test]
    fn test_confirm_quit_modal_renders_and_exposes_buttons() {
        let mut st = AppState::new(Config::default());
        st.overlay = ActiveOverlay::ConfirmQuit;
        let area = Rect::new(0, 0, 120, 40);
        let (exit_r, cancel_r) = confirm_quit_button_rects(area);
        assert!(exit_r.width > 10 && cancel_r.width > 10);
        assert!(exit_r.x + exit_r.width < cancel_r.x);

        let backend = TestBackend::new(120, 40);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_confirm_quit_modal(f, &st)).unwrap();

        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Do you want to exit Phaenna?"));
        assert!(text.contains("Exit Phaenna (y)"));
        assert!(text.contains("Cancel (n)"));
        assert!(text.contains("to cancel."));

        // Compact terminals (e.g. 100x28 and 80x24) must still give the bordered buttons
        // 3 rows so labels never vanish and the prompt line never clips.
        for (w, h) in [(100u16, 28u16), (80u16, 24u16)] {
            let compact = Rect::new(0, 0, w, h);
            let (c_exit, c_cancel) = confirm_quit_button_rects(compact);
            assert_eq!(c_exit.height, 3, "exit button collapsed at {w}x{h}");
            assert_eq!(c_cancel.height, 3, "cancel button collapsed at {w}x{h}");

            let mut c_term = Terminal::new(TestBackend::new(w, h)).unwrap();
            c_term.draw(|f| render_confirm_quit_modal(f, &st)).unwrap();
            let c_text: String = c_term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(c_text.contains("Exit Phaenna (y)"), "missing exit label at {w}x{h}");
            assert!(c_text.contains("Cancel (n)"), "missing cancel label at {w}x{h}");
            assert!(c_text.contains("to cancel."), "prompt clipped at {w}x{h}");
        }
    }

    #[test]
    fn test_video_context_menu_renders_transparent_actions_and_hitboxes() {
        let mut st = AppState::new(Config::default());
        let vid = crate::db::cache::VideoItem {
            id: "vid12345678".into(),
            title: "Sample Video".into(),
            uploader: Some("humzhRAW".into()),
            channel_id: Some("UC123".into()),
            ..Default::default()
        };
        st.open_video_context_menu(vid, 20, 10);
        let backend = TestBackend::new(120, 36);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_video_context_menu(f, &mut st)).unwrap();
        let buf = term.backend().buffer();
        let txt: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(txt.contains("Play Now"));
        assert!(txt.contains("Add to Playlist"));
        assert!(txt.contains("Subscribe to Channel"));
        assert!(txt.contains("Copy Link"));
        assert!(txt.contains("Share / QR Code"));
        assert!(txt.contains("Not interested"));
        assert!(txt.contains("Don't recommend channel"));
        for cell in buf.content() {
            assert_eq!(cell.bg, Color::Reset);
        }
        let m = st.context_menu.as_ref().unwrap();
        assert_eq!(m.hitboxes.len(), 11);
    }

    #[test]
    fn test_music_context_menu_renders_transparent_actions() {
        let mut st = AppState::new(Config::default());
        let item = crate::api::ytmusic::YtmShelfItem {
            kind: crate::api::ytmusic::YtmItemKind::Song,
            title: "knocking".into(),
            subtitle: "Ken Carson".into(),
            video_id: Some("abc12345678".into()),
            browse_id: None,
            playlist_id: None,
            params: None,
            thumb_url: String::new(),
            duration_secs: Some(196),
        };
        st.open_music_context_menu(MusicContextTarget::ShelfItem(0, item), 15, 8);
        let backend = TestBackend::new(120, 36);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_music_context_menu(f, &mut st)).unwrap();
        let buf = term.backend().buffer();
        let txt: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(txt.contains("Play Now"));
        assert!(txt.contains("Add to Karaoke"));
        assert!(txt.contains("Add to Playlist..."));
        assert!(txt.contains("Start Radio Mix"));
        assert!(txt.contains("Copy Music Link"));
        assert!(txt.contains("Copy YouTube Link"));
        assert!(txt.contains("Share / QR Code"));
        for cell in buf.content() {
            assert_eq!(cell.bg, Color::Reset);
        }
        assert!(st.music_context_menu.as_ref().unwrap().hitboxes.len() >= 9);
    }

    #[test]
    fn test_mode_picker_modal_alignment_and_copy() {
        let mut st = AppState::new(Config::default());
        st.overlay = ActiveOverlay::ModePicker;
        st.mode_picker_lite = true;

        for (w, h) in [(96, 26), (132, 36)] {
            let backend = TestBackend::new(w, h);
            let mut term = Terminal::new(backend).unwrap();
            term.draw(|f| render_mode_picker_modal(f, &mut st)).unwrap();
            let buf = term.backend().buffer();
            let mut rendered = String::new();
            for y in 0..h {
                for x in 0..w {
                    rendered.push_str(buf[(x, y)].symbol());
                }
                rendered.push('\n');
            }
            assert!(!rendered.to_lowercase().contains("jargon"));
            assert!(rendered.contains("Relaxed, clean & ready to watch."));
            assert!(rendered.contains("Full control for tinkerers & pros."));
            assert!(rendered.contains("Bigger video grid"));
            assert!(rendered.contains("5-page Playback Studio"));
            assert!(rendered.contains("Best for: chill everyday watching"));
            assert!(rendered.contains("Best for: tweaking every detail"));

            let [Some(lite), Some(pro)] = st.mode_picker_hitboxes else {
                panic!("Expected both Sprout and Savage hitboxes");
            };
            assert!((lite.width as i32 - pro.width as i32).abs() <= 1);
            assert_eq!(lite.height, pro.height);
        }
    }
}
