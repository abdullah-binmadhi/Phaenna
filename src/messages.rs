//! Central asynchronous message bus for background workers and TUI event loop.

use crate::api::dislike::DislikeInfo;
use crate::api::innertube::{
    HomeTopicChip, LiveChatBootstrap, LiveChatMessage, LiveChatPollResult, SearchChannelCard,
    VideoComment, VideoVote,
};
use crate::api::sponsorblock::SponsorSegment;
use crate::api::subtitles::SubtitleTrack;
use crate::api::ytdlp::ResolvedStreamLadder;
use crate::api::ytmusic::{YtmLyrics, YtmPage, YtmTrack, YtmUpNextQueue};
use crate::db::cache::{VideoItem, VideoStatsUpdate};
use crate::db::karaoke::{KaraokePlaylistEntry, KaraokePlaylistSummary};
use crate::services::auth::GoogleAccountSession;
use crate::services::cast::CastDevice;
use crate::services::ipc::{LiveIpcEvent, PlayerCommand};
use crate::services::proxy::{DetectedProxy, ProxyTestResult};
use crate::services::updater::UpdateInfo;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug)]
#[allow(dead_code, clippy::large_enum_variant)]
pub enum AppMessage {
    // Feed & SQLite SWR sync
    FeedLoaded {
        feed_key: String,
        items: Vec<VideoItem>,
        continuation: Option<String>,
        is_from_cache: bool,
    },
    MoreFeedLoaded {
        feed_key: String,
        items: Vec<VideoItem>,
        continuation: Option<String>,
    },
    HomeTopicChipsLoaded {
        chips: Vec<HomeTopicChip>,
    },
    HomeTopicFeedLoaded {
        generation: u64,
        chip_idx: usize,
        items: Vec<VideoItem>,
        continuation: Option<String>,
    },
    FetchProgress {
        feed_key: String,
        current: usize,
        total: usize,
    },
    VideosMetadataEnriched {
        updates: Vec<VideoStatsUpdate>,
    },

    // Search & Drill-down
    SearchResults {
        generation: u64,
        query: String,
        items: Vec<VideoItem>,
        shorts: Vec<VideoItem>,
        channels: Vec<SearchChannelCard>,
        did_you_mean: Option<String>,
        estimated_results: Option<u64>,
        latency_ms: u64,
        continuation: Option<String>,
    },
    LocalSearchResults {
        generation: u64,
        items: Vec<VideoItem>,
    },
    MoreSearchResults {
        generation: u64,
        items: Vec<VideoItem>,
        shorts: Vec<VideoItem>,
        continuation: Option<String>,
    },
    SearchSuggestionsReady {
        generation: u64,
        suggestions: Vec<String>,
    },
    ChannelVideosLoaded {
        channel_key: String,
        items: Vec<VideoItem>,
    },
    VideoDetailsLoaded {
        video_id: String,
        item: VideoItem,
        subtitles: Vec<SubtitleTrack>,
        ladder: Option<ResolvedStreamLadder>,
    },
    VideoSynopsisLoaded {
        video_id: String,
        details: Option<crate::api::innertube::InnerTubeVideoDetails>,
    },
    VideoDetailsFailed {
        video_id: String,
    },
    StreamLadderResolved {
        video_id: String,
        ladder: ResolvedStreamLadder,
    },
    StreamLadderPrefetchDone {
        video_id: String,
    },
    LiveSubtitlesLoaded {
        video_id: String,
        subtitles: Vec<SubtitleTrack>,
        is_reload: bool,
    },
    LiveSubtitleFileReady {
        video_id: String,
        file: crate::api::subtitles::ResolvedSubtitleFile,
    },
    LiveSubtitleLoadFailed {
        video_id: String,
        lang_label: String,
        error: String,
    },

