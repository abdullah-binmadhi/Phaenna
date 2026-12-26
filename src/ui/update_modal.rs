//! 4-Phase Self-Updater & Plain-English "What's New & Fixed" Modal (`U`),
//! matching Solus's transparent, jargon-free changelog UX:
//! 1. **Available**: Shows version diff + plain-English "What's New & Fixed" highlights.
//! 2. **Downloading**: Live progress gauge + speed alongside release highlights.
//! 3. **RestartRequired**: Confirms upgrade & prompts `[Enter]` clean exit / `[Esc]` continue.
//! 4. **PostUpdateWelcome**: Greets the user after updating (and accessible anytime from Settings).

use crate::services::updater::{
    default_current_release_notes, short_sha, simplify_release_notes, COMMUNITY_SHOUTOUTS,
};
use crate::state::{active_modal_rect_for, ActiveOverlay, AppState, UpdateModalPhase};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap},
    Frame,
};

const EMERALD: Color = Color::Rgb(52, 211, 153);
const CYAN: Color = Color::Rgb(56, 189, 248);
const AMBER: Color = Color::Rgb(251, 191, 36);
const CORAL: Color = Color::Rgb(248, 113, 113);

const WHATS_NEW_V2_8_9_ARABIC_LYRICS_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_9_arabic_lyrics.jpg");
const WHATS_NEW_V2_8_9_MUSIC_ADD_PLAYLIST_PNG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_9_music_add_playlist.png");
const WHATS_NEW_V2_8_8_HISTORY_SUBTABS_PNG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_8_history_subtabs.png");
const WHATS_NEW_V2_8_8_GPU_API_WAYLAND_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_8_gpu_api_wayland.jpg");
const WHATS_NEW_V2_8_7_OS_MEDIA_CONTROLS_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_7_os_media_controls.jpg");
const WHATS_NEW_V2_8_5_TIMELINE_PREVIEW_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_5_timeline_preview.jpg");
const WHATS_NEW_V2_8_5_MPV_QUALITY_MENU_PNG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_5_mpv_quality_menu.png");
const WHATS_NEW_V2_8_5_SWIFT_MODE_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_8_5_swift_mode.jpg");
const WHATS_NEW_V2_7_2_TERMINAL_GRAPHICS_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_7_2_terminal_graphics.jpg");
const WHATS_NEW_V2_6_PROXY_QUICK_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_6_proxy_quick.jpg");
const WHATS_NEW_V2_6_PROXY_MANUAL_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_6_proxy_manual.jpg");
const WHATS_NEW_V2_6_MUSIC_ARTIST_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v2_6_music_artist.jpg");

pub const UPDATE_MODAL_PREVIEW_COUNT: usize = 12;
pub const UPDATE_MODAL_PREVIEW_HITBOX_COUNT: usize = UPDATE_MODAL_PREVIEW_COUNT + 2;

