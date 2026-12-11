//! Persistent Studio Shell:
//! Outer frame, marquee video title + engine pills, clickable 6-page tab bar,
//! persistent mini transport + SponsorBlock-annotated scrubber, and contextual footer.

use crate::state::{
    play_options_modal_rect_for, AppState, PlayOptionsHit, StudioPage,
};
use crate::ui::home::marquee_window;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

/// Render the persistent Playback Studio chrome and return the inner canvas `Rect`
/// for the active `StudioPage`.
pub fn render_studio_shell(frame: &mut Frame, state: &mut AppState) -> Option<Rect> {
    let theme = *state.base_theme();
    let area = play_options_modal_rect_for(frame.area(), state.config.modal_proportion, false);
    frame.render_widget(Clear, area);
    state.live_playback.play_hitboxes.clear();

    let live = state.has_live_ipc();
    let is_live_stream = if live {
        state.live_playback.is_live_stream
    } else {
        state
            .active_selected_video()
            .map(|v| v.is_live_stream())
            .unwrap_or(false)
    };
    let video_title = if live {
        state
            .active_playback_title
            .clone()
            .unwrap_or_else(|| "Active Playback".to_string())
    } else {
        state
            .active_selected_video()
            .map(|v| v.title)
            .unwrap_or_else(|| "Selected Video".to_string())
    };
    let title_budget = area.width.saturating_sub(42).max(12) as usize;
    let display_title = marquee_window(&video_title, title_budget, state.ticker_step);
    let badge_text = if live { " [LIVE] " } else { " [READY] " };

    let mut title_spans = vec![
        Span::styled(
            format!(" PLAYBACK STUDIO - {} ", display_title),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            badge_text,
            Style::default()
                .fg(if live {
                    Color::Rgb(52, 211, 153)
                } else {
                    theme.secondary
                })
                .add_modifier(Modifier::BOLD),
        ),
    ];

    if is_live_stream {
        title_spans.push(Span::styled(
            " [BROADCAST] ",
            Style::default()
                .fg(Color::Rgb(248, 113, 113))
                .add_modifier(Modifier::BOLD),
        ));
    }

    let outer = Block::default()
        .title(Line::from(title_spans))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 40 || inner.height < 14 {
        return None;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // 0: 6-page clickable tab bar
            Constraint::Min(10),   // 1: Active Page Canvas (no redundant top video bar)
        ])
        .split(inner);

    render_page_tabs(frame, rows[0], state);

    Some(rows[1])
}

fn render_page_tabs(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = *state.base_theme();
    let active_page = state.studio.page;
    let compact = area.width < 110;

    let mut spans = Vec::new();
    let mut x_cur = area.x;
    for (idx, page) in StudioPage::ALL.iter().enumerate() {
        let is_active = *page == active_page;
        let lbl = if compact {
            format!(" [{}] {} ", page.shortcut(), page.short_label())
        } else {
            format!(" [{}] {} ", page.shortcut(), page.label())
        };
        let w = lbl.chars().count() as u16;
        if x_cur + w <= area.x + area.width {
            state
                .live_playback
                .play_hitboxes
                .push((Rect::new(x_cur, area.y, w, 1), PlayOptionsHit::SelectPage(*page)));
            x_cur += w;
        }
        let st = if is_active {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        spans.push(Span::styled(lbl, st));
        if idx + 1 < StudioPage::ALL.len() && x_cur + 1 < area.x + area.width {
            spans.push(Span::styled("│", Style::default().fg(theme.divider)));
            x_cur += 1;
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}
