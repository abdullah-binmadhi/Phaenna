//! Debounced focused-card stream-ladder prefetch orchestration.
//! Quietly warms `AppState::stream_ladder_cache` after focus settles for 750 ms
//! so pressing Play from Home / Subscriptions / Channel starts near-instantly.

use crate::api::ytdlp::resolve_stream_ladder;
use crate::messages::AppMessage;
use crate::state::AppState;
use std::time::Instant;
use tokio::sync::mpsc;

/// Poll the focused-card prefetch debounce timer and spawn at most one background
/// `resolve_stream_ladder` probe when a non-live video card has settled for >= 750 ms.
pub fn maybe_spawn_focused_prefetch(
    state: &mut AppState,
    now: Instant,
    now_unix: i64,
    tx: &mpsc::Sender<AppMessage>,
) {
    let Some(pref_vid) = state.poll_focused_stream_prefetch(now, now_unix) else {
        return;
    };
    let ck = state.config.cookies_path().ok();
    let ipv4 = state.config.force_ipv4;
    let tx_p = tx.clone();
    tokio::spawn(async move {
        if let Some(lad) = resolve_stream_ladder(ck.as_deref(), &pref_vid, ipv4).await {
            let _ = tx_p
                .send(AppMessage::StreamLadderResolved {
                    video_id: pref_vid.clone(),
                    ladder: lad,
                })
                .await;
        }
        let _ = tx_p
            .send(AppMessage::StreamLadderPrefetchDone { video_id: pref_vid })
            .await;
    });
}

/// Clear the single-flight prefetch lock when `video_id` completes or fails.
pub fn finish_prefetch_flight(state: &mut AppState, video_id: &str) {
    if state.prefetch_in_flight.as_deref() == Some(video_id) {
        state.prefetch_in_flight = None;
    }
}