    // Community Enrichment
    SponsorSegmentsLoaded {
        video_id: String,
        segments: Vec<SponsorSegment>,
    },
    DislikesLoaded {
        video_id: String,
        info: DislikeInfo,
    },
    VideoVoteLoaded {
        video_id: String,
        vote: VideoVote,
    },
    CommentsLoaded {
        video_id: String,
        comments: Vec<VideoComment>,
        create_params: Option<String>,
    },
    CommentRepliesLoaded {
        video_id: String,
        parent_comment_id: String,
        replies: Vec<VideoComment>,
        continuation: Option<String>,
    },
    CommentPosted {
        video_id: String,
        comment: VideoComment,
        parent_comment_id: Option<String>,
        synced_remote: bool,
    },
    CommentTranslated {
        comment_id: String,
        target_lang: String,
        source_lang: Option<String>,
        translated_text: Option<String>,
        error: Option<String>,
    },

    // Thumbnail & Comment Media Pipeline
    ThumbnailReady {
        video_id: String,
        image: image::DynamicImage,
        raw_bytes: Option<Vec<u8>>,
    },
    ThumbnailFailed {
        video_id: String,
    },
    CommentMediaReady(crate::services::comment_media::DecodedCommentMedia),
    CommentMediaFailed(String),

    // In-App Google Auth & Identity Hub
    AuthPopupReady {
        launcher: String,
    },
    AuthOAuthReady {
        url: String,
        opened_browser: bool,
    },
    AuthSignedIn(GoogleAccountSession),
    AuthRefreshed(GoogleAccountSession),
    AuthProfilesSynced {
        account_id: String,
        profiles: Vec<crate::services::auth::YoutubeProfile>,
        active_profile_page_id: Option<String>,
        updated: bool,
        manual: bool,
    },
    AuthFailed(String),

    // Non-Blocking Playback & IPC Telemetry
    PlaybackStarted {
        video_id: String,
        title: String,
        session_id: u64,
        sock_path: String,
        stream_hint: Option<(u16, f32, f64)>,
        is_local: bool,
        player_pid: Option<u32>,
    },
    PlaybackRetry {
        session_id: u64,
        request: Box<crate::PlaybackRequest>,
        retry: crate::services::playback_recovery::Retry,
    },
    PlaybackRecovered {
        session_id: u64,
        key: crate::services::playback_recovery::ProfileKey,
    },
    PlaybackFailure {
        session_id: u64,
        reset_recovery: bool,
        message: String,
    },
    PipToggleFromPlayer {
        enabled: bool,
        corner_idx: Option<usize>,
    },
    PipCornerFromPlayer {
        corner_idx: usize,
    },
    FullscreenToggleFromPlayer {
        enabled: bool,
    },
    ReduceResolutionFromPlayer,
    SelectQualityFromPlayer {
        height: u16,
        target_fps: u16,
    },
    StoryboardReady {
        video_id: String,
        file_path: String,
        width: u32,
        height: u32,
        frame_count: u32,
        interval_secs: f64,
    },
    LinuxFullscreenYielded {
        address: String,
        mode: i32,
    },
    LinuxPipOutcome(crate::services::pip::PipApplyOutcome),
    PlaybackCommandReady {
        session_id: u64,
        cmd_tx: UnboundedSender<PlayerCommand>,
    },
    PlaybackTelemetryUpdated {
        session_id: u64,
        event: LiveIpcEvent,
    },
    PlaybackProgressUpdated {
        session_id: u64,
        video_id: String,
        pos: f64,
        duration: f64,
    },
    OverlayCommentsRequested {
        session_id: u64,
        video_id: String,
        sort_newest: bool,
        force_refresh: bool,
    },
    OverlayPostComment {
        session_id: u64,
        video_id: String,
        parent_id: Option<String>,
        text: String,
    },
    OverlayTranslateComment {
        session_id: u64,
        comment_id: String,
        text: String,
    },
    OverlayRepliesRequested {
        session_id: u64,
        video_id: String,
        root_id: String,
        continuation: Option<String>,
    },
    OverlayLiveChatToggleMode {
        session_id: u64,
        video_id: String,
    },
    LiveChatBootstrapped {
        generation: u64,
        video_id: String,
        bootstrap: Option<LiveChatBootstrap>,
    },
    PlaylistsForVideoLoaded {
        video_id: String,
        playlists: Vec<crate::api::innertube::UserPlaylistSummary>,
        error: Option<String>,
    },
    PlaylistActionDone {
        ok: bool,
        message: String,
        reload_for_video: Option<String>,
    },
    UserPlaylistsLoaded(Vec<crate::api::innertube::UserPlaylistSummary>),
    PlaylistVideosLoaded {
        playlist_id: String,
        videos: Vec<VideoItem>,
        error: Option<String>,
    },
    LiveChatBatch {
        generation: u64,
        video_id: String,
        batch: LiveChatPollResult,
    },
    LiveChatSendResult {
        generation: u64,
        video_id: String,
        ok: bool,
        status: String,
        echoed: Option<LiveChatMessage>,
    },
    SponsorSkipped {
        video_id: String,
        category: String,
        saved_secs: f64,
    },
    VideoAutoCompleted {
        video_id: String,
    },
    PlaybackDone(u64),

