//! Linux MPRIS2 D-Bus media player integration (pure Rust via `mpris-server` / `zbus`).
//!
//! Exposes Phaenna's active playback metadata, artwork, status, and transport controls to
//! desktop environments (GNOME/Ubuntu, KDE, Waybar, lock screens, Bluetooth AVRCP, `playerctl`).
//! On non-Linux platforms, or when no D-Bus session bus is available (SSH, TTY, containers),
//! this module degrades cleanly to a silent no-op.

use crate::messages::AppMessage;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MprisCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Relative seek offset in seconds (positive = forward, negative = backward).
    Seek(f64),
    /// Absolute seek position in seconds.
    SetPosition(f64),
    /// Linear volume in `0.0..=1.5`.
    SetVolume(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MprisPlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MprisMetadata {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub art_url: Option<String>,
    pub duration_secs: f64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub is_live: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MprisSnapshot {
    pub status: MprisPlaybackStatus,
    pub metadata: Option<MprisMetadata>,
    pub position_secs: f64,
    pub volume: f64,
    pub rate: f64,
}

impl Default for MprisSnapshot {
    fn default() -> Self {
        Self {
            status: MprisPlaybackStatus::Stopped,
            metadata: None,
            position_secs: 0.0,
            volume: 1.0,
            rate: 1.0,
        }
    }
}

/// Convert a YouTube video ID or arbitrary track ID into a strictly valid D-Bus object path
/// under `/org/mpris/MediaPlayer2/phaenna/track/`.
pub fn sanitize_track_object_path(video_id: &str) -> String {
    let sanitized: String = video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if sanitized.is_empty() {
        "/org/mpris/MediaPlayer2/phaenna/track/unknown".to_string()
    } else {
        format!("/org/mpris/MediaPlayer2/phaenna/track/{sanitized}")
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use super::*;
    use mpris_server::{
        zbus::{self, fdo},
        LoopStatus, Metadata, PlaybackRate, PlaybackStatus, PlayerInterface, Property,
        RootInterface, Server, Signal, Time, TrackId, Volume,
    };
    use std::sync::Arc;
    use std::time::Instant;
    use tokio::sync::RwLock;

    struct SharedMprisState {
        snapshot: MprisSnapshot,
        pos_anchor_at: Instant,
    }

    impl SharedMprisState {
        fn new() -> Self {
            Self {
                snapshot: MprisSnapshot::default(),
                pos_anchor_at: Instant::now(),
            }
        }

        fn interpolated_position_micros(&self) -> i64 {
            let base = self.snapshot.position_secs.max(0.0);
            let secs = match self.snapshot.status {
                MprisPlaybackStatus::Playing => {
                    let rate = if self.snapshot.rate.is_finite() && self.snapshot.rate > 0.0 {
                        self.snapshot.rate
                    } else {
                        1.0
                    };
                    base + self.pos_anchor_at.elapsed().as_secs_f64() * rate
                }
                MprisPlaybackStatus::Paused => base,
                MprisPlaybackStatus::Stopped => 0.0,
            };
            let clamped = match self.snapshot.metadata.as_ref() {
                Some(meta) if meta.duration_secs > 0.0 && !meta.is_live => {
                    secs.min(meta.duration_secs)
                }
                _ => secs,
            };
            (clamped.max(0.0) * 1_000_000.0).round() as i64
        }

        fn build_metadata(&self) -> Metadata {
            let Some(ref meta) = self.snapshot.metadata else {
                return Metadata::new();
            };
            let mut m = Metadata::new();
            let path = sanitize_track_object_path(&meta.track_id);
            if let Ok(track_id) = TrackId::try_from(path) {
                m.set_trackid(Some(track_id));
            }
            if !meta.title.trim().is_empty() {
                m.set_title(Some(meta.title.trim()));
            }
            if !meta.artist.trim().is_empty() {
                m.set_artist(Some([meta.artist.trim()]));
            }
            if let Some(ref album) = meta.album {
                if !album.trim().is_empty() {
                    m.set_album(Some(album.trim()));
                }
            }
            if let Some(ref art) = meta.art_url {
                if !art.trim().is_empty() {
                    m.set_art_url(Some(art.trim()));
                }
            }
            if meta.duration_secs.is_finite() && meta.duration_secs > 0.0 && !meta.is_live {
                let micros = (meta.duration_secs * 1_000_000.0).round() as i64;
                m.set_length(Some(Time::from_micros(micros)));
            }
            m
        }
    }

    fn map_status(s: MprisPlaybackStatus) -> PlaybackStatus {
        match s {
            MprisPlaybackStatus::Playing => PlaybackStatus::Playing,
            MprisPlaybackStatus::Paused => PlaybackStatus::Paused,
            MprisPlaybackStatus::Stopped => PlaybackStatus::Stopped,
        }
    }

    struct PhaennaMpris {
        state: Arc<RwLock<SharedMprisState>>,
        cmd_tx: mpsc::Sender<AppMessage>,
    }

    impl PhaennaMpris {
        fn send_cmd(&self, cmd: MprisCommand) {
            let _ = self.cmd_tx.try_send(AppMessage::MprisCommand(cmd));
        }
    }

    impl RootInterface for PhaennaMpris {
        async fn raise(&self) -> fdo::Result<()> {
            Ok(())
        }

        async fn quit(&self) -> fdo::Result<()> {
            Ok(())
        }

        async fn can_quit(&self) -> fdo::Result<bool> {
            Ok(false)
        }

        async fn fullscreen(&self) -> fdo::Result<bool> {
            Ok(false)
        }

        async fn set_fullscreen(&self, _fullscreen: bool) -> zbus::Result<()> {
            Ok(())
        }

        async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
            Ok(false)
        }

        async fn can_raise(&self) -> fdo::Result<bool> {
            Ok(false)
        }

        async fn has_track_list(&self) -> fdo::Result<bool> {
            Ok(false)
        }

        async fn identity(&self) -> fdo::Result<String> {
            Ok("Phaenna".to_string())
        }

        async fn desktop_entry(&self) -> fdo::Result<String> {
            Ok("phaenna".to_string())
        }

        async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
            Ok(Vec::new())
        }

        async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
            Ok(Vec::new())
        }
    }

    impl PlayerInterface for PhaennaMpris {
        async fn next(&self) -> fdo::Result<()> {
            self.send_cmd(MprisCommand::Next);
            Ok(())
        }

        async fn previous(&self) -> fdo::Result<()> {
            self.send_cmd(MprisCommand::Previous);
            Ok(())
        }

        async fn pause(&self) -> fdo::Result<()> {
            self.send_cmd(MprisCommand::Pause);
            Ok(())
        }

        async fn play_pause(&self) -> fdo::Result<()> {
            self.send_cmd(MprisCommand::PlayPause);
            Ok(())
        }

        async fn stop(&self) -> fdo::Result<()> {
            self.send_cmd(MprisCommand::Stop);
            Ok(())
        }

        async fn play(&self) -> fdo::Result<()> {
            self.send_cmd(MprisCommand::Play);
            Ok(())
        }

        async fn seek(&self, offset: Time) -> fdo::Result<()> {
            let can_seek = {
                let st = self.state.read().await;
                st.snapshot.metadata.as_ref().is_some_and(|m| !m.is_live)
            };
            if !can_seek {
                return Ok(());
            }
            let secs = offset.as_micros() as f64 / 1_000_000.0;
            if secs.is_finite() {
                self.send_cmd(MprisCommand::Seek(secs));
            }
            Ok(())
        }

        async fn set_position(&self, track_id: TrackId, position: Time) -> fdo::Result<()> {
            let clamped_secs = {
                let st = self.state.read().await;
                let Some(ref meta) = st.snapshot.metadata else {
                    return Ok(());
                };
                if meta.is_live {
                    return Ok(());
                }
                let expected_path = sanitize_track_object_path(&meta.track_id);
                if track_id.as_str() != expected_path {
                    return Ok(());
                }
                let secs = position.as_micros() as f64 / 1_000_000.0;
                if !secs.is_finite() || secs < 0.0 {
                    return Ok(());
                }
                if meta.duration_secs.is_finite()
                    && meta.duration_secs > 0.0
                    && secs > meta.duration_secs
                {
                    return Ok(());
                }
                secs
            };
            self.send_cmd(MprisCommand::SetPosition(clamped_secs));
            Ok(())
        }

        async fn open_uri(&self, _uri: String) -> fdo::Result<()> {
            Ok(())
        }

        async fn playback_status(&self) -> fdo::Result<PlaybackStatus> {
            let st = self.state.read().await;
            Ok(map_status(st.snapshot.status))
        }

        async fn loop_status(&self) -> fdo::Result<LoopStatus> {
            Ok(LoopStatus::None)
        }

        async fn set_loop_status(&self, _loop_status: LoopStatus) -> zbus::Result<()> {
            Ok(())
        }

        async fn rate(&self) -> fdo::Result<PlaybackRate> {
            let st = self.state.read().await;
            let r = if st.snapshot.rate.is_finite() {
                st.snapshot.rate.clamp(0.25, 4.0)
            } else {
                1.0
            };
            Ok(r)
        }

        async fn set_rate(&self, _rate: PlaybackRate) -> zbus::Result<()> {
            Ok(())
        }

        async fn shuffle(&self) -> fdo::Result<bool> {
            Ok(false)
        }

        async fn set_shuffle(&self, _shuffle: bool) -> zbus::Result<()> {
            Ok(())
        }

        async fn metadata(&self) -> fdo::Result<Metadata> {
            let st = self.state.read().await;
            Ok(st.build_metadata())
        }

        async fn volume(&self) -> fdo::Result<Volume> {
            let st = self.state.read().await;
            let v = if st.snapshot.volume.is_finite() {
                st.snapshot.volume.clamp(0.0, 1.5)
            } else {
                1.0
            };
            Ok(v)
        }

        async fn set_volume(&self, volume: Volume) -> zbus::Result<()> {
            if volume.is_finite() {
                self.send_cmd(MprisCommand::SetVolume(volume.clamp(0.0, 1.5)));
            }
            Ok(())
        }

        async fn position(&self) -> fdo::Result<Time> {
            let st = self.state.read().await;
            Ok(Time::from_micros(st.interpolated_position_micros()))
        }

        async fn minimum_rate(&self) -> fdo::Result<PlaybackRate> {
            Ok(0.25)
        }

        async fn maximum_rate(&self) -> fdo::Result<PlaybackRate> {
            Ok(4.0)
        }

        async fn can_go_next(&self) -> fdo::Result<bool> {
            let st = self.state.read().await;
            Ok(st
                .snapshot
                .metadata
                .as_ref()
                .is_some_and(|m| m.can_go_next))
        }

        async fn can_go_previous(&self) -> fdo::Result<bool> {
            let st = self.state.read().await;
            Ok(st
                .snapshot
                .metadata
                .as_ref()
                .is_some_and(|m| m.can_go_previous))
        }

        async fn can_play(&self) -> fdo::Result<bool> {
            let st = self.state.read().await;
            Ok(st.snapshot.metadata.is_some())
        }

        async fn can_pause(&self) -> fdo::Result<bool> {
            let st = self.state.read().await;
            Ok(st.snapshot.metadata.is_some())
        }

        async fn can_seek(&self) -> fdo::Result<bool> {
            let st = self.state.read().await;
            Ok(st
                .snapshot
                .metadata
                .as_ref()
                .is_some_and(|m| !m.is_live))
        }

        async fn can_control(&self) -> fdo::Result<bool> {
            Ok(true)
        }
    }

    pub struct MprisHandle {
        update_tx: Option<mpsc::UnboundedSender<MprisSnapshot>>,
        task: Option<tokio::task::JoinHandle<()>>,
    }

    impl MprisHandle {
        pub async fn start(tx: mpsc::Sender<AppMessage>) -> Option<Self> {
            let state = Arc::new(RwLock::new(SharedMprisState::new()));
            let imp = PhaennaMpris {
                state: Arc::clone(&state),
                cmd_tx: tx,
            };
            let suffix = format!("phaenna.instance{}", std::process::id());
            let server = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                Server::new(&suffix, imp),
            )
            .await
            .ok()?
            .ok()?;
            let (update_tx, mut update_rx) = mpsc::unbounded_channel::<MprisSnapshot>();

            let task = tokio::spawn(async move {
                let mut prev = MprisSnapshot::default();
                let mut prev_meta = Metadata::new();
                while let Some(mut next) = update_rx.recv().await {
                    // Drain stale queued snapshots so rapid progress ticks don't backlog D-Bus.
                    while let Ok(newer) = update_rx.try_recv() {
                        next = newer;
                    }

                    let (expected_pos_secs, next_meta) = {
                        let mut st = state.write().await;
                        let expected = st.interpolated_position_micros() as f64 / 1_000_000.0;
                        st.snapshot = next.clone();
                        st.pos_anchor_at = Instant::now();
                        (expected, st.build_metadata())
                    };

                    let mut changed: Vec<Property> = Vec::new();
                    if next.status != prev.status {
                        changed.push(Property::PlaybackStatus(map_status(next.status)));
                    }
                    if next_meta != prev_meta {
                        changed.push(Property::Metadata(next_meta.clone()));
                        prev_meta = next_meta;
                    }

                    let prev_has_meta = prev.metadata.is_some();
                    let next_has_meta = next.metadata.is_some();
                    if next_has_meta != prev_has_meta {
                        changed.push(Property::CanPlay(next_has_meta));
                        changed.push(Property::CanPause(next_has_meta));
                    }

                    let prev_seek = prev.metadata.as_ref().is_some_and(|m| !m.is_live);
                    let next_seek = next.metadata.as_ref().is_some_and(|m| !m.is_live);
                    if next_seek != prev_seek {
                        changed.push(Property::CanSeek(next_seek));
                    }

                    let prev_next = prev.metadata.as_ref().is_some_and(|m| m.can_go_next);
                    let next_next = next.metadata.as_ref().is_some_and(|m| m.can_go_next);
                    if next_next != prev_next {
                        changed.push(Property::CanGoNext(next_next));
                    }

                    let prev_prev = prev.metadata.as_ref().is_some_and(|m| m.can_go_previous);
                    let next_prev = next.metadata.as_ref().is_some_and(|m| m.can_go_previous);
                    if next_prev != prev_prev {
                        changed.push(Property::CanGoPrevious(next_prev));
                    }

                    if next.volume.is_finite() && (next.volume - prev.volume).abs() > 0.005 {
                        changed.push(Property::Volume(next.volume.clamp(0.0, 1.5)));
                    }
                    if next.rate.is_finite() && (next.rate - prev.rate).abs() > 0.005 {
                        changed.push(Property::Rate(next.rate.clamp(0.25, 4.0)));
                    }

                    if !changed.is_empty() {
                        let _ = server.properties_changed(changed).await;
                    }

                    let same_track = next.metadata.is_some()
                        && prev.metadata.as_ref().map(|m| m.track_id.as_str())
                            == next.metadata.as_ref().map(|m| m.track_id.as_str());
                    if same_track
                        && next.status != MprisPlaybackStatus::Stopped
                        && next.position_secs.is_finite()
                        && (next.position_secs - expected_pos_secs).abs() > 1.5
                    {
                        let micros = (next.position_secs.max(0.0) * 1_000_000.0).round() as i64;
                        let _ = server
                            .emit(Signal::Seeked {
                                position: Time::from_micros(micros),
                            })
                            .await;
                    }

                    prev = next;
                }
                let _ = server.release_bus_name().await;
            });

            Some(Self {
                update_tx: Some(update_tx),
                task: Some(task),
            })
        }

        pub fn update(&self, snapshot: MprisSnapshot) {
            if let Some(ref tx) = self.update_tx {
                let _ = tx.send(snapshot);
            }
        }

        /// Gracefully close the D-Bus loop and await bus-name release so rapid OFF -> ON toggles
        /// never collide on `phaenna.instance<PID>`.
        pub async fn shutdown(mut self) {
            self.update_tx.take();
            if let Some(task) = self.task.take() {
                let abort = task.abort_handle();
                if tokio::time::timeout(std::time::Duration::from_millis(300), task)
                    .await
                    .is_err()
                {
                    abort.abort();
                }
            }
        }
    }

    impl Drop for MprisHandle {
        fn drop(&mut self) {
            // Closing the channel lets the background task exit cleanly and call
            // `server.release_bus_name().await` on its own.
            self.update_tx.take();
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod stub_impl {
    use super::*;

    pub struct MprisHandle;

    impl MprisHandle {
        pub async fn start(_tx: mpsc::Sender<AppMessage>) -> Option<Self> {
            None
        }

        pub fn update(&self, _snapshot: MprisSnapshot) {}

        pub async fn shutdown(self) {}
    }
}

#[cfg(target_os = "linux")]
pub use linux_impl::MprisHandle;

#[cfg(not(target_os = "linux"))]
pub use stub_impl::MprisHandle;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_track_object_path() {
        assert_eq!(
            sanitize_track_object_path("dQw4w9WgXcQ"),
            "/org/mpris/MediaPlayer2/phaenna/track/dQw4w9WgXcQ"
        );
        assert_eq!(
            sanitize_track_object_path("ab-cd_12/34"),
            "/org/mpris/MediaPlayer2/phaenna/track/abcd_1234"
        );
        assert_eq!(
            sanitize_track_object_path("---"),
            "/org/mpris/MediaPlayer2/phaenna/track/unknown"
        );
        assert_eq!(
            sanitize_track_object_path(""),
            "/org/mpris/MediaPlayer2/phaenna/track/unknown"
        );
    }

    #[test]
    fn test_mpris_snapshot_default_and_equality() {
        let def = MprisSnapshot::default();
        assert_eq!(def.status, MprisPlaybackStatus::Stopped);
        assert!(def.metadata.is_none());
        assert_eq!(def.position_secs, 0.0);
        assert_eq!(def.volume, 1.0);
        assert_eq!(def.rate, 1.0);

        let playing = MprisSnapshot {
            status: MprisPlaybackStatus::Playing,
            metadata: Some(MprisMetadata {
                track_id: "abc123".to_string(),
                title: "Song Title".to_string(),
                artist: "Artist".to_string(),
                album: Some("Album".to_string()),
                art_url: Some("https://i.ytimg.com/vi/abc123/hqdefault.jpg".to_string()),
                duration_secs: 215.0,
                can_go_next: true,
                can_go_previous: false,
                is_live: false,
            }),
            position_secs: 12.5,
            volume: 0.85,
            rate: 1.0,
        };
        assert_ne!(def, playing);
        assert_eq!(playing.clone(), playing);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_mpris_dbus_registration_and_metadata_smoke() {
        let (tx, _rx) = mpsc::channel(8);
        let Some(handle) = MprisHandle::start(tx.clone()).await else {
            // Headless / CI environment without a D-Bus session bus: graceful no-op.
            return;
        };

        handle.update(MprisSnapshot {
            status: MprisPlaybackStatus::Playing,
            metadata: Some(MprisMetadata {
                track_id: "dQw4w9WgXcQ".to_string(),
                title: "Phaenna Smoke Test".to_string(),
                artist: "Phaenna Artist".to_string(),
                album: Some("Test Album".to_string()),
                art_url: Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg".to_string()),
                duration_secs: 212.0,
                can_go_next: true,
                can_go_previous: false,
                is_live: false,
            }),
            position_secs: 5.0,
            volume: 0.9,
            rate: 1.0,
        });

        // Give the background D-Bus task a moment to publish the snapshot & properties.
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;

        let expected_name = format!("org.mpris.MediaPlayer2.phaenna.instance{}", std::process::id());
        let out = std::process::Command::new("playerctl")
            .arg("-l")
            .output();
        if let Ok(output) = out {
            if output.status.success() {
                let players = String::from_utf8_lossy(&output.stdout);
                let expected_short = format!("phaenna.instance{}", std::process::id());
                assert!(
                    players.lines().any(|l| l.trim() == expected_short),
                    "Expected {expected_short} in playerctl -l, got: {players}"
                );
                let meta_out = std::process::Command::new("playerctl")
                    .args(["-p", &expected_short, "metadata"])
                    .output()
                    .unwrap();
                let meta_txt = String::from_utf8_lossy(&meta_out.stdout);
                assert!(meta_txt.contains("Phaenna Smoke Test"), "metadata: {meta_txt}");
                assert!(meta_txt.contains("Phaenna Artist"), "metadata: {meta_txt}");
                assert!(meta_txt.contains("Test Album"), "metadata: {meta_txt}");
            }
        }

        // Verify the D-Bus bus name is registered and cleanly released on drop.
        let has_bus = std::process::Command::new("busctl")
            .args(["--user", "list"])
            .output()
            .ok()
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains(&expected_name));
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
            assert!(has_bus, "Expected {expected_name} on session D-Bus");
        }

        // Verify clean shutdown releases the D-Bus name immediately so rapid OFF -> ON re-registration succeeds.
        handle.shutdown().await;
        let restarted = MprisHandle::start(tx).await;
        assert!(
            restarted.is_some(),
            "Expected immediate MPRIS re-registration after shutdown() to succeed"
        );
        if let Some(h2) = restarted {
            h2.shutdown().await;
        }
    }
}
