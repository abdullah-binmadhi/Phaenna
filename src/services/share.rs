//! Canonical Share URL builder for YouTube & YouTube Music, plus browser launch helper.
//!
//! Produces clean, tracking-free URLs for videos, Shorts, timestamped moments, channels,
//! and YouTube Music tracks, albums, playlists, and artists.

use crate::api::ytmusic::{YtmItemKind, YtmShelfItem, YtmTrack};
use crate::db::cache::VideoItem;
use crate::services::platform::ClipboardWriteMethod;
use crate::state::{KaraokePlaylistEntry, MusicContextTarget};

/// Minimum playback/progress position (in seconds) required before offering a `?t=` timestamp URL.
pub const MIN_SHARE_TIMESTAMP_SECS: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareTargetKind {
    Video,
    Short,
    Channel,
    MusicSong,
    MusicAlbum,
    MusicPlaylist,
    MusicArtist,
}

impl ShareTargetKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Video => "YOUTUBE VIDEO",
            Self::Short => "YOUTUBE SHORT",
            Self::Channel => "YOUTUBE CHANNEL",
            Self::MusicSong => "YOUTUBE MUSIC",
            Self::MusicAlbum => "MUSIC ALBUM",
            Self::MusicPlaylist => "MUSIC PLAYLIST",
            Self::MusicArtist => "MUSIC ARTIST",
        }
    }

    pub fn primary_label(self) -> &'static str {
        match self {
            Self::Video => "Short Link",
            Self::Short => "Shorts Link",
            Self::Channel => "Channel Link",
            Self::MusicSong => "Music Link",
            Self::MusicAlbum => "Album Link",
            Self::MusicPlaylist => "Playlist Link",
            Self::MusicArtist => "Artist Link",
        }
    }

    pub fn is_music(self) -> bool {
        matches!(
            self,
            Self::MusicSong | Self::MusicAlbum | Self::MusicPlaylist | Self::MusicArtist
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareUrlChoice {
    #[default]
    Primary,
    Timestamp,
    Alternate,
    Channel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharePayload {
    pub kind: ShareTargetKind,
    pub title: String,
    pub subtitle: Option<String>,
    /// Primary clean share URL (e.g. `https://youtu.be/<id>` or `https://music.youtube.com/watch?v=<id>`).
    pub primary_url: String,
    /// Secondary format (e.g. full `youtube.com/watch?v=`, standard player for Shorts, or `youtu.be` for YTM).
    pub alt_url: Option<String>,
    pub alt_label: Option<String>,
    /// Optional timestamp (in seconds) and corresponding `?t=` / `&t=` URL.
    pub timestamp_secs: Option<u64>,
    pub timestamp_url: Option<String>,
    /// Optional channel / artist URL for the creator.
    pub channel_url: Option<String>,
}

impl SharePayload {
    /// Available URL options in display order.
    pub fn available_choices(&self) -> Vec<(ShareUrlChoice, String, &str)> {
        let mut out = vec![(
            ShareUrlChoice::Primary,
            self.kind.primary_label().to_string(),
            self.primary_url.as_str(),
        )];
        if let (Some(ts), Some(ref url)) = (self.timestamp_secs, &self.timestamp_url) {
            out.push((
                ShareUrlChoice::Timestamp,
                format!("At {}", format_timestamp_mmss(ts)),
                url.as_str(),
            ));
        }
        if let Some(ref url) = self.alt_url {
            let lbl = self
                .alt_label
                .clone()
                .unwrap_or_else(|| "Alternate Link".to_string());
            out.push((ShareUrlChoice::Alternate, lbl, url.as_str()));
        }
        if let Some(ref url) = self.channel_url {
            let lbl = if self.kind.is_music() {
                "Artist Page".to_string()
            } else {
                "Channel".to_string()
            };
            out.push((ShareUrlChoice::Channel, lbl, url.as_str()));
        }
        out
    }

    /// Resolve a choice to its URL, falling back to `primary_url` if that choice isn't present.
    pub fn url_for(&self, choice: ShareUrlChoice) -> &str {
        match choice {
            ShareUrlChoice::Primary => &self.primary_url,
            ShareUrlChoice::Timestamp => self
                .timestamp_url
                .as_deref()
                .unwrap_or(&self.primary_url),
            ShareUrlChoice::Alternate => self.alt_url.as_deref().unwrap_or(&self.primary_url),
            ShareUrlChoice::Channel => self.channel_url.as_deref().unwrap_or(&self.primary_url),
        }
    }

    /// Step to the next available URL choice cyclically.
    pub fn next_choice(&self, current: ShareUrlChoice) -> ShareUrlChoice {
        let choices = self.available_choices();
        if choices.len() <= 1 {
            return ShareUrlChoice::Primary;
        }
        let idx = choices
            .iter()
            .position(|(c, _, _)| *c == current)
            .unwrap_or(0);
        choices[(idx + 1) % choices.len()].0
    }

    /// Step to the previous available URL choice cyclically.
    pub fn prev_choice(&self, current: ShareUrlChoice) -> ShareUrlChoice {
        let choices = self.available_choices();
        if choices.len() <= 1 {
            return ShareUrlChoice::Primary;
        }
        let idx = choices
            .iter()
            .position(|(c, _, _)| *c == current)
            .unwrap_or(0);
        choices[(idx + choices.len() - 1) % choices.len()].0
    }
}

/// Format seconds cleanly as `MM:SS` or `H:MM:SS`.
pub fn format_timestamp_mmss(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn clean_channel_url(channel_id: &str, music: bool) -> Option<String> {
    let cid = channel_id.trim();
    if cid.is_empty() {
        return None;
    }
    if cid.starts_with("http://") || cid.starts_with("https://") {
        return Some(cid.to_string());
    }
    let host = if music {
        "https://music.youtube.com"
    } else {
        "https://www.youtube.com"
    };
    let normalized = cid.trim_start_matches('/');
    let normalized = normalized.strip_prefix("channel/").unwrap_or(normalized).trim();
    if normalized.is_empty() {
        return None;
    }
    if normalized.starts_with('@') {
        if music {
            None
        } else {
            Some(format!("{host}/{normalized}"))
        }
    } else {
        Some(format!("{host}/channel/{normalized}"))
    }
}

fn is_shareable_playlist_id(pid: &str) -> bool {
    pid.starts_with("PL")
        || pid.starts_with("OLAK")
        || pid.starts_with("RD")
        || pid.starts_with("UU")
        || pid.starts_with("FL")
}

fn clean_playlist_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("VL").unwrap_or(trimmed).trim();
    // Private / virtual YouTube Music shelves cannot be shared as public playlist URLs.
    if stripped.is_empty()
        || stripped.eq_ignore_ascii_case("LM")
        || stripped.eq_ignore_ascii_case("WL")
        || stripped.eq_ignore_ascii_case("LL")
        || stripped.eq_ignore_ascii_case("SE")
        || stripped.starts_with("FE")
    {
        return None;
    }
    Some(stripped.to_string())
}

/// Build a canonical SharePayload for a YouTube video or Short.
pub fn share_payload_for_video(
    video: &VideoItem,
    timestamp_secs: Option<u64>,
) -> Option<SharePayload> {
    let vid = video.clean_id().trim();
    if vid.is_empty() {
        return None;
    }
    let is_short = video.is_shorts();
    let kind = if is_short {
        ShareTargetKind::Short
    } else {
        ShareTargetKind::Video
    };

    let (primary_url, alt_url, alt_label) = if is_short {
        (
            format!("https://www.youtube.com/shorts/{vid}"),
            Some(format!("https://www.youtube.com/watch?v={vid}")),
            Some("Watch Link".to_string()),
        )
    } else {
        (
            format!("https://youtu.be/{vid}"),
            Some(format!("https://www.youtube.com/watch?v={vid}")),
            Some("Full URL".to_string()),
        )
    };

    let usable_ts = timestamp_secs.filter(|&t| t >= MIN_SHARE_TIMESTAMP_SECS && !video.is_live_stream());
    let timestamp_url = usable_ts.map(|t| format!("https://youtu.be/{vid}?t={t}"));
    let channel_url = video
        .channel_id
        .as_deref()
        .and_then(|cid| clean_channel_url(cid, false));
    let uploader = video.display_uploader().trim();
    let subtitle = (!uploader.is_empty() && uploader != "Unknown").then(|| uploader.to_string());

    Some(SharePayload {
        kind,
        title: if video.title.trim().is_empty() {
            vid.to_string()
        } else {
            video.title.clone()
        },
        subtitle,
        primary_url,
        alt_url,
        alt_label,
        timestamp_secs: usable_ts,
        timestamp_url,
        channel_url,
    })
}

/// Build a canonical SharePayload for a YouTube Channel screen.
pub fn share_payload_for_channel(title: &str, channel_id: Option<&str>) -> Option<SharePayload> {
    let url = channel_id.and_then(|cid| clean_channel_url(cid, false))?;
    Some(SharePayload {
        kind: ShareTargetKind::Channel,
        title: if title.trim().is_empty() {
            "YouTube Channel".to_string()
        } else {
            title.trim().to_string()
        },
        subtitle: channel_id.map(|s| s.to_string()),
        primary_url: url,
        alt_url: None,
        alt_label: None,
        timestamp_secs: None,
        timestamp_url: None,
        channel_url: None,
    })
}

/// Build a canonical SharePayload for a YouTube Music track.
pub fn share_payload_for_music_track(
    track: &YtmTrack,
    timestamp_secs: Option<u64>,
) -> Option<SharePayload> {
    let vid = track.video_id.trim();
    if vid.is_empty() {
        return None;
    }
    let usable_ts = timestamp_secs.filter(|&t| t >= MIN_SHARE_TIMESTAMP_SECS);
    let primary_url = format!("https://music.youtube.com/watch?v={vid}");
    let timestamp_url = usable_ts.map(|t| format!("https://music.youtube.com/watch?v={vid}&t={t}"));
    let alt_url = Some(format!("https://youtu.be/{vid}"));
    let channel_url = track
        .artist_browse_id
        .as_deref()
        .and_then(|aid| clean_channel_url(aid, true));
    let subtitle = (!track.artist.trim().is_empty()).then(|| track.artist.clone());

    Some(SharePayload {
        kind: ShareTargetKind::MusicSong,
        title: if track.title.trim().is_empty() {
            vid.to_string()
        } else {
            track.title.clone()
        },
        subtitle,
        primary_url,
        alt_url,
        alt_label: Some("YouTube Link".to_string()),
        timestamp_secs: usable_ts,
        timestamp_url,
        channel_url,
    })
}

/// Build a canonical SharePayload for a Karaoke queue entry.
pub fn share_payload_for_karaoke_entry(
    entry: &KaraokePlaylistEntry,
    timestamp_secs: Option<u64>,
) -> Option<SharePayload> {
    let vid = entry.video_id.trim();
    if vid.is_empty() {
        return None;
    }
    let usable_ts = timestamp_secs.filter(|&t| t >= MIN_SHARE_TIMESTAMP_SECS);
    Some(SharePayload {
        kind: ShareTargetKind::MusicSong,
        title: if entry.title.trim().is_empty() {
            vid.to_string()
        } else {
            entry.title.clone()
        },
        subtitle: (!entry.artist.trim().is_empty()).then(|| entry.artist.clone()),
        primary_url: format!("https://music.youtube.com/watch?v={vid}"),
        alt_url: Some(format!("https://youtu.be/{vid}")),
        alt_label: Some("YouTube Link".to_string()),
        timestamp_secs: usable_ts,
        timestamp_url: usable_ts
            .map(|t| format!("https://music.youtube.com/watch?v={vid}&t={t}")),
        channel_url: None,
    })
}

/// Build a canonical SharePayload for a YouTube Music shelf/sidebar item (song, album, playlist, artist).
pub fn share_payload_for_music_shelf_item(
    item: &YtmShelfItem,
    timestamp_secs: Option<u64>,
) -> Option<SharePayload> {
    let subtitle = (!item.subtitle.trim().is_empty()).then(|| item.subtitle.clone());
    match item.kind {
        YtmItemKind::Song | YtmItemKind::Video => {
            let vid = item.video_id.as_deref()?.trim();
            if vid.is_empty() {
                return None;
            }
            let usable_ts = timestamp_secs.filter(|&t| t >= MIN_SHARE_TIMESTAMP_SECS);
            Some(SharePayload {
                kind: ShareTargetKind::MusicSong,
                title: item.title.clone(),
                subtitle,
                primary_url: format!("https://music.youtube.com/watch?v={vid}"),
                alt_url: Some(format!("https://youtu.be/{vid}")),
                alt_label: Some("YouTube Link".to_string()),
                timestamp_secs: usable_ts,
                timestamp_url: usable_ts
                    .map(|t| format!("https://music.youtube.com/watch?v={vid}&t={t}")),
                channel_url: None,
            })
        }
        YtmItemKind::Artist => {
            let bid = item.browse_id.as_deref()?.trim();
            let primary_url = clean_channel_url(bid, true)?;
            let alt_url = clean_channel_url(bid, false);
            Some(SharePayload {
                kind: ShareTargetKind::MusicArtist,
                title: item.title.clone(),
                subtitle,
                primary_url,
                alt_url,
                alt_label: Some("YouTube Channel".to_string()),
                timestamp_secs: None,
                timestamp_url: None,
                channel_url: None,
            })
        }
        YtmItemKind::Album | YtmItemKind::Playlist | YtmItemKind::Radio => {
            share_payload_for_music_collection(
                &item.title,
                subtitle,
                item.browse_id.as_deref(),
                item.playlist_id.as_deref(),
                item.kind == YtmItemKind::Album,
            )
        }
    }
}

/// Build a canonical SharePayload for a YouTube Music album, playlist, or artist page.
pub fn share_payload_for_music_collection(
    title: &str,
    subtitle: Option<String>,
    browse_id: Option<&str>,
    playlist_id: Option<&str>,
    is_album: bool,
) -> Option<SharePayload> {
    if let Some(pid) = playlist_id.and_then(clean_playlist_id) {
        let kind = if is_album || pid.starts_with("OLAK") {
            ShareTargetKind::MusicAlbum
        } else {
            ShareTargetKind::MusicPlaylist
        };
        return Some(SharePayload {
            kind,
            title: title.to_string(),
            subtitle,
            primary_url: format!("https://music.youtube.com/playlist?list={pid}"),
            alt_url: Some(format!("https://www.youtube.com/playlist?list={pid}")),
            alt_label: Some("YouTube Playlist".to_string()),
            timestamp_secs: None,
            timestamp_url: None,
            channel_url: None,
        });
    }

    let bid = browse_id?.trim();
    if bid.is_empty() {
        return None;
    }

    if bid.starts_with("UC") {
        return Some(SharePayload {
            kind: ShareTargetKind::MusicArtist,
            title: title.to_string(),
            subtitle,
            primary_url: format!("https://music.youtube.com/channel/{bid}"),
            alt_url: Some(format!("https://www.youtube.com/channel/{bid}")),
            alt_label: Some("YouTube Channel".to_string()),
            timestamp_secs: None,
            timestamp_url: None,
            channel_url: None,
        });
    }

    if let Some(stripped) = bid.strip_prefix("VL") {
        let pid = clean_playlist_id(stripped)?;
        return Some(SharePayload {
            kind: ShareTargetKind::MusicPlaylist,
            title: title.to_string(),
            subtitle,
            primary_url: format!("https://music.youtube.com/playlist?list={pid}"),
            alt_url: Some(format!("https://www.youtube.com/playlist?list={pid}")),
            alt_label: Some("YouTube Playlist".to_string()),
            timestamp_secs: None,
            timestamp_url: None,
            channel_url: None,
        });
    }

    if bid.starts_with("MPREb") {
        return Some(SharePayload {
            kind: ShareTargetKind::MusicAlbum,
            title: title.to_string(),
            subtitle,
            primary_url: format!("https://music.youtube.com/browse/{bid}"),
            alt_url: None,
            alt_label: None,
            timestamp_secs: None,
            timestamp_url: None,
            channel_url: None,
        });
    }

    // Internal browse endpoints (e.g. MPAD/MPLA/MPSP/FE*) are not valid playlist IDs.
    if bid.starts_with("MP") || bid.starts_with("FE") {
        return None;
    }

    if let Some(pid) = clean_playlist_id(bid).filter(|p| is_shareable_playlist_id(p)) {
        return Some(SharePayload {
            kind: if is_album || pid.starts_with("OLAK") {
                ShareTargetKind::MusicAlbum
            } else {
                ShareTargetKind::MusicPlaylist
            },
            title: title.to_string(),
            subtitle,
            primary_url: format!("https://music.youtube.com/playlist?list={pid}"),
            alt_url: Some(format!("https://www.youtube.com/playlist?list={pid}")),
            alt_label: Some("YouTube Playlist".to_string()),
            timestamp_secs: None,
            timestamp_url: None,
            channel_url: None,
        });
    }

    None
}

/// Build a canonical SharePayload for any `MusicContextTarget`.
pub fn share_payload_for_music_target(
    target: &MusicContextTarget,
    timestamp_secs: Option<u64>,
) -> Option<SharePayload> {
    match target {
        MusicContextTarget::ShelfItem(_, it) | MusicContextTarget::SidebarPlaylist(_, it) => {
            share_payload_for_music_shelf_item(it, timestamp_secs)
        }
        MusicContextTarget::AlbumPopupTrack(_, tr) | MusicContextTarget::UpNextTrack(_, tr) => {
            share_payload_for_music_track(tr, timestamp_secs)
        }
        MusicContextTarget::KaraokeTrack(_, entry) => {
            share_payload_for_karaoke_entry(entry, timestamp_secs)
        }
        MusicContextTarget::SidebarEmpty => None,
    }
}

/// Format a clear, informative toast message after attempting to copy `url`.
pub fn format_copy_toast(label: &str, url: &str, method: ClipboardWriteMethod) -> String {
    match method {
        ClipboardWriteMethod::System => format!("Copied {label}: {url}"),
        ClipboardWriteMethod::Osc52 => format!("Copied {label} (OSC 52): {url}"),
        ClipboardWriteMethod::Failed => {
            format!("Clipboard unavailable — {label}: {url}")
        }
    }
}

/// Return true when `url` is a safe HTTP(S) URL suitable for passing to the OS browser launcher.
pub fn is_safe_browser_url(url: &str) -> bool {
    let trimmed = url.trim();
    (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Open a URL in the system's default web browser (non-blocking, cross-platform).
pub fn open_url_in_browser(url: &str) -> bool {
    if !is_safe_browser_url(url) {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        // Use rundll32 FileProtocolHandler rather than `cmd /C start` so `&` in URLs
        // (e.g. `watch?v=...&t=45`) is never interpreted as a cmd.exe command separator.
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = url;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_video_share_payload_regular_and_timestamp() {
        let vid = VideoItem {
            id: "dQw4w9WgXcQ".to_string(),
            title: "Test Video".to_string(),
            uploader: Some("Channel Name".to_string()),
            channel_id: Some("UCuAXFkgsw1L7xaCfnd5JJOw".to_string()),
            duration: Some(212),
            ..Default::default()
        };
        let p = share_payload_for_video(&vid, Some(83)).unwrap();
        assert_eq!(p.kind, ShareTargetKind::Video);
        assert_eq!(p.primary_url, "https://youtu.be/dQw4w9WgXcQ");
        assert_eq!(
            p.alt_url.as_deref(),
            Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(
            p.timestamp_url.as_deref(),
            Some("https://youtu.be/dQw4w9WgXcQ?t=83")
        );
        assert_eq!(
            p.channel_url.as_deref(),
            Some("https://www.youtube.com/channel/UCuAXFkgsw1L7xaCfnd5JJOw")
        );
        assert_eq!(p.available_choices().len(), 4);

        // Very early timestamp (<5s) should be omitted cleanly
        let p_early = share_payload_for_video(&vid, Some(2)).unwrap();
        assert!(p_early.timestamp_url.is_none());
    }

    #[test]
    fn test_short_share_payload_includes_watch_fallback() {
        let short = VideoItem {
            id: "abc12345678".to_string(),
            title: "Quick Short".to_string(),
            is_short_flag: true,
            ..Default::default()
        };
        let p = share_payload_for_video(&short, None).unwrap();
        assert_eq!(p.kind, ShareTargetKind::Short);
        assert_eq!(p.primary_url, "https://www.youtube.com/shorts/abc12345678");
        assert_eq!(
            p.alt_url.as_deref(),
            Some("https://www.youtube.com/watch?v=abc12345678")
        );
    }

    #[test]
    fn test_music_track_and_collections() {
        let tr = YtmTrack {
            video_id: "trk12345678".to_string(),
            title: "Starboy".to_string(),
            artist: "The Weeknd".to_string(),
            artist_browse_id: Some("UC0WP5P-ufpRfjbNrmOWwLBQ".to_string()),
            album: Some("Starboy".to_string()),
            album_browse_id: Some("MPREb_abc".to_string()),
            duration_text: Some("3:50".to_string()),
            duration_secs: Some(230),
            plays_text: None,
            thumb_url: String::new(),
            playlist_id: None,
            kind: YtmItemKind::Song,
        };
        let p = share_payload_for_music_track(&tr, Some(45)).unwrap();
        assert_eq!(p.kind, ShareTargetKind::MusicSong);
        assert_eq!(
            p.primary_url,
            "https://music.youtube.com/watch?v=trk12345678"
        );
        assert_eq!(p.alt_url.as_deref(), Some("https://youtu.be/trk12345678"));
        assert_eq!(
            p.timestamp_url.as_deref(),
            Some("https://music.youtube.com/watch?v=trk12345678&t=45")
        );

        // User playlist with VL prefix stripped cleanly
        let pl = YtmShelfItem {
            kind: YtmItemKind::Playlist,
            title: "Late Night".to_string(),
            subtitle: "Playlist".to_string(),
            video_id: None,
            browse_id: Some("VLPL123456".to_string()),
            playlist_id: None,
            params: None,
            thumb_url: String::new(),
            duration_secs: None,
        };
        let p_pl = share_payload_for_music_shelf_item(&pl, None).unwrap();
        assert_eq!(p_pl.kind, ShareTargetKind::MusicPlaylist);
        assert_eq!(
            p_pl.primary_url,
            "https://music.youtube.com/playlist?list=PL123456"
        );
        assert_eq!(
            p_pl.alt_url.as_deref(),
            Some("https://www.youtube.com/playlist?list=PL123456")
        );

        // Private Liked Music virtual shelf (`VLLM`) returns None
        let liked = YtmShelfItem {
            kind: YtmItemKind::Playlist,
            title: "Liked Music".to_string(),
            subtitle: String::new(),
            video_id: None,
            browse_id: Some("VLLM".to_string()),
            playlist_id: Some("LM".to_string()),
            params: None,
            thumb_url: String::new(),
            duration_secs: None,
        };
        assert!(share_payload_for_music_shelf_item(&liked, None).is_none());

        // Album with MPREb browse_id
        let album = YtmShelfItem {
            kind: YtmItemKind::Album,
            title: "After Hours".to_string(),
            subtitle: "Album".to_string(),
            video_id: None,
            browse_id: Some("MPREb_afterhours".to_string()),
            playlist_id: None,
            params: None,
            thumb_url: String::new(),
            duration_secs: None,
        };
        let p_alb = share_payload_for_music_shelf_item(&album, None).unwrap();
        assert_eq!(p_alb.kind, ShareTargetKind::MusicAlbum);
        assert_eq!(
            p_alb.primary_url,
            "https://music.youtube.com/browse/MPREb_afterhours"
        );
    }

    #[test]
    fn test_format_timestamp_mmss() {
        assert_eq!(format_timestamp_mmss(65), "1:05");
        assert_eq!(format_timestamp_mmss(3661), "1:01:01");
    }

    #[test]
    fn test_channel_normalization_and_browse_guards() {
        let p_handle = share_payload_for_channel("Creator", Some("/@creator")).unwrap();
        assert_eq!(p_handle.primary_url, "https://www.youtube.com/@creator");

        let p_chan =
            share_payload_for_channel("Creator", Some("/channel/UCuAXFkgsw1L7xaCfnd5JJOw"))
                .unwrap();
        assert_eq!(
            p_chan.primary_url,
            "https://www.youtube.com/channel/UCuAXFkgsw1L7xaCfnd5JJOw"
        );

        // Internal YTM browse endpoints (MPAD/MPLA) should not become broken playlist URLs
        assert!(share_payload_for_music_collection(
            "Discography",
            None,
            Some("MPADUC123456"),
            None,
            false
        )
        .is_none());

        // Safe URL validator rejects non-HTTP schemes and whitespace/control chars
        assert!(is_safe_browser_url("https://music.youtube.com/watch?v=trk12345678&t=45"));
        assert!(is_safe_browser_url("http://192.168.1.5:8765"));
        assert!(!is_safe_browser_url("file:///etc/passwd"));
        assert!(!is_safe_browser_url("https://youtu.be/abc\nwhoami"));
    }
}
