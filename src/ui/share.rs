//! Interactive Share & QR Code Modal (`ActiveOverlay::Share`).
//!
//! Displays clean canonical YouTube & YouTube Music URLs with live format switching
//! (Short/Music URL, Timestamp `?t=`, Full/YouTube fallback, Channel/Artist) and a
//! scannable terminal QR code for instant phone handoff.

use crate::services::share::ShareUrlChoice;
use crate::state::{
    active_modal_rect_for, centered_rect, ActiveOverlay, AppState, ShareModalHit,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

pub fn render_share_modal(frame: &mut Frame, state: &mut AppState) {
    let theme = *state.base_theme();
    let area = active_modal_rect_for(
        frame.area(),
        ActiveOverlay::Share,
        state.config.modal_proportion,
        state.is_lite_mode(),
    )
    .unwrap_or_else(|| centered_rect(68, 82, frame.area()));
    frame.render_widget(Clear, area);

    let Some(payload) = state.share_modal.payload.clone() else {
        state.share_modal.hitboxes.clear();
        return;
    };

    let active_choice = state.share_modal.active_choice;
    let active_url = payload.url_for(active_choice).to_string();
    let accent = if payload.kind.is_music() {
        Color::Rgb(30, 215, 96)
    } else {
        theme.primary
    };

    let title = format!(" SHARE & QR CODE — {} ", payload.kind.badge());
    let outer = Block::default()
        .title(Span::styled(
            title,
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2), // Title + subtitle
            Constraint::Length(1), // Choice pills
            Constraint::Length(2), // Active URL preview
            Constraint::Min(8),    // Scannable QR code
            Constraint::Length(2), // Action bar
        ])
        .split(inner);

    let mut hitboxes: Vec<(Rect, ShareModalHit)> = Vec::new();

    // 1. Item title & subtitle
    let max_title_w = rows[0].width.saturating_sub(2) as usize;
    let fit_title: String = if payload.title.chars().count() > max_title_w && max_title_w > 3 {
        format!(
            "{}…",
            payload
                .title
                .chars()
                .take(max_title_w.saturating_sub(1))
                .collect::<String>()
        )
    } else {
        payload.title.clone()
    };
    let mut header_lines = vec![Line::from(Span::styled(
        fit_title,
        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
    ))];
    if let Some(ref sub) = payload.subtitle {
        let fit_sub: String = sub.chars().take(max_title_w).collect();
        header_lines.push(Line::from(Span::styled(
            fit_sub,
            Style::default().fg(theme.text_dim),
        )));
    }
    frame.render_widget(
        Paragraph::new(header_lines).alignment(Alignment::Center),
        rows[0],
    );

    // 2. Clickable URL format pills ([1] Short Link · [2] At 14:22 · [3] Full URL · [4] Channel)
    let choices = payload.available_choices();
    let pill_strings: Vec<(ShareUrlChoice, String)> = choices
        .iter()
        .enumerate()
        .map(|(i, (choice, label, _))| {
            let num = i + 1;
            let text = if *choice == active_choice {
                format!(" [{num}] {label} ")
            } else {
                format!("  {num}  {label} ")
            };
            (*choice, text)
        })
        .collect();
    let total_pill_w: u16 = pill_strings
        .iter()
        .map(|(_, s)| s.chars().count() as u16)
        .sum::<u16>()
        + pill_strings.len().saturating_sub(1) as u16;
    let start_x = rows[1].x + rows[1].width.saturating_sub(total_pill_w) / 2;
    let mut cx = start_x;
    let mut pill_spans: Vec<Span> = Vec::new();
    for (idx, (choice, text)) in pill_strings.into_iter().enumerate() {
        if idx > 0 {
            pill_spans.push(Span::raw(" "));
            cx = cx.saturating_add(1);
        }
        let w = text.chars().count() as u16;
        if cx + w <= rows[1].x + rows[1].width {
            hitboxes.push((
                Rect::new(cx, rows[1].y, w, 1),
                ShareModalHit::SelectChoice(choice),
            ));
        }
        let st = if choice == active_choice {
            Style::default()
                .fg(accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(theme.text_dim)
        };
        pill_spans.push(Span::styled(text, st));
        cx = cx.saturating_add(w);
    }
    frame.render_widget(
        Paragraph::new(Line::from(pill_spans)).alignment(Alignment::Center),
        rows[1],
    );

    // 3. Active URL display
    let max_url_w = rows[2].width.saturating_sub(2) as usize;
    let fit_url: String = if active_url.chars().count() > max_url_w && max_url_w > 3 {
        format!(
            "{}…",
            active_url
                .chars()
                .take(max_url_w.saturating_sub(1))
                .collect::<String>()
        )
    } else {
        active_url
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                "Scan with phone camera or press [Enter / c] to copy:",
                Style::default().fg(theme.text_dim),
            )),
            Line::from(Span::styled(
                fit_url,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
        ])
        .alignment(Alignment::Center),
        rows[2],
    );

    // 4. Crisp terminal QR code (never render a vertically/horizontally clipped unscannable QR)
    let qr_lines = &state.share_modal.qr_lines;
    let qr_max_w = qr_lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0);
    if !qr_lines.is_empty()
        && qr_lines.len() <= rows[3].height as usize
        && qr_max_w <= rows[3].width as usize
    {
        let top_pad = rows[3].height.saturating_sub(qr_lines.len() as u16) / 2;
        let mut rendered: Vec<Line> = Vec::with_capacity(qr_lines.len() + top_pad as usize);
        for _ in 0..top_pad {
            rendered.push(Line::default());
        }
        for row in qr_lines {
            rendered.push(Line::from(Span::styled(
                row.clone(),
                Style::default().fg(Color::White),
            )));
        }
        frame.render_widget(
            Paragraph::new(rendered).alignment(Alignment::Center),
            rows[3],
        );
    } else {
        let top_pad = rows[3].height.saturating_sub(2) / 2;
        let mut fallback: Vec<Line> = Vec::with_capacity(top_pad as usize + 2);
        for _ in 0..top_pad {
            fallback.push(Line::default());
        }
        fallback.push(Line::from(Span::styled(
            "Terminal too compact to display scannable QR code",
            Style::default().fg(theme.text_dim),
        )));
        fallback.push(Line::from(Span::styled(
            "Resize taller to scan, or press [c / Enter] to copy the link above.",
            Style::default().fg(theme.text_dim),
        )));
        frame.render_widget(
            Paragraph::new(fallback).alignment(Alignment::Center),
            rows[3],
        );
    }

    // 5. Clickable action bar
    let btns: Vec<(&str, Style, ShareModalHit)> = vec![
        (
            " [c / Enter] Copy Link ",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ShareModalHit::CopyActive,
        ),
        (
            " [o] Open Browser ",
            Style::default().fg(theme.secondary),
            ShareModalHit::OpenBrowser,
        ),
        (
            " [Esc] Close ",
            Style::default().fg(theme.text_dim),
            ShareModalHit::Close,
        ),
    ];
    let sep = " · ";
    let total_btn_w: u16 = btns
        .iter()
        .map(|(l, _, _)| l.chars().count() as u16)
        .sum::<u16>()
        + (btns.len().saturating_sub(1) * sep.chars().count()) as u16;
    let btn_y = rows[4].y + rows[4].height.saturating_sub(1);
    let mut bx = rows[4].x + rows[4].width.saturating_sub(total_btn_w) / 2;
    let mut action_spans: Vec<Span> = Vec::new();
    for (idx, (lbl, st, hit)) in btns.into_iter().enumerate() {
        if idx > 0 {
            action_spans.push(Span::styled(sep, Style::default().fg(theme.divider)));
            bx = bx.saturating_add(sep.chars().count() as u16);
        }
        let w = lbl.chars().count() as u16;
        if bx + w <= rows[4].x + rows[4].width {
            hitboxes.push((Rect::new(bx, btn_y, w, 1), hit));
        }
        action_spans.push(Span::styled(lbl, st));
        bx = bx.saturating_add(w);
    }
    let hint_line = Line::from(Span::styled(
        if choices.len() > 1 {
            "[Tab / 1-4] Switch URL format"
        } else {
            "Clean tracking-free link ready to share"
        },
        Style::default().fg(theme.text_dim),
    ));
    frame.render_widget(
        Paragraph::new(vec![hint_line, Line::from(action_spans)]).alignment(Alignment::Center),
        rows[4],
    );

    state.share_modal.hitboxes = hitboxes;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::db::cache::VideoItem;
    use crate::services::share::share_payload_for_video;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_share_modal_renders_qr_and_hitboxes() {
        let mut st = AppState::new(Config::default());
        let vid = VideoItem {
            id: "dQw4w9WgXcQ".into(),
            title: "Never Gonna Give You Up".into(),
            uploader: Some("Rick Astley".into()),
            channel_id: Some("UCuAXFkgsw1L7xaCfnd5JJOw".into()),
            ..Default::default()
        };
        let payload = share_payload_for_video(&vid, Some(72)).unwrap();
        st.open_share_modal(payload, ShareUrlChoice::Primary);

        let backend = TestBackend::new(110, 36);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render_share_modal(f, &mut st)).unwrap();
        let buf = term.backend().buffer();
        let txt: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(txt.contains("SHARE & QR CODE"));
        assert!(txt.contains("https://youtu.be/dQw4w9WgXcQ"));
        assert!(txt.contains("At 1:12"));
        assert!(txt.contains("Copy Link"));
        assert!(st
            .share_modal
            .hitboxes
            .iter()
            .any(|(_, h)| *h == ShareModalHit::CopyActive));
        assert!(st
            .share_modal
            .hitboxes
            .iter()
            .any(|(_, h)| *h == ShareModalHit::SelectChoice(ShareUrlChoice::Timestamp)));

        // Switching to Timestamp choice updates URL & QR cleanly
        st.set_share_modal_choice(ShareUrlChoice::Timestamp);
        term.draw(|f| render_share_modal(f, &mut st)).unwrap();
        let txt2: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(txt2.contains("https://youtu.be/dQw4w9WgXcQ?t=72"));

        // Very short terminal shows compact notice instead of clipping QR into an unscannable fragment
        let mut short_term = Terminal::new(TestBackend::new(80, 18)).unwrap();
        short_term.draw(|f| render_share_modal(f, &mut st)).unwrap();
        let short_txt: String = short_term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(short_txt.contains("Terminal too compact"));
    }
}