/// Render release notes alongside a single large interactive 1–3 preview gallery when the
/// modal is wide enough; gracefully falls back to full-width notes on compact terminals.
fn render_notes_with_previews(
    frame: &mut Frame,
    area: Rect,
    notes_lines: Vec<Line<'static>>,
    scroll: u16,
    accent: Color,
    state: &mut AppState,
) {
    state.update_modal_preview_hitboxes = [None; UPDATE_MODAL_PREVIEW_HITBOX_COUNT];

    if area.width >= 88 && area.height >= 14 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(50),
                Constraint::Length(1),
                Constraint::Percentage(50),
            ])
            .split(area);

        frame.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0)),
            cols[0],
        );

        let slides: [(&str, &str, &'static [u8]); UPDATE_MODAL_PREVIEW_COUNT] = [
            (
                " Preview 1/12 · Connected Arabic Lyrics (HarfBuzz) ",
                "__whats_new_v2_8_9_arabic_lyrics__",
                WHATS_NEW_V2_8_9_ARABIC_LYRICS_JPG,
            ),
            (
                " Preview 2/12 · Music Right-Click Add to Playlist ",
                "__whats_new_v2_8_9_music_add_playlist__",
                WHATS_NEW_V2_8_9_MUSIC_ADD_PLAYLIST_PNG,
            ),
            (
                " Preview 3/12 · Watch History Subtabs (All / Videos / Shorts) ",
                "__whats_new_v2_8_8_history_subtabs__",
                WHATS_NEW_V2_8_8_HISTORY_SUBTABS_PNG,
            ),
            (
                " Preview 4/12 · GPU API & Safe Wayland Controls ",
                "__whats_new_v2_8_8_gpu_api_wayland__",
                WHATS_NEW_V2_8_8_GPU_API_WAYLAND_JPG,
            ),
            (
                " Preview 5/12 · Linux OS Media Controls & Now Playing ",
                "__whats_new_v2_8_7_os_media_controls__",
                WHATS_NEW_V2_8_7_OS_MEDIA_CONTROLS_JPG,
            ),
            (
                " Preview 6/12 · Timeline Hover Thumbnail Preview ",
                "__whats_new_v2_8_5_timeline_preview__",
                WHATS_NEW_V2_8_5_TIMELINE_PREVIEW_JPG,
            ),
            (
                " Preview 7/12 · In-Player Quality & Frame Rate Menu ",
                "__whats_new_v2_8_5_mpv_quality_menu__",
                WHATS_NEW_V2_8_5_MPV_QUALITY_MENU_PNG,
            ),
            (
                " Preview 8/12 · Swift Mode (Instant-Start Preset) ",
                "__whats_new_v2_8_5_swift_mode__",
                WHATS_NEW_V2_8_5_SWIFT_MODE_JPG,
            ),
            (
                " Preview 9/12 · Terminal Graphics & Konsole HD ",
                "__whats_new_v2_7_2_terminal_graphics__",
                WHATS_NEW_V2_7_2_TERMINAL_GRAPHICS_JPG,
            ),
            (
                " Preview 10/12 · One-Click Proxy Setup ",
                "__whats_new_v2_6_proxy_quick__",
                WHATS_NEW_V2_6_PROXY_QUICK_JPG,
            ),
            (
                " Preview 11/12 · Pro Manual Proxy Controls ",
                "__whats_new_v2_6_proxy_manual__",
                WHATS_NEW_V2_6_PROXY_MANUAL_JPG,
            ),
            (
                " Preview 12/12 · Music Artist Pages & Filters ",
                "__whats_new_v2_6_music_artist__",
                WHATS_NEW_V2_6_MUSIC_ARTIST_JPG,
            ),
        ];

        let idx = state.update_modal_preview_idx % slides.len();
        let (title, cache_id, bytes) = slides[idx];

        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(8), Constraint::Length(2)])
            .split(cols[2]);

        let max_title_w = right_chunks[0].width.saturating_sub(2) as usize;
        let fitted_title = if title.chars().count() <= max_title_w {
            title.to_string()
        } else {
            let trimmed = title.trim();
            let mut out = String::new();
            for word in trimmed.split_whitespace() {
                let candidate_len = if out.is_empty() {
                    word.chars().count()
                } else {
                    out.chars().count() + 1 + word.chars().count()
                };
                if candidate_len + 3 > max_title_w {
                    break;
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(word);
            }
            if out.is_empty() {
                format!(" {} ", trimmed.chars().take(max_title_w.saturating_sub(2)).collect::<String>())
            } else {
                format!(" {out}… ")
            }
        };

        let block = Block::default()
            .title(Span::styled(
                fitted_title,
                Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Rgb(85, 95, 118)))
            .style(Style::default().bg(Color::Reset));
        let img_area = block.inner(right_chunks[0]);
        frame.render_widget(block, right_chunks[0]);
        crate::ui::components::cover::render_embedded_image_preview(
            frame, img_area, cache_id, bytes, state,
        );

        // Interactive gallery pager:   ◀   [1]   2   3   4   ▶
        // Render directly at the exact centered Rect we store in hitboxes so hitbox
        // columns and rendered glyphs can never drift by 1 cell across even/odd widths.
        let pager_area = right_chunks[1];
        let compact_pager = pager_area.width < 46;
        let prev_lbl = if compact_pager { "◀" } else { " ◀ " };
        let next_lbl = if compact_pager { "▶" } else { " ▶ " };
        let num_lbls: [&str; UPDATE_MODAL_PREVIEW_COUNT] = if compact_pager {
            [
                if idx == 0 { "[1]" } else { "1" },
                if idx == 1 { "[2]" } else { "2" },
                if idx == 2 { "[3]" } else { "3" },
                if idx == 3 { "[4]" } else { "4" },
                if idx == 4 { "[5]" } else { "5" },
                if idx == 5 { "[6]" } else { "6" },
                if idx == 6 { "[7]" } else { "7" },
                if idx == 7 { "[8]" } else { "8" },
                if idx == 8 { "[9]" } else { "9" },
                if idx == 9 { "[10]" } else { "10" },
                if idx == 10 { "[11]" } else { "11" },
                if idx == 11 { "[12]" } else { "12" },
            ]
        } else {
            [
                if idx == 0 { "[1]" } else { " 1 " },
                if idx == 1 { "[2]" } else { " 2 " },
                if idx == 2 { "[3]" } else { " 3 " },
                if idx == 3 { "[4]" } else { " 4 " },
                if idx == 4 { "[5]" } else { " 5 " },
                if idx == 5 { "[6]" } else { " 6 " },
                if idx == 6 { "[7]" } else { " 7 " },
                if idx == 7 { "[8]" } else { " 8 " },
                if idx == 8 { "[9]" } else { " 9 " },
                if idx == 9 { "[10]" } else { " 10 " },
                if idx == 10 { "[11]" } else { " 11 " },
                if idx == 11 { "[12]" } else { " 12 " },
            ]
        };
        let parts: [&str; UPDATE_MODAL_PREVIEW_HITBOX_COUNT] = [
            prev_lbl,
            num_lbls[0],
            num_lbls[1],
            num_lbls[2],
            num_lbls[3],
            num_lbls[4],
            num_lbls[5],
            num_lbls[6],
            num_lbls[7],
            num_lbls[8],
            num_lbls[9],
            num_lbls[10],
            num_lbls[11],
            next_lbl,
        ];
        let last_part_idx = parts.len() - 1;
        let labels_w: u16 = parts
            .iter()
            .map(|s| s.chars().count() as u16)
            .sum::<u16>();
        let gap: u16 = if labels_w + (last_part_idx as u16) <= pager_area.width {
            1
        } else {
            0
        };
        let total_w: u16 = labels_w + gap * (last_part_idx as u16);
        let start_x = pager_area.x + pager_area.width.saturating_sub(total_w) / 2;
        let mut cx = start_x;
        let py = pager_area.y;
        let mut spans: Vec<Span<'static>> = Vec::with_capacity(parts.len() * 2);
        for (i, lbl) in parts.iter().enumerate() {
            let w = lbl.chars().count() as u16;
            let clamped_w = w.min(pager_area.right().saturating_sub(cx));
            if clamped_w > 0 {
                state.update_modal_preview_hitboxes[i] = Some(Rect::new(cx, py, clamped_w, 1));
            }
            cx = cx.saturating_add(w + gap);
            let style = if i == 0 || i == last_part_idx {
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD)
            } else if i - 1 == idx {
                Style::default().fg(EMERALD).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(150, 155, 175))
            };
            spans.push(Span::styled((*lbl).to_string(), style));
            if gap > 0 && i < last_part_idx {
                spans.push(Span::raw(" "));
            }
        }
        let pager_row = Rect::new(
            start_x,
            py,
            total_w.min(pager_area.right().saturating_sub(start_x)),
            1,
        );
        frame.render_widget(Paragraph::new(Line::from(spans)), pager_row);
        if pager_area.height >= 2 {
            let hint_row = Rect::new(pager_area.x, py.saturating_add(1), pager_area.width, 1);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!("Press ← / → or click 1–{UPDATE_MODAL_PREVIEW_COUNT} to flip previews"),
                    Style::default().fg(Color::Rgb(130, 138, 160)),
                )))
                .alignment(Alignment::Center),
                hint_row,
            );
        }
    } else {
        frame.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0)),
            area,
        );
    }
}

