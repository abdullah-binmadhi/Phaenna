pub mod analytics;
pub mod bidi;
pub mod big_text;
pub mod calendar;
pub mod cast;
pub mod channel;
pub mod components;
pub mod detail;
pub mod download;
pub mod help;
pub mod home;
pub mod karaoke;
pub mod login;
pub mod music;
pub mod play_options;
pub mod proxy;
pub mod remote;
pub mod rtl_canvas;
pub mod search;
pub mod settings;
pub mod share;
pub mod studio;
pub mod terminal_video;
pub mod theme;
pub mod update_modal;

use crate::state::{active_modal_rect_for, ActiveOverlay, AppState, Screen};
use ratatui::Frame;

pub fn render_app(frame: &mut Frame, state: &mut AppState) {
    rtl_canvas::begin_render_frame();
    if state.overlay == ActiveOverlay::Search {
        search::render_search_modal(frame, state);
        if let Some((ref msg, _)) = state.toast {
            help::render_toast(frame, msg, state);
        }
        return;
    }

    let modal_rect = active_modal_rect_for(
        frame.area(),
        state.overlay,
        state.config.modal_proportion,
        state.is_lite_mode(),
    );
    let split_areas = if modal_rect.is_none()
        && state.terminal_video.active
        && state.context_menu.is_none()
        && state.music_context_menu.is_none()
        && state.playlist_prompt.is_none()
    {
        state.terminal_video.compute_split_areas(frame.area())
    } else {
        None
    };

    let (phaenna_area, split_pane) = if let Some((pa, div, vid)) = split_areas {
        (pa, Some((div, vid)))
    } else {
        (frame.area(), None)
    };
    state.screen_area = Some(phaenna_area);

    let term_box_occlusion = if split_pane.is_none()
        && modal_rect.is_none()
        && state.terminal_video.active
        && state.context_menu.is_none()
        && state.music_context_menu.is_none()
        && state.playlist_prompt.is_none()
    {
        let font_size = state
            .picker
            .as_ref()
            .map(|p| p.font_size)
            .unwrap_or((8, 16));
        state.terminal_video.compute_rect(frame.area(), font_size)
    } else {
        None
    };
    let screen_occlusion = modal_rect.or(term_box_occlusion);

    match state.screen {
        Screen::Home => home::render_home_screen(frame, state, screen_occlusion),
        Screen::Detail => detail::render_detail_screen(frame, state, screen_occlusion),
        Screen::Channel => channel::render_channel_screen(frame, state, screen_occlusion),
    }

    terminal_video::render_terminal_video_box(frame, state, split_pane);
    if state.terminal_video.context_menu.is_some() && state.overlay == ActiveOverlay::None {
        terminal_video::render_terminal_video_context_menu(frame, state);
    }

    match state.overlay {
        ActiveOverlay::None => {}
        ActiveOverlay::Search => search::render_search_modal(frame, state),
        ActiveOverlay::Login => login::render_login_modal(frame, state),
        ActiveOverlay::Filter => home::render_filter_modal(frame, state),
        ActiveOverlay::PlayOptions => studio::render_studio_modal(frame, state),
        ActiveOverlay::Settings => settings::render_settings_modal(frame, state),
        ActiveOverlay::MusicSettings => music::render_music_settings_modal(frame, state),
        ActiveOverlay::MusicEq => music::render_music_eq_modal(frame, state),
        ActiveOverlay::MusicAlbum => music::render_album_popup_modal(frame, state),
        ActiveOverlay::Help => help::render_help_modal(frame, state),
        ActiveOverlay::Analytics => analytics::render_analytics_modal(frame, state),
        ActiveOverlay::Calendar => calendar::render_calendar_modal(frame, state),
        ActiveOverlay::Remote => remote::render_remote_modal(frame, state),
        ActiveOverlay::Share => share::render_share_modal(frame, state),
        ActiveOverlay::Cast => cast::render_cast_modal(frame, state),
        ActiveOverlay::Proxy => proxy::render_proxy_modal(frame, state),
        ActiveOverlay::Download => download::render_download_modal(frame, state),
        ActiveOverlay::PlaylistPicker => download::render_playlist_picker_modal(frame, state),
        ActiveOverlay::Update => update_modal::render_update_modal(frame, state),
        ActiveOverlay::ConfirmQuit => help::render_confirm_quit_modal(frame, state),
        ActiveOverlay::ModePicker => help::render_mode_picker_modal(frame, state),
    }

    if state.context_menu.is_some() {
        help::render_video_context_menu(frame, state);
    } else if state.music_context_menu.is_some() {
        help::render_music_context_menu(frame, state);
    }

    if state.playlist_prompt.is_some() {
        help::render_playlist_prompt_modal(frame, state);
    }

    if let Some((ref msg, _)) = state.toast {
        help::render_toast(frame, msg, state);
    }
}