    // Offline Vault Downloader
    DownloadProgress {
        video_id: String,
        percent: f32,
        speed: String,
    },
    DownloadComplete {
        video_id: String,
        file_path: String,
    },
    DownloadFailed {
        video_id: String,
        error: String,
    },

    // Self-Updater & UI Notifications
    UpdateCheckResult(Option<UpdateInfo>),
    UpdateProgress(f32, String),
    UpdateSuccess(String),
    UpdateFailed(String),
    ShowToast(String),

    // LAN Remote & TV Cast
    CastDevicesDiscovered(Vec<CastDevice>),
    CastStarted(String),
    CastFailed(String),
    RemotePlayVideo(String),
    RemotePlayFromPos(String, f64),
    RemoteToggleSubtitle(String),

    // YouTube Music Tab & Audio Queue
    MusicPageLoaded {
        section: crate::state::YtmSection,
        append: bool,
        page: YtmPage,
        title: Option<String>,
    },
    MusicAlbumPopupLoaded {
        browse_id: String,
        generation: u64,
        title: String,
        page: YtmPage,
    },
    MusicAlbumPopupMoreLoaded {
        browse_id: String,
        generation: u64,
        page: YtmPage,
    },
    MusicAlbumPopupMoreFailed {
        browse_id: String,
        generation: u64,
        error: String,
    },
    MusicAlbumPopupFailed {
        browse_id: String,
        generation: u64,
        error: String,
    },
    MusicSidebarPlaylistActionReady {
        action: crate::state::MusicContextAction,
        title: String,
        browse_id: String,
        params: Option<String>,
        page: YtmPage,
    },
    MusicPageFailed {
        section: crate::state::YtmSection,
        error: String,
    },
    MusicUpNextLoaded {
        video_id: String,
        queue: YtmUpNextQueue,
    },
    MusicUpNextMoreLoaded {
        video_id: String,
        queue: YtmUpNextQueue,
    },
    MusicLyricsLoaded {
        video_id: String,
        lyrics: YtmLyrics,
    },
    MusicTrackEof {
        session_id: u64,
    },
    MprisCommand(crate::services::mpris::MprisCommand),

    // Dedicated Karaoke Stage & Playlist Management
    KaraokePlaylistsLoaded {
        playlists: Vec<KaraokePlaylistSummary>,
        active_playlist_id: i64,
        items: Vec<KaraokePlaylistEntry>,
    },
    KaraokeLyricsPrefetched {
        video_id: String,
        lyrics: YtmLyrics,
    },
    KaraokeInlineSearchLoaded {
        query: String,
        tracks: Vec<YtmTrack>,
    },
    KaraokeVersionCandidatesLoaded {
        item_id: i64,
        video_id: String,
        audio_candidates: Vec<YtmTrack>,
        lrc_candidates: Vec<(String, YtmLyrics)>,
    },

    // Proxy & Tunnel Auto-Detect & Live Verification
    ProxyAutoDetectDone {
        candidates: Vec<DetectedProxy>,
    },
    ProxyTestDone {
        generation: u64,
        result: ProxyTestResult,
    },
    BugReportExported(Result<crate::services::diagnostics::BugReportExport, String>),
}