fn notes_for_info(info: &crate::services::updater::UpdateInfo) -> Vec<String> {
    let notes = if !info.simple_notes.is_empty() {
        info.simple_notes.clone()
    } else if let Some(ref raw) = info.release_notes {
        simplify_release_notes(raw)
    } else {
        default_current_release_notes()
    };

    if notes.is_empty() {
        default_current_release_notes()
    } else {
        notes
    }
}

fn append_body_with_how_to_use(spans: &mut Vec<Span<'static>>, body: &str) {
    let soft_body = Style::default().fg(Color::Rgb(215, 222, 238));
    if let Some((desc, guide)) = body.split_once("How to use:") {
        if !desc.is_empty() {
            append_title_and_desc(spans, desc, soft_body);
        }
        spans.push(Span::styled(
            "How to use:",
            Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(guide.to_string(), soft_body));
    } else {
        append_title_and_desc(spans, body, soft_body);
    }
}

fn append_title_and_desc(spans: &mut Vec<Span<'static>>, text: &str, desc_style: Style) {
    if let Some((title, rest)) = text.split_once(": ") {
        if !title.is_empty() && title.chars().count() <= 64 {
            spans.push(Span::styled(
                format!("{title}: "),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(rest.to_string(), desc_style));
            return;
        }
    }
    spans.push(Span::styled(text.to_string(), desc_style));
}

fn format_plain_english_bullet(note: &str) -> Line<'static> {
    let trimmed = note.trim();
    for (badge, color) in [("[NEW]", EMERALD), ("[FIXED]", CYAN), ("[IMPROVED]", AMBER)] {
        if let Some(rest) = trimmed.strip_prefix(badge) {
            let mut spans = vec![
                Span::styled("  • ", Style::default().fg(color)),
                Span::styled(
                    format!("{badge} "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
            ];
            append_body_with_how_to_use(&mut spans, rest.trim());
            return Line::from(spans);
        }
    }

    let mut spans = vec![Span::styled("  • ", Style::default().fg(CYAN))];
    append_body_with_how_to_use(&mut spans, trimmed);
    Line::from(spans)
}

fn push_plain_english_section(lines: &mut Vec<Line<'static>>, notes: &[String], header: &str) {
    lines.push(Line::from(Span::styled(
        header.to_string(),
        Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));
    for (idx, note) in notes.iter().enumerate() {
        lines.push(format_plain_english_bullet(note));
        if idx + 1 < notes.len() {
            lines.push(Line::from(""));
        }
    }
}

fn push_shoutouts_section(lines: &mut Vec<Line<'static>>) {
    lines.push(Line::from(Span::styled(
        "Community Shoutouts & Contributors:",
        Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(Span::styled(
        "Huge thanks to everyone whose bug reports, PRs, and ideas shaped Phaenna:",
        Style::default().fg(Color::Rgb(170, 175, 195)),
    )));
    lines.push(Line::from(""));
    for (idx, (name, patch, contrib)) in COMMUNITY_SHOUTOUTS.iter().enumerate() {
        lines.push(Line::from(vec![
            Span::styled("  ★ ", Style::default().fg(EMERALD)),
            Span::styled(
                (*name).to_string(),
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  ({patch}): "),
                Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
            ),
            Span::styled((*contrib).to_string(), Style::default().fg(Color::White)),
        ]));
        if idx + 1 < COMMUNITY_SHOUTOUTS.len() {
            lines.push(Line::from(""));
        }
    }
}

fn render_tab_bar(
    frame: &mut Frame,
    area: Rect,
    active_tab: usize,
    hitboxes: &mut [Option<Rect>; 2],
) {
    let t0_label = if active_tab == 0 {
        " [ Update Info ] "
    } else {
        "   Update Info   "
    };
    let t1_label = if active_tab == 1 {
        " [ Shoutouts ] "
    } else {
        "   Shoutouts   "
    };
    let t0_style = if active_tab == 0 {
        Style::default().fg(EMERALD).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Rgb(150, 155, 175))
    };
    let t1_style = if active_tab == 1 {
        Style::default().fg(AMBER).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Rgb(150, 155, 175))
    };

    let t0_w = t0_label.chars().count() as u16;
    let t1_w = t1_label.chars().count() as u16;
    let gap = 3u16;
    let total_w = t0_w + gap + t1_w;
    let start_x = area.x + area.width.saturating_sub(total_w) / 2;
    hitboxes[0] = Some(Rect::new(
        start_x,
        area.y,
        t0_w.min(area.right().saturating_sub(start_x)),
        1,
    ));
    let t1_x = start_x.saturating_add(t0_w + gap);
    hitboxes[1] = Some(Rect::new(
        t1_x,
        area.y,
        t1_w.min(area.right().saturating_sub(t1_x)),
        1,
    ));

    let bar_rect = Rect::new(
        start_x,
        area.y,
        total_w.min(area.right().saturating_sub(start_x)),
        1,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(t0_label, t0_style),
            Span::raw("   "),
            Span::styled(t1_label, t1_style),
        ])),
        bar_rect,
    );
}

fn render_continue_button(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    close_hitbox: &mut Option<Rect>,
) {
    let w = label.chars().count() as u16;
    let x = area.x + area.width.saturating_sub(w) / 2;
    let btn_rect = Rect::new(x, area.y, w.min(area.right().saturating_sub(x)), 1);
    *close_hitbox = Some(btn_rect);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            label.to_string(),
            Style::default().fg(EMERALD).add_modifier(Modifier::BOLD),
        ))),
        btn_rect,
    );
}

