//! 7-Day Subscription Upload Radar Calendar (`c`) — Split-Pane Timeline + Live 16:9 Preview.
//! Supports full mouse navigation (day tabs, week arrows, filter pill, list clicks, double-click play,
//! scroll wheel, right-click context menu, and clickable preview action pills) with zero keybind clutter.

use crate::db::cache::format_duration_secs;
use crate::services::calendar::{bucket_videos_by_week, CalendarDayEntry};
use crate::state::{active_modal_rect_for, centered_rect, ActiveOverlay, AppState, CalendarHit};
use crate::ui::components::cover::{render_thumbnail_cover, unix_now_secs};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};
use std::collections::HashSet;

pub fn render_calendar_modal(frame: &mut Frame, state: &mut AppState) {
    state.calendar_hitboxes.clear();
    state.calendar_list_rect = Rect::default();
    state.calendar_preview_video = None;

    let theme = *state.base_theme();
    let area = active_modal_rect_for(
        frame.area(),
        ActiveOverlay::Calendar,
        state.config.modal_proportion,
        state.is_lite_mode(),
    )
    .unwrap_or_else(|| centered_rect(90, 84, frame.area()));
    frame.render_widget(Clear, area);

    let outer = Block::default()
        .title(Span::styled(
            format!(
                " UPLOAD RADAR — {} ",
                state.calendar_bounds.range_label,
            ),
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.secondary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2), // Clickable week/day/filter strip
            Constraint::Min(12),   // Split pane: list + live preview
        ])
        .split(inner);

    let subs_only = state
        .categories
        .iter()
        .find(|(c, _)| *c == crate::state::Category::Subscriptions)
        .map(|(_, v)| v.as_slice())
        .unwrap_or(&[]);
    let fallback_pool;
    let pool = if subs_only.is_empty() {
        fallback_pool = state.all_known_videos();
        fallback_pool.as_slice()
    } else {
        subs_only
    };

    let wl_ids: HashSet<String> = state.watch_later_sources.keys().cloned().collect();
    let buckets = bucket_videos_by_week(
        pool,
        &state.calendar_bounds,
        state.calendar_tz_offset,
        &state.watched_ids,
        &wl_ids,
        state.calendar_filter,
    );

    // Clickable week navigation + day tabs + filter pill
    let mut header_items: Vec<(String, Style, Option<CalendarHit>)> = Vec::new();
    header_items.push((
        " ‹ Prev ".to_string(),
        Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        Some(CalendarHit::PrevWeek),
    ));
    header_items.push(("  ".to_string(), Style::default(), None));

    for meta in &state.calendar_bounds.days {
        let count = buckets.get(&meta.day_idx).map(|v| v.len()).unwrap_or(0);
        let is_cur = meta.day_idx == state.calendar_day_cursor;
        let is_today = state.calendar_bounds.today_day_idx == Some(meta.day_idx);
        let label = format!(
            " {}{} ({}) ",
            meta.short_name,
            if is_today { "*" } else { "" },
            count
        );
        let st = if is_cur {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else if is_today {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        header_items.push((label, st, Some(CalendarHit::SelectDay(meta.day_idx))));
        header_items.push((" ".to_string(), Style::default(), None));
    }

    header_items.push((" ".to_string(), Style::default(), None));
    header_items.push((
        " Next › ".to_string(),
        Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        Some(CalendarHit::NextWeek),
    ));
    header_items.push(("   ".to_string(), Style::default(), None));
    header_items.push((
        format!(" [{} ▾] ", state.calendar_filter.label()),
        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        Some(CalendarHit::CycleFilter),
    ));

    let total_hdr_w: u16 = header_items
        .iter()
        .map(|(s, _, _)| crate::ui::bidi::display_width(s) as u16)
        .sum();
    let mut cur_x = rows[0].x + rows[0].width.saturating_sub(total_hdr_w) / 2;
    let mut tab_spans = Vec::with_capacity(header_items.len());
    for (text, style, hit) in header_items {
        let w = crate::ui::bidi::display_width(&text) as u16;
        if let Some(h) = hit {
            if cur_x < rows[0].x + rows[0].width {
                let clipped_w = w.min((rows[0].x + rows[0].width).saturating_sub(cur_x));
                state
                    .calendar_hitboxes
                    .push((Rect::new(cur_x, rows[0].y, clipped_w, 1), h));
            }
        }
        cur_x = cur_x.saturating_add(w);
        tab_spans.push(Span::styled(text, style));
    }
    frame.render_widget(
        Paragraph::new(Line::from(tab_spans)).alignment(Alignment::Center),
        rows[0],
    );

    let active_day_entries: Vec<CalendarDayEntry> = buckets
        .get(&state.calendar_day_cursor)
        .cloned()
        .unwrap_or_default();
    let cur_meta = state.calendar_bounds.days.get(state.calendar_day_cursor).cloned();
    let day_title = cur_meta
        .as_ref()
        .map(|m| format!(" {} — {} ({} uploads) ", m.full_name, m.date_short, active_day_entries.len()))
        .unwrap_or_else(|| " Day ".to_string());

    // 56% Left Chronological Radar List / 44% Right Live 16:9 Preview
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
        .split(rows[1]);
    state.calendar_list_rect = panes[0];

    let list_blk = Block::default()
        .title(Span::styled(
            day_title,
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let list_inner = list_blk.inner(panes[0]);
    frame.render_widget(list_blk, panes[0]);

    if active_day_entries.is_empty() {
        frame.render_widget(
            Paragraph::new("No recorded uploads on this day for the current filter.\nClick another day above or switch weeks.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim)),
            list_inner,
        );

        let empty_right = Block::default()
            .title(Span::styled(
                " LIVE PREVIEW ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border_idle));
        let empty_inner = empty_right.inner(panes[1]);
        frame.render_widget(empty_right, panes[1]);
        frame.render_widget(
            Paragraph::new("Select a day with uploads to preview its thumbnail, release time, and quick actions.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim))
                .wrap(Wrap { trim: true }),
            empty_inner,
        );
        return;
    }

    let max_vis = list_inner.height.max(1) as usize;
    let cur = state
        .calendar_item_cursor
        .min(active_day_entries.len().saturating_sub(1));
    let start = if cur >= max_vis { cur + 1 - max_vis } else { 0 };

    for entry in active_day_entries.iter().skip(start).take(max_vis + 2) {
        state.queue_thumb_if_needed(&entry.video.id, &entry.video.best_thumbnail_url());
    }

    let total_w = list_inner.width as usize;
    let uploader_w = (total_w / 4).clamp(10, 18);
    let prefix_w = 14usize; // " ▸ " (3) + "HH:MM " (6) + "[OK] " (5)
    let title_w = total_w.saturating_sub(prefix_w + uploader_w + 2).max(12);

    let mut lines = Vec::new();
    for (vis_idx, (i, entry)) in active_day_entries
        .iter()
        .enumerate()
        .skip(start)
        .take(max_vis)
        .enumerate()
    {
        let sel = i == cur;
        let row_y = list_inner.y + vis_idx as u16;
        state.calendar_hitboxes.push((
            Rect::new(list_inner.x, row_y, list_inner.width, 1),
            CalendarHit::SelectRow(i, entry.video.clone()),
        ));

        let badge = if entry.is_watched {
            Span::styled("[OK] ", Style::default().fg(theme.accent))
        } else if entry.is_watch_later {
            Span::styled("[WL] ", Style::default().fg(Color::Rgb(251, 191, 36)))
        } else {
            Span::styled("  ·  ", Style::default().fg(theme.text_dim))
        };
        let title_text = crate::ui::bidi::truncate_to_width(&entry.video.title, title_w);
        let uploader_text =
            crate::ui::bidi::truncate_to_width(entry.video.display_uploader(), uploader_w);

        lines.push(Line::from(vec![
            Span::styled(
                if sel { " ▸ " } else { "   " },
                Style::default().fg(theme.primary),
            ),
            Span::styled(
                format!("{} ", entry.local_hhmm),
                Style::default().fg(theme.secondary),
            ),
            badge,
            Span::styled(
                format!("{:<width$} ", title_text, width = title_w),
                Style::default()
                    .fg(if sel { theme.primary } else { theme.text })
                    .add_modifier(if sel { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled(
                format!("{:<width$}", uploader_text, width = uploader_w),
                Style::default().fg(theme.text_dim),
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), list_inner);

    // Right Pane: Clean Live Preview (no keybind text clutter, larger 16:9 thumbnail, clickable action pills)
    if let Some(selected) = active_day_entries.get(cur) {
        let video = selected.video.clone();
        state.calendar_preview_video = Some(video.clone());

        let preview_blk = Block::default()
            .title(Span::styled(
                " LIVE PREVIEW ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border_idle));
        let p_inner = preview_blk.inner(panes[1]);
        frame.render_widget(preview_blk, panes[1]);

        if p_inner.width >= 16 && p_inner.height >= 8 {
            let ideal_thumb_h = ((p_inner.width as f32) / 3.65).round() as u16;
            let max_thumb_h = p_inner.height.saturating_sub(7).clamp(5, 16);
            let thumb_h = ideal_thumb_h.clamp(5, max_thumb_h);

            let p_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(thumb_h), // 0: 16:9 Thumbnail
                    Constraint::Length(1),       // 1: Spacer
                    Constraint::Min(4),          // 2: Title + metadata
                    Constraint::Length(2),       // 3: Clickable action buttons
                ])
                .split(p_inner);

            // Center 16:9 thumbnail cleanly inside p_rows[0]
            let ideal_w = ((thumb_h as f32) * 3.55).round() as u16;
            let thumb_w = ideal_w.min(p_rows[0].width).max(p_rows[0].width.min(20));
            let thumb_x = p_rows[0].x + p_rows[0].width.saturating_sub(thumb_w) / 2;
            let thumb_rect = Rect::new(thumb_x, p_rows[0].y, thumb_w, p_rows[0].height);

            // Don't draw Kitty image over an open context menu
            if state.context_menu.is_none() {
                render_thumbnail_cover(frame, thumb_rect, &video.id, state, "Loading preview...");
            }
            state
                .calendar_hitboxes
                .push((thumb_rect, CalendarHit::PlayVideo(video.clone())));

            let now_unix = unix_now_secs();
            let day_label = cur_meta.as_ref().map(|m| m.short_name).unwrap_or("Day");
            let views = video.compact_views(true).unwrap_or_default();
            let age = video.compact_age(now_unix, true).unwrap_or_default();
            let dur = video
                .duration
                .map(format_duration_secs)
                .unwrap_or_else(|| video.display_duration());

            let mut meta_spans = vec![
                Span::styled(
                    video.display_uploader().to_string(),
                    Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  ·  {dur}"), Style::default().fg(theme.accent)),
            ];
            if video.is_new_release(now_unix) {
                meta_spans.push(Span::styled(
                    "  [NEW]",
                    Style::default()
                        .fg(Color::Rgb(52, 211, 153))
                        .add_modifier(Modifier::BOLD),
                ));
            }
            if selected.is_watched {
                meta_spans.push(Span::styled(
                    "  [WATCHED]",
                    Style::default().fg(theme.accent),
                ));
            }
            if selected.is_watch_later {
                meta_spans.push(Span::styled(
                    "  [SAVED]",
                    Style::default().fg(Color::Rgb(251, 191, 36)),
                ));
            }

            let sub_meta = [views, age, format!("Upload {} {}", selected.local_hhmm, day_label)]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");

            let info_lines = vec![
                Line::from(Span::styled(
                    crate::ui::bidi::shape_tui_line(&video.title),
                    Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
                )),
                Line::from(meta_spans),
                Line::from(Span::styled(sub_meta, Style::default().fg(theme.text_dim))),
            ];
            frame.render_widget(
                Paragraph::new(info_lines).wrap(Wrap { trim: true }),
                p_rows[2],
            );

            // Clean clickable action buttons (zero keybind text!)
            let in_q = state.is_in_continue_watching(&video.id);
            let emerald = Color::Rgb(52, 211, 153);
            let amber = Color::Rgb(251, 191, 36);
            let actions: Vec<(String, Style, CalendarHit)> = vec![
                (
                    " ▶ Play ".to_string(),
                    Style::default().fg(emerald).add_modifier(Modifier::BOLD),
                    CalendarHit::PlayVideo(video.clone()),
                ),
                (
                    " Details ".to_string(),
                    Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
                    CalendarHit::OpenDetail(video.clone()),
                ),
                (
                    if in_q { " In Queue " } else { " + Queue " }.to_string(),
                    Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                    CalendarHit::ToggleQueue(video.clone()),
                ),
                (
                    if selected.is_watch_later { " Saved " } else { " Watch Later " }.to_string(),
                    Style::default().fg(amber).add_modifier(Modifier::BOLD),
                    CalendarHit::ToggleWatchLater(video.clone()),
                ),
                (
                    " ⬇ Download ".to_string(),
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                    CalendarHit::DownloadVideo(video.clone()),
                ),
            ];

            let btn_y = p_rows[3].y + p_rows[3].height.saturating_sub(1);
            let mut bx = p_rows[3].x;
            let mut btn_spans = Vec::new();
            for (idx, (lbl, st, hit)) in actions.into_iter().enumerate() {
                let w = crate::ui::bidi::display_width(&lbl) as u16;
                if bx + w > p_rows[3].x + p_rows[3].width {
                    break;
                }
                if idx > 0 {
                    btn_spans.push(Span::raw(" "));
                    bx += 1;
                }
                if bx + w > p_rows[3].x + p_rows[3].width {
                    break;
                }
                state
                    .calendar_hitboxes
                    .push((Rect::new(bx, btn_y, w, 1), hit));
                btn_spans.push(Span::styled(lbl, st));
                bx += w;
            }
            frame.render_widget(
                Paragraph::new(Line::from(btn_spans)),
                Rect::new(p_rows[3].x, btn_y, p_rows[3].width, 1),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::db::cache::VideoItem;
    use crate::services::calendar::compute_week_bounds;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_calendar_split_pane_renders_cleanly_without_emoji() {
        let now = unix_now_secs();
        let mut state = AppState::new(Config::default());
        state.calendar_bounds = compute_week_bounds(now, 0, 0);
        if let Some(d) = state.calendar_bounds.today_day_idx {
            state.calendar_day_cursor = d;
        }
        let vid = VideoItem {
            id: "caltest001".to_string(),
            title: "Long Engineering Video Title With Extra Detail For Marquee Scroll".to_string(),
            uploader: Some("Rust Foundry".to_string()),
            duration: Some(930),
            view_count: Some(125_000),
            timestamp: Some(now),
            description: Some("Chronological release radar test description.".to_string()),
            ..Default::default()
        };
        if let Some((_, list)) = state.categories.first_mut() {
            list.push(vid);
        }

        let backend = TestBackend::new(130, 36);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_calendar_modal(f, &mut state)).unwrap();

        let buf_text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(buf_text.contains("UPLOAD RADAR"));
        assert!(buf_text.contains("LIVE PREVIEW"));
        assert!(!buf_text.contains("[h/l] Day"));
        assert!(!buf_text.contains("Press [Enter] for full Detail Deck"));
        assert!(!state.calendar_hitboxes.is_empty());
    }
}
