//! Resizable In-Terminal Video Box renderer (`vo=kitty` / `vo=tct`) with Floating, Split Screen,
//! Focus indicator, transparent terminal chrome, and Right-Click Context Menu support.
//!
//! - 100% transparent terminal backgrounds (`Color::Reset`) outside the video frame & behind all text
//! - Clean uncluttered border (right-click opens all layout, sizing, and close options)
//! - Clear `[FOCUSED]` visual state so keyboard playback vs Phaenna browsing focus is unmistakable
//! - Aspect-accurate 16:9 centering inside Split Screen panes so video never stretches

use crate::services::terminal_video::{TctPixelFrame, TerminalVideoFrame};
use crate::state::{
    ActiveOverlay, AppState, TerminalVideoHit, TerminalVideoLayout, TerminalVideoMenuAction,
};
use crate::ui::components::cover::fit_centered_rect;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Widget},
    Frame,
};

struct TctVideoWidget<'a> {
    frame: &'a TctPixelFrame,
}

impl<'a> Widget for TctVideoWidget<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 || self.frame.width == 0 || self.frame.height == 0 {
            return;
        }
        let sw = self.frame.width as usize;
        let sh = self.frame.height as usize;
        let dw = area.width as usize;
        let dh_px = (area.height as usize) * 2;

        for row in 0..area.height as usize {
            let sy_top = ((row * 2) * sh / dh_px).min(sh.saturating_sub(1)) as u16;
            let sy_bot = ((row * 2 + 1) * sh / dh_px).min(sh.saturating_sub(1)) as u16;
            let y = area.y + row as u16;
            for col in 0..dw {
                let sx = (col * sw / dw).min(sw.saturating_sub(1)) as u16;
                let top = self.frame.pixel_at(sx, sy_top);
                let bot = self.frame.pixel_at(sx, sy_bot);
                let cell = &mut buf[(area.x + col as u16, y)];
                cell.set_symbol("▀");
                cell.set_fg(Color::Rgb(top[0], top[1], top[2]));
                cell.set_bg(Color::Rgb(bot[0], bot[1], bot[2]));
            }
        }
    }
}