pub fn render_update_modal(frame: &mut Frame, state: &mut AppState) {
    state.update_modal_tab_hitboxes = [None, None];
    state.update_modal_close_hitbox = None;
    state.update_modal_preview_hitboxes = [None; UPDATE_MODAL_PREVIEW_HITBOX_COUNT];
    let active_tab = state.update_modal_tab % 2;
    let scroll = state.update_modal_scroll;
    let theme = state.base_theme();
    let area = active_modal_rect_for(
        frame.area(),
        ActiveOverlay::Update,
        state.config.modal_proportion,
        state.is_lite_mode(),
    )
    .unwrap_or_else(|| crate::state::centered_rect(78, 74, frame.area()));
    frame.render_widget(Clear, area);

    let derived_phase = state.update_modal_phase.clone().or_else(|| {
        if let Some(ref ver) = state.update_completed_version {
            let notes = state
                .available_update
                .as_ref()
                .map(notes_for_info)
                .unwrap_or_else(default_current_release_notes);
            Some(UpdateModalPhase::RestartRequired {
                new_version: ver.clone(),
                simple_notes: notes,
            })
        } else if state.is_updating || state.update_progress > 0.0 {
            Some(UpdateModalPhase::Downloading {
                info: state.available_update.clone(),
                progress_pct: state.update_progress,
                speed: state
                    .update_status
                    .clone()
                    .unwrap_or_else(|| "Updating...".to_string()),
            })
        } else {
            state
                .available_update
                .clone()
                .map(|info| UpdateModalPhase::Available { info })
        }
    });

    let (title, border_color) = match derived_phase {
        Some(UpdateModalPhase::Available { .. }) => {
            (" ◈ PHAENNA UPDATE AVAILABLE ◈ ".to_string(), theme.primary)
        }
        Some(UpdateModalPhase::Downloading { .. }) => {
            (" ◈ DOWNLOADING PHAENNA UPDATE ◈ ".to_string(), CYAN)
        }
        Some(UpdateModalPhase::RestartRequired { .. }) => {
            (" ◈ UPDATE SUCCESSFULLY APPLIED ◈ ".to_string(), EMERALD)
        }
        Some(UpdateModalPhase::PostUpdateWelcome {
            ref version_label, ..
        }) => (
            format!(" ◈ Phaenna Just Got Better! ({version_label}) ◈ "),
            EMERALD,
        ),
        Some(UpdateModalPhase::Failed { .. }) => {
            (" [!] PHAENNA UPDATE NOTICE ".to_string(), CORAL)
        }
        None => (" ◈ PHAENNA — UPDATES & WHAT'S NEW ◈ ".to_string(), theme.primary),
    };

    let outer = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(Color::Reset));

    let inner = outer.inner(area).inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    frame.render_widget(outer, area);

    match derived_phase {
        Some(UpdateModalPhase::Available { ref info }) => {
            render_available(
                frame,
                inner,
                info,
                border_color,
                active_tab,
                scroll,
                &mut state.update_modal_tab_hitboxes,
            );
        }
        Some(UpdateModalPhase::Downloading {
            ref info,
            progress_pct,
            ref speed,
        }) => {
            render_downloading(frame, inner, info.as_ref(), progress_pct, speed, border_color);
        }
        Some(UpdateModalPhase::RestartRequired {
            ref new_version,
            ref simple_notes,
        }) => {
            render_restart_required(
                frame,
                inner,
                new_version,
                simple_notes,
                border_color,
                scroll,
                state.auto_relaunch_at.is_some(),
            );
        }
        Some(UpdateModalPhase::PostUpdateWelcome {
            ref version_label,
            ref simple_notes,
        }) => {
            render_post_update_welcome(
                frame,
                inner,
                version_label,
                simple_notes,
                active_tab,
                scroll,
                border_color,
                state,
            );
        }
        Some(UpdateModalPhase::Failed { ref error }) => {
            render_failed(frame, inner, error, border_color, &mut state.update_modal_close_hitbox);
        }
        None => {
            render_idle_status(frame, inner, state, active_tab, scroll);
        }
    }
}

fn render_available(
    frame: &mut Frame,
    area: Rect,
    info: &crate::services::updater::UpdateInfo,
    accent: Color,
    active_tab: usize,
    scroll: u16,
    tab_hitboxes: &mut [Option<Rect>; 2],
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Min(6),
            Constraint::Length(2),
        ])
        .split(area);

    render_tab_bar(frame, chunks[0], active_tab, tab_hitboxes);

    let version_lines = vec![Line::from(vec![
        Span::styled(
            "Current Version: ",
            Style::default().fg(Color::Rgb(160, 160, 180)),
        ),
        Span::styled(
            &info.current_version,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "   ──►   ",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "New Version: ",
            Style::default().fg(Color::Rgb(160, 160, 180)),
        ),
        Span::styled(
            &info.latest_version,
            Style::default().fg(EMERALD).add_modifier(Modifier::BOLD),
        ),
    ])];
    frame.render_widget(
        Paragraph::new(version_lines).alignment(Alignment::Center),
        chunks[1],
    );

    let mut notes_lines = Vec::new();
    if active_tab == 1 {
        push_shoutouts_section(&mut notes_lines);
    } else {
        let notes = notes_for_info(info);
        push_plain_english_section(&mut notes_lines, &notes, "What's New & Fixed:");
    }
    frame.render_widget(
        Paragraph::new(notes_lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        chunks[2],
    );

    let action_line = if info.is_externally_managed() {
        let hint = info
            .external_upgrade_hint()
            .unwrap_or_else(|| "Update via your system package manager.".to_string());
        Line::from(Span::styled(
            hint,
            Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
        ))
    } else {
        Line::from(vec![
            Span::styled(
                " [ Update Now ] ",
                Style::default()
                    .fg(EMERALD)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(
                " [ Later ] ",
                Style::default().fg(Color::Rgb(180, 180, 195)),
            ),
        ])
    };
    frame.render_widget(
        Paragraph::new(vec![action_line]).alignment(Alignment::Center),
        chunks[3],
    );
}

fn render_downloading(
    frame: &mut Frame,
    area: Rect,
    info: Option<&crate::services::updater::UpdateInfo>,
    pct: f32,
    speed: &str,
    accent: Color,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(2),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(area);

    let target_label = info
        .map(|i| format!("Updating Phaenna: {}  ──►  {}", i.current_version, i.latest_version))
        .unwrap_or_else(|| "Downloading & installing latest Phaenna update...".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            target_label,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )))
        .alignment(Alignment::Center),
        chunks[0],
    );

    let clamped_pct = pct.clamp(0.0, 100.0);
    let gauge = Gauge::default()
        .block(
            Block::default()
                .title(" Download Progress ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(accent)),
        )
        .gauge_style(Style::default().fg(accent).bg(Color::Reset))
        .percent(clamped_pct as u16)
        .label(Span::styled(
            format!("{clamped_pct:.1}%"),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ));
    frame.render_widget(gauge, chunks[1]);

    frame.render_widget(
        Paragraph::new(vec![Line::from(vec![
            Span::styled("Status: ", Style::default().fg(Color::Rgb(140, 140, 160))),
            Span::styled(speed, Style::default().fg(EMERALD).add_modifier(Modifier::BOLD)),
            Span::styled("   ·   ", Style::default().fg(Color::Rgb(80, 80, 100))),
            Span::styled(
                "Your history and playlists stay safe during update",
                Style::default().fg(Color::Rgb(180, 180, 200)),
            ),
        ])])
        .alignment(Alignment::Center),
        chunks[2],
    );

    let notes = info
        .map(notes_for_info)
        .unwrap_or_else(default_current_release_notes);
    let mut notes_lines = Vec::new();
    push_plain_english_section(
        &mut notes_lines,
        &notes,
        "What's New & Fixed in This Update:",
    );
    frame.render_widget(
        Paragraph::new(notes_lines).wrap(Wrap { trim: false }),
        chunks[3],
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "[b / Esc] ",
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Finish Quietly in Background",
                Style::default().fg(Color::Rgb(170, 175, 195)),
            ),
        ]))
        .alignment(Alignment::Center),
        chunks[4],
    );
}