fn fmt_mmss(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Menu items shown when right-clicking the Terminal Video Box.
pub fn terminal_video_menu_items(
    paused: bool,
    layout: TerminalVideoLayout,
    is_gpu_overlay: bool,
) -> Vec<(&'static str, TerminalVideoMenuAction)> {
    let play_lbl = if paused {
        "▶  Resume Playback"
    } else {
        "⏸  Pause Playback"
    };
    let engine_lbl = if is_gpu_overlay {
        "▣  Switch to Terminal Box"
    } else {
        "◈  Switch to GPU Overlay"
    };
    let mut items = vec![
        (play_lbl, TerminalVideoMenuAction::TogglePlay),
        (engine_lbl, TerminalVideoMenuAction::SwitchEngine),
        (
            if layout == TerminalVideoLayout::SplitRight {
                "●  Split Screen (Right)"
            } else {
                "   Split Screen (Right)"
            },
            TerminalVideoMenuAction::SetLayout(TerminalVideoLayout::SplitRight),
        ),
        (
            if layout == TerminalVideoLayout::SplitBottom {
                "●  Split Screen (Bottom)"
            } else {
                "   Split Screen (Bottom)"
            },
            TerminalVideoMenuAction::SetLayout(TerminalVideoLayout::SplitBottom),
        ),
    ];

    // Floating mode is only for Terminal Video Box; GPU Split Overlay is Split Right / Bottom only
    // (users already have native PiP via `p` for floating GPU windows).
    if !is_gpu_overlay {
        items.push((
            if layout == TerminalVideoLayout::Floating {
                "●  Floating Video Box"
            } else {
                "   Floating Video Box"
            },
            TerminalVideoMenuAction::SetLayout(TerminalVideoLayout::Floating),
        ));
    }

    if layout.is_split() || is_gpu_overlay {
        items.push(("   Split Width: Small (34%)", TerminalVideoMenuAction::SizePreset(34)));
        items.push(("   Split Width: Balanced (48%)", TerminalVideoMenuAction::SizePreset(48)));
        items.push(("   Split Width: Wide (62%)", TerminalVideoMenuAction::SizePreset(62)));
    } else {
        items.push(("   Size: Small (34%)", TerminalVideoMenuAction::SizePreset(34)));
        items.push(("   Size: Medium (52%)", TerminalVideoMenuAction::SizePreset(52)));
        items.push(("   Size: Large (72%)", TerminalVideoMenuAction::SizePreset(72)));
        items.push(("   Size: Max Theatre (94%)", TerminalVideoMenuAction::SizePreset(94)));
    }
    items.push(("   Shrink (-10%)", TerminalVideoMenuAction::Shrink));
    items.push(("   Grow (+10%)", TerminalVideoMenuAction::Grow));
    items.push(("⎘  Copy Video Link", TerminalVideoMenuAction::CopyLink));
    items.push(("⏱  Copy Link at Current Time", TerminalVideoMenuAction::CopyLinkAtTime));
    items.push(("⊞  Share / QR Code...", TerminalVideoMenuAction::ShareQr));
    items.push(("✕  Close Video Box", TerminalVideoMenuAction::Close));
    items
}

/// Render the transparent Split Screen partition divider bar (`┃` or `━`) between Phaenna and the Video Pane.
pub fn render_split_partition_divider(
    frame: &mut Frame,
    div_rect: Rect,
    layout: TerminalVideoLayout,
    state: &mut AppState,
) {
    let theme = state.base_theme();
    let accent = if state.terminal_video.dragging_divider {
        theme.accent
    } else if state.terminal_video.focused {
        theme.primary
    } else {
        theme.secondary
    };
    let buf = frame.buffer_mut();
    match layout {
        TerminalVideoLayout::SplitRight => {
            let mid_y = div_rect.y + div_rect.height / 2;
            for y in div_rect.y..div_rect.y + div_rect.height {
                let sym = if y.abs_diff(mid_y) <= 1 { "┃" } else { "│" };
                let col = if y.abs_diff(mid_y) <= 1 {
                    accent
                } else {
                    theme.border_idle
                };
                let cell = &mut buf[(div_rect.x, y)];
                cell.set_symbol(sym);
                cell.set_fg(col);
                cell.set_bg(Color::Reset);
            }
        }
        TerminalVideoLayout::SplitBottom => {
            let mid_x = div_rect.x + div_rect.width / 2;
            for x in div_rect.x..div_rect.x + div_rect.width {
                let sym = if x.abs_diff(mid_x) <= 2 { "━" } else { "─" };
                let col = if x.abs_diff(mid_x) <= 2 {
                    accent
                } else {
                    theme.border_idle
                };
                let cell = &mut buf[(x, div_rect.y)];
                cell.set_symbol(sym);
                cell.set_fg(col);
                cell.set_bg(Color::Reset);
            }
        }
        TerminalVideoLayout::Floating => {}
    }
    state.terminal_video.divider_rect = Some(div_rect);
    let grab_rect = match layout {
        TerminalVideoLayout::SplitRight => Rect::new(
            div_rect.x.saturating_sub(1),
            div_rect.y,
            3,
            div_rect.height,
        ),
        TerminalVideoLayout::SplitBottom => Rect::new(
            div_rect.x,
            div_rect.y.saturating_sub(1),
            div_rect.width,
            3,
        ),
        TerminalVideoLayout::Floating => div_rect,
    };
    state
        .terminal_video
        .hitboxes
        .push((grab_rect, TerminalVideoHit::DividerDrag));
}

/// Render the transparent floating or split-screen Resizable Terminal Video Box when active.
pub fn render_terminal_video_box(
    frame: &mut Frame,
    state: &mut AppState,
    explicit_split_area: Option<(Rect, Rect)>,
) {
    state.terminal_video.hitboxes.clear();
    state.terminal_video.divider_rect = None;

    let occluded_by_ui = state.overlay != ActiveOverlay::None
        || state.context_menu.is_some()
        || state.music_context_menu.is_some()
        || state.playlist_prompt.is_some();

    if !state.terminal_video.active || occluded_by_ui {
        state.terminal_video.box_rect = None;
        state.terminal_video.viewport_rect = None;
        return;
    }

    let font_size = state
        .picker
        .as_ref()
        .map(|p| p.font_size)
        .unwrap_or((8, 16));

    let is_split = explicit_split_area.is_some();
    let area = if let Some((div_rect, pane_rect)) = explicit_split_area {
        render_split_partition_divider(frame, div_rect, state.terminal_video.layout, state);
        pane_rect
    } else {
        let Some(r) = state.terminal_video.compute_rect(frame.area(), font_size) else {
            state.terminal_video.box_rect = None;
            state.terminal_video.viewport_rect = None;
            return;
        };
        r
    };

    state.terminal_video.box_rect = Some(area);
    let theme = state.base_theme();
    let is_focused = state.terminal_video.focused;

    // Clear resets cells to transparent `Color::Reset` (never paints opaque black!)
    frame.render_widget(Clear, area);

    let border_col = if is_focused {
        theme.primary
    } else {
        theme.border_idle
    };
    let blk = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_col));
    let inner = blk.inner(area);
    frame.render_widget(blk, area);

    if inner.width < 12 || inner.height < 4 {
        state.terminal_video.viewport_rect = None;
        return;
    }

    // 1. Transparent uncluttered top border header:
    //    Left: " ▶ <Title> [FOCUSED] " (or without [FOCUSED] when browsing Phaenna)
    //    Right: " Right-Click: Menu "
    let focus_tag = if is_focused { " [FOCUSED]" } else { "" };
    let hint_str = if area.width >= 52 {
        if is_focused {
            " Esc: Browse · Right-Click: Menu "
        } else {
            " Click: Focus · Right-Click: Menu "
        }
    } else if area.width >= 38 {
        " Right-Click: Menu "
    } else {
        ""
    };
    let hint_w = hint_str.chars().count() as u16;
    let title_budget = area
        .width
        .saturating_sub(hint_w + focus_tag.chars().count() as u16 + 5) as usize;
    let raw_title = format!(" ▶ {}", state.terminal_video.title);
    let shown_title: String = if raw_title.chars().count() > title_budget.max(8) {
        let mut s: String = raw_title
            .chars()
            .take(title_budget.max(8).saturating_sub(1))
            .collect();
        s.push('…');
        s
    } else {
        raw_title
    };

    let mut title_spans = vec![Span::styled(
        shown_title,
        Style::default()
            .fg(if is_focused { theme.text } else { theme.text_dim })
            .add_modifier(Modifier::BOLD),
    )];
    if !focus_tag.is_empty() {
        title_spans.push(Span::styled(
            focus_tag,
            Style::default()
                .fg(Color::Rgb(52, 211, 153))
                .add_modifier(Modifier::BOLD),
        ));
    }
    title_spans.push(Span::raw(" "));

    let title_rect = Rect::new(
        area.x.saturating_add(1),
        area.y,
        area.width.saturating_sub(hint_w + 2).max(1),
        1,
    );
    frame.render_widget(Paragraph::new(Line::from(title_spans)), title_rect);
    if !hint_str.is_empty() {
        let hx = area.x + area.width.saturating_sub(hint_w + 1);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                hint_str,
                Style::default().fg(theme.text_dim),
            ))),
            Rect::new(hx, area.y, hint_w, 1),
        );
    }

    state
        .terminal_video
        .hitboxes
        .push((area, TerminalVideoHit::Body));
    if !is_split {
        state.terminal_video.hitboxes.push((
            Rect::new(area.x, area.y, area.width, 1),
            TerminalVideoHit::TitleDrag,
        ));
    }

    // 2. Inner layout: video viewport (top N-1 rows) + transparent bottom transport bar (last row)
    let raw_viewport = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(1));
    let bar_rect = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(1),
        inner.width,
        1,
    );
    // Aspect-lock 16:9 cleanly inside Split Screen panes so video never stretches
    let viewport = if is_split {
        fit_centered_rect(raw_viewport, 16, 9, font_size)
    } else {
        raw_viewport
    };

    // Suppress Kitty video output while the right-click context menu is open so the menu is 100% readable
    let menu_open = state.terminal_video.context_menu.is_some();
    state.terminal_video.viewport_rect = if menu_open { None } else { Some(viewport) };

    if state.terminal_video.is_gpu_overlay {
        let status_txt = if menu_open {
            "GPU Overlay Paused for Menu"
        } else if state.live_playback.paused_for_cache {
            "GPU Overlay · Buffering stream..."
        } else {
            "GPU Split Overlay (100% GPU)"
        };
        let cy = raw_viewport.y + raw_viewport.height / 2;
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                status_txt,
                Style::default().fg(theme.text_dim),
            )))
            .alignment(Alignment::Center),
            Rect::new(raw_viewport.x, cy, raw_viewport.width, 1),
        );
    } else {
        match state.terminal_video.frame_slot.snapshot() {
            Some(TerminalVideoFrame::Tct(ref tct)) => {
                frame.render_widget(TctVideoWidget { frame: tct }, viewport);
            }
            Some(TerminalVideoFrame::Kitty(_)) => {
                // Kitty frame is flushed atomically inside BeginSynchronizedUpdate..EndSynchronizedUpdate
                // into `viewport`; space outside `viewport` remains 100% transparent!
            }
            None => {
                let status_txt = if state.live_playback.paused_for_cache {
                    "Buffering stream..."
                } else {
                    "Loading video into Terminal Box..."
                };
                let cy = raw_viewport.y + raw_viewport.height / 2;
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        status_txt,
                        Style::default().fg(theme.text_dim),
                    )))
                    .alignment(Alignment::Center),
                    Rect::new(raw_viewport.x, cy, raw_viewport.width, 1),
                );
            }
        }
    }

    // 3. Transparent bottom interactive transport bar with YouTube-style Buffer Health:
    //    [▶/⏸] ━━●━━━────── 01:23/05:40 +42s  80%  ◢
    //    - Played (`theme.primary` ━ + white ●)
    //    - Buffered ahead (`Color::Rgb(165, 178, 200)` ━ — safe to seek without buffering!)
    //    - Unbuffered (`theme.divider` ─)
    let paused = state.live_playback.paused;
    let play_lbl = if paused { " ▶ " } else { " ⏸ " };
    let pos = state.active_playback_pos;
    let dur = state.active_playback_dur;
    let ahead = state.live_playback.cache_ahead_secs.max(0.0);
    let time_str = if dur > 0.5 {
        format!(" {}/{} ", fmt_mmss(pos), fmt_mmss(dur))
    } else {
        format!(" {} ", fmt_mmss(pos))
    };
    let buf_badge = if bar_rect.width >= 52 {
        if state.live_playback.paused_for_cache {
            " BUF ".to_string()
        } else if ahead >= 1.0 {
            format!(" +{}s ", ahead.round() as u64)
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let vol_str = if bar_rect.width >= 42 {
        format!(" {}% ", state.live_playback.volume)
    } else {
        String::new()
    };
    let handle_str = if is_split { "" } else { " ◢" };

    let left_w = play_lbl.chars().count() as u16;
    let right_w = (time_str.chars().count()
        + buf_badge.chars().count()
        + vol_str.chars().count()
        + handle_str.chars().count()) as u16;
    let bar_w = bar_rect.width.saturating_sub(left_w + right_w + 1);

    let play_rect = Rect::new(bar_rect.x, bar_rect.y, left_w.min(bar_rect.width), 1);
    let scrub_rect = Rect::new(bar_rect.x + left_w, bar_rect.y, bar_w, 1);
    let played_ratio = if dur > 0.5 {
        (pos / dur).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let buffered_ratio = if dur > 0.5 {
        ((pos + ahead) / dur).clamp(played_ratio, 1.0)
    } else {
        played_ratio
    };
    let bar_len = bar_w as usize;
    let played_cols = ((bar_len as f64 * played_ratio).round() as usize).min(bar_len);
    let buffered_end = ((bar_len as f64 * buffered_ratio).round() as usize)
        .max(played_cols)
        .min(bar_len);

    let mut bar_spans = vec![Span::styled(
        play_lbl,
        Style::default()
            .fg(if paused { theme.accent } else { Color::Green })
            .add_modifier(Modifier::BOLD),
    )];
    if bar_len > 2 {
        let knob_pos = played_cols.min(bar_len.saturating_sub(1));
        let left_track = "━".repeat(knob_pos);
        let buf_start = (knob_pos + 1).min(bar_len);
        let buf_len = buffered_end.saturating_sub(buf_start);
        let buf_track = "━".repeat(buf_len);
        let unbuf_len = bar_len.saturating_sub(buf_start + buf_len);
        let right_track = "─".repeat(unbuf_len);

        if !left_track.is_empty() {
            bar_spans.push(Span::styled(left_track, Style::default().fg(theme.primary)));
        }
        bar_spans.push(Span::styled(
            "●",
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ));
        if !buf_track.is_empty() {
            bar_spans.push(Span::styled(
                buf_track,
                Style::default().fg(Color::Rgb(165, 178, 200)),
            ));
        }
        if !right_track.is_empty() {
            bar_spans.push(Span::styled(right_track, Style::default().fg(theme.divider)));
        }
    }
    bar_spans.push(Span::styled(time_str, Style::default().fg(theme.text)));
    if !buf_badge.is_empty() {
        let buf_col = if state.live_playback.paused_for_cache {
            Color::Yellow
        } else {
            Color::Rgb(140, 210, 190)
        };
        bar_spans.push(Span::styled(buf_badge, Style::default().fg(buf_col)));
    }
    if !vol_str.is_empty() {
        bar_spans.push(Span::styled(vol_str, Style::default().fg(theme.text_dim)));
    }
    if !handle_str.is_empty() {
        bar_spans.push(Span::styled(
            handle_str,
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(bar_spans)), bar_rect);

    state
        .terminal_video
        .hitboxes
        .push((play_rect, TerminalVideoHit::TogglePlay));
    if bar_w > 2 {
        state
            .terminal_video
            .hitboxes
            .push((scrub_rect, TerminalVideoHit::ScrubBar(scrub_rect)));
    }
    if !is_split {
        let corner_rect = Rect::new(
            area.x + area.width.saturating_sub(3),
            area.y + area.height.saturating_sub(2),
            3.min(area.width),
            2.min(area.height),
        );
        state
            .terminal_video
            .hitboxes
            .push((corner_rect, TerminalVideoHit::ResizeCorner));
    }
}

/// Render the transparent Right-Click Context Menu for Terminal Video Box layout, sizing, and close.
pub fn render_terminal_video_context_menu(frame: &mut Frame, state: &mut AppState) {
    let Some(ref menu) = state.terminal_video.context_menu else {
        return;
    };
    let items = terminal_video_menu_items(
        state.live_playback.paused,
        state.terminal_video.layout,
        state.terminal_video.is_gpu_overlay,
    );
    let menu_w: u16 = 34;
    let menu_h: u16 = (items.len() as u16 + 2).min(frame.area().height.saturating_sub(2));
    let max_x = frame.area().width.saturating_sub(menu_w);
    let max_y = frame.area().height.saturating_sub(menu_h);
    let mx = menu.x.min(max_x);
    let my = menu.y.min(max_y);
    let rect = Rect::new(mx, my, menu_w.min(frame.area().width), menu_h);
    let cur = menu.cursor.min(items.len().saturating_sub(1));

    let theme = state.base_theme();
    frame.render_widget(Clear, rect);
    let blk = Block::default()
        .title(Span::styled(
            " Terminal Video ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    let inner = blk.inner(rect);
    frame.render_widget(blk, rect);

    let mut hitboxes = Vec::with_capacity(items.len());
    let mut lines = Vec::with_capacity(items.len());
    for (idx, (lbl, act)) in items.iter().enumerate().take(inner.height as usize) {
        let is_sel = idx == cur;
        let is_close = matches!(act, TerminalVideoMenuAction::Close);
        let row_y = inner.y + idx as u16;
        hitboxes.push((Rect::new(inner.x, row_y, inner.width, 1), *act));

        let fg = if is_close {
            Color::LightRed
        } else if is_sel {
            Color::Rgb(52, 211, 153)
        } else {
            theme.text
        };
        let mut st = Style::default().fg(fg);
        if is_sel {
            st = st.add_modifier(Modifier::BOLD);
        }
        let prefix = if is_sel { "▸" } else { " " };
        lines.push(Line::from(Span::styled(format!("{prefix}{lbl}"), st)));
    }
    frame.render_widget(Paragraph::new(lines), inner);

    if let Some(ref mut m) = state.terminal_video.context_menu {
        m.hitboxes = hitboxes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ratatui::{backend::TestBackend, Terminal};
    use std::sync::Arc;

    #[test]
    fn test_terminal_video_box_transparent_focus_split_and_session_isolation() {
        let mut state = AppState::new(Config::default());
        let dummy_video = crate::db::cache::VideoItem {
            id: "abc12345678".into(),
            title: "Arch Linux Hyprland Showcase".into(),
            ..Default::default()
        };
        let slot1 = state
            .terminal_video
            .start_session(1, dummy_video.clone(), false, "TCT".into());
        assert_eq!(state.terminal_video.session_id, 1);
        assert!(state.terminal_video.focused);

        // Starting Session 2 must allocate a brand-new LatestVideoSlot so Session 1 cannot poison it
        let slot2 = state
            .terminal_video
            .start_session(2, dummy_video, false, "TCT".into());
        assert_eq!(state.terminal_video.session_id, 2);
        assert!(!Arc::ptr_eq(&slot1, &slot2));
        slot1.mark_ended();
        assert!(!state.terminal_video.frame_slot.has_ended());

        state.terminal_video.width_pct = 52;
        state.active_playback_pos = 42.0;
        state.active_playback_dur = 180.0;
        slot2.publish(TerminalVideoFrame::Tct(Arc::new(TctPixelFrame {
            width: 4,
            height: 4,
            rgb: vec![[30, 120, 220]; 16],
        })));

        let backend = TestBackend::new(110, 34);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_terminal_video_box(f, &mut state, None))
            .unwrap();

        let box_rect = state.terminal_video.box_rect.expect("box_rect should be set");
        let vp_rect = state
            .terminal_video
            .viewport_rect
            .expect("viewport_rect should be set");
        let buf = terminal.backend().buffer();
        // Border and header text must remain transparent (Color::Reset, no opaque black fill!)
        assert_eq!(buf[(box_rect.x, box_rect.y)].bg, Color::Reset);
        assert_eq!(buf[(vp_rect.x, vp_rect.y)].symbol(), "▀");

        // Header should show [FOCUSED] badge
        let top_row: String = (box_rect.x..box_rect.right())
            .map(|x| buf[(x, box_rect.y)].symbol())
            .collect();
        assert!(top_row.contains("[FOCUSED]"), "top row was: {top_row}");

        // Verify SplitRight + Right-Click menu has NO Pop Out option and transparent cells
        state.terminal_video.layout = TerminalVideoLayout::SplitRight;
        let split = state
            .terminal_video
            .compute_split_areas(Rect::new(0, 0, 110, 34))
            .expect("split areas should compute");
        state.terminal_video.context_menu = Some(crate::state::TerminalVideoContextMenu {
            x: 50,
            y: 10,
            cursor: 0,
            hitboxes: Vec::new(),
        });
        terminal
            .draw(|f| {
                render_terminal_video_box(f, &mut state, Some((split.1, split.2)));
                render_terminal_video_context_menu(f, &mut state);
            })
            .unwrap();
        let buf2 = terminal.backend().buffer();
        // Divider cell must also be transparent (Color::Reset)
        assert_eq!(buf2[(split.1.x, split.1.y)].bg, Color::Reset);
        let items = terminal_video_menu_items(false, TerminalVideoLayout::SplitRight, false);
        assert!(!items.iter().any(|(lbl, _)| lbl.contains("Pop Out")));
        assert!(items.iter().any(|(lbl, act)| {
            *act == TerminalVideoMenuAction::SwitchEngine && lbl.contains("GPU Overlay")
        }));
        let gpu_items = terminal_video_menu_items(false, TerminalVideoLayout::SplitRight, true);
        assert!(gpu_items.iter().any(|(lbl, act)| {
            *act == TerminalVideoMenuAction::SwitchEngine && lbl.contains("Terminal Box")
        }));
    }
}