fn render_restart_required(
    frame: &mut Frame,
    area: Rect,
    new_version: &str,
    simple_notes: &[String],
    accent: Color,
    scroll: u16,
    auto_relaunching: bool,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(area);

    let header = if auto_relaunching {
        format!("◈ Phaenna updated to {new_version} — relaunching automatically...")
    } else {
        format!("◈ Phaenna has been updated to {new_version} and is ready!")
    };
    frame.render_widget(
        Paragraph::new(vec![Line::from(Span::styled(
            header,
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ))])
        .alignment(Alignment::Center),
        chunks[0],
    );

    let notes = if simple_notes.is_empty() {
        default_current_release_notes()
    } else {
        simple_notes.to_vec()
    };
    let mut notes_lines = Vec::new();
    push_plain_english_section(
        &mut notes_lines,
        &notes,
        "What's Included in This Update:",
    );
    frame.render_widget(
        Paragraph::new(notes_lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        chunks[1],
    );

    let (primary_lbl, secondary_lbl) = if auto_relaunching {
        (" [Enter] Relaunch Now ", " [Esc] Cancel & Continue Session ")
    } else {
        (" [Enter] Relaunch Phaenna ", " [Esc] Continue Session ")
    };
    frame.render_widget(
        Paragraph::new(vec![Line::from(vec![
            Span::styled(
                primary_lbl,
                Style::default()
                    .fg(EMERALD)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("    "),
            Span::styled(secondary_lbl, Style::default().fg(Color::Rgb(160, 160, 180))),
        ])])
        .alignment(Alignment::Center),
        chunks[2],
    );
}

#[allow(clippy::too_many_arguments)]
fn render_post_update_welcome(
    frame: &mut Frame,
    area: Rect,
    _version_label: &str,
    simple_notes: &[String],
    active_tab: usize,
    scroll: u16,
    accent: Color,
    state: &mut AppState,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Min(6),
            Constraint::Length(2),
        ])
        .split(area);

    render_tab_bar(
        frame,
        chunks[0],
        active_tab,
        &mut state.update_modal_tab_hitboxes,
    );

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            if active_tab == 1 {
                "Thank you to the community members who helped build Phaenna!"
            } else {
                "You are running the latest version of Phaenna! Here is what changed:"
            },
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )))
        .alignment(Alignment::Center),
        chunks[1],
    );

    let mut notes_lines = Vec::new();
    if active_tab == 1 {
        push_shoutouts_section(&mut notes_lines);
        frame.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0)),
            chunks[2],
        );
    } else {
        let notes = if simple_notes.is_empty() {
            default_current_release_notes()
        } else {
            simple_notes.to_vec()
        };
        push_plain_english_section(&mut notes_lines, &notes, "What's New & Fixed:");
        render_notes_with_previews(frame, chunks[2], notes_lines, scroll, accent, state);
    }

    render_continue_button(
        frame,
        chunks[3],
        " [ Start Watching ] ",
        &mut state.update_modal_close_hitbox,
    );
}

fn render_failed(
    frame: &mut Frame,
    area: Rect,
    error: &str,
    accent: Color,
    close_hitbox: &mut Option<Rect>,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(4),
            Constraint::Length(2),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(vec![Line::from(Span::styled(
            "Automatic update could not be completed right now.",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ))])
        .alignment(Alignment::Center),
        chunks[0],
    );

    frame.render_widget(
        Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("Details: {error}"),
                Style::default().fg(Color::Rgb(255, 160, 160)),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Your current Phaenna installation was not modified.",
                Style::default().fg(Color::Rgb(170, 175, 195)),
            )),
        ])
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: false }),
        chunks[1],
    );

    render_continue_button(frame, chunks[2], " [ Dismiss ] ", close_hitbox);
}

fn render_idle_status(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    active_tab: usize,
    scroll: u16,
) {
    let theme = state.base_theme();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Min(6),
            Constraint::Length(2),
        ])
        .split(area);

    render_tab_bar(frame, chunks[0], active_tab, &mut state.update_modal_tab_hitboxes);

    let channel_label = crate::services::updater::detect_install_channel().label();
    let status_text = if state.is_checking_update {
        format!(
            "Checking GitHub Releases... Running v{} ({}) · {}",
            env!("CARGO_PKG_VERSION"),
            short_sha(env!("PHAENNA_GIT_SHA")),
            channel_label
        )
    } else {
        format!(
            "You are running Phaenna v{} ({}) · {}. Here is what changed recently:",
            env!("CARGO_PKG_VERSION"),
            short_sha(env!("PHAENNA_GIT_SHA")),
            channel_label
        )
    };
    frame.render_widget(
        Paragraph::new(status_text)
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
        chunks[1],
    );

    let mut notes_lines = Vec::new();
    if active_tab == 1 {
        push_shoutouts_section(&mut notes_lines);
        frame.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0)),
            chunks[2],
        );
    } else {
        push_plain_english_section(
            &mut notes_lines,
            &default_current_release_notes(),
            "What's New & Fixed:",
        );
        render_notes_with_previews(frame, chunks[2], notes_lines, scroll, theme.primary, state);
    }

    render_continue_button(frame, chunks[3], " [ Close ] ", &mut state.update_modal_close_hitbox);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::services::updater::UpdateInfo;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_update_modal_shows_plain_english_notes_across_all_phases() {
        let mut st = AppState::new(Config::default());
        let info = UpdateInfo {
            current_version: "v1.0.0 (1111111)".to_string(),
            latest_version: "main@abcdef1".to_string(),
            download_url: "https://example.com/phaenna".to_string(),
            asset_name: "phaenna-linux-x86_64".to_string(),
            sha256sums_url: None,
            release_notes: Some("Automated build for commit `abcdef1`: feat: add eq presets".to_string()),
            simple_notes: vec![
                "[NEW] Added 18 audiophile equalizer profiles. How to use: Press 'e' in Music.".to_string(),
                "[FIXED] Videos now open cleanly in front of fullscreen terminals.".to_string(),
            ],
            is_homebrew: false,
            install_channel: crate::services::updater::InstallChannel::Standalone,
        };

        st.open_update_modal(info.clone());
        let mut term = Terminal::new(TestBackend::new(130, 42)).unwrap();
        term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let avail_text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(avail_text.contains("Update Now"));
        assert!(avail_text.contains("What's New & Fixed:"));
        assert!(avail_text.contains("How to use:"));

        st.open_post_update_welcome("main@abcdef1".to_string(), info.simple_notes.clone());
        term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let welcome_text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(welcome_text.contains("Phaenna Just Got Better! (main@abcdef1)"));
        assert!(welcome_text.contains("Start Watching"));
        assert!(!welcome_text.contains("Tip: Re-open"));

        // Tab 2: Shoutouts displays community contributors (newest at top, older entries reachable via scroll)
        st.update_modal_tab = 1;
        st.update_modal_scroll = 0;
        term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let shout_text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(shout_text.contains("Community Shoutouts"));
        assert!(shout_text.contains("@Dospoint0"));
        assert!(shout_text.contains("@DrozdMensch"));
        assert!(shout_text.contains("@Liferenko"));
        assert!(shout_text.contains("@its-Du"));
        assert!(shout_text.contains("@ppaauuoo"));

        st.update_modal_scroll = 14;
        term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let shout_scrolled: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(shout_scrolled.contains("pirate-boop"));
        assert!(shout_scrolled.contains("Ba77yogurt"));
        assert!(shout_scrolled.contains("Budget_Confection498"));

        // Verify all 12 showcase slides and all 14 gallery pager hitboxes render cleanly.
        st.update_modal_tab = 0;
        st.open_post_update_welcome("v2.9.0".to_string(), default_current_release_notes());
        for (idx, expected_title, expected_label) in [
            (0, "Preview 1/12", "Connected Arabic Lyrics"),
            (1, "Preview 2/12", "Music Right-Click Add to Playlist"),
            (2, "Preview 3/12", "Watch History Subtabs"),
            (3, "Preview 4/12", "GPU API & Safe Wayland"),
            (4, "Preview 5/12", "Linux OS Media Controls"),
            (5, "Preview 6/12", "Timeline Hover"),
            (6, "Preview 7/12", "In-Player Quality"),
            (7, "Preview 8/12", "Swift Mode"),
            (8, "Preview 9/12", "Terminal Graphics"),
            (9, "Preview 10/12", "One-Click Proxy Setup"),
            (10, "Preview 11/12", "Pro Manual Proxy Controls"),
            (11, "Preview 12/12", "Music Artist Pages & Filters"),
        ] {
            st.update_modal_preview_idx = idx;
            term.draw(|f| render_update_modal(f, &mut st)).unwrap();
            let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
            assert!(text.contains(expected_title), "missing {expected_title}");
            assert!(text.contains(expected_label), "missing {expected_label}");
            assert!(
                st.update_modal_preview_hitboxes.iter().all(|h| h.is_some()),
                "all 14 gallery pager hitboxes should be populated"
            );
        }

        // Verify Update modal renders cleanly inside Fitted 136x34 on a 220x64 macOS Kitty viewport
        let mut mac_term = Terminal::new(TestBackend::new(220, 64)).unwrap();
        st.update_modal_preview_idx = 0;
        mac_term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let mac_text: String = mac_term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(mac_text.contains("Preview 1/12"));
        assert!(mac_text.contains("Connected Arabic Lyrics"));

        // Verify externally managed channels show their native package-manager command and ModePicker dismissal opens queued update modal.
        let mut aur_info = info.clone();
        aur_info.install_channel = crate::services::updater::InstallChannel::Pacman;
        st.overlay = ActiveOverlay::ModePicker;
        st.available_update = Some(aur_info.clone());
        st.update_modal_pending = true;
        st.dismiss_mode_picker(Some("Sprout Mode enabled!".to_string()));
        assert_eq!(st.overlay, ActiveOverlay::Update);
        assert!(!st.update_modal_pending);
        term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let aur_text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(aur_text.contains("yay -Syu phaenna-bin"));
        assert!(!aur_text.contains("[ Update Now ]"));

        // Verify hands-free auto-update default, busy-playback/form deferral checks, and auto-relaunch modal UI.
        assert!(Config::default().update.auto_install);
        st.overlay = ActiveOverlay::None;
        assert!(!st.is_busy_for_auto_relaunch());
        st.active_playback_video_id = Some("dQw4w9WgXcQ".to_string());
        assert!(st.is_busy_for_auto_relaunch());
        st.active_playback_video_id = None;
        st.overlay = ActiveOverlay::Login;
        assert!(st.is_busy_for_auto_relaunch());
        st.overlay = ActiveOverlay::Proxy;
        assert!(st.is_busy_for_auto_relaunch());
        st.overlay = ActiveOverlay::None;
        st.detail_comment_input = "Great video!".to_string();
        assert!(st.is_busy_for_auto_relaunch());
        st.detail_comment_input.clear();

        // Closing PostUpdateWelcome preserves a deferred auto-relaunch (unlike cancelling RestartRequired).
        st.open_post_update_welcome("v2.8.0".to_string(), default_current_release_notes());
        assert!(st.is_busy_for_auto_relaunch());
        st.deferred_auto_relaunch = true;
        st.close_update_modal();
        assert!(st.deferred_auto_relaunch);
        assert_eq!(st.overlay, ActiveOverlay::None);

        // Closing PostUpdateWelcome opens queued update_modal_pending when no ModePicker is waiting.
        st.deferred_auto_relaunch = false;
        st.open_post_update_welcome("v2.8.0".to_string(), default_current_release_notes());
        st.available_update = Some(info.clone());
        st.update_modal_pending = true;
        st.close_update_modal();
        assert_eq!(st.overlay, ActiveOverlay::Update);
        assert!(matches!(st.update_modal_phase, Some(UpdateModalPhase::Available { .. })));

        st.auto_relaunch_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(5));
        st.update_modal_phase = Some(UpdateModalPhase::RestartRequired {
            new_version: "v2.8.0".to_string(),
            simple_notes: default_current_release_notes(),
        });
        st.overlay = ActiveOverlay::Update;
        term.draw(|f| render_update_modal(f, &mut st)).unwrap();
        let relaunch_text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(relaunch_text.contains("relaunching automatically"));
        assert!(relaunch_text.contains("Relaunch Now"));

        // Dismissing RestartRequired cancels armed auto-relaunch cleanly.
        st.close_update_modal();
        assert!(st.auto_relaunch_at.is_none());
        assert!(!st.deferred_auto_relaunch);
    }

    #[test]
    fn test_update_modal_preview_hitboxes_align_with_rendered_cells_across_even_and_odd_widths() {
        for (tw, th) in [(120, 38), (130, 42), (136, 34), (137, 35), (150, 38), (220, 64)] {
            let mut st = AppState::new(Config::default());
            st.open_post_update_welcome("v2.7.2".to_string(), default_current_release_notes());
            let mut term = Terminal::new(TestBackend::new(tw, th)).unwrap();
            for slide_idx in 0..UPDATE_MODAL_PREVIEW_COUNT {
                st.update_modal_preview_idx = slide_idx;
                term.draw(|f| render_update_modal(f, &mut st)).unwrap();
                let buf = term.backend().buffer();
                let expected = ["◀", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "▶"];
                for (hb_i, needle) in expected.iter().enumerate() {
                    let hb = st.update_modal_preview_hitboxes[hb_i]
                        .unwrap_or_else(|| panic!("missing hitbox {hb_i} at {tw}x{th}"));
                    assert!(hb.width >= 1, "hitbox {hb_i} should have non-zero width");
                    let rendered: String = (hb.x..hb.x + hb.width)
                        .map(|x| buf[(x, hb.y)].symbol())
                        .collect();
                    assert!(
                        rendered.contains(needle),
                        "at {tw}x{th} slide {slide_idx}, hitbox {hb_i} ({hb:?}) rendered '{rendered}', expected '{needle}'"
                    );
                }
            }
        }
    }
}
