//! Central Application State — single source of truth for screens, overlays, cache & playback.

use crate::api::dislike::DislikeInfo;
use crate::api::innertube::{
    LiveChatBootstrap, LiveChatMessage, LiveChatMode, LiveChatPinnedBanner, LiveChatPollResult,
    SearchChannelCard, VideoComment, VideoVote,
};
pub use crate::api::player::KaraokeVocalMode;
use crate::api::sponsorblock::SponsorSegment;
use crate::api::subtitles::SubtitleTrack;
use crate::api::ytdlp::ResolvedStreamLadder;
use crate::api::ytmusic::{
    YtmLyrics, YtmPage, YtmSearchFilter, YtmShelfItem, YtmTrack,
};
use crate::config::{
    Config, PerformanceMode, PicturePreset, Player, Quality, SponsorBlockMode, VideoShaderMode,
};
use crate::db::cache::VideoItem;
pub use crate::db::karaoke::{
    KaraokeLyricsReadiness, KaraokePlaylistEntry, KaraokePlaylistSummary, KaraokeTrackPref,
};
use crate::db::sync::{
    HISTORY, RECOMMENDED, SHORTS_SUBSCRIBED, SHORTS_SUGGESTED, SUBSCRIPTIONS, WATCH_LATER,
};
use crate::db::user::{
    AnalysisChannelSort, AnalysisRange, AnalysisTab, ContinueWatchingMeta, UserAnalytics,
    WatchLaterSource,
};
use crate::services::auth::{AuthVault, LoginUiState};
use crate::services::calendar::{compute_week_bounds, local_tz_offset_secs, CalendarFilter, WeekBounds};
use crate::services::cast::CastDevice;
use crate::services::ipc::{LiveIpcEvent, LiveMediaTrack, PlayerCommand};
use crate::services::remote::RemoteServerHandle;
use crate::services::substyler::SubtitlePreset;
use crate::services::updater::UpdateInfo;
use crate::ui::theme::{self, extract_ambilight_palette, ThemePalette};
use fuzzy_matcher::{skim::SkimMatcherV2, FuzzyMatcher};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui_image::{picker::Picker, protocol::StatefulProtocol};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ThumbPriority {
    Focused = 0,
    #[default]
    Visible = 1,
    Prefetch = 2,
}

#[derive(Debug, Clone)]
pub struct ThumbRequest {
    pub video_id: String,
    pub url: String,
    pub priority: ThumbPriority,
}

#[derive(Debug, Clone)]
pub struct FailedThumbEntry {
    pub attempts: u8,
    pub next_retry_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchViewMode {
    #[default]
    Grid,
    Split,
}

impl SearchViewMode {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Grid => Self::Split,
            Self::Split => Self::Grid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchFocus {
    #[default]
    Query,
    Results,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSearchQuery {
    pub api_query: String,
    pub tokens: Vec<String>,
    pub exact_phrases: Vec<String>,
    pub excluded_terms: Vec<String>,
    pub channel_filter: Option<String>,
    pub force_type: Option<SearchTypeFilter>,
    pub only_4k: bool,
    pub only_hd: bool,
    pub only_live: bool,
    pub only_unwatched: bool,
}

pub fn parse_search_query(raw: &str) -> ParsedSearchQuery {
    let mut parsed = ParsedSearchQuery::default();
    let mut api_parts: Vec<String> = Vec::new();
    let mut i = 0;
    let bytes = raw.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let phrase = raw[start..i].trim().to_lowercase();
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
            if !phrase.is_empty() {
                api_parts.push(format!("\"{phrase}\""));
                for w in phrase.split_whitespace() {
                    parsed.tokens.push(w.to_string());
                }
                parsed.exact_phrases.push(phrase);
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let tok = &raw[start..i];
        let low = tok.to_ascii_lowercase();
        if let Some(ex) = low.strip_prefix('-').filter(|s| !s.is_empty()) {
            parsed.excluded_terms.push(ex.to_string());
            api_parts.push(format!("-{ex}"));
        } else if matches!(low.as_str(), "is:short" | "is:shorts") {
            parsed.force_type = Some(SearchTypeFilter::Shorts);
        } else if matches!(low.as_str(), "is:video" | "is:videos") {
            parsed.force_type = Some(SearchTypeFilter::Videos);
        } else if low == "is:live" {
            parsed.only_live = true;
            parsed.force_type = Some(SearchTypeFilter::Live);
        } else if low == "is:4k" {
            parsed.only_4k = true;
        } else if low == "is:hd" {
            parsed.only_hd = true;
        } else if low == "is:unwatched" {
            parsed.only_unwatched = true;
        } else if let Some(ch) = low.strip_prefix("ch:").or_else(|| low.strip_prefix("channel:")) {
            let clean = ch.trim_start_matches('@').trim();
            if !clean.is_empty() {
                parsed.channel_filter = Some(clean.to_string());
                api_parts.push(clean.to_string());
            }
        } else if let Some(handle) = low.strip_prefix('@') {
            let clean = handle.trim();
            if !clean.is_empty() {
                parsed.channel_filter = Some(clean.to_string());
                api_parts.push(clean.to_string());
            }
        } else if !low.is_empty() {
            parsed.tokens.push(low.clone());
            api_parts.push(tok.to_string());
        }
    }
    parsed.api_query = api_parts.join(" ");
    parsed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisHit {
    SelectTab(AnalysisTab),
    SelectRange(AnalysisRange),
    ToggleYtSync,
    CycleChannelSort,
    BudgetDelta(i32),
    SelectChannel(usize),
    SelectSession(usize),
    SelectResume(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HelpCategory {
    #[default]
    All,
    Browsing,
    Playback,
    Music,
    Karaoke,
    Detail,
    Tools,
}

impl HelpCategory {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Browsing,
        Self::Playback,
        Self::Music,
        Self::Karaoke,
        Self::Detail,
        Self::Tools,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Browsing => "Browsing",
            Self::Playback => "Video & Player",
            Self::Music => "Music",
            Self::Karaoke => "Karaoke",
            Self::Detail => "Comments",
            Self::Tools => "Search & Tools",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Browsing,
            Self::Browsing => Self::Playback,
            Self::Playback => Self::Music,
            Self::Music => Self::Karaoke,
            Self::Karaoke => Self::Detail,
            Self::Detail => Self::Tools,
            Self::Tools => Self::All,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::All => Self::Tools,
            Self::Browsing => Self::All,
            Self::Playback => Self::Browsing,
            Self::Music => Self::Playback,
            Self::Karaoke => Self::Music,
            Self::Detail => Self::Karaoke,
            Self::Tools => Self::Detail,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuAction {
    PlayNow,
    OpenDetail,
    ToggleContinueWatching,
    ToggleWatchLater,
    AddToPlaylist,
    OpenChannel,
    ToggleSubscribe,
    CopyLink,
    CopyLinkAtTime,
    ShareQr,
    NotInterested,
    DontRecommendChannel,
}

/// Snapshot saved before `[x]` / `[X]` hides videos from Home or Shorts so `[u]` can undo cleanly.
#[derive(Debug, Clone)]
pub struct FeedHideUndoEntry {
    pub newly_dismissed_video_id: Option<String>,
    pub newly_dismissed_clean_id: Option<String>,
    pub muted_channel_keys: Vec<String>,
    pub channel_label: Option<String>,
    /// `(category_index, original_index, video)` snapshots removed from `state.categories`.
    pub removed_from_categories: Vec<(usize, usize, VideoItem)>,
    pub removed_from_shorts_suggested: Vec<(usize, VideoItem)>,
    pub removed_from_shorts_subscribed: Vec<(usize, VideoItem)>,
    pub prev_active_category: usize,
    pub prev_cursor: usize,
}

#[derive(Debug, Clone)]
pub struct VideoContextMenuState {
    pub video: VideoItem,
    pub anchor_x: u16,
    pub anchor_y: u16,
    pub cursor: usize,
    pub rect: Rect,
    pub hitboxes: Vec<(Rect, ContextMenuAction)>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum MusicContextTarget {
    ShelfItem(usize, YtmShelfItem),
    AlbumPopupTrack(usize, YtmTrack),
    UpNextTrack(usize, YtmTrack),
    KaraokeTrack(usize, KaraokePlaylistEntry),
    SidebarPlaylist(usize, YtmShelfItem),
    SidebarEmpty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum MusicContextAction {
    PlayNow,
    PlayNext,
    AddToQueue,
    ShufflePlay,
    StartRadio,
    AddToKaraoke,
    SendAllToKaraoke,
    AddToPlaylist,
    ToggleLike,
    OpenAlbum,
    OpenArtist,
    OpenItem,
    RemoveFromUpNext,
    RemoveFromPlaylist,
    SingNow,
    KaraokeMoveUp,
    KaraokeMoveDown,
    RemoveFromKaraoke,
    CreatePlaylist,
    RenamePlaylist,
    DeletePlaylist,
    RefreshLibrary,
    CopyMusicLink,
    CopyYouTubeLink,
    ShareQr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaylistPromptKind {
    Create,
    Rename { playlist_id: String },
}

#[derive(Debug, Clone)]
pub struct PlaylistPromptState {
    pub kind: PlaylistPromptKind,
    pub input: String,
    pub privacy_idx: usize, // 0 = Private, 1 = Unlisted, 2 = Public
}

#[derive(Debug, Clone)]
pub struct MusicContextMenuState {
    pub target: MusicContextTarget,
    pub anchor_x: u16,
    pub anchor_y: u16,
    pub cursor: usize,
    pub rect: Rect,
    pub hitboxes: Vec<(Rect, MusicContextAction)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpHit {
    SelectCategory(HelpCategory),
    OpenSettings,
    OpenSearch,
    OpenStudio,
    OpenAnalytics,
    OpenCalendar,
    OpenLogin,
    CycleTheme,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Detail,
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailViewMode {
    Overview,
    Chapters,
}

#[derive(Debug, Clone, Default)]
pub struct PlaylistPickerState {
    pub video: Option<VideoItem>,
    pub playlists: Vec<crate::api::innertube::UserPlaylistSummary>,
    pub loading: bool,
    pub cursor: usize,
    pub creating_new: bool,
    pub new_name_input: String,
    pub new_privacy_idx: usize,
    pub status_msg: Option<String>,
    pub row_hitboxes: Vec<(Rect, usize)>,
    pub new_btn_hitbox: Option<Rect>,
    pub return_overlay: Option<ActiveOverlay>,
}

impl PlaylistPickerState {
    pub fn privacy_api_str(&self) -> &'static str {
        match self.new_privacy_idx % 3 {
            0 => "PRIVATE",
            1 => "UNLISTED",
            _ => "PUBLIC",
        }
    }

    pub fn privacy_label(&self) -> &'static str {
        match self.new_privacy_idx % 3 {
            0 => "Private",
            1 => "Unlisted",
            _ => "Public",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveOverlay {
    None,
    Search,
    Login,
    Filter,
    PlayOptions,
    Settings,
    MusicSettings,
    MusicEq,
    MusicAlbum,
    Help,
    Analytics,
    Calendar,
    Remote,
    Share,
    Cast,
    Proxy,
    Download,
    PlaylistPicker,
    Update,
    ConfirmQuit,
    ModePicker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareModalHit {
    SelectChoice(crate::services::share::ShareUrlChoice),
    CopyActive,
    OpenBrowser,
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct ShareModalState {
    pub payload: Option<crate::services::share::SharePayload>,
    pub active_choice: crate::services::share::ShareUrlChoice,
    pub qr_lines: Vec<String>,
    pub return_overlay: Option<ActiveOverlay>,
    pub hitboxes: Vec<(Rect, ShareModalHit)>,
}

/// Active view tab inside the Proxy & Tunnel modal (`Quick` for casual 1-click, `Manual` for pro).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyModalTab {
    #[default]
    Quick,
    Manual,
}

/// Live health status of the configured proxy tunnel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProxyHealthStatus {
    #[default]
    Idle,
    Connected {
        latency_ms: u64,
        detail: String,
    },
    Error(String),
}

/// Clickable hitboxes inside the Proxy & Tunnel modal (`ActiveOverlay::Proxy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyHit {
    Tab(ProxyModalTab),
    AutoDetect,
    QuickRow(usize),
    ManualRow(usize),
    Preset(usize),
}

/// Interactive state for the dual-mode Proxy & Tunnel configuration modal.
#[derive(Debug, Clone, Default)]
pub struct ProxyModalState {
    pub tab: ProxyModalTab,
    pub quick_cursor: usize,
    pub manual_cursor: usize,
    pub editing: bool,
    pub edit_buf: String,
    pub preset_idx: usize,
    pub is_detecting: bool,
    pub is_testing: bool,
    pub test_generation: u64,
    pub health: ProxyHealthStatus,
    pub bridge_addr: Option<String>,
    pub detected_count: usize,
    pub last_detected_source: Option<String>,
    pub hitboxes: Vec<(Rect, ProxyHit)>,
}

impl ProxyModalState {
    pub const QUICK_ROWS: usize = 4;
    pub const MANUAL_ROWS: usize = 13;

    pub fn active_cursor(&self) -> usize {
        match self.tab {
            ProxyModalTab::Quick => self.quick_cursor,
            ProxyModalTab::Manual => self.manual_cursor,
        }
    }

    pub fn active_cursor_mut(&mut self) -> &mut usize {
        match self.tab {
            ProxyModalTab::Quick => &mut self.quick_cursor,
            ProxyModalTab::Manual => &mut self.manual_cursor,
        }
    }

    pub fn active_row_count(&self) -> usize {
        match self.tab {
            ProxyModalTab::Quick => Self::QUICK_ROWS,
            ProxyModalTab::Manual => Self::MANUAL_ROWS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Recommended,
    Shorts,
    Subscriptions,
    History,
    WatchLater,
    ContinueWatching,
    Music,
}

impl Category {
    pub fn all_shelves() -> [Category; 7] {
        [
            Category::ContinueWatching,
            Category::Recommended,
            Category::Shorts,
            Category::Subscriptions,
            Category::History,
            Category::WatchLater,
            Category::Music,
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Category::ContinueWatching => "Continue Watching",
            Category::Recommended => "Home Feed",
            Category::Shorts => "Shorts",
            Category::Subscriptions => "Subscriptions",
            Category::History => "History",
            Category::WatchLater => "Watch Later",
            Category::Music => "Music",
        }
    }

    pub fn feed_key(&self) -> &'static str {
        match self {
            Category::ContinueWatching => "continue_watching",
            Category::Recommended => RECOMMENDED,
            Category::Shorts => "shorts",
            Category::Subscriptions => SUBSCRIPTIONS,
            Category::History => HISTORY,
            Category::WatchLater => WATCH_LATER,
            Category::Music => "music",
        }
    }

    pub fn url(&self) -> Option<&'static str> {
        match self {
            Category::Recommended => Some("https://www.youtube.com"),
            Category::Shorts => Some("https://www.youtube.com/shorts"),
            Category::Subscriptions => Some("https://www.youtube.com/feed/subscriptions"),
            Category::History => Some("https://www.youtube.com/feed/history"),
            Category::WatchLater => Some("https://www.youtube.com/playlist?list=WL"),
            Category::ContinueWatching => None,
            Category::Music => Some("https://music.youtube.com"),
        }
    }
}

/// Top-level navigation section inside the YouTube Music tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum YtmSection {
    Home,
    Library,
    Liked,
    Charts,
    Search,
    Karaoke,
    Browse,
}

impl YtmSection {
    #[allow(dead_code)]
    pub const NAV_TABS: [Self; 6] = [
        Self::Home,
        Self::Library,
        Self::Liked,
        Self::Charts,
        Self::Search,
        Self::Karaoke,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Library => "Library",
            Self::Liked => "Liked",
            Self::Charts => "Charts",
            Self::Search => "Search",
            Self::Karaoke => "Karaoke",
            Self::Browse => "Browse",
        }
    }
}

/// Repeat policy for the Music player queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum YtmRepeatMode {
    Off,
    All,
    One,
}

impl YtmRepeatMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::All => "All",
            Self::One => "One",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// Right-hand auxiliary pane inside Now Playing on the Music tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum YtmRightPaneTab {
    UpNext,
    Lyrics,
    Info,
}

/// Flattened display row rendered in the Music browse list.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum YtmBrowseRow {
    ShelfHeader {
        title: String,
    },
    Item {
        item: YtmShelfItem,
        selectable_idx: usize,
        track_num: Option<usize>,
    },
}

/// Mouse click target inside the Music tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicHit {
    SelectSection(YtmSection),
    OpenSidebarPlaylist(usize),
    GoBack,
    FocusSearch,
    SelectSearchFilter(YtmSearchFilter),
    SelectItem(usize),
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    ToggleShuffle,
    CycleRepeat,
    ToggleVideoMode,
    ToggleLike,
    ToggleRightDrawer,
    CycleGridSize,
    OpenMusicSettings,
    OpenMusicEq,
    OpenCurrentAlbum,
    VolumeDelta(i64),
    VolumeBar,
    ToggleMute,
    SelectRightTab(YtmRightPaneTab),
    SelectQueueTrack(usize),
    ResumeLiveLyrics,
    ResumeLiveQueue,
    SeekLyricMs(u64),
    TogglePreviewLike,
    PreviewPlay,
    ShowNowPlaying,
    SendPreviewToKaraoke,
    SendCurrentToKaraoke,
    SeekBar,
}

/// Behavioral mode on the dedicated Karaoke page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KaraokeMode {
    #[default]
    Practice,
    Party,
}

impl KaraokeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Practice => Self::Party,
            Self::Party => Self::Practice,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Practice => "Practice",
            Self::Party => "Party",
        }
    }
}

/// Visual scale for the active singing lyric line in Karaoke Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KaraokeLyricSize {
    Normal,
    #[default]
    Large,
    Jumbo,
}

impl KaraokeLyricSize {
    pub const fn next(self) -> Self {
        match self {
            Self::Normal => Self::Large,
            Self::Large => Self::Jumbo,
            Self::Jumbo => Self::Normal,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "1x",
            Self::Large => "2x",
            Self::Jumbo => "3x",
        }
    }
}

/// Interactive hit targets inside the dedicated Karaoke Stage and Setlist Companion panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum KaraokeHit {
    ToggleMode,
    ToggleFocus,
    ToggleFullscreen,
    ToggleCompactSetlist,
    CycleLyricSize,
    CyclePlaylistNext,
    DeleteCurrentPlaylist,
    StartNewPlaylist,
    SaveQueueAsPlaylist,
    ToggleInlineSearch,
    FocusInlineSearch,
    AddSearchTrack(usize),
    SelectItem(usize),
    PlayItem(usize),
    MoveItemUp(usize),
    MoveItemDown(usize),
    RemoveItem(usize),
    StartSingerPrompt(usize),
    OpenVersionPicker(usize),
    CloseVersionPicker,
    PickAudioVersion(usize),
    PickLrcCandidate(usize),
    CycleVocalMode,
    PitchDelta(i8),
    SpeedDelta(i16),
    SweepSpeedDelta(i16),
    ResetSweepSpeed,
    OffsetDelta(i64),
    SetLoopA,
    SetLoopB,
    ClearLoop,
    ToggleTapSync,
    StampTapSync,
    CommitTapSync,
    CancelTapSync,
    SeekLyricMs(u64),
    ResumeLiveLyrics,
    IntermissionStartNow,
    IntermissionHoldToggle,
    IntermissionSkip,
}

/// Track-level version & synced-lyrics candidate chooser inside the Karaoke page.
#[derive(Debug, Clone)]
pub struct KaraokeVersionPickerState {
    pub item_id: i64,
    pub video_id: String,
    pub track_title: String,
    pub loading: bool,
    pub audio_candidates: Vec<YtmTrack>,
    pub lrc_candidates: Vec<(String, YtmLyrics)>,
    pub tab_is_lrc: bool,
    pub cursor: usize,
}

/// Full interactive state for the dedicated Karaoke Stage, Setlist playlists, Practice & Party modes.
#[derive(Debug, Clone)]
pub struct KaraokeStageState {
    pub mode: KaraokeMode,
    pub session_active: bool,
    pub stage_focus: bool,
    pub fullscreen: bool,
    pub show_compact_setlist: bool,
    pub playlists: Vec<KaraokePlaylistSummary>,
    pub active_playlist_id: i64,
    pub items: Vec<KaraokePlaylistEntry>,
    pub sung_history: Vec<KaraokePlaylistEntry>,
    pub active_item_id: Option<i64>,
    pub cursor: usize,
    pub scroll: usize,
    pub last_click: Option<(usize, Instant)>,
    pub lyrics_scroll: usize,
    pub lyrics_max_scroll: usize,
    pub lyrics_manual_scroll: bool,
    pub vocal_mode: KaraokeVocalMode,
    pub pitch_semitones: i8,
    pub speed_pct: u16,
    pub sweep_speed_pct: u16,
    pub lyric_offset_ms: i64,
    pub lyric_size: KaraokeLyricSize,
    pub hovered_hit: Option<KaraokeHit>,
    pub selected_control: Option<usize>,
    pub loop_start_ms: Option<u64>,
    pub loop_end_ms: Option<u64>,
    pub inline_search_open: bool,
    pub inline_search_editing: bool,
    pub inline_search_query: String,
    pub inline_search_loading: bool,
    pub inline_search_results: Vec<YtmTrack>,
    pub playlist_prompt_open: bool,
    pub playlist_prompt_input: String,
    pub singer_prompt_item_id: Option<i64>,
    pub singer_prompt_input: String,
    pub tap_sync_active: bool,
    pub tap_sync_stamps: Vec<u64>,
    pub intermission_next_idx: Option<usize>,
    pub intermission_deadline: Option<Instant>,
    pub intermission_paused: bool,
    pub version_picker: Option<KaraokeVersionPickerState>,
    pub track_prefs: HashMap<String, KaraokeTrackPref>,
    pub stage_rect: Rect,
    pub setlist_rect: Rect,
    pub hitboxes: Vec<(Rect, KaraokeHit)>,
}

impl Default for KaraokeStageState {
    fn default() -> Self {
        Self {
            mode: KaraokeMode::Practice,
            session_active: false,
            stage_focus: false,
            fullscreen: false,
            show_compact_setlist: false,
            playlists: Vec::new(),
            active_playlist_id: 0,
            items: Vec::new(),
            sung_history: Vec::new(),
            active_item_id: None,
            cursor: 0,
            scroll: 0,
            last_click: None,
            lyrics_scroll: 0,
            lyrics_max_scroll: 0,
            lyrics_manual_scroll: false,
            vocal_mode: KaraokeVocalMode::Original,
            pitch_semitones: 0,
            speed_pct: 100,
            sweep_speed_pct: 100,
            lyric_offset_ms: 0,
            lyric_size: KaraokeLyricSize::Large,
            hovered_hit: None,
            selected_control: None,
            loop_start_ms: None,
            loop_end_ms: None,
            inline_search_open: false,
            inline_search_editing: false,
            inline_search_query: String::new(),
            inline_search_loading: false,
            inline_search_results: Vec::new(),
            playlist_prompt_open: false,
            playlist_prompt_input: String::new(),
            singer_prompt_item_id: None,
            singer_prompt_input: String::new(),
            tap_sync_active: false,
            tap_sync_stamps: Vec::new(),
            intermission_next_idx: None,
            intermission_deadline: None,
            intermission_paused: false,
            version_picker: None,
            track_prefs: HashMap::new(),
            stage_rect: Rect::default(),
            setlist_rect: Rect::default(),
            hitboxes: Vec::new(),
        }
    }
}

/// Filter tabs inside a YouTube Music Artist Profile popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum YtmArtistSectionTab {
    #[default]
    All,
    TopSongs,
    Albums,
    Singles,
    Videos,
    About,
}

impl YtmArtistSectionTab {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::TopSongs,
        Self::Albums,
        Self::Singles,
        Self::Videos,
        Self::About,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::TopSongs => "Top Songs",
            Self::Albums => "Albums",
            Self::Singles => "Singles",
            Self::Videos => "Videos",
            Self::About => "About",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::TopSongs,
            Self::TopSongs => Self::Albums,
            Self::Albums => Self::Singles,
            Self::Singles => Self::Videos,
            Self::Videos => Self::About,
            Self::About => Self::All,
        }
    }
}

/// Mouse click target inside the Spotify-style Album / Playlist / Artist popup modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YtmAlbumPopupHit {
    Close,
    Back,
    ToggleDrawer,
    PlayAll,
    ShuffleAll,
    StartRadio,
    OpenArtist,
    SelectArtistTab(YtmArtistSectionTab),
    ExpandShelf(usize),
    SelectRow(usize),
    PlayTrack(usize),
    QueueTrack(usize),
    LikeTrack(usize),
    OpenItem(usize),
    PreviewPlay,
    PreviewOpenAlbum,
    PreviewQueue,
    PreviewLike,
    KaraokeTrack(usize),
    PreviewKaraoke,
    SendAllToKaraoke,
}

/// Saved navigation snapshot for `Back` inside the Album / Playlist / Artist popup.
#[derive(Debug, Clone)]
pub struct YtmPopupHistoryEntry {
    pub title: String,
    pub browse_id: String,
    pub params: Option<String>,
    pub page: YtmPage,
    pub section_filter: YtmArtistSectionTab,
    pub cursor: usize,
    pub scroll: usize,
    pub filter_query: String,
}

/// Interactive state for the centered Spotify-style Album / Playlist / Artist detail popup.
#[derive(Debug, Clone)]
pub struct YtmAlbumPopupState {
    pub title: String,
    pub browse_id: String,
    pub params: Option<String>,
    pub page: Option<YtmPage>,
    pub loading: bool,
    pub loading_more: bool,
    pub load_generation: u64,
    pub auto_pages_loaded: usize,
    pub seen_continuations: HashSet<String>,
    pub error: Option<String>,
    pub cursor: usize,
    pub scroll: usize,
    pub drawer_open: bool,
    pub last_click: Option<(usize, Instant)>,
    pub section_filter: YtmArtistSectionTab,
    pub filter_query: String,
    pub filter_editing: bool,
    pub history: Vec<YtmPopupHistoryEntry>,
    pub hitboxes: Vec<(Rect, YtmAlbumPopupHit)>,
}

impl Default for YtmAlbumPopupState {
    fn default() -> Self {
        Self {
            title: String::new(),
            browse_id: String::new(),
            params: None,
            page: None,
            loading: false,
            loading_more: false,
            load_generation: 0,
            auto_pages_loaded: 0,
            seen_continuations: HashSet::new(),
            error: None,
            cursor: 0,
            scroll: 0,
            drawer_open: true,
            last_click: None,
            section_filter: YtmArtistSectionTab::All,
            filter_query: String::new(),
            filter_editing: false,
            history: Vec::new(),
            hitboxes: Vec::new(),
        }
    }
}

/// Mouse click target inside the dedicated YouTube Music Settings modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicSettingsHit {
    Close,
    OpenEqStudio,
    ActivateRow(usize),
}

/// Mouse click target inside the dedicated YouTube Music 10-Band EQ Studio modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicEqHit {
    Close,
    ToggleDropdown,
    SelectDropdownPreset(crate::config::AudioEqPreset),
    SelectSavedPreset(usize),
    DeleteSavedPreset(usize),
    StartSavePrompt,
    OverwriteCustom,
    CancelSavePrompt,
    ToggleBypass,
    ResetFlat,
    PreampDelta(i8),
    SelectBand(usize),
    BandDelta(usize, i8),
    SetBandGain(usize, i8),
}

/// Interactive state for the dedicated YouTube Music 10-Band EQ Studio modal.
#[derive(Debug, Clone, Default)]
pub struct YtmMusicEqState {
    pub band_cursor: usize,
    pub dropdown_open: bool,
    pub dropdown_cursor: usize,
    pub save_editing: bool,
    pub save_input: String,
    pub hitboxes: Vec<(Rect, MusicEqHit)>,
}

/// Full interactive state for the YouTube Music tab and background audio player.
#[derive(Debug, Clone)]
pub struct YtmMusicState {
    pub section: YtmSection,
    pub browse_stack: Vec<(YtmSection, String, YtmPage)>,
    pub home_page: Option<YtmPage>,
    pub library_page: Option<YtmPage>,
    pub liked_page: Option<YtmPage>,
    pub charts_page: Option<YtmPage>,
    pub search_page: Option<YtmPage>,
    pub browse_page: Option<YtmPage>,
    pub browse_title: String,
    pub search_query: String,
    pub search_editing: bool,
    pub search_filter: YtmSearchFilter,
    pub cursor: usize,
    pub scroll: usize,
    pub loading: bool,
    pub loading_label: String,
    pub loading_more_sections: HashSet<YtmSection>,
    pub seen_section_continuations: HashMap<YtmSection, HashSet<String>>,
    pub error: Option<String>,
    pub queue: Vec<YtmTrack>,
    pub queue_index: usize,
    pub queue_continuation: Option<String>,
    pub queue_loading_more: bool,
    pub radio_seed_pending: bool,
    pub active_queue_browse_id: Option<String>,
    pub shuffle: bool,
    pub repeat: YtmRepeatMode,
    pub video_mode: bool,
    pub right_drawer_open: bool,
    pub active_audio_session_id: Option<u64>,
    pub consecutive_instant_eofs: u32,
    pub liked_ids: HashSet<String>,
    pub right_tab: YtmRightPaneTab,
    pub queue_cursor: usize,
    pub sidebar_rect: Rect,
    pub sidebar_scroll: usize,
    pub sidebar_total: usize,
    pub sidebar_visible_rows: usize,
    pub right_drawer_rect: Rect,
    pub up_next_scroll: usize,
    pub up_next_max_scroll: usize,
    pub up_next_manual_scroll: bool,
    pub lyrics_scroll: usize,
    pub lyrics_max_scroll: usize,
    pub lyrics_manual_scroll: bool,
    pub lyrics_browse_id: Option<String>,
    pub related_browse_id: Option<String>,
    pub lyrics: Option<YtmLyrics>,
    pub lyrics_loading: bool,
    pub album_popup: YtmAlbumPopupState,
    pub last_opened_collection: Option<(String, String, Option<String>)>,
    pub preview_item: Option<YtmShelfItem>,
    pub karaoke: KaraokeStageState,
    pub eq: YtmMusicEqState,
    pub settings_cursor: usize,
    pub settings_hitboxes: Vec<(Rect, MusicSettingsHit)>,
    pub last_click: Option<(usize, Instant)>,
    pub sidebar_last_click: Option<(usize, Instant)>,
    pub hitboxes: Vec<(Rect, MusicHit)>,
    pub hovered_index: Option<usize>,
    pub progress_bar_rect: Rect,
}

impl Default for YtmMusicState {
    fn default() -> Self {
        Self {
            section: YtmSection::Home,
            browse_stack: Vec::new(),
            home_page: None,
            library_page: None,
            liked_page: None,
            charts_page: None,
            search_page: None,
            browse_page: None,
            browse_title: String::new(),
            search_query: String::new(),
            search_editing: false,
            search_filter: YtmSearchFilter::All,
            cursor: 0,
            scroll: 0,
            loading: false,
            loading_label: String::new(),
            loading_more_sections: HashSet::new(),
            seen_section_continuations: HashMap::new(),
            error: None,
            queue: Vec::new(),
            queue_index: 0,
            queue_continuation: None,
            queue_loading_more: false,
            radio_seed_pending: false,
            active_queue_browse_id: None,
            shuffle: false,
            repeat: YtmRepeatMode::Off,
            video_mode: false,
            right_drawer_open: true,
            active_audio_session_id: None,
            consecutive_instant_eofs: 0,
            liked_ids: HashSet::new(),
            right_tab: YtmRightPaneTab::UpNext,
            queue_cursor: 0,
            sidebar_rect: Rect::default(),
            sidebar_scroll: 0,
            sidebar_total: 0,
            sidebar_visible_rows: 0,
            right_drawer_rect: Rect::default(),
            up_next_scroll: 0,
            up_next_max_scroll: 0,
            up_next_manual_scroll: false,
            lyrics_scroll: 0,
            lyrics_max_scroll: 0,
            lyrics_manual_scroll: false,
            lyrics_browse_id: None,
            related_browse_id: None,
            lyrics: None,
            lyrics_loading: false,
            album_popup: YtmAlbumPopupState::default(),
            last_opened_collection: None,
            preview_item: None,
            karaoke: KaraokeStageState::default(),
            eq: YtmMusicEqState::default(),
            settings_cursor: 0,
            settings_hitboxes: Vec::new(),
            last_click: None,
            sidebar_last_click: None,
            hitboxes: Vec::new(),
            hovered_index: None,
            progress_bar_rect: Rect::default(),
        }
    }
}

impl YtmMusicState {
    /// Active page corresponding to the current `section`.
    pub fn current_page(&self) -> Option<&YtmPage> {
        match self.section {
            YtmSection::Home => self.home_page.as_ref(),
            YtmSection::Library => self.library_page.as_ref(),
            YtmSection::Liked => self.liked_page.as_ref(),
            YtmSection::Charts => self.charts_page.as_ref(),
            YtmSection::Search => self.search_page.as_ref(),
            YtmSection::Karaoke | YtmSection::Browse => self.browse_page.as_ref(),
        }
    }

    /// Mutable slot for storing a loaded page for `section`.
    pub fn page_slot_mut(&mut self, section: YtmSection) -> &mut Option<YtmPage> {
        match section {
            YtmSection::Home => &mut self.home_page,
            YtmSection::Library => &mut self.library_page,
            YtmSection::Liked => &mut self.liked_page,
            YtmSection::Charts => &mut self.charts_page,
            YtmSection::Search => &mut self.search_page,
            YtmSection::Karaoke | YtmSection::Browse => &mut self.browse_page,
        }
    }

    /// Flatten current shelves + direct track list into navigable rows.
    pub fn build_rows(&self) -> (Vec<YtmBrowseRow>, Vec<YtmShelfItem>) {
        let Some(page) = self.current_page() else {
            return (Vec::new(), Vec::new());
        };
        let mut rows = Vec::new();
        let mut items = Vec::new();

        for shelf in &page.shelves {
            if shelf.items.is_empty() {
                continue;
            }
            if !shelf.title.trim().is_empty() {
                rows.push(YtmBrowseRow::ShelfHeader {
                    title: shelf.title.clone(),
                });
            }
            for item in &shelf.items {
                let idx = items.len();
                items.push(item.clone());
                rows.push(YtmBrowseRow::Item {
                    item: item.clone(),
                    selectable_idx: idx,
                    track_num: None,
                });
            }
        }

        if !page.tracks.is_empty() {
            if !page.shelves.is_empty() {
                rows.push(YtmBrowseRow::ShelfHeader {
                    title: "Tracks".to_string(),
                });
            }
            for (i, tr) in page.tracks.iter().enumerate() {
                let mut subtitle_parts = vec![tr.artist.clone()];
                if let Some(ref alb) = tr.album {
                    subtitle_parts.push(alb.clone());
                }
                if let Some(ref dur) = tr.duration_text {
                    subtitle_parts.push(dur.clone());
                }
                let item = YtmShelfItem {
                    kind: tr.kind,
                    title: tr.title.clone(),
                    subtitle: subtitle_parts.join(" • "),
                    video_id: Some(tr.video_id.clone()),
                    browse_id: tr.album_browse_id.clone(),
                    playlist_id: tr
                        .playlist_id
                        .clone()
                        .or_else(|| page.header_playlist_id.clone()),
                    params: None,
                    thumb_url: if !tr.thumb_url.is_empty() {
                        tr.thumb_url.clone()
                    } else if let Some(ref ht) = page.header_thumb {
                        ht.clone()
                    } else {
                        String::new()
                    },
                    duration_secs: tr.duration_secs,
                };
                let idx = items.len();
                items.push(item.clone());
                rows.push(YtmBrowseRow::Item {
                    item,
                    selectable_idx: idx,
                    track_num: Some(i + 1),
                });
            }
        }

        (rows, items)
    }

    /// Return all selectable items on the current page.
    pub fn selectable_items(&self) -> Vec<YtmShelfItem> {
        self.build_rows().1
    }

    /// Currently active track in the Music queue.
    pub fn current_track(&self) -> Option<&YtmTrack> {
        self.queue.get(self.queue_index)
    }

    /// Compute next track index honoring Shuffle and Repeat mode (`manual` overrides Repeat::One).
    pub fn next_queue_index(&self, manual: bool) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        if !manual && self.repeat == YtmRepeatMode::One {
            return Some(self.queue_index);
        }
        if self.shuffle && self.queue.len() > 1 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as usize)
                .unwrap_or(1);
            let mut next =
                (self.queue_index + 1 + (nanos % (self.queue.len() - 1))) % self.queue.len();
            if next == self.queue_index {
                next = (self.queue_index + 1) % self.queue.len();
            }
            return Some(next);
        }
        if self.queue_index + 1 < self.queue.len() {
            Some(self.queue_index + 1)
        } else if self.repeat == YtmRepeatMode::All {
            Some(0)
        } else {
            None
        }
    }

    /// Guard against instant-EOF auto-advance loops: a track that ends
    /// after less than 3s of playback counts as a failed start. Returns
    /// `false` (stop advancing) after 3 consecutive failed starts,
    /// resetting the counter so a later manual play starts fresh.
    pub fn note_track_eof(&mut self, played_secs: f64) -> bool {
        if played_secs >= 3.0 {
            self.consecutive_instant_eofs = 0;
            return true;
        }
        self.consecutive_instant_eofs += 1;
        if self.consecutive_instant_eofs >= 3 {
            self.consecutive_instant_eofs = 0;
            return false;
        }
        true
    }

    /// Compute previous track index honoring Repeat mode.
    pub fn prev_queue_index(&self) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        if self.queue_index > 0 {
            Some(self.queue_index - 1)
        } else if self.repeat == YtmRepeatMode::All {
            Some(self.queue.len() - 1)
        } else {
            Some(0)
        }
    }

    /// Find the index of the active synced lyric line for `pos_secs`.
    pub fn active_lyric_index(&self, pos_secs: f64) -> Option<usize> {
        let lyrics = self.lyrics.as_ref()?;
        if !lyrics.is_timed || lyrics.lines.is_empty() {
            return None;
        }
        let offset = if self.karaoke.session_active || self.section == YtmSection::Karaoke {
            self.karaoke.lyric_offset_ms
        } else {
            0
        };
        let pos_ms = ((pos_secs.max(0.0) * 1000.0) as i64 + offset).max(0) as u64;
        let mut active = None;
        for (idx, line) in lyrics.lines.iter().enumerate() {
            if let Some(start) = line.start_ms {
                if pos_ms >= start {
                    active = Some(idx);
                } else {
                    break;
                }
            }
        }
        active
    }

    /// Effective lyric position in milliseconds honoring per-track Karaoke sync offset.
    pub fn effective_lyric_pos_ms(&self, pos_secs: f64) -> u64 {
        let offset = if self.karaoke.session_active || self.section == YtmSection::Karaoke {
            self.karaoke.lyric_offset_ms
        } else {
            0
        };
        ((pos_secs.max(0.0) * 1000.0) as i64 + offset).max(0) as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortsSource {
    Suggested,
    Subscribed,
}

impl ShortsSource {
    pub fn label(self) -> &'static str {
        match self {
            ShortsSource::Suggested => "Algorithm Suggested",
            ShortsSource::Subscribed => "Subscribed",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            ShortsSource::Suggested => ShortsSource::Subscribed,
            ShortsSource::Subscribed => ShortsSource::Suggested,
        }
    }

    pub fn feed_key(self) -> &'static str {
        match self {
            ShortsSource::Suggested => SHORTS_SUGGESTED,
            ShortsSource::Subscribed => SHORTS_SUBSCRIBED,
        }
    }
}

/// Subtab filter inside the Watch History tab (mirroring YouTube's All / Videos / Shorts pills).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryFilter {
    #[default]
    All,
    Videos,
    Shorts,
}

impl HistoryFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Videos, Self::Shorts];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Videos => "Videos",
            Self::Shorts => "Shorts",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Videos,
            Self::Videos => Self::Shorts,
            Self::Shorts => Self::All,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::All => Self::Shorts,
            Self::Videos => Self::All,
            Self::Shorts => Self::Videos,
        }
    }

    pub fn matches(self, video: &VideoItem) -> bool {
        match self {
            Self::All => true,
            Self::Videos => !video.is_shorts(),
            Self::Shorts => video.is_shorts(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentFilter {
    All,
    Longform,
    Shorts,
}

impl ContentFilter {
    pub fn label(&self) -> &'static str {
        match self {
            ContentFilter::All => "All Formats",
            ContentFilter::Longform => "Longform Only (5m+)",
            ContentFilter::Shorts => "Shorts / Quick (<=1m)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Default,
    Newest,
    DurationLongest,
    DurationShortest,
    ChannelAZ,
}

impl SortOrder {
    pub fn label(&self) -> &'static str {
        match self {
            SortOrder::Default => "Default / Algorithm",
            SortOrder::Newest => "Newest Uploads",
            SortOrder::DurationLongest => "Duration (Longest)",
            SortOrder::DurationShortest => "Duration (Shortest)",
            SortOrder::ChannelAZ => "Channel (A-Z)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsHit {
    ClickRow(usize, crate::ui::settings::HubActionId),
    PickDropdown(usize),
    CloseDropdown,
    DropdownNoop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginHit {
    Tab(usize),
    AccountRow(usize),
    CycleProfile,
    SyncProfiles,
    GuestMode,
    ToggleBrowserDropdown,
    SelectBrowserRow(usize),
    TriggerBrowserSignIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalVideoLayout {
    #[default]
    Floating,
    SplitRight,
    SplitBottom,
}

impl TerminalVideoLayout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Floating => "Floating Box",
            Self::SplitRight => "Split Screen (Right)",
            Self::SplitBottom => "Split Screen (Bottom)",
        }
    }

    pub const fn is_split(self) -> bool {
        !matches!(self, Self::Floating)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalVideoMenuAction {
    TogglePlay,
    SwitchEngine,
    SetLayout(TerminalVideoLayout),
    SizePreset(u16),
    Shrink,
    Grow,
    CopyLink,
    CopyLinkAtTime,
    ShareQr,
    Close,
}

#[derive(Debug, Clone)]
pub struct TerminalVideoContextMenu {
    pub x: u16,
    pub y: u16,
    pub cursor: usize,
    pub hitboxes: Vec<(Rect, TerminalVideoMenuAction)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalVideoHit {
    TitleDrag,
    DividerDrag,
    ResizeCorner,
    TogglePlay,
    ScrubBar(Rect),
    Body,
}

/// Interactive state for Phaenna's live-resizable In-Terminal Video Box (`vo=kitty` / `vo=tct`).
pub struct TerminalVideoBoxState {
    pub active: bool,
    /// Playback session ID owning this Terminal Video Box (prevents stale `PlaybackDone(old_sess)` races).
    pub session_id: u64,
    /// When the current Terminal Video Box session launched (prevents premature startup teardown).
    pub started_at: Option<std::time::Instant>,
    /// True when keyboard focus is on the Terminal Video Box (playback keys active); false when browsing Phaenna.
    pub focused: bool,
    pub is_kitty: bool,
    /// True when rendering via Engine B (100% GPU borderless `mpv` window synced to viewport rect).
    pub is_gpu_overlay: bool,
    /// PID of the active GPU Split Overlay `mpv` process for compositor geometry sync.
    pub player_pid: Option<u32>,
    /// Last synced viewport rect for GPU Split Overlay (avoids redundant compositor IPC calls).
    pub last_overlay_rect: Option<Rect>,
    /// Last synced visibility state (`Some(true)` = shown, `Some(false)` = hidden for modal/menu).
    pub last_overlay_visible: Option<bool>,
    /// Debounce timestamp for divider-drag GPU overlay resizes.
    pub last_overlay_sync: Option<std::time::Instant>,
    /// Abort handle for any in-flight GPU Split Overlay compositor sync task (prevents out-of-order drags & modal pop-back).
    pub overlay_sync_abort: Option<tokio::task::AbortHandle>,
    pub video_id: String,
    pub title: String,
    pub engine_badge: String,
    pub last_video: Option<crate::db::cache::VideoItem>,
    /// Layout mode: Floating overlay box, Split Screen (Right), or Split Screen (Bottom).
    pub layout: TerminalVideoLayout,
    /// Video pane percentage in Split Screen mode (`24..=74`), default `46`.
    pub split_pct: u16,
    /// Target box width as a percentage of terminal width in Floating mode (`26..=96`), default `52`.
    pub width_pct: u16,
    /// Optional explicit user-dragged cell size `(cols, rows)` overriding `width_pct` in Floating mode.
    pub custom_size: Option<(u16, u16)>,
    /// Optional explicit user-dragged top-left position `(x, y)` (defaults to bottom-right dock).
    pub anchor_pos: Option<(u16, u16)>,
    /// Drag-move offset `(grab_dx, grab_dy)` from box top-left while left mouse is held on title bar.
    pub dragging_move: Option<(u16, u16)>,
    /// True while dragging the bottom-right `◢` resize handle in Floating mode.
    pub dragging_resize: bool,
    /// True while dragging the vertical/horizontal partition bar in Split Screen mode.
    pub dragging_divider: bool,
    /// Last rendered partition divider rectangle (in Split Screen mode).
    pub divider_rect: Option<Rect>,
    /// Last rendered outer box rectangle (used for mouse hit-testing & occlusion).
    pub box_rect: Option<Rect>,
    /// Last rendered inner video viewport rectangle (exact placement rect for Kitty `i=999001`).
    pub viewport_rect: Option<Rect>,
    /// Last Kitty placement rect actually written to stdout (detects move/resize for ghost-free clear).
    pub last_kitty_emitted_rect: Option<Rect>,
    /// Last Kitty frame sequence number emitted to stdout.
    pub last_kitty_emitted_seq: u64,
    /// Active right-click context menu for Terminal Video Box controls.
    pub context_menu: Option<TerminalVideoContextMenu>,
    /// Single-slot thread-safe frame mailbox fed by the async `mpv` stdout pipe reader.
    pub frame_slot: std::sync::Arc<crate::services::terminal_video::LatestVideoSlot>,
    /// Abort handle for the currently running stdout frame reader task.
    pub reader_abort: Option<tokio::task::AbortHandle>,
    /// Clickable hitboxes inside the Terminal Video Box.
    pub hitboxes: Vec<(Rect, TerminalVideoHit)>,
}

impl Default for TerminalVideoBoxState {
    fn default() -> Self {
        Self {
            active: false,
            session_id: 0,
            started_at: None,
            focused: false,
            is_kitty: false,
            is_gpu_overlay: false,
            player_pid: None,
            last_overlay_rect: None,
            last_overlay_visible: None,
            last_overlay_sync: None,
            overlay_sync_abort: None,
            video_id: String::new(),
            title: String::new(),
            engine_badge: String::new(),
            last_video: None,
            layout: TerminalVideoLayout::Floating,
            split_pct: 46,
            width_pct: 52,
            custom_size: None,
            anchor_pos: None,
            dragging_move: None,
            dragging_resize: false,
            dragging_divider: false,
            divider_rect: None,
            box_rect: None,
            viewport_rect: None,
            last_kitty_emitted_rect: None,
            last_kitty_emitted_seq: 0,
            context_menu: None,
            frame_slot: std::sync::Arc::new(crate::services::terminal_video::LatestVideoSlot::new()),
            reader_abort: None,
            hitboxes: Vec::new(),
        }
    }
}

impl TerminalVideoBoxState {
    /// Start a new Terminal Video Box session with an isolated `session_id` and fresh `LatestVideoSlot`.
    /// Returns the fresh `Arc<LatestVideoSlot>` to hand exclusively to this session's stdout reader.
    pub fn start_session(
        &mut self,
        session_id: u64,
        video: crate::db::cache::VideoItem,
        is_kitty: bool,
        engine_badge: String,
    ) -> std::sync::Arc<crate::services::terminal_video::LatestVideoSlot> {
        if let Some(old) = self.reader_abort.take() {
            old.abort();
        }
        if let Some(old) = self.overlay_sync_abort.take() {
            old.abort();
        }
        let fresh_slot =
            std::sync::Arc::new(crate::services::terminal_video::LatestVideoSlot::new());
        self.frame_slot = fresh_slot.clone();
        self.active = true;
        self.session_id = session_id;
        self.started_at = Some(std::time::Instant::now());
        self.focused = true;
        self.is_kitty = is_kitty;
        self.is_gpu_overlay = false;
        self.player_pid = None;
        self.last_overlay_rect = None;
        self.last_overlay_visible = None;
        self.last_overlay_sync = None;
        self.video_id = video.id.clone();
        self.title = video.title.clone();
        self.last_video = Some(video);
        self.engine_badge = engine_badge;
        self.dragging_move = None;
        self.dragging_resize = false;
        self.dragging_divider = false;
        self.context_menu = None;
        self.last_kitty_emitted_seq = 0;
        fresh_slot
    }

    /// Start a new Engine B (100% GPU Split Overlay) session synced to Phaenna's Split Screen / Floating viewport.
    pub fn start_gpu_overlay_session(
        &mut self,
        session_id: u64,
        video: crate::db::cache::VideoItem,
        player_pid: Option<u32>,
        engine_badge: String,
    ) {
        if let Some(old) = self.reader_abort.take() {
            old.abort();
        }
        if let Some(old) = self.overlay_sync_abort.take() {
            old.abort();
        }
        self.frame_slot =
            std::sync::Arc::new(crate::services::terminal_video::LatestVideoSlot::new());
        self.active = true;
        self.session_id = session_id;
        self.started_at = Some(std::time::Instant::now());
        self.focused = true;
        self.is_kitty = false;
        self.is_gpu_overlay = true;
        // GPU Split Overlay is strictly Split Screen (Right or Bottom) — Floating is handled by PiP (`p`).
        if !self.layout.is_split() {
            self.layout = TerminalVideoLayout::SplitRight;
        }
        self.player_pid = player_pid;
        self.last_overlay_rect = None;
        self.last_overlay_visible = None;
        self.last_overlay_sync = None;
        self.video_id = video.id.clone();
        self.title = video.title.clone();
        self.last_video = Some(video);
        self.engine_badge = engine_badge;
        self.dragging_move = None;
        self.dragging_resize = false;
        self.dragging_divider = false;
        self.context_menu = None;
        self.last_kitty_emitted_seq = 0;
    }

    pub fn attach_reader(&mut self, abort: tokio::task::AbortHandle) {
        if let Some(old) = self.reader_abort.replace(abort) {
            old.abort();
        }
    }

    pub fn replace_overlay_sync(&mut self, abort: tokio::task::AbortHandle) {
        if let Some(old) = self.overlay_sync_abort.replace(abort) {
            old.abort();
        }
    }

    pub fn stop_session(&mut self) {
        if let Some(old) = self.reader_abort.take() {
            old.abort();
        }
        if let Some(old) = self.overlay_sync_abort.take() {
            old.abort();
        }
        self.frame_slot =
            std::sync::Arc::new(crate::services::terminal_video::LatestVideoSlot::new());
        self.active = false;
        self.session_id = 0;
        self.started_at = None;
        self.focused = false;
        self.is_gpu_overlay = false;
        self.player_pid = None;
        self.last_overlay_rect = None;
        self.last_overlay_visible = None;
        self.last_overlay_sync = None;
        self.dragging_move = None;
        self.dragging_resize = false;
        self.dragging_divider = false;
        self.divider_rect = None;
        self.box_rect = None;
        self.viewport_rect = None;
        self.context_menu = None;
        self.hitboxes.clear();
    }

    pub fn step_size(&mut self, delta_pct: i16) {
        if self.layout.is_split() {
            self.split_pct = (self.split_pct as i16 + delta_pct).clamp(24, 74) as u16;
        } else {
            self.custom_size = None;
            let next = (self.width_pct as i16 + delta_pct).clamp(26, 96) as u16;
            self.width_pct = next;
            if next >= 90 {
                self.anchor_pos = None;
            }
        }
    }

    pub fn apply_preset(&mut self, pct: u16) {
        if self.layout.is_split() {
            self.split_pct = pct.clamp(24, 74);
        } else {
            self.custom_size = None;
            self.width_pct = pct.clamp(26, 96);
            if self.width_pct >= 90 {
                self.anchor_pos = None;
            }
        }
    }

    /// Compute `(phaenna_area, divider_rect, video_pane_rect)` when in Split Screen mode.
    /// Returns `None` if in Floating mode or if the terminal is too small to split cleanly.
    pub fn compute_split_areas(&self, frame_area: Rect) -> Option<(Rect, Rect, Rect)> {
        if !self.active || !self.layout.is_split() {
            return None;
        }
        match self.layout {
            TerminalVideoLayout::SplitRight => {
                if frame_area.width < 72 || frame_area.height < 14 {
                    return None;
                }
                let max_v = frame_area.width.saturating_sub(38).max(30);
                let vid_w = ((frame_area.width as u32 * self.split_pct as u32) / 100) as u16;
                let vid_w = vid_w.clamp(30, max_v);
                let left_w = frame_area.width.saturating_sub(vid_w + 1);
                let phaenna_area = Rect::new(frame_area.x, frame_area.y, left_w, frame_area.height);
                let div_area = Rect::new(phaenna_area.right(), frame_area.y, 1, frame_area.height);
                let vid_area = Rect::new(div_area.right(), frame_area.y, vid_w, frame_area.height);
                Some((phaenna_area, div_area, vid_area))
            }
            TerminalVideoLayout::SplitBottom => {
                if frame_area.width < 48 || frame_area.height < 22 {
                    return None;
                }
                let max_v = frame_area.height.saturating_sub(12).max(9);
                let vid_h = ((frame_area.height as u32 * self.split_pct as u32) / 100) as u16;
                let vid_h = vid_h.clamp(9, max_v);
                let top_h = frame_area.height.saturating_sub(vid_h + 1);
                let phaenna_area = Rect::new(frame_area.x, frame_area.y, frame_area.width, top_h);
                let div_area = Rect::new(frame_area.x, phaenna_area.bottom(), frame_area.width, 1);
                let vid_area = Rect::new(frame_area.x, div_area.bottom(), frame_area.width, vid_h);
                Some((phaenna_area, div_area, vid_area))
            }
            TerminalVideoLayout::Floating => None,
        }
    }

    /// Compute the aspect-locked floating outer box `Rect` clamped safely inside `frame_area`.
    pub fn compute_rect(&self, frame_area: Rect, font_size: (u16, u16)) -> Option<Rect> {
        if !self.active || frame_area.width < 34 || frame_area.height < 11 {
            return None;
        }
        if let Some((_, _, vid_area)) = self.compute_split_areas(frame_area) {
            return Some(vid_area);
        }
        let max_w = frame_area.width.saturating_sub(2).max(32);
        let max_h = frame_area.height.saturating_sub(3).max(10);
        let fw = font_size.0.max(6) as f64;
        let fh = font_size.1.max(12) as f64;

        let (box_w, box_h) = if let Some((cw, ch)) = self.custom_size {
            (cw.clamp(32, max_w), ch.clamp(10, max_h))
        } else {
            let target_w = ((frame_area.width as u32 * self.width_pct as u32) / 100) as u16;
            let mut w = target_w.clamp(34, max_w);
            let inner_w = w.saturating_sub(2).max(16) as f64;
            let ideal_inner_h = (inner_w * fw * 9.0 / (16.0 * fh)).round() as u16;
            let mut h = ideal_inner_h.saturating_add(3);
            if h > max_h {
                h = max_h;
                let inner_h = h.saturating_sub(3).max(6) as f64;
                let fit_inner_w = (inner_h * fh * 16.0 / (9.0 * fw)).round() as u16;
                w = fit_inner_w.saturating_add(2).clamp(32, max_w);
            }
            (w, h.clamp(10, max_h))
        };

        let (x, y) = if self.width_pct >= 90 && self.custom_size.is_none() && self.anchor_pos.is_none() {
            // Centered theatre box for [Max]
            let cx = frame_area.x + frame_area.width.saturating_sub(box_w) / 2;
            let cy = frame_area.y + frame_area.height.saturating_sub(box_h) / 2;
            (cx, cy)
        } else if let Some((ax, ay)) = self.anchor_pos {
            let max_x = frame_area.x + frame_area.width.saturating_sub(box_w);
            let max_y = frame_area.y + frame_area.height.saturating_sub(box_h);
            (ax.clamp(frame_area.x, max_x), ay.clamp(frame_area.y, max_y))
        } else {
            // Default bottom-right dock with a 1-cell breathing margin above bottom bar
            let dx = frame_area
                .x
                .saturating_add(frame_area.width.saturating_sub(box_w).saturating_sub(1));
            let dy = frame_area
                .y
                .saturating_add(frame_area.height.saturating_sub(box_h).saturating_sub(2));
            (dx, dy)
        };

        Some(Rect::new(x, y, box_w, box_h))
    }
}

#[derive(Debug, Clone)]
pub struct SettingsDropdownState {
    pub action: crate::ui::settings::HubActionId,
    pub title: String,
    pub options: Vec<(String, String)>, // (label, description)
    pub cursor: usize,
    pub active_idx: usize,
}

#[derive(Debug, Clone)]
pub enum CalendarHit {
    PrevWeek,
    NextWeek,
    SelectDay(usize),
    CycleFilter,
    SelectRow(usize, VideoItem),
    PlayVideo(VideoItem),
    OpenDetail(VideoItem),
    ToggleQueue(VideoItem),
    ToggleWatchLater(VideoItem),
    DownloadVideo(VideoItem),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DownloadMediaKind {
    #[default]
    Video,
    Music,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoDownloadFormat {
    #[default]
    Mp4,
    Mkv,
    Webm,
}

impl VideoDownloadFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4 (Most Compatible)",
            Self::Mkv => "MKV (Best Quality & Subs)",
            Self::Webm => "WebM (Compact)",
        }
    }
    pub const fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
        }
    }
    pub const fn next(self) -> Self {
        match self {
            Self::Mp4 => Self::Mkv,
            Self::Mkv => Self::Webm,
            Self::Webm => Self::Mp4,
        }
    }
    pub const fn prev(self) -> Self {
        match self {
            Self::Mp4 => Self::Webm,
            Self::Mkv => Self::Mp4,
            Self::Webm => Self::Mkv,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MusicDownloadFormat {
    #[default]
    Mp3,
    M4a,
    Opus,
    Flac,
}

impl MusicDownloadFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3 (Works Everywhere)",
            Self::M4a => "M4A / AAC (Apple & Mobile)",
            Self::Opus => "Opus (Best Size & Clarity)",
            Self::Flac => "FLAC (Lossless Container)",
        }
    }
    pub const fn ext(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Opus => "opus",
            Self::Flac => "flac",
        }
    }
    pub const fn next(self) -> Self {
        match self {
            Self::Mp3 => Self::M4a,
            Self::M4a => Self::Opus,
            Self::Opus => Self::Flac,
            Self::Flac => Self::Mp3,
        }
    }
    pub const fn prev(self) -> Self {
        match self {
            Self::Mp3 => Self::Flac,
            Self::M4a => Self::Mp3,
            Self::Opus => Self::M4a,
            Self::Flac => Self::Opus,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MusicBitrate {
    #[default]
    High320,
    Medium192,
    Compact128,
}

impl MusicBitrate {
    pub const fn label(self) -> &'static str {
        match self {
            Self::High320 => "High (320 kbps)",
            Self::Medium192 => "Standard (192 kbps)",
            Self::Compact128 => "Compact (128 kbps)",
        }
    }
    pub const fn yt_dlp_quality(self) -> &'static str {
        match self {
            Self::High320 => "320K",
            Self::Medium192 => "192K",
            Self::Compact128 => "128K",
        }
    }
    pub const fn next(self) -> Self {
        match self {
            Self::High320 => Self::Medium192,
            Self::Medium192 => Self::Compact128,
            Self::Compact128 => Self::High320,
        }
    }
    pub const fn prev(self) -> Self {
        match self {
            Self::High320 => Self::Compact128,
            Self::Medium192 => Self::High320,
            Self::Compact128 => Self::Medium192,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DownloadModalStep {
    #[default]
    Configure,
    Progress,
}

#[derive(Debug, Clone)]
pub struct DownloadModalState {
    pub step: DownloadModalStep,
    pub kind: DownloadMediaKind,
    pub video_id: String,
    pub title: String,
    pub channel_name: String,
    pub cursor: usize,
    pub video_quality_idx: usize,
    pub video_format: VideoDownloadFormat,
    pub embed_subtitles: bool,
    pub embed_chapters: bool,
    pub music_format: MusicDownloadFormat,
    pub music_bitrate: MusicBitrate,
    pub embed_metadata: bool,
}

impl Default for DownloadModalState {
    fn default() -> Self {
        Self {
            step: DownloadModalStep::Configure,
            kind: DownloadMediaKind::Video,
            video_id: String::new(),
            title: String::new(),
            channel_name: String::new(),
            cursor: 0,
            video_quality_idx: 2, // 1080p default
            video_format: VideoDownloadFormat::Mp4,
            embed_subtitles: true,
            embed_chapters: true,
            music_format: MusicDownloadFormat::Mp3,
            music_bitrate: MusicBitrate::High320,
            embed_metadata: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateModalPhase {
    Available {
        info: UpdateInfo,
    },
    Downloading {
        info: Option<UpdateInfo>,
        progress_pct: f32,
        speed: String,
    },
    RestartRequired {
        new_version: String,
        simple_notes: Vec<String>,
    },
    PostUpdateWelcome {
        version_label: String,
        simple_notes: Vec<String>,
    },
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone)]
pub struct DownloadJobState {
    pub video_id: String,
    pub title: String,
    pub percent: f32,
    pub speed: String,
    pub done_path: Option<String>,
    pub error: Option<String>,
}

pub struct AppState {
    pub screen: Screen,
    pub overlay: ActiveOverlay,
    pub config: Config,

    // Shelves & Home grid
    pub categories: Vec<(Category, Vec<VideoItem>)>,
    pub active_category: usize,
    pub category_cursors: Vec<usize>,
    pub grid_scroll_rows: Vec<usize>,
    pub content_filter: ContentFilter,
    pub sort_order: SortOrder,
    pub shorts_source: ShortsSource,
    pub shorts_suggested: Vec<VideoItem>,
    pub shorts_subscribed: Vec<VideoItem>,
    pub history_filter: HistoryFilter,
    pub history_filter_hitboxes: Vec<(Rect, HistoryFilter)>,
    pub home_channel_hitboxes: Vec<(Rect, VideoItem)>,

    // User library fast-lookup caches
    pub watched_ids: HashSet<String>,
    pub progress_map: HashMap<String, (f64, f64)>,
    pub watch_later_sources: HashMap<String, WatchLaterSource>,
    pub offline_paths: HashMap<String, String>,
    pub continue_watching_meta: HashMap<String, ContinueWatchingMeta>,
    pub continue_watching_grid_mode: bool,

    // Detail & Channel drill-down stack
    pub detail_video: Option<VideoItem>,
    pub detail_history: Vec<VideoItem>,
    pub detail_view_mode: DetailViewMode,
    pub detail_focus_pane: usize, // 0: Synopsis, 1: Chapters, 2: Comments
    pub detail_chapter_cursor: usize,
    pub detail_related_cursor: usize,
    pub detail_scroll: u16,
    pub detail_subtitles: Vec<SubtitleTrack>,
    pub detail_selected_sub_idx: usize,
    pub detail_sponsor_segments: Vec<SponsorSegment>,
    pub detail_dislikes: Option<DislikeInfo>,
    pub detail_video_vote: VideoVote,
    pub detail_comments: Vec<VideoComment>,
    pub detail_comment_cursor: usize,
    pub detail_comment_sort: CommentSort,
    pub detail_comment_collapsed: HashSet<String>,
    pub detail_reply_target: Option<ReplyTarget>,
    pub detail_translate_lang: String,
    pub detail_translate_editing: bool,
    pub detail_translate_input: String,
    pub detail_comment_translations: HashMap<String, CommentTranslation>,
    pub detail_comment_translating: HashSet<String>,
    pub live_chat: LiveChatState,
    pub detail_comments_loading: bool,
    pub detail_metadata_loading: bool,
    pub detail_create_comment_params: Option<String>,
    pub detail_comment_composing: bool,
    pub detail_comment_input: String,
    pub detail_comments_panel_rect: Rect,
    pub detail_comment_composer_rect: Rect,
    pub detail_comment_hitboxes: Vec<(u16, u16, usize)>,
    pub detail_comment_node_hitboxes: Vec<CommentNodeHitbox>,
    pub detail_comment_last_click: Option<(usize, Instant)>,
    pub detail_last_node_click: Option<(String, Instant)>,
    pub detail_hitboxes: Vec<(Rect, DetailHit)>,

    pub channel_title: String,
    pub channel_id: Option<String>,
    pub channel_videos: Vec<VideoItem>,
    pub channel_cursor: usize,
    pub is_loading_channel: bool,
    pub channel_return_screen: Screen,

    // Search Studio + 120ms/350ms debounce + smart filters + hybrid RRF engine
    pub search_query: String,
    pub search_results: Vec<VideoItem>,
    pub search_shorts: Vec<VideoItem>,
    pub search_channels: Vec<SearchChannelCard>,
    pub search_did_you_mean: Option<String>,
    pub search_estimated_results: Option<u64>,
    pub search_latency_ms: Option<u64>,
    pub search_last_executed_query: String,
    pub search_local_results: Vec<VideoItem>,
    pub search_suggestions: Vec<String>,
    pub search_history: Vec<String>,
    pub search_continuation: Option<String>,
    pub search_scope: SearchScope,
    pub search_type_filter: SearchTypeFilter,
    pub search_date_filter: SearchDateFilter,
    pub search_duration_filter: SearchDurationFilter,
    pub search_sort_order: SearchSortOrder,
    pub search_hide_watched: bool,
    pub search_hd_4k_only: bool,
    pub search_view_mode: SearchViewMode,
    pub search_focus: SearchFocus,
    pub search_grid_cols: usize,
    pub return_to_search: bool,
    pub search_hitboxes: Vec<(Rect, SearchHit)>,
    pub search_results_rect: Rect,
    pub search_last_click: Option<(usize, Instant)>,
    pub search_cursor: usize,
    pub search_generation: u64,
    pub search_last_typed: Option<Instant>,
    pub search_pending_local: bool,
    pub search_pending_suggest: bool,
    pub search_pending_remote: bool,
    pub is_searching_remote: bool,
    pub search_local_task: Option<tokio::task::JoinHandle<()>>,
    pub search_suggest_task: Option<tokio::task::JoinHandle<()>>,
    pub search_remote_task: Option<tokio::task::JoinHandle<()>>,

    // Multi-page Playback Studio state
    pub studio: StudioNavState,
    pub play_quality_idx: usize,
    pub manual_mastering_cursor: usize,

    // Filter modal
    pub filter_modal_section: usize,
    pub filter_modal_option: usize,

    // Settings Command Hub
    pub settings_query: String,
    pub settings_cursor: usize,

    // In-app Google Identity Hub & vault
    pub auth_vault: AuthVault,
    pub identity_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub login_ui: LoginUiState,
    pub music: YtmMusicState,

    // Loading & pagination flags
    pub loading_feeds: HashSet<String>,
    pub is_fetching_more: bool,
    pub pagination_progress: Option<(usize, usize)>,
    pub feed_continuations: HashMap<String, String>,
    pub exhausted_feeds: HashSet<String>,
    pub last_pagination_at: Option<Instant>,

    // Playback IPC state
    pub active_playback_video_id: Option<String>,
    pub active_playback_title: Option<String>,
    pub active_playback_pos: f64,
    pub active_playback_dur: f64,
    pub active_playback_synced_at: Option<Instant>,
    pub active_session_id: u64,
    pub playback_observation: std::sync::Arc<crate::services::playback_recovery::Observation>,
    pub recovered_profile: Option<crate::services::playback_recovery::ProfileKey>,
    pub sponsor_skips_session: u32,
    pub live_playback: LivePlaybackControlState,
    pub stream_ladder_cache: HashMap<String, ResolvedStreamLadder>,
    pub prefetch_focus_candidate: Option<(String, Instant)>,
    pub prefetch_in_flight: Option<String>,
    pub prefetch_cooldown: HashMap<String, i64>,
    pub overlay_comments: Vec<crate::api::innertube::VideoComment>,
    pub overlay_comment_params: Option<String>,
    pub overlay_comments_video_id: Option<String>,
    pub overlay_comments_uploader: Option<String>,
    pub overlay_comments_sort_newest: bool,

    // Intelligence & Services
    pub analytics: UserAnalytics,
    pub analytics_loaded: bool,
    pub analysis_tab: AnalysisTab,
    pub analysis_range: AnalysisRange,
    pub analysis_include_yt_sync: bool,
    pub analysis_channel_sort: AnalysisChannelSort,
    pub analysis_cursor: usize,
    pub analysis_hitboxes: Vec<(Rect, AnalysisHit)>,
    pub help_hitboxes: Vec<(Rect, HelpHit)>,
    pub help_category: HelpCategory,
    pub help_scroll: usize,
    pub help_max_scroll: usize,
    pub subscribed_channel_ids: HashSet<String>,
    pub dismissed_video_ids: HashSet<String>,
    pub muted_channel_keys: HashSet<String>,
    pub feed_hide_undo_stack: Vec<FeedHideUndoEntry>,
    pub context_menu: Option<VideoContextMenuState>,
    pub music_context_menu: Option<MusicContextMenuState>,
    pub playlist_prompt: Option<PlaylistPromptState>,
    pub home_card_hitboxes: Vec<(Rect, usize)>,
    pub home_hovered_index: Option<usize>,
    pub home_topic_chips: Vec<crate::api::innertube::HomeTopicChip>,
    pub active_home_chip: usize,
    pub home_chip_generation: u64,
    pub home_chip_hitboxes: Vec<(Rect, usize)>,
    pub subs_live_strip_hitboxes: Vec<(Rect, String)>,
    pub subs_live_focus: bool,
    pub subs_live_cursor: usize,
    pub playlist_picker: PlaylistPickerState,
    pub user_playlists: Vec<crate::api::innertube::UserPlaylistSummary>,
    pub active_playlist_idx: usize,
    pub playlist_chip_hitboxes: Vec<(Rect, usize)>,
    pub playlist_delete_hitbox: Option<Rect>,
    pub download_queue: VecDeque<crate::services::downloader::DownloadTask>,
    pub download_modal_tab: usize,
    pub download_library_cursor: usize,
    pub channel_subscribe_hitbox: Option<Rect>,
    pub channel_list_rect: Rect,
    pub channel_list_scroll: usize,
    pub calendar_bounds: WeekBounds,
    pub calendar_day_cursor: usize,
    pub calendar_item_cursor: usize,
    pub calendar_filter: CalendarFilter,
    pub calendar_tz_offset: i64,
    pub calendar_hitboxes: Vec<(Rect, CalendarHit)>,
    pub calendar_list_rect: Rect,
    pub calendar_preview_video: Option<VideoItem>,
    pub calendar_last_click: Option<(usize, Instant)>,

    pub remote_handle: Option<RemoteServerHandle>,
    pub share_modal: ShareModalState,
    pub mpris_handle: Option<crate::services::mpris::MprisHandle>,
    /// Session-latched fallback tier for Wayland compositors hitting `CM Surface already exists`
    /// or early `VK_ERROR_SURFACE_LOST_KHR` (`Standard` -> `SafeColorSurface` -> `OpenGlFallback`).
    pub wayland_compat_tier: crate::api::player::WaylandCompatTier,
    pub cast_devices: Vec<CastDevice>,
    pub cast_cursor: usize,
    pub proxy_modal: ProxyModalState,
    pub is_scanning_cast: bool,
    pub active_download: Option<DownloadJobState>,
    pub download_modal: DownloadModalState,
    pub available_update: Option<UpdateInfo>,
    pub update_modal_phase: Option<UpdateModalPhase>,
    pub update_modal_tab: usize,
    pub update_modal_scroll: u16,
    pub update_modal_tab_hitboxes: [Option<Rect>; 2],
    pub update_modal_close_hitbox: Option<Rect>,
    /// Active showcase preview slide index (`0..UPDATE_MODAL_PREVIEW_COUNT`) in the Update Modal's Update Info tab.
    pub update_modal_preview_idx: usize,
    /// Clickable gallery pager hitboxes: `[Prev, Slide 1, ..., Slide N, Next]`.
    pub update_modal_preview_hitboxes:
        [Option<Rect>; crate::ui::update_modal::UPDATE_MODAL_PREVIEW_HITBOX_COUNT],
    pub update_modal_cleanup_copy_hitbox: Option<Rect>,
    pub update_modal_cleanup_copied_at: Option<Instant>,
    pub settings_hitboxes: Vec<(Rect, SettingsHit)>,
    pub settings_dropdown: Option<SettingsDropdownState>,
    pub login_hitboxes: Vec<(Rect, LoginHit)>,
    pub terminal_video: TerminalVideoBoxState,
    /// Active content area used for Home / Detail / Channel (full frame or left/top Split Screen pane).
    pub screen_area: Option<Rect>,
    pub update_status: Option<String>,
    pub update_progress: f32,
    pub is_checking_update: bool,
    pub is_updating: bool,
    pub update_completed_version: Option<String>,
    pub top_account_hitbox: Option<Rect>,
    pub top_whats_new_hitbox: Option<Rect>,
    pub yielded_fullscreen_window: Option<(String, i32)>,
    pub should_quit: bool,
    pub should_relaunch: bool,
    pub auto_relaunch_at: Option<Instant>,
    pub deferred_auto_relaunch: bool,
    pub quit_confirm_yes: bool,
    pub mode_picker_lite: bool,
    pub mode_picker_pending: bool,
    pub update_modal_pending: bool,
    pub mode_picker_hitboxes: [Option<Rect>; 2],
    pub debug_mode: bool,

    // Toast & focused-card stock-ticker marquee
    pub toast: Option<(String, Instant)>,
    pub ticker_step: usize,
    pub ticker_focus_started_at: Instant,
    pub ticker_last_step_at: Instant,

    // Thumbnail & Ambilight Cache (keyed by (video_id, cell_w, cell_h) for 100% edge-to-edge cover)
    pub picker: Option<Picker>,
    /// True when running directly inside KDE Konsole / Konsole KPart (outside tmux/screen).
    pub is_konsole: bool,
    /// True when thumbnails should use cell-locked OSC 1337 (`StatefulKonsoleIterm2`) for crisp
    /// HiDPI-proof rendering in Konsole without Kitty Unicode placeholders.
    pub use_konsole_cell_iterm2: bool,
    /// Auto-detected baseline graphics protocol from startup probing (restored when switching back to `Auto`).
    pub detected_protocol_type: ratatui_image::picker::ProtocolType,
    /// Set when the user switches `TerminalGraphicsProtocol` live in Settings so the next redraw
    /// wipes all previous Kitty/OSC1337/Sixel placements cleanly regardless of the new target mode.
    pub protocol_switch_clear_needed: bool,
    pub image_cache: HashMap<(String, u16, u16), Box<dyn StatefulProtocol>>,
    pub image_cache_order: VecDeque<(String, u16, u16)>,
    pub raw_thumbs: HashMap<String, image::DynamicImage>,
    pub raw_thumbs_order: VecDeque<String>,
    pub ambilight_cache: HashMap<String, ThemePalette>,
    pub loading_thumbs: HashSet<String>,
    pub failed_thumbs: HashMap<String, FailedThumbEntry>,
    pub pending_thumb_requests: Vec<ThumbRequest>,
    pub kitty_flush_needed: bool,
    pub comment_media_cache: HashMap<String, crate::services::comment_media::DecodedCommentMedia>,
    pub loading_comment_media: HashSet<String>,
    pub pending_comment_media: Vec<(String, String)>,
    pub failed_comment_media: HashSet<String>,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let categories = Category::all_shelves()
            .into_iter()
            .map(|c| (c, Vec::new()))
            .collect::<Vec<_>>();
        let n_cats = categories.len();
        let play_quality_idx = Quality::ALL
            .iter()
            .position(|&q| q == config.quality)
            .unwrap_or(0);
        let init_pic = config.picture.active_grade();
        let init_live_playback = LivePlaybackControlState {
            sub_visible: config.subtitles_enabled,
            brightness: init_pic.brightness,
            contrast: init_pic.contrast,
            saturation: init_pic.saturation,
            gamma: init_pic.gamma,
            hue: init_pic.hue,
            sharpness: init_pic.sharpness,
            ..Default::default()
        };

        let mut music = YtmMusicState::default();
        music.right_drawer_open = config.music.show_right_drawer;
        music.video_mode = config.music.default_video_mode;
        let active_content_profile = config.active_content_profile;

        Self {
            screen: Screen::Home,
            overlay: ActiveOverlay::None,
            config,
            categories,
            active_category: 1, // Start on Recommended Home Feed (0 is ContinueWatching)
            category_cursors: vec![0; n_cats],
            grid_scroll_rows: vec![0; n_cats],
            content_filter: ContentFilter::All,
            sort_order: SortOrder::Default,
            shorts_source: ShortsSource::Suggested,
            shorts_suggested: Vec::new(),
            shorts_subscribed: Vec::new(),
            history_filter: HistoryFilter::All,
            history_filter_hitboxes: Vec::new(),
            home_channel_hitboxes: Vec::new(),

            watched_ids: HashSet::new(),
            progress_map: HashMap::new(),
            watch_later_sources: HashMap::new(),
            offline_paths: HashMap::new(),
            continue_watching_meta: HashMap::new(),
            continue_watching_grid_mode: false,

            detail_video: None,
            detail_history: Vec::new(),
            detail_view_mode: DetailViewMode::Overview,
            detail_focus_pane: 0,
            detail_chapter_cursor: 0,
            detail_related_cursor: 0,
            detail_scroll: 0,
            detail_subtitles: Vec::new(),
            detail_selected_sub_idx: 0,
            detail_sponsor_segments: Vec::new(),
            detail_dislikes: None,
            detail_video_vote: VideoVote::None,
            detail_comments: Vec::new(),
            detail_comment_cursor: 0,
            detail_comment_sort: CommentSort::Top,
            detail_comment_collapsed: HashSet::new(),
            detail_reply_target: None,
            detail_translate_lang: "en".to_string(),
            detail_translate_editing: false,
            detail_translate_input: String::new(),
            detail_comment_translations: HashMap::new(),
            detail_comment_translating: HashSet::new(),
            live_chat: LiveChatState::new(),
            detail_comments_loading: false,
            detail_metadata_loading: false,
            detail_create_comment_params: None,
            detail_comment_composing: false,
            detail_comment_input: String::new(),
            detail_comments_panel_rect: Rect::default(),
            detail_comment_composer_rect: Rect::default(),
            detail_comment_hitboxes: Vec::new(),
            detail_comment_node_hitboxes: Vec::new(),
            detail_comment_last_click: None,
            detail_last_node_click: None,
            detail_hitboxes: Vec::new(),

            channel_title: String::new(),
            channel_id: None,
            channel_videos: Vec::new(),
            channel_cursor: 0,
            is_loading_channel: false,
            channel_return_screen: Screen::Home,

            search_query: String::new(),
            search_results: Vec::new(),
            search_shorts: Vec::new(),
            search_channels: Vec::new(),
            search_did_you_mean: None,
            search_estimated_results: None,
            search_latency_ms: None,
            search_last_executed_query: String::new(),
            search_local_results: Vec::new(),
            search_suggestions: Vec::new(),
            search_history: Vec::new(),
            search_continuation: None,
            search_scope: SearchScope::All,
            search_type_filter: SearchTypeFilter::All,
            search_date_filter: SearchDateFilter::Any,
            search_duration_filter: SearchDurationFilter::Any,
            search_sort_order: SearchSortOrder::Relevance,
            search_hide_watched: false,
            search_hd_4k_only: false,
            search_view_mode: SearchViewMode::Grid,
            search_focus: SearchFocus::Query,
            search_grid_cols: 3,
            return_to_search: false,
            search_hitboxes: Vec::new(),
            search_results_rect: Rect::default(),
            search_last_click: None,
            search_cursor: 0,
            search_generation: 0,
            search_last_typed: None,
            search_pending_local: false,
            search_pending_suggest: false,
            search_pending_remote: false,
            is_searching_remote: false,
            search_local_task: None,
            search_suggest_task: None,
            search_remote_task: None,

            studio: StudioNavState {
                active_profile: active_content_profile,
                ..StudioNavState::default()
            },
            play_quality_idx,
            manual_mastering_cursor: 0,

            filter_modal_section: 0,
            filter_modal_option: 0,

            settings_query: String::new(),
            settings_cursor: 0,

            auth_vault: Config::auth_vault_path()
                .map(|p| AuthVault::load_or_default(&p))
                .unwrap_or_default(),
            identity_gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            login_ui: LoginUiState::default(),
            music,

            loading_feeds: HashSet::new(),
            is_fetching_more: false,
            pagination_progress: None,
            feed_continuations: HashMap::new(),
            exhausted_feeds: HashSet::new(),
            last_pagination_at: None,

            active_playback_video_id: None,
            active_playback_title: None,
            active_playback_pos: 0.0,
            active_playback_dur: 0.0,
            active_playback_synced_at: None,
            active_session_id: 0,
            playback_observation: Default::default(),
            recovered_profile: None,
            sponsor_skips_session: 0,
            live_playback: init_live_playback,
            stream_ladder_cache: HashMap::new(),
            prefetch_focus_candidate: None,
            prefetch_in_flight: None,
            prefetch_cooldown: HashMap::new(),
            overlay_comments: Vec::new(),
            overlay_comment_params: None,
            overlay_comments_video_id: None,
            overlay_comments_uploader: None,
            overlay_comments_sort_newest: false,

            analytics: UserAnalytics::default(),
            analytics_loaded: false,
            analysis_tab: AnalysisTab::Overview,
            analysis_range: AnalysisRange::Days7,
            analysis_include_yt_sync: false,
            analysis_channel_sort: AnalysisChannelSort::Hours,
            analysis_cursor: 0,
            analysis_hitboxes: Vec::new(),
            help_hitboxes: Vec::new(),
            help_category: HelpCategory::All,
            help_scroll: 0,
            help_max_scroll: 0,
            subscribed_channel_ids: HashSet::new(),
            dismissed_video_ids: HashSet::new(),
            muted_channel_keys: HashSet::new(),
            feed_hide_undo_stack: Vec::new(),
            context_menu: None,
            music_context_menu: None,
            playlist_prompt: None,
            home_card_hitboxes: Vec::new(),
            home_hovered_index: None,
            home_topic_chips: Vec::new(),
            active_home_chip: 0,
            home_chip_generation: 0,
            home_chip_hitboxes: Vec::new(),
            subs_live_strip_hitboxes: Vec::new(),
            subs_live_focus: false,
            subs_live_cursor: 0,
            playlist_picker: PlaylistPickerState::default(),
            user_playlists: vec![crate::api::innertube::UserPlaylistSummary {
                id: "WL".to_string(),
                title: "Watch Later".to_string(),
                privacy: "PRIVATE".to_string(),
                contains_video: false,
            }],
            active_playlist_idx: 0,
            playlist_chip_hitboxes: Vec::new(),
            playlist_delete_hitbox: None,
            download_queue: VecDeque::new(),
            download_modal_tab: 0,
            download_library_cursor: 0,
            channel_subscribe_hitbox: None,
            channel_list_rect: Rect::default(),
            channel_list_scroll: 0,
            calendar_bounds: compute_week_bounds(now_unix, 0, 0),
            calendar_day_cursor: 0,
            calendar_item_cursor: 0,
            calendar_filter: CalendarFilter::All,
            calendar_tz_offset: 0,
            calendar_hitboxes: Vec::new(),
            calendar_list_rect: Rect::default(),
            calendar_preview_video: None,
            calendar_last_click: None,

            remote_handle: None,
            share_modal: ShareModalState::default(),
            mpris_handle: None,
            wayland_compat_tier: crate::api::player::WaylandCompatTier::Standard,
            cast_devices: Vec::new(),
            cast_cursor: 0,
            proxy_modal: ProxyModalState::default(),
            is_scanning_cast: false,
            active_download: None,
            download_modal: DownloadModalState::default(),
            available_update: None,
            update_modal_phase: None,
            update_modal_tab: 0,
            update_modal_scroll: 0,
            update_modal_tab_hitboxes: [None, None],
            update_modal_close_hitbox: None,
            update_modal_preview_idx: 0,
            update_modal_preview_hitboxes:
                [None; crate::ui::update_modal::UPDATE_MODAL_PREVIEW_HITBOX_COUNT],
            update_modal_cleanup_copy_hitbox: None,
            update_modal_cleanup_copied_at: None,
            settings_hitboxes: Vec::new(),
            settings_dropdown: None,
            login_hitboxes: Vec::new(),
            terminal_video: TerminalVideoBoxState::default(),
            screen_area: None,
            update_status: None,
            update_progress: 0.0,
            is_checking_update: false,
            is_updating: false,
            update_completed_version: None,
            top_account_hitbox: None,
            top_whats_new_hitbox: None,
            yielded_fullscreen_window: None,
            should_quit: false,
            should_relaunch: false,
            auto_relaunch_at: None,
            deferred_auto_relaunch: false,
            quit_confirm_yes: false,
            mode_picker_lite: true,
            mode_picker_pending: false,
            update_modal_pending: false,
            mode_picker_hitboxes: [None, None],
            debug_mode: false,

            toast: None,
            ticker_step: 0,
            ticker_focus_started_at: Instant::now(),
            ticker_last_step_at: Instant::now(),

            picker: None,
            is_konsole: false,
            use_konsole_cell_iterm2: false,
            detected_protocol_type: ratatui_image::picker::ProtocolType::Halfblocks,
            protocol_switch_clear_needed: false,
            image_cache: HashMap::new(),
            image_cache_order: VecDeque::new(),
            raw_thumbs: HashMap::new(),
            raw_thumbs_order: VecDeque::new(),
            ambilight_cache: HashMap::new(),
            loading_thumbs: HashSet::new(),
            failed_thumbs: HashMap::new(),
            pending_thumb_requests: Vec::new(),
            kitty_flush_needed: false,
            comment_media_cache: HashMap::new(),
            loading_comment_media: HashSet::new(),
            pending_comment_media: Vec::new(),
            failed_comment_media: HashSet::new(),
        }
    }

    pub fn base_theme(&self) -> &'static ThemePalette {
        theme::get_theme(self.config.theme_index)
    }

    pub fn active_palette_for(&self, video_id: Option<&str>) -> ThemePalette {
        let base = self.base_theme();
        if self.config.ambilight_enabled {
            if let Some(id) = video_id {
                if let Some(pal) = self.ambilight_cache.get(id) {
                    return *pal;
                }
            }
        }
        *base
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub fn clear_expired_toast(&mut self) {
        if let Some((_, ts)) = &self.toast {
            if ts.elapsed().as_secs() >= 4 {
                self.toast = None;
            }
        }
    }

    pub fn is_lite_mode(&self) -> bool {
        self.config.ui_mode.is_lite()
    }

    pub fn open_update_modal(&mut self, info: UpdateInfo) {
        self.available_update = Some(info.clone());
        self.update_modal_phase = Some(UpdateModalPhase::Available { info });
        self.update_modal_tab = 0;
        self.update_modal_scroll = 0;
        self.update_modal_preview_idx = 0;
        self.overlay = ActiveOverlay::Update;
        self.kitty_flush_needed = true;
    }

    pub fn is_video_hidden_by_user(&self, v: &VideoItem) -> bool {
        if self.dismissed_video_ids.contains(&v.id)
            || self.dismissed_video_ids.contains(v.clean_id())
        {
            return true;
        }
        let id_key = crate::db::user::normalize_channel_mute_key(
            v.channel_id.as_deref(),
            v.display_uploader(),
        );
        let name_key = crate::db::user::normalize_channel_mute_key(None, v.display_uploader());
        self.muted_channel_keys.contains(&id_key)
            || (name_key != "name:" && self.muted_channel_keys.contains(&name_key))
    }

    pub fn is_channel_subscribed(&self, channel_id: Option<&str>, channel_name: &str) -> bool {
        if let Some(cid) = channel_id.map(str::trim).filter(|s| !s.is_empty()) {
            if self.subscribed_channel_ids.contains(cid) {
                return true;
            }
        }
        let name_low = channel_name.trim().to_ascii_lowercase();
        if !name_low.is_empty() {
            if let Some((_, subs)) = self
                .categories
                .iter()
                .find(|(c, _)| *c == Category::Subscriptions)
            {
                if subs.iter().any(|v| {
                    channel_id
                        .filter(|c| !c.is_empty())
                        .is_some_and(|cid| v.channel_id.as_deref() == Some(cid))
                        || v.display_uploader().to_ascii_lowercase() == name_low
                }) {
                    return true;
                }
            }
        }
        false
    }

    pub fn open_video_context_menu(&mut self, video: VideoItem, anchor_x: u16, anchor_y: u16) {
        self.music_context_menu = None;
        self.context_menu = Some(VideoContextMenuState {
            video,
            anchor_x,
            anchor_y,
            cursor: 0,
            rect: Rect::default(),
            hitboxes: Vec::new(),
        });
    }

    pub fn open_music_context_menu(
        &mut self,
        target: MusicContextTarget,
        anchor_x: u16,
        anchor_y: u16,
    ) {
        self.context_menu = None;
        self.music_context_menu = Some(MusicContextMenuState {
            target,
            anchor_x,
            anchor_y,
            cursor: 0,
            rect: Rect::default(),
            hitboxes: Vec::new(),
        });
    }

    /// Best known playback/progress timestamp (seconds) for a YouTube video (live mpv -> progress_map -> CW).
    pub fn video_share_timestamp_secs(&self, video_id: &str) -> Option<u64> {
        let clean = video_id.trim().trim_start_matches("RD");
        if self
            .active_playback_video_id
            .as_deref()
            .is_some_and(|id| id.trim().trim_start_matches("RD") == clean)
            && self.active_playback_pos >= crate::services::share::MIN_SHARE_TIMESTAMP_SECS as f64
        {
            return Some(self.active_playback_pos.floor() as u64);
        }
        if let Some(&(pos, _)) = self
            .progress_map
            .get(video_id)
            .or_else(|| self.progress_map.get(clean))
        {
            if pos >= crate::services::share::MIN_SHARE_TIMESTAMP_SECS as f64 {
                return Some(pos.floor() as u64);
            }
        }
        if let Some(meta) = self.continue_watching_meta.get(clean) {
            if meta.last_pos_secs >= crate::services::share::MIN_SHARE_TIMESTAMP_SECS as f64 {
                return Some(meta.last_pos_secs.floor() as u64);
            }
        }
        None
    }

    /// Best known live playback timestamp (seconds) for a YouTube Music track when it is currently playing.
    pub fn music_share_timestamp_secs(&self, video_id: &str) -> Option<u64> {
        let clean = video_id.trim().trim_start_matches("RD");
        if self
            .active_playback_video_id
            .as_deref()
            .is_some_and(|id| id.trim().trim_start_matches("RD") == clean)
            && self.active_playback_pos >= crate::services::share::MIN_SHARE_TIMESTAMP_SECS as f64
        {
            return Some(self.active_playback_pos.floor() as u64);
        }
        None
    }

    /// Open the Share & QR Code modal for `payload`, preserving any parent overlay (e.g. `MusicAlbum` or `Search`).
    pub fn open_share_modal(
        &mut self,
        payload: crate::services::share::SharePayload,
        initial_choice: crate::services::share::ShareUrlChoice,
    ) {
        let return_overlay = if self.overlay == ActiveOverlay::Share {
            self.share_modal.return_overlay
        } else if self.overlay != ActiveOverlay::None {
            Some(self.overlay)
        } else {
            None
        };
        let url = payload.url_for(initial_choice).to_string();
        let qr_lines = crate::services::remote::generate_terminal_qr(&url);
        self.share_modal = ShareModalState {
            payload: Some(payload),
            active_choice: initial_choice,
            qr_lines,
            return_overlay,
            hitboxes: Vec::new(),
        };
        self.context_menu = None;
        self.music_context_menu = None;
        self.terminal_video.context_menu = None;
        self.overlay = ActiveOverlay::Share;
        self.kitty_flush_needed = true;
    }

    /// Switch the active URL format inside the Share modal and regenerate its QR code immediately.
    pub fn set_share_modal_choice(&mut self, choice: crate::services::share::ShareUrlChoice) {
        if let Some(ref payload) = self.share_modal.payload {
            self.share_modal.active_choice = choice;
            let url = payload.url_for(choice);
            self.share_modal.qr_lines = crate::services::remote::generate_terminal_qr(url);
        }
    }

    /// Close the Share & QR Code modal and restore any parent overlay cleanly.
    pub fn close_share_modal(&mut self) {
        let ret = self
            .share_modal
            .return_overlay
            .take()
            .unwrap_or(ActiveOverlay::None);
        self.overlay = ret;
        self.kitty_flush_needed = true;
    }

    pub fn purge_hidden_videos(&mut self) {
        let dismissed = self.dismissed_video_ids.clone();
        let muted = self.muted_channel_keys.clone();
        let keep = |v: &VideoItem| -> bool {
            if dismissed.contains(&v.id) || dismissed.contains(v.clean_id()) {
                return false;
            }
            let k1 = crate::db::user::normalize_channel_mute_key(
                v.channel_id.as_deref(),
                v.display_uploader(),
            );
            let k2 = crate::db::user::normalize_channel_mute_key(None, v.display_uploader());
            !muted.contains(&k1) && (k2 == "name:" || !muted.contains(&k2))
        };
        for (cat, items) in &mut self.categories {
            if *cat == Category::Music {
                continue;
            }
            items.retain(keep);
        }
        self.shorts_suggested.retain(keep);
        self.shorts_subscribed.retain(keep);
        self.channel_videos.retain(keep);
        self.sync_active_shorts_list();
        for (i, (_, items)) in self.categories.iter().enumerate() {
            if items.is_empty() {
                self.category_cursors[i] = 0;
            } else if self.category_cursors[i] >= items.len() {
                self.category_cursors[i] = items.len() - 1;
            }
        }
        let active_filtered_len = self.current_filtered_videos().len();
        if active_filtered_len == 0 {
            self.category_cursors[self.active_category] = 0;
        } else if self.category_cursors[self.active_category] >= active_filtered_len {
            self.category_cursors[self.active_category] = active_filtered_len - 1;
        }
        if !self.channel_videos.is_empty() && self.channel_cursor >= self.channel_videos.len() {
            self.channel_cursor = self.channel_videos.len() - 1;
        }
    }

    /// True when Konsole is rendering inline bitmap placements (OSC 1337 or Sixel) that require
    /// an atomic synchronized screen clear on view/scroll/modal transitions to prevent ghosting.
    pub fn konsole_needs_clear_on_transition(&self) -> bool {
        if !self.is_konsole {
            return false;
        }
        if self.use_konsole_cell_iterm2 {
            return true;
        }
        self.picker.as_ref().is_some_and(|p| {
            matches!(
                p.protocol_type,
                ratatui_image::picker::ProtocolType::Iterm2
                    | ratatui_image::picker::ProtocolType::Sixel
            )
        })
    }

    pub fn open_post_update_welcome(&mut self, version_label: String, simple_notes: Vec<String>) {
        self.update_modal_phase = Some(UpdateModalPhase::PostUpdateWelcome {
            version_label,
            simple_notes,
        });
        self.update_modal_tab = 0;
        self.update_modal_scroll = 0;
        self.update_modal_preview_idx = 0;
        self.overlay = ActiveOverlay::Update;
        self.kitty_flush_needed = true;
    }

    pub fn close_update_modal(&mut self) {
        let was_restart_prompt = matches!(
            self.update_modal_phase,
            Some(UpdateModalPhase::RestartRequired { .. })
        );
        self.update_modal_phase = None;
        if was_restart_prompt {
            self.auto_relaunch_at = None;
            self.deferred_auto_relaunch = false;
        }
        if self.overlay == ActiveOverlay::Update {
            if self.mode_picker_pending {
                self.mode_picker_pending = false;
                self.mode_picker_lite = self.config.ui_mode.is_lite() || !self.config.ui_mode_chosen;
                self.overlay = ActiveOverlay::ModePicker;
            } else if self.update_modal_pending {
                self.update_modal_pending = false;
                if let Some(info) = self.available_update.clone() {
                    self.open_update_modal(info);
                    return;
                }
                self.overlay = ActiveOverlay::None;
            } else {
                self.overlay = ActiveOverlay::None;
            }
            self.kitty_flush_needed = true;
        }
    }

    /// Returns true if media playback, in-terminal video, offline downloads, interactive forms,
    /// or the Post-Update Welcome screen are active so hands-free auto-relaunch waits politely
    /// instead of interrupting the user.
    pub fn is_busy_for_auto_relaunch(&self) -> bool {
        self.active_playback_video_id.is_some()
            || self.has_live_ipc()
            || self.terminal_video.active
            || self.active_download.is_some()
            || !self.download_queue.is_empty()
            || !self.detail_comment_input.is_empty()
            || matches!(
                self.overlay,
                ActiveOverlay::Login
                    | ActiveOverlay::Proxy
                    | ActiveOverlay::Search
                    | ActiveOverlay::PlaylistPicker
                    | ActiveOverlay::Settings
                    | ActiveOverlay::Download
                    | ActiveOverlay::Cast
                    | ActiveOverlay::Remote
                    | ActiveOverlay::Share
            )
            || (self.overlay == ActiveOverlay::Update
                && matches!(
                    self.update_modal_phase,
                    Some(UpdateModalPhase::PostUpdateWelcome { .. })
                ))
    }

    pub fn dismiss_mode_picker(&mut self, toast: Option<String>) {
        self.overlay = ActiveOverlay::None;
        self.kitty_flush_needed = true;
        if self.update_modal_pending {
            self.update_modal_pending = false;
            if let Some(info) = self.available_update.clone() {
                self.open_update_modal(info);
                return;
            }
        }
        if let Some(msg) = toast {
            self.show_toast(msg);
        }
    }

    pub fn has_live_ipc(&self) -> bool {
        self.active_playback_video_id.is_some() && self.live_playback.cmd_tx.is_some()
    }

    /// True when an external visible video player window (`mpv`) is running or launching
    /// (excluding windowless Music Audio mode and embedded in-terminal video boxes).
    pub fn has_active_video_player(&self) -> bool {
        (self.has_live_ipc() || self.live_playback.player_pid.is_some())
            && self.music.active_audio_session_id != Some(self.active_session_id)
            && !self.terminal_video.active
    }

    pub fn send_player_cmd(&self, cmd: PlayerCommand) -> bool {
        if matches!(
            cmd,
            PlayerCommand::Stop
                | PlayerCommand::HotSwitchStream { .. }
                | PlayerCommand::SwitchAudioTrack { .. }
        ) {
            self.playback_observation.cancel();
        }
        if let Some(ref tx) = self.live_playback.cmd_tx {
            tx.send(cmd).is_ok()
        } else {
            false
        }
    }

    pub fn reset_live_playback(&mut self) {
        let pic = self.config.picture.active_grade();
        self.live_playback = LivePlaybackControlState {
            sub_visible: self.config.subtitles_enabled,
            pip_mode: self.config.auto_pip,
            ontop: self.config.auto_pip,
            fullscreen: self.config.auto_fullscreen && !self.config.auto_pip,
            brightness: pic.brightness,
            contrast: pic.contrast,
            saturation: pic.saturation,
            gamma: pic.gamma,
            hue: pic.hue,
            sharpness: pic.sharpness,
            ..Default::default()
        };
    }

    pub fn apply_live_ipc_event(&mut self, ev: LiveIpcEvent) {
        match ev {
            LiveIpcEvent::Paused(v) => self.live_playback.paused = v,
            LiveIpcEvent::Volume(v) => self.live_playback.volume = v,
            LiveIpcEvent::Muted(v) => self.live_playback.muted = v,
            LiveIpcEvent::Speed(v) => self.live_playback.speed = v,
            LiveIpcEvent::AudioId(v) => self.live_playback.active_aid = v,
            LiveIpcEvent::SubId(v) => self.live_playback.active_sid = v,
            LiveIpcEvent::SubVisible(v) => self.live_playback.sub_visible = v,
            LiveIpcEvent::SubDelay(s) => self.live_playback.sub_delay_ms = (s * 1000.0).round() as i32,
            LiveIpcEvent::AudioDelay(s) => {
                self.live_playback.audio_delay_ms = (s * 1000.0).round() as i32;
            }
            LiveIpcEvent::OnTop(v) => self.live_playback.ontop = v,
            LiveIpcEvent::LoopVideo(v) => self.live_playback.loop_video = v,
            LiveIpcEvent::Brightness(v) => {
                if !self.live_playback.picture_bypass {
                    self.live_playback.brightness = v;
                }
            }
            LiveIpcEvent::Contrast(v) => {
                if !self.live_playback.picture_bypass {
                    self.live_playback.contrast = v;
                }
            }
            LiveIpcEvent::Saturation(v) => {
                if !self.live_playback.picture_bypass {
                    self.live_playback.saturation = v;
                }
            }
            LiveIpcEvent::Gamma(v) => {
                if !self.live_playback.picture_bypass {
                    self.live_playback.gamma = v;
                }
            }
            LiveIpcEvent::Hue(v) => {
                if !self.live_playback.picture_bypass {
                    self.live_playback.hue = v;
                }
            }
            LiveIpcEvent::Sharpness(v) => {
                // When fused GLSL mastering shaders fold Picture EQ sharpness into RCAS (`eq_sharp`),
                // mpv's native `sharpen` property stays at 0 to avoid a redundant unsharp-mask pass.
                let fused_active = self.config.shader_mode != crate::config::VideoShaderMode::Off
                    && matches!(
                        self.config.effective_mastering().glsl_stage,
                        crate::config::GlslStageMode::Guided444
                            | crate::config::GlslStageMode::FullMastering
                    )
                    && crate::services::platform::detect_player_capabilities().has_shader_opts;
                if !self.live_playback.picture_bypass && !(fused_active && v == 0) {
                    self.live_playback.sharpness = v;
                }
            }
            LiveIpcEvent::VideoZoom(z) => self.live_playback.video_zoom = z,
            LiveIpcEvent::Panscan(p) => self.live_playback.panscan = p,
            LiveIpcEvent::AspectOverride(a) => self.live_playback.aspect_override = a,
            LiveIpcEvent::VideoRotate(deg) => self.live_playback.video_rotate = deg,
            LiveIpcEvent::MirrorX(m) => self.live_playback.mirror_x = m,
            LiveIpcEvent::Fullscreen(f) => {
                self.live_playback.fullscreen = f;
                if f {
                    self.live_playback.pip_mode = false;
                }
            }
            LiveIpcEvent::PitchCorrection(p) => self.live_playback.pitch_correction = p,
            LiveIpcEvent::AbLoopA(a) => self.live_playback.ab_loop_a = a,
            LiveIpcEvent::AbLoopB(b) => self.live_playback.ab_loop_b = b,
            LiveIpcEvent::CacheBytes(b) => self.live_playback.cache_bytes = b,
            LiveIpcEvent::LiveCacheTelemetry {
                cache_ahead_secs,
                seekable_end_secs,
            } => {
                self.live_playback.cache_ahead_secs = cache_ahead_secs;
                self.live_playback.seekable_end_secs = seekable_end_secs;
            }
            LiveIpcEvent::DroppedFrames(d) => self.live_playback.dropped_frames = d,
            LiveIpcEvent::PausedForCache(v) => {
                if v && !self.live_playback.paused_for_cache {
                    let pos = self.active_playback_pos;
                    self.live_playback
                        .telemetry_history
                        .push_event(pos, "STALL", "Rebuffering / paused for cache");
                }
                self.live_playback.paused_for_cache = v;
            }
            LiveIpcEvent::CacheSpeed(bps) => self.live_playback.cache_speed_bps = bps,
            LiveIpcEvent::BufferingPct(pct) => self.live_playback.buffering_pct = pct,
            LiveIpcEvent::VfFps(fps) => self.live_playback.estimated_vf_fps = fps,
            LiveIpcEvent::VideoBitrateBps(bps) => {
                self.live_playback.video_bitrate_kbps = bps / 1000.0;
            }
            LiveIpcEvent::AudioBitrateBps(bps) => {
                self.live_playback.audio_bitrate_kbps = bps / 1000.0;
            }
            LiveIpcEvent::AvSyncSecs(secs) => {
                self.live_playback.avsync_ms = secs * 1000.0;
            }
            LiveIpcEvent::HwdecCurrent(s) => self.live_playback.hwdec_current = s,
            LiveIpcEvent::VideoCodec(s) => self.live_playback.video_codec_live = s,
            LiveIpcEvent::VideoWidth(w) => self.live_playback.decoded_width = w,
            LiveIpcEvent::VideoHeight(h) => self.live_playback.decoded_height = h,
            LiveIpcEvent::ColorMatrix(m) => self.live_playback.colormatrix = m,
            LiveIpcEvent::HdrSigPeak(p) => self.live_playback.hdr_sig_peak = p,
            LiveIpcEvent::DelayedFrames(d) => self.live_playback.delayed_frames = d,
            LiveIpcEvent::AudioSampleRate(sr) => self.live_playback.audio_samplerate = sr,
            LiveIpcEvent::AudioChannels(ch) => self.live_playback.audio_channels = ch,
            LiveIpcEvent::Tracks { audio, sub } => {
                if let Some(sel) = audio.iter().find(|t| t.selected) {
                    self.live_playback.active_aid = Some(sel.id);
                }
                if let Some(sel) = sub.iter().find(|t| t.selected) {
                    self.live_playback.active_sid = Some(sel.id);
                }
                self.live_playback.audio_tracks = audio;
                self.live_playback.sub_tracks = sub;
            }
        }
        self.record_telemetry_sample_if_due();
    }

    /// Live playback position smoothly interpolated between IPC ticks for karaoke sync.
    pub fn effective_playback_pos_secs(&self) -> f64 {
        let base = self.active_playback_pos.max(0.0);
        if !self.has_live_ipc()
            || self.live_playback.paused
            || self.live_playback.paused_for_cache
        {
            return base;
        }
        let Some(ts) = self.active_playback_synced_at else {
            return base;
        };
        let speed = self.live_playback.speed.clamp(0.25, 4.0);
        let delta = (ts.elapsed().as_secs_f64() * speed).min(0.6);
        let pos = base + delta;
        if self.active_playback_dur > 0.0 {
            pos.min(self.active_playback_dur)
        } else {
            pos
        }
    }

    pub fn log_studio_event(&mut self, kind: &'static str, summary: impl Into<String>) {
        let summary_str = summary.into();
        if kind == "ERR" {
            crate::services::diagnostics::log_error(kind, &summary_str);
        } else if kind == "WARN" {
            crate::services::diagnostics::log_warn(kind, &summary_str);
        } else {
            crate::services::diagnostics::log_info(kind, &summary_str);
        }
        self.live_playback
            .telemetry_history
            .push_event(self.active_playback_pos, kind, summary_str);
    }

    /// Store a resolved stream ladder under both raw and `RD`-stripped keys while keeping
    /// the in-memory cache strictly bounded (max 64 entries, evicting oldest down to 48).
    pub fn cache_stream_ladder(&mut self, video_id: &str, ladder: ResolvedStreamLadder) {
        let clean = video_id.trim_start_matches("RD").to_string();
        self.stream_ladder_cache
            .insert(video_id.to_string(), ladder.clone());
        self.stream_ladder_cache.insert(clean, ladder);
        if self.stream_ladder_cache.len() > 64 {
            let mut entries: Vec<(String, i64)> = self
                .stream_ladder_cache
                .iter()
                .map(|(k, v)| (k.clone(), v.resolved_at_unix))
                .collect();
            entries.sort_by_key(|(_, ts)| *ts);
            let remove_n = entries.len().saturating_sub(48);
            for (k, _) in entries.into_iter().take(remove_n) {
                self.stream_ladder_cache.remove(&k);
            }
        }
    }

    /// Debounced focused-card stream-ladder prefetch (750 ms settle, single in-flight cap).
    /// Skips UltraSaver mode, active overlays, active playback, livestreams, and already-fresh entries.
    pub fn poll_focused_stream_prefetch(
        &mut self,
        now: Instant,
        now_unix: i64,
    ) -> Option<String> {
        if self.config.network_mode == crate::config::NetworkMode::UltraSaver
            || self.overlay != ActiveOverlay::None
            || self.prefetch_in_flight.is_some()
            || self.has_live_ipc()
        {
            return None;
        }

        let focused = match self.screen {
            Screen::Home => {
                let is_non_video_tab = self
                    .categories
                    .get(self.active_category)
                    .is_some_and(|(cat, _)| *cat == Category::Music);
                if is_non_video_tab {
                    None
                } else {
                    self.current_home_video()
                }
            }
            Screen::Channel => self.channel_videos.get(self.channel_cursor).cloned(),
            Screen::Detail => None,
        };

        let Some(video) = focused else {
            self.prefetch_focus_candidate = None;
            return None;
        };
        if video.id.is_empty() || video.is_live_stream() {
            self.prefetch_focus_candidate = None;
            return None;
        }
        let clean_id = video.clean_id().to_string();
        let already_fresh = self
            .stream_ladder_cache
            .get(&video.id)
            .or_else(|| self.stream_ladder_cache.get(&clean_id))
            .is_some_and(|l| l.is_fresh(now_unix));
        let in_cooldown = self
            .prefetch_cooldown
            .get(&clean_id)
            .is_some_and(|&ts| now_unix.saturating_sub(ts) < 300);
        if already_fresh || in_cooldown {
            self.prefetch_focus_candidate = None;
            return None;
        }

        match &self.prefetch_focus_candidate {
            Some((prev_id, settled_at)) if prev_id == &video.id => {
                if now.saturating_duration_since(*settled_at) >= Duration::from_millis(750) {
                    self.prefetch_in_flight = Some(video.id.clone());
                    self.prefetch_focus_candidate = None;
                    self.prefetch_cooldown.insert(clean_id, now_unix);
                    if self.prefetch_cooldown.len() > 64 {
                        self.prefetch_cooldown
                            .retain(|_, &mut ts| now_unix.saturating_sub(ts) < 300);
                    }
                    return Some(video.id);
                }
                None
            }
            _ => {
                self.prefetch_focus_candidate = Some((video.id, now));
                None
            }
        }
    }

    pub fn record_telemetry_sample_if_due(&mut self) {
        if !self.has_live_ipc() {
            return;
        }
        let due = self
            .live_playback
            .telemetry_history
            .last_sampled_at
            .map(|t| t.elapsed() >= Duration::from_millis(900))
            .unwrap_or(true);
        if !due {
            return;
        }
        let net_kbps = (self.live_playback.cache_speed_bps as f64 * 8.0) / 1000.0;
        let vid_kbps = if self.live_playback.video_bitrate_kbps > 0.0 {
            self.live_playback.video_bitrate_kbps
        } else {
            self.live_playback.current_stream_tbr_kbps
        };
        let ahead = self.live_playback.cache_ahead_secs;
        let fps = self.live_playback.estimated_vf_fps;
        let avsync = self.live_playback.avsync_ms;
        let lag = if self.live_playback.is_live_stream {
            self.live_playback.live_edge_lag_secs(self.active_playback_pos)
        } else {
            0.0
        };
        let stalled = self.live_playback.paused_for_cache;
        self.live_playback.telemetry_history.push_sample(
            net_kbps,
            vid_kbps,
            ahead,
            fps,
            avsync,
            lag,
            stalled,
        );
        self.live_playback.telemetry_history.last_sampled_at = Some(Instant::now());
    }

    /// Pick matching audio track ID from live `mpv` `track-list` for Original vs. Dubbed audio.
    pub fn find_audio_track_for_dub(&self, want_dub: bool) -> Option<i64> {
        let tracks = &self.live_playback.audio_tracks;
        if tracks.len() < 2 {
            return None;
        }
        if want_dub {
            let pref_lang = self.config.dub_lang.to_lowercase();
            tracks
                .iter()
                .find(|t| {
                    t.is_dubbed
                        && t.lang
                            .as_deref()
                            .map(|l| l.to_lowercase().starts_with(&pref_lang))
                            .unwrap_or(false)
                })
                .or_else(|| tracks.iter().find(|t| t.is_dubbed))
                .or_else(|| {
                    tracks.iter().find(|t| {
                        t.lang
                            .as_deref()
                            .map(|l| l.to_lowercase().starts_with(&pref_lang))
                            .unwrap_or(false)
                    })
                })
                .map(|t| t.id)
        } else {
            tracks
                .iter()
                .find(|t| t.is_original && !t.is_dubbed)
                .or_else(|| tracks.iter().find(|t| !t.is_dubbed))
                .map(|t| t.id)
        }
    }

    #[allow(dead_code)]
    pub fn active_cursor(&self) -> usize {
        self.category_cursors[self.active_category]
    }

    pub fn active_shorts_feed_key(&self) -> &'static str {
        self.shorts_source.feed_key()
    }

    pub fn active_feed_key_for(&self, cat: Category) -> &'static str {
        if cat == Category::Shorts {
            self.active_shorts_feed_key()
        } else {
            cat.feed_key()
        }
    }

    pub fn sync_active_shorts_list(&mut self) {
        let items = match self.shorts_source {
            ShortsSource::Suggested => self.shorts_suggested.clone(),
            ShortsSource::Subscribed => self.shorts_subscribed.clone(),
        };
        if let Some(idx) = self
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Shorts)
        {
            let new_len = items.len();
            self.categories[idx].1 = items;
            if self.category_cursors[idx] >= new_len {
                self.category_cursors[idx] = new_len.saturating_sub(1);
            }
            if self.grid_scroll_rows[idx] >= new_len {
                self.grid_scroll_rows[idx] = 0;
            }
        }
    }

    /// Sorted list of `(video_id, file_path)` for downloaded files present on disk.
    pub fn offline_library_entries(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .offline_paths
            .iter()
            .filter(|(_, p)| std::path::Path::new(p).exists())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    /// Currently live streams from the user's Subscriptions feed, sorted by live viewer count descending.
    pub fn live_subscriptions(&self) -> Vec<VideoItem> {
        let Some((_, list)) = self
            .categories
            .iter()
            .find(|(c, _)| *c == Category::Subscriptions)
        else {
            return Vec::new();
        };
        let mut live: Vec<VideoItem> = list
            .iter()
            .filter(|v| v.is_live_stream())
            .cloned()
            .collect();
        live.sort_by_key(|v| std::cmp::Reverse(v.view_count.unwrap_or(0)));
        live
    }

    /// Returns `(all, videos, shorts)` counts for the raw Watch History shelf.
    pub fn history_subtab_counts(&self) -> (usize, usize, usize) {
        let Some((_, list)) = self
            .categories
            .iter()
            .find(|(c, _)| *c == Category::History)
        else {
            return (0, 0, 0);
        };
        let total = list.len();
        let shorts = list.iter().filter(|v| v.is_shorts()).count();
        let videos = total.saturating_sub(shorts);
        (total, videos, shorts)
    }

    /// Switch the Watch History subtab and reset cursor/scroll cleanly so selection stays in bounds.
    pub fn set_history_filter(&mut self, filter: HistoryFilter) {
        self.history_filter = filter;
        if let Some(hist_idx) = self
            .categories
            .iter()
            .position(|(c, _)| *c == Category::History)
        {
            if hist_idx < self.category_cursors.len() {
                self.category_cursors[hist_idx] = 0;
            }
            if hist_idx < self.grid_scroll_rows.len() {
                self.grid_scroll_rows[hist_idx] = 0;
            }
        }
    }

    pub fn current_filtered_videos(&self) -> Vec<VideoItem> {
        let (cat, raw_list) = if self.active_category < self.categories.len() {
            (self.categories[self.active_category].0, &self.categories[self.active_category].1)
        } else {
            return Vec::new();
        };

        if cat == Category::ContinueWatching && self.sort_order == SortOrder::Default {
            return raw_list.clone();
        }

        let hide_subs_live = cat == Category::Subscriptions
            && raw_list.iter().any(|v| v.is_live_stream())
            && raw_list.iter().any(|v| !v.is_live_stream());

        let mut filtered: Vec<VideoItem> = raw_list
            .iter()
            .filter(|v| {
                if hide_subs_live && v.is_live_stream() {
                    return false;
                }
                if cat == Category::Recommended
                    && (self.is_video_watched(&v.id)
                        || v.is_shorts()
                        || (!self.config.show_members_only_videos && v.is_members_only))
                {
                    return false;
                }
                if cat == Category::Shorts {
                    return true;
                }
                if cat == Category::History && self.history_filter != HistoryFilter::All {
                    return self.history_filter.matches(v);
                }
                match self.content_filter {
                    ContentFilter::All => true,
                    ContentFilter::Longform => v.duration.map(|d| d >= 300).unwrap_or(true),
                    ContentFilter::Shorts => v.duration.map(|d| d <= 60).unwrap_or(false),
                }
            })
            .cloned()
            .collect();

        match self.sort_order {
            SortOrder::Default => {}
            SortOrder::Newest => filtered.sort_by_key(|a| std::cmp::Reverse(a.timestamp)),
            SortOrder::DurationLongest => filtered.sort_by_key(|a| std::cmp::Reverse(a.duration)),
            SortOrder::DurationShortest => filtered.sort_by_key(|a| a.duration),
            SortOrder::ChannelAZ => filtered.sort_by(|a, b| {
                a.display_uploader()
                    .to_lowercase()
                    .cmp(&b.display_uploader().to_lowercase())
            }),
        }
        filtered
    }

    pub fn is_video_watched(&self, video_id: &str) -> bool {
        let clean = video_id.trim_start_matches("RD");
        self.watched_ids.contains(video_id) || self.watched_ids.contains(clean)
    }

    pub fn prune_watched_from_recommended(&mut self) {
        let watched = self.watched_ids.clone();
        if let Some(idx) = self
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Recommended)
        {
            self.categories[idx]
                .1
                .retain(|v| !v.is_shorts() && !watched.contains(&v.id) && !watched.contains(v.clean_id()));
            let new_len = self.categories[idx].1.len();
            if self.category_cursors[idx] >= new_len {
                self.category_cursors[idx] = new_len.saturating_sub(1);
            }
        }
    }

    pub fn mark_video_watched(&mut self, video: &VideoItem) {
        let clean = video.clean_id().to_string();
        self.watched_ids.insert(video.id.clone());
        self.watched_ids.insert(clean.clone());

        if let Some((_, hist)) = self
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::History)
        {
            hist.retain(|v| v.clean_id() != clean);
            hist.insert(0, video.clone());
        }

        self.prune_watched_from_recommended();
    }

    pub fn is_in_continue_watching(&self, video_id: &str) -> bool {
        let clean = video_id.trim_start_matches("RD");
        self.continue_watching_meta.contains_key(clean)
            || self
                .categories
                .iter()
                .find(|(c, _)| *c == Category::ContinueWatching)
                .map(|(_, list)| list.iter().any(|v| v.clean_id() == clean))
                .unwrap_or(false)
    }

    pub fn current_home_video(&self) -> Option<VideoItem> {
        let list = self.current_filtered_videos();
        let idx = self.category_cursors[self.active_category].min(list.len().saturating_sub(1));
        list.get(idx).cloned()
    }

    pub fn reset_ticker(&mut self) {
        let now = Instant::now();
        self.ticker_step = 0;
        self.ticker_focus_started_at = now;
        self.ticker_last_step_at = now;
    }

    /// Related items helper (retained for tests / up-next resolution).
    #[allow(dead_code)]
    pub fn detail_related_entries(&self) -> Vec<(&'static str, VideoItem)> {
        let Some(ref cur) = self.detail_video else {
            return Vec::new();
        };
        let cur_id = cur.clean_id();
        let cur_uploader = cur.display_uploader();
        let mut seen = HashSet::new();
        seen.insert(cur_id.to_string());
        let mut out = Vec::new();

        if let Some((_, cw_items)) = self
            .categories
            .iter()
            .find(|(c, _)| *c == Category::ContinueWatching)
        {
            for v in cw_items {
                if seen.insert(v.clean_id().to_string()) {
                    out.push(("QUEUE", v.clone()));
                    if out.len() >= 3 {
                        break;
                    }
                }
            }
        }

        for v in self.all_known_videos() {
            let same_cid = cur.channel_id.is_some() && v.channel_id == cur.channel_id;
            let same_up = !cur_uploader.eq_ignore_ascii_case("Unknown")
                && v.display_uploader().eq_ignore_ascii_case(cur_uploader);
            if (same_cid || same_up) && seen.insert(v.clean_id().to_string()) {
                out.push(("CH", v));
                if out.len() >= 8 {
                    break;
                }
            }
        }
        out
    }

    pub fn same_creator_videos(&self, video: &VideoItem, limit: usize) -> Vec<VideoItem> {
        let cur_id = video.clean_id();
        let cur_uploader = video.display_uploader();
        let mut seen = HashSet::new();
        seen.insert(cur_id.to_string());
        let mut out = Vec::new();
        for v in self.all_known_videos() {
            let same_cid = video.channel_id.is_some() && v.channel_id == video.channel_id;
            let same_up = !cur_uploader.eq_ignore_ascii_case("Unknown")
                && v.display_uploader().eq_ignore_ascii_case(cur_uploader);
            if (same_cid || same_up) && seen.insert(v.clean_id().to_string()) {
                out.push(v);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    pub fn detail_up_next_videos(&self, limit: usize) -> Vec<VideoItem> {
        self.detail_related_entries()
            .into_iter()
            .map(|(_, v)| v)
            .take(limit)
            .collect()
    }

    pub fn build_comment_tree(&self) -> Vec<CommentTreeRow> {
        if self.detail_comments.is_empty() {
            return Vec::new();
        }
        let mut root_indices: Vec<usize> = (0..self.detail_comments.len()).collect();
        if self.detail_comment_sort == CommentSort::Newest {
            root_indices.sort_by_key(|&idx| {
                let c = &self.detail_comments[idx];
                (usize::from(!c.is_self), comment_age_rank(&c.published_text), idx)
            });
        }

        let mut rows = Vec::new();
        for r_idx in root_indices {
            let root = &self.detail_comments[r_idx];
            let has_root_children = !root.replies.is_empty()
                || root.reply_count > 0
                || root.replies_continuation.is_some();
            let root_child_cnt = subtree_descendant_count(&root.replies, root.reply_count);
            rows.push(CommentTreeRow {
                comment: root.clone(),
                depth: 0,
                parent_id: None,
                root_id: root.id.clone(),
                root_idx: r_idx,
                is_last_sibling: false,
                rail_active: Vec::new(),
                has_children: has_root_children,
                child_count: root_child_cnt,
                collapsed: !root.replies_expanded,
            });
            if !root.replies_expanded || root.replies.is_empty() {
                continue;
            }

            let children_map = build_reply_adjacency(&root.replies);
            let direct_children = &children_map.root_children;
            for (pos, &child_i) in direct_children.iter().enumerate() {
                let is_last = pos + 1 == direct_children.len();
                push_reply_subtree(
                    &root.replies,
                    &children_map.by_reply,
                    child_i,
                    root.id.clone(),
                    root.id.clone(),
                    r_idx,
                    1,
                    is_last,
                    Vec::new(),
                    &self.detail_comment_collapsed,
                    &mut rows,
                );
            }
        }
        rows
    }

    pub fn insert_comment_reply(
        &mut self,
        root_id: &str,
        parent_id: &str,
        mut reply: VideoComment,
    ) -> bool {
        reply.parent_id = Some(parent_id.to_string());
        self.detail_comment_collapsed.remove(root_id);
        self.detail_comment_collapsed.remove(parent_id);
        if let Some(root) = self.detail_comments.iter_mut().find(|c| c.id == root_id) {
            root.replies_expanded = true;
            root.reply_count = root.reply_count.saturating_add(1);
            if parent_id == root_id {
                root.replies.insert(0, reply);
            } else if let Some(pos) = root.replies.iter().position(|r| r.id == parent_id) {
                root.replies.insert(pos + 1, reply);
            } else {
                root.replies.push(reply);
            }
            return true;
        }
        false
    }

    pub fn active_selected_video(&self) -> Option<VideoItem> {
        if self.overlay == ActiveOverlay::Search {
            let combined = self.combined_search_items();
            return combined.get(self.search_cursor).cloned();
        }
        match self.screen {
            Screen::Detail => self.detail_video.clone(),
            Screen::Channel => self.channel_videos.get(self.channel_cursor).cloned(),
            Screen::Home => self.current_home_video(),
        }
    }

    pub fn abort_search_tasks(&mut self) {
        if let Some(h) = self.search_local_task.take() {
            h.abort();
        }
        if let Some(h) = self.search_suggest_task.take() {
            h.abort();
        }
        if let Some(h) = self.search_remote_task.take() {
            h.abort();
        }
    }

    /// Record a Search Studio text edit without running synchronous SQLite or network work.
    /// The main event loop executes local cache search (120ms), autocomplete suggestions (240ms),
    /// and remote InnerTube search (350ms) only after typing pauses.
    pub fn schedule_debounced_search(&mut self) {
        self.abort_search_tasks();
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_continuation = None;
        self.search_cursor = 0;
        self.search_last_typed = Some(Instant::now());
        self.search_pending_local = true;

        if self.search_query.trim().is_empty() {
            self.search_results.clear();
            self.search_shorts.clear();
            self.search_channels.clear();
            self.search_did_you_mean = None;
            self.search_estimated_results = None;
            self.search_latency_ms = None;
            self.search_last_executed_query.clear();
            self.search_suggestions.clear();
            self.search_pending_suggest = false;
            self.search_pending_remote = false;
            self.is_searching_remote = false;
            self.kitty_flush_needed = true;
        } else {
            let wants_remote = matches!(self.search_scope, SearchScope::All | SearchScope::LiveYt);
            self.search_pending_suggest = wants_remote;
            self.search_pending_remote = wants_remote;
            self.is_searching_remote = false;
        }
    }

    pub fn combined_search_items(&self) -> Vec<VideoItem> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let parsed = parse_search_query(&self.search_query);
        let eff_type = parsed.force_type.unwrap_or(self.search_type_filter);
        let query_wants_shorts = eff_type == SearchTypeFilter::Shorts
            || parsed
                .tokens
                .iter()
                .any(|t| t == "short" || t == "shorts");
        let q_joined = parsed.tokens.join(" ");

        let sub_items: Vec<&VideoItem> = self
            .categories
            .iter()
            .find(|(c, _)| *c == Category::Subscriptions)
            .map(|(_, list)| list.iter().collect())
            .unwrap_or_default();
        let sub_uploaders: HashSet<String> = sub_items
            .iter()
            .map(|v| v.display_uploader().to_lowercase())
            .collect();

        let mut pool: Vec<VideoItem> = Vec::new();
        let mut seen = HashSet::new();
        let mut push_dedupe = |v: &VideoItem| {
            let cid = v.clean_id().to_string();
            if seen.insert(cid) {
                pool.push(v.clone());
            }
        };

        match self.search_scope {
            SearchScope::All => {
                for v in &self.search_results {
                    push_dedupe(v);
                }
                if eff_type == SearchTypeFilter::Shorts
                    || query_wants_shorts
                    || self.search_results.len() < 8
                {
                    for v in &self.search_shorts {
                        push_dedupe(v);
                    }
                }
                for v in &self.search_local_results {
                    push_dedupe(v);
                }
            }
            SearchScope::LiveYt => {
                for v in &self.search_results {
                    push_dedupe(v);
                }
                if eff_type == SearchTypeFilter::Shorts || query_wants_shorts {
                    for v in &self.search_shorts {
                        push_dedupe(v);
                    }
                }
            }
            SearchScope::Subscribed => {
                for v in sub_items.into_iter().chain(self.shorts_subscribed.iter()) {
                    if parsed.tokens.is_empty() || video_matches_parsed(v, &parsed) {
                        push_dedupe(v);
                    }
                }
            }
            SearchScope::Cached => {
                for v in &self.search_local_results {
                    if parsed.tokens.is_empty() || video_matches_parsed(v, &parsed) {
                        push_dedupe(v);
                    }
                }
            }
        }

        // Apply Search filters + inline operator constraints
        let min_ts = self.search_date_filter.min_timestamp(now);
        let hide_watched = self.search_hide_watched || parsed.only_unwatched;
        pool.retain(|v| {
            if hide_watched && self.is_video_watched(&v.id) {
                return false;
            }
            match eff_type {
                SearchTypeFilter::All => {}
                SearchTypeFilter::Videos => {
                    if v.is_shorts() {
                        return false;
                    }
                }
                SearchTypeFilter::Shorts => {
                    if !v.is_shorts() {
                        return false;
                    }
                }
                SearchTypeFilter::Live => {
                    if !v.is_live_stream() {
                        return false;
                    }
                }
            }
            if parsed.only_live && !v.is_live_stream() {
                return false;
            }
            if !parsed.exact_phrases.is_empty() {
                let hay = format!(
                    "{} {} {}",
                    v.title,
                    v.display_uploader(),
                    v.search_snippet.as_deref().unwrap_or("")
                )
                .to_lowercase();
                if !parsed.exact_phrases.iter().all(|p| hay.contains(p)) {
                    return false;
                }
            }
            if !parsed.excluded_terms.is_empty() {
                let hay = format!("{} {}", v.title, v.display_uploader()).to_lowercase();
                if parsed.excluded_terms.iter().any(|ex| hay.contains(ex)) {
                    return false;
                }
            }
            if let Some(ref ch_req) = parsed.channel_filter {
                if !v.display_uploader().to_lowercase().contains(ch_req) {
                    return false;
                }
            }
            if !self.search_duration_filter.matches(v.duration) {
                return false;
            }
            if let Some(cutoff) = min_ts {
                if let Some(ts) = v.timestamp {
                    if ts < cutoff {
                        return false;
                    }
                }
            }
            true
        });

        // Score with Hybrid Reciprocal Rank Fusion (YouTube rank + text/fuzzy/quality priors)
        let matcher = SkimMatcherV2::default();
        let mut scored: Vec<(i64, VideoItem)> = pool
            .into_iter()
            .map(|v| {
                let s = search_relevance_score(
                    &v,
                    &q_joined,
                    &parsed,
                    &sub_uploaders,
                    &self.progress_map,
                    query_wants_shorts,
                    &matcher,
                    now,
                );
                (s, v)
            })
            .collect();

        match self.search_sort_order {
            SearchSortOrder::Relevance => {
                scored.sort_by(|a, b| {
                    b.0.cmp(&a.0).then_with(|| {
                        a.1.yt_rank
                            .unwrap_or(usize::MAX)
                            .cmp(&b.1.yt_rank.unwrap_or(usize::MAX))
                    })
                });
            }
            SearchSortOrder::Newest => {
                scored.sort_by(|a, b| {
                    b.1.timestamp
                        .unwrap_or(0)
                        .cmp(&a.1.timestamp.unwrap_or(0))
                        .then_with(|| b.0.cmp(&a.0))
                });
            }
            SearchSortOrder::Views => {
                scored.sort_by(|a, b| {
                    b.1.view_count
                        .unwrap_or(0)
                        .cmp(&a.1.view_count.unwrap_or(0))
                        .then_with(|| b.0.cmp(&a.0))
                });
            }
            SearchSortOrder::Duration => {
                scored.sort_by(|a, b| {
                    b.1.duration
                        .unwrap_or(0)
                        .cmp(&a.1.duration.unwrap_or(0))
                        .then_with(|| b.0.cmp(&a.0))
                });
            }
        }

        scored.into_iter().map(|(_, v)| v).collect()
    }

    pub fn push_search_history(&mut self, query: &str) {
        let q = query.trim().to_string();
        if q.len() < 2 {
            return;
        }
        self.search_history.retain(|h| !h.eq_ignore_ascii_case(&q));
        self.search_history.insert(0, q);
        self.search_history.truncate(8);
    }

    pub fn search_params_token(&self) -> Option<String> {
        let parsed = parse_search_query(&self.search_query);
        let eff_type = parsed.force_type.unwrap_or(self.search_type_filter);
        let sort_code = match self.search_sort_order {
            SearchSortOrder::Relevance => 0,
            SearchSortOrder::Newest => 2,
            SearchSortOrder::Views => 3,
            SearchSortOrder::Duration => 0,
        };
        let date_code = match self.search_date_filter {
            SearchDateFilter::Any => 0,
            SearchDateFilter::Hour => 1,
            SearchDateFilter::Today => 2,
            SearchDateFilter::Week => 3,
            SearchDateFilter::Month => 4,
            SearchDateFilter::Year => 5,
        };
        let dur_code = match self.search_duration_filter {
            SearchDurationFilter::Any => 0,
            SearchDurationFilter::Short => 1,
            SearchDurationFilter::Medium => 3,
            SearchDurationFilter::Long => 2,
        };
        let videos_only = eff_type == SearchTypeFilter::Videos;
        let is_live = eff_type == SearchTypeFilter::Live || parsed.only_live;
        let is_4k = self.search_hd_4k_only || parsed.only_4k;
        let is_hd = parsed.only_hd;
        crate::api::innertube::encode_search_params_ex(
            sort_code,
            date_code,
            dur_code,
            videos_only,
            is_hd,
            is_4k,
            is_live,
        )
    }

    pub fn all_known_videos(&self) -> Vec<VideoItem> {
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for (_, items) in &self.categories {
            for v in items {
                if seen.insert(v.id.clone()) {
                    all.push(v.clone());
                }
            }
        }
        for v in self.shorts_suggested.iter().chain(self.shorts_subscribed.iter()) {
            if seen.insert(v.id.clone()) {
                all.push(v.clone());
            }
        }
        all
    }

    pub fn insert_loaded_thumbnail(
        &mut self,
        video_id: String,
        img: image::DynamicImage,
    ) {
        self.loading_thumbs.remove(&video_id);
        self.failed_thumbs.remove(&video_id);

        let ambi = extract_ambilight_palette(&img, self.base_theme());
        self.ambilight_cache.insert(video_id.clone(), ambi);
        if self.raw_thumbs.contains_key(&video_id) {
            if let Some(pos) = self.raw_thumbs_order.iter().position(|x| x == &video_id) {
                self.raw_thumbs_order.remove(pos);
            }
        } else if self.raw_thumbs.len() >= 240 {
            for _ in 0..40 {
                if let Some(evicted) = self.raw_thumbs_order.pop_front() {
                    self.raw_thumbs.remove(&evicted);
                    self.image_cache.retain(|(id, _, _), _| id != &evicted);
                    self.image_cache_order.retain(|(id, _, _)| id != &evicted);
                } else {
                    break;
                }
            }
        }
        self.raw_thumbs_order.push_back(video_id.clone());
        self.raw_thumbs.insert(video_id.clone(), img);
        self.image_cache.retain(|(id, _, _), _| id != &video_id);
        self.image_cache_order.retain(|(id, _, _)| id != &video_id);
    }

    pub fn queue_thumb_if_needed(&mut self, id: &str, url: &str) {
        self.queue_thumb_with_priority(id, url, ThumbPriority::Visible);
    }

    pub fn queue_comment_media(&mut self, key: &str, url: &str) {
        if key.is_empty()
            || url.is_empty()
            || self.comment_media_cache.contains_key(key)
            || self.loading_comment_media.contains(key)
            || self.failed_comment_media.contains(key)
            || self.pending_comment_media.iter().any(|(k, _)| k == key)
        {
            return;
        }
        self.pending_comment_media
            .push((key.to_string(), url.to_string()));
    }

    pub fn queue_thumb_with_priority(&mut self, id: &str, url: &str, priority: ThumbPriority) {
        if id.is_empty() || self.raw_thumbs.contains_key(id) || self.loading_thumbs.contains(id) {
            return;
        }
        if let Some(fail) = self.failed_thumbs.get(id) {
            if fail.attempts >= 3 || Instant::now() < fail.next_retry_at {
                return;
            }
        }
        if let Some(existing) = self
            .pending_thumb_requests
            .iter_mut()
            .find(|req| req.video_id == id)
        {
            if priority < existing.priority {
                existing.priority = priority;
            }
            if existing.url.is_empty() && !url.is_empty() {
                existing.url = url.to_string();
            }
            return;
        }
        self.pending_thumb_requests.push(ThumbRequest {
            video_id: id.to_string(),
            url: url.to_string(),
            priority,
        });
    }

    pub fn is_thumb_failed(&self, id: &str) -> bool {
        !self.raw_thumbs.contains_key(id)
            && !self.loading_thumbs.contains(id)
            && self
                .failed_thumbs
                .get(id)
                .map(|f| f.attempts >= 3)
                .unwrap_or(false)
    }

    pub fn retry_failed_thumbs(&mut self) {
        self.failed_thumbs.clear();
    }

    pub async fn sync_calendar_tz(&mut self, pool: &sqlx::SqlitePool) {
        self.calendar_tz_offset = local_tz_offset_secs(pool).await;
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.calendar_bounds = compute_week_bounds(now_unix, self.calendar_tz_offset, 0);
        if let Some(today) = self.calendar_bounds.today_day_idx {
            self.calendar_day_cursor = today;
        }
    }
}

fn video_matches_parsed(v: &VideoItem, parsed: &ParsedSearchQuery) -> bool {
    let title_l = v.title.to_lowercase();
    let up_l = v.display_uploader().to_lowercase();
    if let Some(ref ch) = parsed.channel_filter {
        if !up_l.contains(ch) {
            return false;
        }
    }
    if parsed
        .excluded_terms
        .iter()
        .any(|ex| title_l.contains(ex) || up_l.contains(ex))
    {
        return false;
    }
    if parsed.tokens.is_empty() {
        return true;
    }
    parsed
        .tokens
        .iter()
        .all(|t| title_l.contains(t.as_str()) || up_l.contains(t.as_str()))
}

#[allow(clippy::too_many_arguments)]
fn search_relevance_score(
    v: &VideoItem,
    q_joined: &str,
    parsed: &ParsedSearchQuery,
    sub_uploaders: &HashSet<String>,
    progress_map: &HashMap<String, (f64, f64)>,
    query_wants_shorts: bool,
    matcher: &SkimMatcherV2,
    now_unix: i64,
) -> i64 {
    // 1. Preserve YouTube's ML Search ranking order via smooth Reciprocal Rank prior
    let yt_rank_prior = v
        .yt_rank
        .map(|r| (180.0 / (1.0 + 0.14 * r as f64)).round() as i64)
        .unwrap_or(0);

    if q_joined.is_empty() && parsed.channel_filter.is_none() && parsed.exact_phrases.is_empty() {
        let rec = v.timestamp.unwrap_or(0) / 86_400;
        let views = v.view_count.unwrap_or(0).min(10_000_000) as i64 / 50_000;
        return yt_rank_prior + rec + views;
    }

    let title_l = v.title.to_lowercase();
    let up_l = v.display_uploader().to_lowercase();
    let mut score = yt_rank_prior;

    if !q_joined.is_empty() {
        if title_l.contains(q_joined) {
            score += 65;
            if title_l.starts_with(q_joined) {
                score += 18;
            }
        }
        if up_l == q_joined {
            score += 55;
        } else if up_l.contains(q_joined) {
            score += 32;
        }
        if let Some(fuzzy) = matcher.fuzzy_match(&title_l, q_joined) {
            score += (fuzzy / 4).clamp(0, 42);
        }
    }

    for phrase in &parsed.exact_phrases {
        if title_l.contains(phrase.as_str()) {
            score += 80;
        }
    }

    let matched_tokens = parsed
        .tokens
        .iter()
        .filter(|t| title_l.contains(t.as_str()) || up_l.contains(t.as_str()))
        .count();
    score += (matched_tokens as i64) * 14;
    if !parsed.tokens.is_empty() && matched_tokens == parsed.tokens.len() {
        score += 30;
    }

    if let Some(ref ch) = parsed.channel_filter {
        if up_l == *ch {
            score += 70;
        } else if up_l.contains(ch.as_str()) {
            score += 45;
        }
    }

    if sub_uploaders.contains(&up_l) {
        score += 15;
    }
    if v.channel_verified {
        score += 8;
    }
    if progress_map.get(v.clean_id()).map(|(p, _)| *p > 5.0).unwrap_or(false) {
        score += 6;
    }
    if let Some(ts) = v.timestamp {
        if now_unix.saturating_sub(ts) <= 7 * 86_400 {
            score += 8;
        }
    }
    if let Some(vw) = v.view_count {
        if vw > 0 {
            score += ((vw as f64).log10() * 1.4).round() as i64;
        }
    }

    // Penalize metadata-less items & unintended Shorts hijackers
    if v.display_uploader() == "Unknown" {
        score -= 25;
    }
    if v.is_shorts() && !query_wants_shorts {
        score -= 45;
    }

    score
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchScope {
    All,
    LiveYt,
    Subscribed,
    Cached,
}

impl SearchScope {
    pub const ALL: [Self; 4] = [Self::All, Self::LiveYt, Self::Subscribed, Self::Cached];
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::LiveYt,
            Self::LiveYt => Self::Subscribed,
            Self::Subscribed => Self::Cached,
            Self::Cached => Self::All,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::LiveYt => "Live YT",
            Self::Subscribed => "Subscribed",
            Self::Cached => "Cached",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTypeFilter {
    All,
    Videos,
    Shorts,
    Live,
}

impl SearchTypeFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Videos, Self::Shorts, Self::Live];
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Videos,
            Self::Videos => Self::Shorts,
            Self::Shorts => Self::Live,
            Self::Live => Self::All,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Videos => "Videos",
            Self::Shorts => "Shorts",
            Self::Live => "Live",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchDateFilter {
    Any,
    Hour,
    Today,
    Week,
    Month,
    Year,
}

impl SearchDateFilter {
    pub const ALL: [Self; 6] = [
        Self::Any,
        Self::Hour,
        Self::Today,
        Self::Week,
        Self::Month,
        Self::Year,
    ];
    pub const fn next(self) -> Self {
        match self {
            Self::Any => Self::Hour,
            Self::Hour => Self::Today,
            Self::Today => Self::Week,
            Self::Week => Self::Month,
            Self::Month => Self::Year,
            Self::Year => Self::Any,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Hour => "Hour",
            Self::Today => "Today",
            Self::Week => "Week",
            Self::Month => "Mo",
            Self::Year => "Yr",
        }
    }
    pub fn min_timestamp(self, now: i64) -> Option<i64> {
        match self {
            Self::Any => None,
            Self::Hour => Some(now - 3_600),
            Self::Today => Some(now - 86_400),
            Self::Week => Some(now - 7 * 86_400),
            Self::Month => Some(now - 30 * 86_400),
            Self::Year => Some(now - 365 * 86_400),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchDurationFilter {
    Any,
    Short,
    Medium,
    Long,
}

impl SearchDurationFilter {
    pub const ALL: [Self; 4] = [Self::Any, Self::Short, Self::Medium, Self::Long];
    pub const fn next(self) -> Self {
        match self {
            Self::Any => Self::Short,
            Self::Short => Self::Medium,
            Self::Medium => Self::Long,
            Self::Long => Self::Any,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Short => "<4m",
            Self::Medium => "4-20m",
            Self::Long => ">20m",
        }
    }
    pub fn matches(self, duration: Option<u64>) -> bool {
        let Some(d) = duration else {
            return self == Self::Any;
        };
        match self {
            Self::Any => true,
            Self::Short => d < 240,
            Self::Medium => (240..=1200).contains(&d),
            Self::Long => d > 1200,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchSortOrder {
    Relevance,
    Newest,
    Views,
    Duration,
}

impl SearchSortOrder {
    pub const ALL: [Self; 4] = [Self::Relevance, Self::Newest, Self::Views, Self::Duration];
    pub const fn next(self) -> Self {
        match self {
            Self::Relevance => Self::Newest,
            Self::Newest => Self::Views,
            Self::Views => Self::Duration,
            Self::Duration => Self::Relevance,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Relevance => "Relevance",
            Self::Newest => "Newest",
            Self::Views => "Views",
            Self::Duration => "Duration",
        }
    }
}

pub const MAX_LIVE_CHAT_MESSAGES: usize = 400;

/// Real-time YouTube Live Chat ring buffer, poller handle, and UI scroll state shared by TUI Detail & mpv Overlay.
#[derive(Debug, Default)]
pub struct LiveChatState {
    pub video_id: Option<String>,
    pub active: bool,
    pub loading: bool,
    pub ended: bool,
    pub fallback_to_comments: bool,
    pub reconnecting: bool,
    pub mode: LiveChatMode,
    pub top_chat_token: Option<String>,
    pub live_chat_token: Option<String>,
    pub send_params: Option<String>,
    pub disabled_reason: Option<String>,
    pub pinned_banner: Option<LiveChatPinnedBanner>,
    pub messages: std::collections::VecDeque<LiveChatMessage>,
    pub seen_ids: HashSet<String>,
    pub follow_live: bool,
    pub scroll_from_bottom: usize,
    pub generation: u64,
    pub poller_abort: Option<tokio::task::AbortHandle>,
}

impl LiveChatState {
    pub fn new() -> Self {
        Self {
            follow_live: true,
            ..Default::default()
        }
    }

    pub fn is_for_video(&self, vid: &str) -> bool {
        let clean = vid.trim_start_matches("RD");
        self.video_id
            .as_deref()
            .is_some_and(|cur| cur.trim_start_matches("RD") == clean)
    }

    pub fn stop(&mut self) {
        if let Some(handle) = self.poller_abort.take() {
            handle.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.active = false;
        self.loading = false;
        self.ended = false;
        self.fallback_to_comments = false;
        self.reconnecting = false;
        self.video_id = None;
        self.top_chat_token = None;
        self.live_chat_token = None;
        self.send_params = None;
        self.disabled_reason = None;
        self.pinned_banner = None;
        self.messages.clear();
        self.seen_ids.clear();
        self.follow_live = true;
        self.scroll_from_bottom = 0;
    }

    pub fn begin_session(&mut self, video_id: &str, mode: LiveChatMode) -> u64 {
        if let Some(handle) = self.poller_abort.take() {
            handle.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.video_id = Some(video_id.trim_start_matches("RD").to_string());
        self.active = true;
        self.loading = true;
        self.ended = false;
        self.fallback_to_comments = false;
        self.reconnecting = false;
        self.mode = mode;
        self.top_chat_token = None;
        self.live_chat_token = None;
        self.send_params = None;
        self.disabled_reason = None;
        self.pinned_banner = None;
        self.messages.clear();
        self.seen_ids.clear();
        self.follow_live = true;
        self.scroll_from_bottom = 0;
        self.generation
    }

    pub fn apply_bootstrap(&mut self, boot: &LiveChatBootstrap) {
        if boot.top_chat_continuation.is_some() {
            self.top_chat_token = boot.top_chat_continuation.clone();
        }
        if boot.live_chat_continuation.is_some() {
            self.live_chat_token = boot.live_chat_continuation.clone();
        }
        if boot.send_params.is_some() {
            self.send_params = boot.send_params.clone();
        }
        if boot.disabled_reason.is_some() {
            self.disabled_reason = boot.disabled_reason.clone();
        }
    }

    pub fn push_optimistic_self_message(&mut self, msg: LiveChatMessage) {
        if !self.seen_ids.insert(msg.id.clone()) {
            return;
        }
        self.messages.push_back(msg);
        self.enforce_cap();
        self.follow_live = true;
        self.scroll_from_bottom = 0;
    }

    /// Apply an incremental poll batch, returning newly accepted messages for incremental IPC push.
    pub fn apply_poll_batch(&mut self, batch: LiveChatPollResult) -> Vec<LiveChatMessage> {
        self.loading = false;
        self.reconnecting = false;
        if batch.top_chat_continuation.is_some() {
            self.top_chat_token = batch.top_chat_continuation;
        }
        if batch.live_chat_continuation.is_some() {
            self.live_chat_token = batch.live_chat_continuation;
        }
        if batch.send_params.is_some() {
            self.send_params = batch.send_params;
            self.disabled_reason = None;
        } else if batch.disabled_reason.is_some() {
            self.disabled_reason = batch.disabled_reason;
        }
        if let Some(pin_update) = batch.pinned_banner {
            self.pinned_banner = pin_update;
        }
        if batch.chat_ended {
            self.ended = true;
        }

        if !batch.deleted_ids.is_empty() || !batch.deleted_author_ids.is_empty() {
            let del_id_set: HashSet<&str> =
                batch.deleted_ids.iter().map(String::as_str).collect();
            let del_auth_set: HashSet<&str> =
                batch.deleted_author_ids.iter().map(String::as_str).collect();
            self.messages.retain(|m| {
                !del_id_set.contains(m.id.as_str())
                    && (m.author_channel_id.is_empty()
                        || !del_auth_set.contains(m.author_channel_id.as_str()))
            });
            for id in &batch.deleted_ids {
                self.seen_ids.remove(id);
            }
        }

        let mut newly_added = Vec::new();
        for mut msg in batch.messages {
            if let Some(opt_idx) = self.messages.iter().rposition(|existing| {
                existing.is_self
                    && existing.id.starts_with("optimistic-")
                    && existing.text.trim() == msg.text.trim()
            }) {
                msg.is_self = true;
                if let Some(old) = self.messages.remove(opt_idx) {
                    self.seen_ids.remove(&old.id);
                }
            }
            if self.seen_ids.insert(msg.id.clone()) {
                newly_added.push(msg.clone());
                self.messages.push_back(msg);
            }
        }
        self.enforce_cap();
        if !self.follow_live && !newly_added.is_empty() {
            self.scroll_from_bottom = self
                .scroll_from_bottom
                .saturating_add(newly_added.len())
                .min(self.messages.len().saturating_sub(1));
        }
        newly_added
    }

    fn enforce_cap(&mut self) {
        while self.messages.len() > MAX_LIVE_CHAT_MESSAGES {
            if let Some(evicted) = self.messages.pop_front() {
                self.seen_ids.remove(&evicted.id);
            }
        }
    }

    pub fn scroll_up(&mut self, lines: usize) {
        let max_off = self.messages.len().saturating_sub(1);
        self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(lines).min(max_off);
        if self.scroll_from_bottom > 0 {
            self.follow_live = false;
        }
    }

    pub fn scroll_down(&mut self, lines: usize) {
        self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(lines);
        if self.scroll_from_bottom == 0 {
            self.follow_live = true;
        }
    }

    pub fn jump_to_live(&mut self) {
        self.follow_live = true;
        self.scroll_from_bottom = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentSort {
    Top,
    Newest,
}

#[derive(Debug, Clone)]
pub struct ReplyTarget {
    pub root_id: String,
    pub parent_id: String,
    pub author: String,
    pub reply_params: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CommentTreeRow {
    pub comment: VideoComment,
    pub depth: usize,
    pub parent_id: Option<String>,
    pub root_id: String,
    pub root_idx: usize,
    pub is_last_sibling: bool,
    pub rail_active: Vec<bool>,
    pub has_children: bool,
    pub child_count: usize,
    pub collapsed: bool,
}

#[derive(Debug, Clone)]
pub struct CommentTranslation {
    pub target_lang: String,
    pub source_lang: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct CommentNodeHitbox {
    pub y0: u16,
    pub y1: u16,
    pub flat_idx: usize,
    pub node_id: String,
    pub fold_rect: Option<Rect>,
    pub reply_rect: Option<Rect>,
    pub translate_rect: Option<Rect>,
}

#[derive(Debug, Clone)]
pub enum DetailHit {
    Play,
    PlayLiveFromStart,
    PlayAudioRadio,
    CycleLiveMode,
    VoteLike,
    VoteDislike,
    PinQueue,
    WatchLater,
    Share,
    Download,
    OpenChannel(VideoItem),
    ToggleSubscribe(VideoItem),
    SelectUpNext(VideoItem),
    SelectChapter(usize),
    SortComments(CommentSort),
    LiveChatMode(LiveChatMode),
    LiveChatJumpLive,
    LiveChatRetry,
    JumpHighlight(f64),
    EditTranslateLang,
    TranslateNode(usize),
    FocusPane(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchHit {
    ApplySuggestion(String),
    SetScope(SearchScope),
    SetType(SearchTypeFilter),
    SetDate(SearchDateFilter),
    SetDuration(SearchDurationFilter),
    SetSort(SearchSortOrder),
    ToggleHideWatched,
    ToggleHd4k,
    ToggleViewMode,
    SetViewMode(SearchViewMode),
    SelectRow(usize),
    ActionPlay,
    ActionDetail,
    ActionPinCw,
    ActionWatchLater,
    ActionChannel,
    OpenSpotlightChannel(usize),
    FilterByChannel(String),
    RetryThumbs,
    ExecuteQueryNow,
    FocusQuery,
    DirectJumpDetail(String),
    DirectJumpPlay(String),
    CloseSearch,
    LoadMore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ManualToggle {
    SuperRes,
    GovernorMode,
    OrganicGrain,
    CodecPriority,
    Hwdec,
    HdrComputePeak,
    ToneMap,
    GlslStage,
    Deband,
    GpuScaler,
    Motion,
    DemuxerCache,
}

#[allow(dead_code)]
impl ManualToggle {
    pub const STREAMLINED_7: [Self; 7] = [
        Self::SuperRes,
        Self::GovernorMode,
        Self::GlslStage,
        Self::ToneMap,
        Self::Motion,
        Self::OrganicGrain,
        Self::DemuxerCache,
    ];

    pub const ALL: [Self; 12] = [
        Self::SuperRes,
        Self::GovernorMode,
        Self::OrganicGrain,
        Self::CodecPriority,
        Self::Hwdec,
        Self::HdrComputePeak,
        Self::ToneMap,
        Self::GlslStage,
        Self::Deband,
        Self::GpuScaler,
        Self::Motion,
        Self::DemuxerCache,
    ];
}

pub const TELEMETRY_CAPACITY: usize = 60;
pub const SESSION_EVENT_CAPACITY: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StudioPage {
    #[default]
    Deck,
    MasteringGpu,
    AudioSync,
    CaptionsSkip,
    LiveTelemetry,
}

#[allow(dead_code)]
impl StudioPage {
    pub const ALL: [Self; 5] = [
        Self::Deck,
        Self::MasteringGpu,
        Self::AudioSync,
        Self::CaptionsSkip,
        Self::LiveTelemetry,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn shortcut(self) -> char {
        match self {
            Self::Deck => '1',
            Self::MasteringGpu => '2',
            Self::AudioSync => '3',
            Self::CaptionsSkip => '4',
            Self::LiveTelemetry => '5',
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Deck => "Deck",
            Self::MasteringGpu => "Quality & GPU",
            Self::AudioSync => "Audio & EQ",
            Self::CaptionsSkip => "Ad-Block & Subs",
            Self::LiveTelemetry => "Stream & Network",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Deck => "Deck",
            Self::MasteringGpu => "Quality",
            Self::AudioSync => "AudioEQ",
            Self::CaptionsSkip => "Subs",
            Self::LiveTelemetry => "Network",
        }
    }

    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % 5]
    }

    pub const fn prev(self) -> Self {
        Self::ALL[(self.index() + 4) % 5]
    }
}

pub use crate::config::ContentProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EventLogFilter {
    #[default]
    All,
    Stalls,
    Skips,
    Changes,
}

#[allow(dead_code)]
impl EventLogFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Stalls, Self::Skips, Self::Changes];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Stalls => "Stalls",
            Self::Skips => "Skips",
            Self::Changes => "Changes",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Stalls,
            Self::Stalls => Self::Skips,
            Self::Skips => Self::Changes,
            Self::Changes => Self::All,
        }
    }

    pub fn matches(self, kind: &str) -> bool {
        match self {
            Self::All => true,
            Self::Stalls => matches!(kind, "STALL" | "ABR"),
            Self::Skips => kind == "SKIP",
            Self::Changes => !matches!(kind, "STALL" | "SKIP"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptionsTab {
    #[default]
    Segments,
    Chapters,
    Shield,
}

#[allow(dead_code)]
impl CaptionsTab {
    pub const fn next(self) -> Self {
        match self {
            Self::Segments => Self::Chapters,
            Self::Chapters => Self::Shield,
            Self::Shield => Self::Segments,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StudioNavState {
    pub page: StudioPage,
    pub pane_focus: usize,
    pub eq_cursor: usize,
    pub audio_eq_band_cursor: usize,
    pub sub_track_scroll: usize,
    pub sub_lang_dropdown_open: bool,
    pub sub_lang_query: String,
    pub sub_lang_cursor: usize,
    pub sub_lang_scroll: usize,
    pub eq_dropdown_open: bool,
    pub eq_dropdown_cursor: usize,
    pub picture_dropdown_open: bool,
    pub picture_dropdown_cursor: usize,
    pub profile_dropdown_open: bool,
    pub profile_dropdown_cursor: usize,
    pub hwdec_dropdown_open: bool,
    pub hwdec_dropdown_cursor: usize,
    pub hwdec_guide_open: bool,
    pub active_profile: Option<ContentProfile>,
    pub sponsor_cursor: usize,
    pub sponsor_scroll: usize,
    pub captions_tab: Option<CaptionsTab>,
    pub chapter_cursor: usize,
    pub chapter_scroll: usize,
    pub event_log_scroll: usize,
    pub event_log_filter: EventLogFilter,
}

#[derive(Debug, Clone)]
pub struct SessionEvent {
    pub media_pos_secs: f64,
    pub kind: &'static str,
    pub summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct TelemetryHistory {
    pub cache_speed_kbps: VecDeque<f64>,
    pub video_bitrate_kbps: VecDeque<f64>,
    pub cache_ahead_secs: VecDeque<f64>,
    pub vf_fps: VecDeque<f64>,
    pub avsync_ms: VecDeque<f64>,
    pub live_lag_secs: VecDeque<f64>,
    pub stall_samples: VecDeque<bool>,
    pub events: VecDeque<SessionEvent>,
    pub last_sampled_at: Option<Instant>,
}

impl TelemetryHistory {
    fn push_bounded<T>(buf: &mut VecDeque<T>, val: T, cap: usize) {
        if buf.len() >= cap {
            buf.pop_front();
        }
        buf.push_back(val);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_sample(
        &mut self,
        cache_speed_kbps: f64,
        video_bitrate_kbps: f64,
        cache_ahead_secs: f64,
        vf_fps: f64,
        avsync_ms: f64,
        live_lag_secs: f64,
        stalled: bool,
    ) {
        Self::push_bounded(&mut self.cache_speed_kbps, cache_speed_kbps.max(0.0), TELEMETRY_CAPACITY);
        Self::push_bounded(&mut self.video_bitrate_kbps, video_bitrate_kbps.max(0.0), TELEMETRY_CAPACITY);
        Self::push_bounded(&mut self.cache_ahead_secs, cache_ahead_secs.max(0.0), TELEMETRY_CAPACITY);
        Self::push_bounded(&mut self.vf_fps, vf_fps.max(0.0), TELEMETRY_CAPACITY);
        Self::push_bounded(&mut self.avsync_ms, avsync_ms, TELEMETRY_CAPACITY);
        Self::push_bounded(&mut self.live_lag_secs, live_lag_secs.max(0.0), TELEMETRY_CAPACITY);
        Self::push_bounded(&mut self.stall_samples, stalled, TELEMETRY_CAPACITY);
    }

    pub fn push_event(
        &mut self,
        media_pos_secs: f64,
        kind: &'static str,
        summary: impl Into<String>,
    ) {
        Self::push_bounded(
            &mut self.events,
            SessionEvent {
                media_pos_secs: media_pos_secs.max(0.0),
                kind,
                summary: summary.into(),
            },
            SESSION_EVENT_CAPACITY,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SleepTimerMode {
    #[default]
    Off,
    Mins15,
    Mins30,
    Mins45,
    Mins60,
    EndOfVideo,
}

#[allow(dead_code)]
impl SleepTimerMode {
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Mins15,
        Self::Mins30,
        Self::Mins45,
        Self::Mins60,
        Self::EndOfVideo,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Mins15 => "15m",
            Self::Mins30 => "30m",
            Self::Mins45 => "45m",
            Self::Mins60 => "60m",
            Self::EndOfVideo => "EOF",
        }
    }

    pub const fn duration_secs(self) -> Option<u64> {
        match self {
            Self::Off | Self::EndOfVideo => None,
            Self::Mins15 => Some(15 * 60),
            Self::Mins30 => Some(30 * 60),
            Self::Mins45 => Some(45 * 60),
            Self::Mins60 => Some(60 * 60),
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Mins15,
            Self::Mins15 => Self::Mins30,
            Self::Mins30 => Self::Mins45,
            Self::Mins45 => Self::Mins60,
            Self::Mins60 => Self::EndOfVideo,
            Self::EndOfVideo => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub enum PlayOptionsHit {
    SelectPage(StudioPage),
    FocusPane(usize),
    FocusSection(usize),
    SelectQuality(usize),
    SelectPlayer(Player),
    CycleCodecPriority,
    SetCodecPriority(crate::config::CodecPriority),
    SetMaxFpsCap(Option<u16>),
    RefreshStreamLadder,
    SetNetworkMode(crate::config::NetworkMode),
    ToggleDub,
    CycleDubLang,
    SelectDubLang(String),
    ToggleMultistreams,
    ToggleLoudnorm,
    SelectAudioEq(crate::config::AudioEqPreset),
    CycleAudioEq,
    AudioEqBandDelta(usize, i8),
    SetAudioEqBand(usize, i8),
    AudioEqPreampDelta(i8),
    ToggleAudioEqBypass,
    SaveCustomAudioEq,
    ResetAudioEq,
    SelectAudioSpatial(crate::config::AudioChannelMode),
    ToggleAudioChannelMode,
    ToggleAudioHighpass,
    AudioDelayDelta(i32),
    SetAudioDelay(i32),
    SetAudioDelayRatio,
    SelectAudioTrack(i64),
    ToggleSubtitles,
    CycleSubStyle,
    SelectSubPreset(SubtitlePreset),
    ToggleSubCollision,
    SetDefaultSubLang(&'static str),
    ToggleSubLangDropdown,
    CloseSubLangDropdown,
    ToggleEqDropdown,
    CloseEqDropdown,
    ToggleProfileDropdown,
    CloseProfileDropdown,
    ToggleHwdecDropdown,
    CloseHwdecDropdown,
    ApplyHwdecMode(crate::config::HwdecMode),
    ToggleHwdecGuide,
    CloseHwdecGuide,
    SetGpuBackend(crate::config::GpuBackendPreference),
    PickSubLang(String),
    SubLangDropdownNoop,
    SetSubFont(&'static str),
    SubFontSizeDelta(i32),
    SubBorderDelta(f32),
    SubMarginYDelta(i32),
    SubShadowDelta(f32),
    SetSubBackdrop(f32),
    SetSubColor(&'static str),
    ReloadSubtitles,
    SetCaptionsTab(CaptionsTab),
    ReScanSponsorBlock,
    UndoLastSponsorSkip,
    SkipActiveSponsorNow,
    ToggleWhitelistChannel,
    RemoveWhitelistChannel(String),
    CycleSponsorCategory(&'static str),
    SetSponsorMinSecs(u8),
    ToggleSponsorOsdToast,
    SubDelayDelta(i32),
    SetSubDelay(i32),
    SelectSubTrack(i64),
    ScrollSubTracks(i8),
    SelectSponsorBlock(SponsorBlockMode),
    ToggleSkipOutro,
    JumpSponsorSegment(f64),
    ScrollSponsorSegments(i8),
    SelectShader(VideoShaderMode),
    SetPerformanceMode(PerformanceMode),
    ReduceResolution,
    ApplyContentProfile(ContentProfile),
    ToggleManual(ManualToggle),
    SeedManualFrom(PerformanceMode),
    DownloadShaderPack,
    CycleLiveMode,
    SetLiveMode(crate::config::LiveStreamMode),
    CycleNetworkMode,
    ToggleForceIpv4,
    ToggleAutoAbr,
    ToggleLiveCatchup,
    JumpToLiveEdge,
    PlayLiveFromStart,
    LaunchAudioRadio,
    ScrollAudioTracks(i8),
    ScrollEventLog(i8),
    SetEventLogFilter(EventLogFilter),
    ClearEventLog,
    ReportIssue,
    TogglePause,
    SeekDelta(f64),
    SeekRatio(f64),
    FrameStep(i8),
    ChapterStep(i32),
    SetSpeed(f64),
    SpeedDelta(f64),
    TogglePitchCorrection,
    VolumeDelta(i64),
    SetVolume(i64),
    SetVolumeRatio,
    ToggleMute,
    MarkAbLoopA,
    MarkAbLoopB,
    ClearAbLoop,
    TakeScreenshot,
    SetSleepTimer(SleepTimerMode),
    CycleSleepTimer,
    ToggleFullscreen,
    TogglePipMode,
    CyclePipCorner,
    ToggleAutoFullscreen,
    ToggleInfoHud,
    PictureDelta(&'static str, i64),
    SetPictureRatio(&'static str),
    SelectPicturePreset(PicturePreset),
    TogglePictureDropdown,
    ClosePictureDropdown,
    SaveCustomPicturePreset,
    TogglePictureBypass,
    ResetPicture,
    ZoomDelta(f64),
    SetAspectOverride(&'static str),
    TogglePanscan,
    CycleRotate,
    ToggleMirrorX,
    ResetGeometry,
    ToggleOnTop,
    ToggleLoop,
    LaunchOrRelaunch,
    StopPlayer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NowPlayingHit {
    TogglePause,
    SeekBack,
    SeekFwd,
    ToggleDub,
    SpeedStep(i8),
    VolumeDelta(i64),
    ToggleMute,
    CycleShader,
    CyclePerfMode,
    CycleMotion,
    JumpToLiveEdge,
    CycleLiveMode,
    CycleNetworkMode,
    ReduceResolution,
    OpenStudio,
    StopPlayer,
}

#[derive(Debug, Clone)]
pub struct LivePlaybackControlState {
    pub paused: bool,
    pub volume: i64,
    pub muted: bool,
    pub speed: f64,
    pub audio_delay_ms: i32,
    pub sub_delay_ms: i32,
    pub sub_visible: bool,
    pub active_aid: Option<i64>,
    pub active_sid: Option<i64>,
    pub ontop: bool,
    pub fullscreen: bool,
    pub pip_mode: bool,
    pub pip_corner_idx: usize,
    pub player_pid: Option<u32>,
    pub loop_video: bool,
    pub pitch_correction: bool,
    pub ab_loop_a: Option<f64>,
    pub ab_loop_b: Option<f64>,
    pub sleep_timer_mode: SleepTimerMode,
    pub sleep_timer_deadline: Option<Instant>,
    pub brightness: i64,
    pub contrast: i64,
    pub saturation: i64,
    pub gamma: i64,
    pub hue: i64,
    pub sharpness: i64,
    pub picture_bypass: bool,
    pub audio_eq_bypass: bool,
    pub video_zoom: f64,
    pub panscan: f64,
    pub aspect_override: String,
    pub video_rotate: u16,
    pub mirror_x: bool,
    pub cache_bytes: u64,
    pub cache_ahead_secs: f64,
    pub seekable_end_secs: f64,
    pub is_live_stream: bool,
    pub dropped_frames: i64,
    pub paused_for_cache: bool,
    pub cache_speed_bps: u64,
    pub buffering_pct: i64,
    pub stall_count: u32,
    pub recent_stall_times: Vec<Instant>,
    pub current_stream_height: u16,
    pub current_stream_fps: f32,
    pub current_stream_tbr_kbps: f64,
    pub video_bitrate_kbps: f64,
    pub audio_bitrate_kbps: f64,
    pub estimated_vf_fps: f64,
    pub avsync_ms: f64,
    pub hwdec_current: String,
    pub video_codec_live: String,
    pub decoded_width: u32,
    pub decoded_height: u32,
    pub colormatrix: String,
    pub hdr_sig_peak: f64,
    pub delayed_frames: i64,
    pub audio_samplerate: u32,
    pub audio_channels: String,
    pub is_local_file: bool,
    pub playback_started_at: Option<Instant>,
    pub last_abr_switch_at: Option<Instant>,
    pub swift_target_height: u16,
    pub pending_reduce_resolution: bool,
    pub pending_quality_switch: Option<(u16, u16)>,
    pub last_swift_buffer_hint_at: Option<Instant>,
    pub audio_tracks: Vec<LiveMediaTrack>,
    pub audio_track_scroll: usize,
    pub sub_tracks: Vec<LiveMediaTrack>,
    pub loaded_sub_keys: std::collections::HashSet<String>,
    pub available_yt_subtitles: Vec<crate::api::subtitles::SubtitleTrack>,
    pub sub_loading_lang: Option<String>,
    pub telemetry_history: TelemetryHistory,
    pub cmd_tx: Option<UnboundedSender<PlayerCommand>>,
    pub play_hitboxes: Vec<(Rect, PlayOptionsHit)>,
    pub now_playing_hitboxes: Vec<(Rect, NowPlayingHit)>,
}

impl Default for LivePlaybackControlState {
    fn default() -> Self {
        Self {
            paused: false,
            volume: 100,
            muted: false,
            speed: 1.0,
            audio_delay_ms: 0,
            sub_delay_ms: 0,
            sub_visible: true,
            active_aid: None,
            active_sid: None,
            ontop: false,
            fullscreen: false,
            pip_mode: false,
            pip_corner_idx: 0,
            player_pid: None,
            loop_video: false,
            pitch_correction: true,
            ab_loop_a: None,
            ab_loop_b: None,
            sleep_timer_mode: SleepTimerMode::Off,
            sleep_timer_deadline: None,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: 0,
            hue: 0,
            sharpness: 0,
            picture_bypass: false,
            audio_eq_bypass: false,
            video_zoom: 0.0,
            panscan: 0.0,
            aspect_override: "-1".to_string(),
            video_rotate: 0,
            mirror_x: false,
            cache_bytes: 0,
            cache_ahead_secs: 0.0,
            seekable_end_secs: 0.0,
            is_live_stream: false,
            dropped_frames: 0,
            paused_for_cache: false,
            cache_speed_bps: 0,
            buffering_pct: 0,
            stall_count: 0,
            recent_stall_times: Vec::new(),
            current_stream_height: 0,
            current_stream_fps: 0.0,
            current_stream_tbr_kbps: 0.0,
            video_bitrate_kbps: 0.0,
            audio_bitrate_kbps: 0.0,
            estimated_vf_fps: 0.0,
            avsync_ms: 0.0,
            hwdec_current: String::new(),
            video_codec_live: String::new(),
            decoded_width: 0,
            decoded_height: 0,
            colormatrix: String::new(),
            hdr_sig_peak: 0.0,
            delayed_frames: 0,
            audio_samplerate: 0,
            audio_channels: String::new(),
            is_local_file: false,
            playback_started_at: None,
            last_abr_switch_at: None,
            swift_target_height: 1440,
            pending_reduce_resolution: false,
            pending_quality_switch: None,
            last_swift_buffer_hint_at: None,
            audio_tracks: Vec::new(),
            audio_track_scroll: 0,
            sub_tracks: Vec::new(),
            loaded_sub_keys: std::collections::HashSet::new(),
            available_yt_subtitles: Vec::new(),
            sub_loading_lang: None,
            telemetry_history: TelemetryHistory::default(),
            cmd_tx: None,
            play_hitboxes: Vec::new(),
            now_playing_hitboxes: Vec::new(),
        }
    }
}

impl LivePlaybackControlState {
    pub fn live_edge_lag_secs(&self, current_pos: f64) -> f64 {
        if self.seekable_end_secs > current_pos {
            (self.seekable_end_secs - current_pos).max(0.0)
        } else {
            self.cache_ahead_secs.max(0.0)
        }
    }
}

pub fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

fn clamped_centered_rect(
    frame_area: Rect,
    margin_x: u16,
    margin_y: u16,
    min_w: u16,
    max_w: u16,
    min_h: u16,
    max_h: u16,
) -> Rect {
    let target_w = frame_area
        .width
        .saturating_sub(margin_x)
        .min(max_w)
        .max(frame_area.width.min(min_w));
    let target_h = frame_area
        .height
        .saturating_sub(margin_y)
        .min(max_h)
        .max(frame_area.height.min(min_h));
    let x = frame_area.x + frame_area.width.saturating_sub(target_w) / 2;
    let y = frame_area.y + frame_area.height.saturating_sub(target_h) / 2;
    Rect::new(x, y, target_w, target_h)
}

/// Generous, content-fitted centered bounding box for the scrollable Shortcut Guide (`?`) modal.
pub fn help_modal_rect(frame_area: Rect) -> Rect {
    clamped_centered_rect(frame_area, 4, 2, 76, 126, 20, 36)
}

/// Content-fitted bounding box for Playback Studio (`p`) honoring the user's `ModalProportion`
/// and Sprout (`is_lite`) vs. Savage layout mode.
pub fn play_options_modal_rect_for(
    frame_area: Rect,
    proportion: crate::config::ModalProportion,
    is_lite: bool,
) -> Rect {
    use crate::config::ModalProportion;
    if is_lite {
        match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 70, 88, 19, 24),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 70, 94, 19, 26),
            ModalProportion::Classic => clamped_centered_rect(frame_area, 4, 2, 70, 88, 19, 25),
        }
    } else {
        match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 2, 1, 96, 134, 26, 30),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 2, 1, 96, 144, 26, 34),
            ModalProportion::Classic => clamped_centered_rect(frame_area, 2, 1, 96, 156, 26, 40),
        }
    }
}

/// Content-fitted bounding box for the Playback Studio (`p`) modal using the default proportion.
#[allow(dead_code)]
pub fn play_options_modal_rect(frame_area: Rect) -> Rect {
    play_options_modal_rect_for(frame_area, crate::config::ModalProportion::default(), false)
}

/// Content-fitted bounding box for Settings (`s` / `,`) honoring the user's `ModalProportion`
/// and Sprout (`is_lite`) vs. Savage item count.
pub fn settings_modal_rect_for(
    frame_area: Rect,
    proportion: crate::config::ModalProportion,
    is_lite: bool,
) -> Rect {
    use crate::config::ModalProportion;
    match proportion {
        ModalProportion::Fitted => {
            if is_lite {
                clamped_centered_rect(frame_area, 4, 2, 88, 114, 20, 26)
            } else {
                clamped_centered_rect(frame_area, 4, 2, 88, 118, 20, 30)
            }
        }
        ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 88, 136, 20, 36),
        ModalProportion::Classic => centered_rect(82, 74, frame_area),
    }
}

/// Content-fitted centered bounding box for the Confirm Exit modal so the prompt and
/// 3-row bordered Exit/Cancel buttons never collapse on compact terminals.
pub fn confirm_quit_modal_rect(frame_area: Rect) -> Rect {
    clamped_centered_rect(frame_area, 4, 2, 72, 78, 10, 11)
}

/// Content-fitted centered bounding box for the first-launch Lite vs Pro mode picker.
pub fn mode_picker_modal_rect(frame_area: Rect) -> Rect {
    clamped_centered_rect(frame_area, 4, 2, 84, 98, 21, 21)
}

/// Content-fitted centered bounding box for the 2-step Video & Music Downloader modal.
pub fn download_modal_rect(frame_area: Rect) -> Rect {
    clamped_centered_rect(frame_area, 4, 2, 72, 84, 18, 22)
}

/// Exact bounds of active modal overlay honoring `ModalProportion` & Sprout/Savage mode,
/// so underlying native Kitty thumbnails aren't drawn over it and click-outside hit-tests match.
pub fn active_modal_rect_for(
    frame_area: Rect,
    overlay: ActiveOverlay,
    proportion: crate::config::ModalProportion,
    is_lite: bool,
) -> Option<Rect> {
    use crate::config::ModalProportion;
    match overlay {
        ActiveOverlay::None => None,
        ActiveOverlay::Search => Some(frame_area),
        ActiveOverlay::Login => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 72, 116, 24, 30),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 72, 130, 24, 34),
            ModalProportion::Classic => centered_rect(84, 78, frame_area),
        }),
        ActiveOverlay::Filter => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 68, 86, 18, 20),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 68, 96, 18, 22),
            ModalProportion::Classic => centered_rect(64, 66, frame_area),
        }),
        ActiveOverlay::PlayOptions => {
            Some(play_options_modal_rect_for(frame_area, proportion, is_lite))
        }
        ActiveOverlay::Settings => Some(settings_modal_rect_for(frame_area, proportion, is_lite)),
        ActiveOverlay::MusicSettings => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 78, 104, 20, 25),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 78, 116, 20, 29),
            ModalProportion::Classic => centered_rect(72, 72, frame_area),
        }),
        ActiveOverlay::MusicEq => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 84, 128, 24, 32),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 84, 142, 24, 36),
            ModalProportion::Classic => centered_rect(84, 78, frame_area),
        }),
        ActiveOverlay::MusicAlbum => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 88, 136, 24, 36),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 88, 150, 24, 40),
            ModalProportion::Classic => centered_rect(88, 86, frame_area),
        }),
        ActiveOverlay::Help => Some(help_modal_rect(frame_area)),
        ActiveOverlay::Analytics => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 92, 116, 22, 26),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 92, 134, 24, 32),
            ModalProportion::Classic => centered_rect(94, 90, frame_area),
        }),
        ActiveOverlay::Calendar => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 92, 142, 24, 36),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 92, 156, 24, 40),
            ModalProportion::Classic => centered_rect(90, 84, frame_area),
        }),
        ActiveOverlay::Remote => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 60, 78, 22, 30),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 60, 90, 22, 34),
            ModalProportion::Classic => centered_rect(64, 78, frame_area),
        }),
        ActiveOverlay::Share => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 64, 82, 24, 32),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 64, 94, 24, 36),
            ModalProportion::Classic => centered_rect(68, 82, frame_area),
        }),
        ActiveOverlay::Cast => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 64, 84, 16, 22),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 64, 96, 16, 26),
            ModalProportion::Classic => centered_rect(68, 60, frame_area),
        }),
        ActiveOverlay::Proxy => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 76, 94, 22, 27),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 80, 104, 22, 30),
            ModalProportion::Classic => centered_rect(76, 72, frame_area),
        }),
        ActiveOverlay::Download => Some(download_modal_rect(frame_area)),
        ActiveOverlay::PlaylistPicker => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 64, 86, 16, 24),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 64, 98, 16, 28),
            ModalProportion::Classic => centered_rect(64, 62, frame_area),
        }),
        ActiveOverlay::Update => Some(match proportion {
            ModalProportion::Fitted => clamped_centered_rect(frame_area, 4, 2, 94, 136, 24, 34),
            ModalProportion::Balanced => clamped_centered_rect(frame_area, 4, 2, 94, 150, 24, 38),
            ModalProportion::Classic => centered_rect(78, 74, frame_area),
        }),
        ActiveOverlay::ConfirmQuit => Some(confirm_quit_modal_rect(frame_area)),
        ActiveOverlay::ModePicker => Some(mode_picker_modal_rect(frame_area)),
    }
}

/// Exact bounds of active modal overlay using default proportion and Savage mode.
pub fn active_modal_rect(frame_area: Rect, overlay: ActiveOverlay) -> Option<Rect> {
    active_modal_rect_for(
        frame_area,
        overlay,
        crate::config::ModalProportion::default(),
        false,
    )
}

/// Checks if a card/hero Rect overlaps an open modal to prevent terminal protocol image bleed-through.
pub fn occluded_by_modal(card_area: Rect, modal_rect: Option<Rect>) -> bool {
    let Some(m) = modal_rect else {
        return false;
    };
    let x_overlap = card_area.x < m.x + m.width && m.x < card_area.x + card_area.width;
    let y_overlap = card_area.y < m.y + m.height && m.y < card_area.y + card_area.height;
    x_overlap && y_overlap
}

struct ReplyAdjacency {
    root_children: Vec<usize>,
    by_reply: Vec<Vec<usize>>,
}

fn norm_handle(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('@')
        .to_lowercase()
}

fn leading_mention_handle(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix('@')?;
    let tok: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    if tok.len() >= 2 {
        Some(tok.to_lowercase())
    } else {
        None
    }
}

fn build_reply_adjacency(replies: &[VideoComment]) -> ReplyAdjacency {
    let mut root_children = Vec::new();
    let mut by_reply = vec![Vec::new(); replies.len()];
    let mut id_to_idx: HashMap<&str, usize> = HashMap::new();
    let mut handle_to_idx: HashMap<String, usize> = HashMap::new();

    for (idx, r) in replies.iter().enumerate() {
        id_to_idx.insert(r.id.as_str(), idx);
    }
    for (idx, r) in replies.iter().enumerate() {
        let mut attached = false;
        if let Some(ref pid) = r.parent_id {
            if let Some(&p_idx) = id_to_idx.get(pid.as_str()) {
                if p_idx != idx {
                    by_reply[p_idx].push(idx);
                    attached = true;
                }
            }
        }
        if !attached {
            if let Some(m_handle) = leading_mention_handle(&r.text) {
                if m_handle != norm_handle(&r.author) {
                    if let Some(&p_idx) = handle_to_idx.get(&m_handle) {
                        if p_idx < idx {
                            by_reply[p_idx].push(idx);
                            attached = true;
                        }
                    }
                }
            }
        }
        if !attached {
            root_children.push(idx);
        }
        let h = norm_handle(&r.author);
        if !h.is_empty() {
            handle_to_idx.insert(h, idx);
        }
    }

    ReplyAdjacency {
        root_children,
        by_reply,
    }
}

fn count_tree_descendants(by_reply: &[Vec<usize>], idx: usize) -> usize {
    let mut total = by_reply[idx].len();
    for &c in &by_reply[idx] {
        total += count_tree_descendants(by_reply, c);
    }
    total
}

fn subtree_descendant_count(replies: &[VideoComment], remote_cnt: u32) -> usize {
    (remote_cnt as usize).max(replies.len())
}

#[allow(clippy::too_many_arguments)]
fn push_reply_subtree(
    replies: &[VideoComment],
    by_reply: &[Vec<usize>],
    idx: usize,
    parent_id: String,
    root_id: String,
    root_idx: usize,
    depth: usize,
    is_last_sibling: bool,
    rail_active: Vec<bool>,
    collapsed_ids: &HashSet<String>,
    out: &mut Vec<CommentTreeRow>,
) {
    let r = &replies[idx];
    let children = &by_reply[idx];
    let has_children = !children.is_empty();
    let collapsed = has_children && collapsed_ids.contains(&r.id);
    let desc_count = count_tree_descendants(by_reply, idx);

    out.push(CommentTreeRow {
        comment: r.clone(),
        depth: depth.min(6),
        parent_id: Some(parent_id),
        root_id: root_id.clone(),
        root_idx,
        is_last_sibling,
        rail_active: rail_active.clone(),
        has_children,
        child_count: desc_count,
        collapsed,
    });

    if collapsed || children.is_empty() {
        return;
    }

    let mut next_rails = rail_active;
    if depth < 6 {
        next_rails.push(!is_last_sibling);
    }
    for (pos, &child_i) in children.iter().enumerate() {
        let child_last = pos + 1 == children.len();
        push_reply_subtree(
            replies,
            by_reply,
            child_i,
            r.id.clone(),
            root_id.clone(),
            root_idx,
            (depth + 1).min(6),
            child_last,
            next_rails.clone(),
            collapsed_ids,
            out,
        );
    }
}

pub fn comment_age_rank(published: &str) -> (u8, u64) {
    let low = published.trim().to_lowercase();
    if low.is_empty() || low.contains("just now") {
        return (0, 0);
    }
    let num = low
        .split_whitespace()
        .find_map(|w| w.parse::<u64>().ok())
        .unwrap_or(1);
    if low.contains("second") {
        (1, num)
    } else if low.contains("minute") {
        (2, num)
    } else if low.contains("hour") {
        (3, num)
    } else if low.contains("day") {
        (4, num)
    } else if low.contains("week") {
        (5, num)
    } else if low.contains("month") {
        (6, num)
    } else {
        (7, num)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_state_defaults_and_modal_occlusion() {
        let st = AppState::new(Config::default());
        assert_eq!(st.screen, Screen::Home);
        assert_eq!(st.overlay, ActiveOverlay::None);
        assert_eq!(st.active_category, 1);
        assert!(active_modal_rect(Rect::new(0, 0, 120, 40), ActiveOverlay::None).is_none());

        let m = active_modal_rect(Rect::new(0, 0, 120, 40), ActiveOverlay::Settings);
        assert!(occluded_by_modal(Rect::new(40, 15, 24, 10), m));
        assert!(!occluded_by_modal(Rect::new(0, 0, 5, 2), m));
    }

    #[test]
    fn test_modal_proportion_rects_across_viewports() {
        use crate::config::ModalProportion;

        let compact = Rect::new(0, 0, 100, 28);
        let arch_kitty = Rect::new(0, 0, 136, 36);
        let macos_kitty = Rect::new(0, 0, 220, 64);

        // Compact terminal stays well-fitted and identical for Studio across all presets
        for prop in ModalProportion::all() {
            let st = play_options_modal_rect_for(compact, prop, false);
            assert_eq!((st.width, st.height), (98, 27));
        }

        // macOS Kitty Retina (220x64): Fitted clamps cleanly; Balanced gives extra room; Classic preserves v2.5
        let mac_fit = play_options_modal_rect_for(macos_kitty, ModalProportion::Fitted, false);
        let mac_bal = play_options_modal_rect_for(macos_kitty, ModalProportion::Balanced, false);
        let mac_cls = play_options_modal_rect_for(macos_kitty, ModalProportion::Classic, false);
        assert_eq!((mac_fit.width, mac_fit.height), (134, 30));
        assert_eq!((mac_bal.width, mac_bal.height), (144, 34));
        assert_eq!((mac_cls.width, mac_cls.height), (156, 40));

        // Sprout Studio occlusion rect matches Sprout's compact size (not Savage's 134x30 / 156x40)
        let sprout_fit =
            active_modal_rect_for(macos_kitty, ActiveOverlay::PlayOptions, ModalProportion::Fitted, true)
                .unwrap();
        assert_eq!((sprout_fit.width, sprout_fit.height), (88, 24));

        // Settings on macOS Kitty: Fitted stays capped, Classic preserves legacy 82%x74%
        let set_fit_savage =
            settings_modal_rect_for(macos_kitty, ModalProportion::Fitted, false);
        let set_fit_sprout =
            settings_modal_rect_for(macos_kitty, ModalProportion::Fitted, true);
        let set_bal =
            settings_modal_rect_for(macos_kitty, ModalProportion::Balanced, false);
        let set_cls =
            settings_modal_rect_for(macos_kitty, ModalProportion::Classic, false);
        assert_eq!((set_fit_savage.width, set_fit_savage.height), (118, 30));
        assert_eq!((set_fit_sprout.width, set_fit_sprout.height), (114, 26));
        assert_eq!((set_bal.width, set_bal.height), (136, 36));
        assert!(set_cls.width >= 175 && set_cls.height >= 45);

        // Arch Linux Kitty (136x36) remains balanced & readable
        let arch_set = settings_modal_rect_for(arch_kitty, ModalProportion::Fitted, false);
        assert_eq!((arch_set.width, arch_set.height), (118, 30));

        // Utility popups (Cast, Remote, Filter, PlaylistPicker, MusicSettings, Login) honor ModalProportion
        for (overlay, fit_dims, bal_dims) in [
            (ActiveOverlay::Cast, (84, 22), (96, 26)),
            (ActiveOverlay::Remote, (78, 30), (90, 34)),
            (ActiveOverlay::Share, (82, 32), (94, 36)),
            (ActiveOverlay::Filter, (86, 20), (96, 22)),
            (ActiveOverlay::PlaylistPicker, (86, 24), (98, 28)),
            (ActiveOverlay::MusicSettings, (104, 25), (116, 29)),
            (ActiveOverlay::Login, (116, 30), (130, 34)),
            (ActiveOverlay::MusicEq, (128, 32), (142, 36)),
            (ActiveOverlay::MusicAlbum, (136, 36), (150, 40)),
            (ActiveOverlay::Analytics, (116, 26), (134, 32)),
            (ActiveOverlay::Calendar, (142, 36), (156, 40)),
            (ActiveOverlay::Update, (136, 34), (150, 38)),
        ] {
            let r_fit =
                active_modal_rect_for(macos_kitty, overlay, ModalProportion::Fitted, false)
                    .unwrap();
            let r_bal =
                active_modal_rect_for(macos_kitty, overlay, ModalProportion::Balanced, false)
                    .unwrap();
            let r_cls =
                active_modal_rect_for(macos_kitty, overlay, ModalProportion::Classic, false)
                    .unwrap();
            assert_eq!((r_fit.width, r_fit.height), fit_dims, "Fitted mismatch on {overlay:?}");
            assert_eq!((r_bal.width, r_bal.height), bal_dims, "Balanced mismatch on {overlay:?}");
            assert!(
                r_cls.width > r_bal.width && r_cls.height > r_bal.height,
                "Classic should remain spacious on {overlay:?}"
            );
        }
    }

    #[test]
    fn test_focused_stream_prefetch_debounce_guards_and_cache_cap() {
        use crate::api::ytdlp::ResolvedStreamLadder;
        use crate::config::NetworkMode;

        let mut st = AppState::new(Config::default());
        let vid = VideoItem {
            id: "dQw4w9WgXcQ".into(),
            title: "Prefetch Target".into(),
            duration: Some(212),
            ..Default::default()
        };
        if let Some((_, rec)) = st
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::Recommended)
        {
            rec.push(vid.clone());
        }
        st.active_category = 1;
        st.category_cursors[1] = 0;

        let t0 = Instant::now();
        let now_ts = 1_800_000_000i64;
        // Initial observation arms the 750ms debounce timer without firing
        assert_eq!(st.poll_focused_stream_prefetch(t0, now_ts), None);
        // Before 750ms -> still None
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_millis(500), now_ts),
            None
        );
        // At >= 750ms -> fires once and locks prefetch_in_flight
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_millis(800), now_ts),
            Some("dQw4w9WgXcQ".to_string())
        );
        // Second call while in-flight -> skipped
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_secs(2), now_ts),
            None
        );

        // Even if the probe fails (no ladder cached) and in-flight clears, 5-minute cooldown
        // prevents an infinite 750ms retry loop while the user rests on that card.
        st.prefetch_in_flight = None;
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_secs(3), now_ts + 10),
            None
        );
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_secs(4), now_ts + 10),
            None
        );

        // Once cooldown expires AND cached as fresh -> still skipped
        st.cache_stream_ladder(
            "dQw4w9WgXcQ",
            ResolvedStreamLadder {
                video_id: "dQw4w9WgXcQ".into(),
                resolved_at_unix: now_ts + 400,
                video_variants: Vec::new(),
                audio_variants: Vec::new(),
                preferred_sub_url: None,
                subtitles: Vec::new(),
                storyboard: None,
            },
        );
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_secs(5), now_ts + 400),
            None
        );

        // UltraSaver mode disables prefetch completely
        st.stream_ladder_cache.clear();
        st.prefetch_cooldown.clear();
        st.config.network_mode = NetworkMode::UltraSaver;
        assert_eq!(st.poll_focused_stream_prefetch(t0, now_ts), None);
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_secs(5), now_ts),
            None
        );

        // Livestream cards are never prefetched
        st.prefetch_cooldown.clear();
        st.config.network_mode = NetworkMode::Normal;
        if let Some((_, rec)) = st
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::Recommended)
        {
            rec[0].is_live = Some(true);
        }
        assert_eq!(st.poll_focused_stream_prefetch(t0, now_ts), None);
        assert_eq!(
            st.poll_focused_stream_prefetch(t0 + Duration::from_secs(5), now_ts),
            None
        );

        // Bounded cache eviction keeps stream_ladder_cache <= 64 entries
        for i in 0..80 {
            let id = format!("vid_{i:03}");
            st.cache_stream_ladder(
                &id,
                ResolvedStreamLadder {
                    video_id: id.clone(),
                    resolved_at_unix: now_ts + i as i64,
                    video_variants: Vec::new(),
                    audio_variants: Vec::new(),
                    preferred_sub_url: None,
                    subtitles: Vec::new(),
                    storyboard: None,
                },
            );
        }
        assert!(st.stream_ladder_cache.len() <= 64);
        assert!(st.stream_ladder_cache.contains_key("vid_079"));
    }

    #[test]
    fn test_mark_video_watched_removes_from_recommended_and_adds_to_history() {
        let mut st = AppState::new(Config::default());
        let v1 = VideoItem {
            id: "home_v1".into(),
            title: "First Video".into(),
            ..Default::default()
        };
        let v2 = VideoItem {
            id: "home_v2".into(),
            title: "Second Video".into(),
            ..Default::default()
        };
        if let Some((_, rec)) = st
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::Recommended)
        {
            *rec = vec![v1.clone(), v2.clone()];
        }
        st.active_category = st
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Recommended)
            .unwrap();

        st.mark_video_watched(&v1);

        let rec_filtered = st.current_filtered_videos();
        assert_eq!(rec_filtered.len(), 1);
        assert_eq!(rec_filtered[0].id, "home_v2");

        let hist_items = &st
            .categories
            .iter()
            .find(|(c, _)| *c == Category::History)
            .unwrap()
            .1;
        assert_eq!(hist_items.len(), 1);
        assert_eq!(hist_items[0].id, "home_v1");
    }

    #[test]
    fn test_shorts_excluded_from_home_feed_only_live_in_shorts() {
        let mut st = AppState::new(Config::default());
        let long_vid = VideoItem {
            id: "long_home_1".into(),
            title: "Deep Architecture Talk".into(),
            duration: Some(1200),
            ..Default::default()
        };
        let short_by_flag = VideoItem {
            id: "short_flg_1".into(),
            title: "45s Reel Short".into(),
            duration: Some(45),
            is_short_flag: true,
            ..Default::default()
        };
        let short_by_url = VideoItem {
            id: "short_url_1".into(),
            title: "Shorts URL Clip".into(),
            webpage_url: Some("https://www.youtube.com/shorts/short_url_1".into()),
            ..Default::default()
        };
        let short_by_label = VideoItem {
            id: "short_lbl_1".into(),
            title: "Tagged Short".into(),
            duration_string: Some("SHORT".into()),
            ..Default::default()
        };

        if let Some((_, rec)) = st
            .categories
            .iter_mut()
            .find(|(c, _)| *c == Category::Recommended)
        {
            *rec = vec![
                long_vid.clone(),
                short_by_flag.clone(),
                short_by_url.clone(),
                short_by_label.clone(),
            ];
        }
        st.active_category = st
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Recommended)
            .unwrap();

        let rec_filtered = st.current_filtered_videos();
        assert_eq!(rec_filtered.len(), 1);
        assert_eq!(rec_filtered[0].id, "long_home_1");

        st.prune_watched_from_recommended();
        assert_eq!(st.categories[st.active_category].1.len(), 1);

        st.shorts_suggested = vec![short_by_flag, short_by_url, short_by_label];
        st.sync_active_shorts_list();
        st.active_category = st
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Shorts)
            .unwrap();
        assert_eq!(st.current_filtered_videos().len(), 3);
    }

    #[test]
    fn test_reddit_comment_tree_nesting_collapse_and_sub_reply() {
        let mut st = AppState::new(Config::default());
        st.detail_comments = vec![VideoComment {
            id: "root_1".into(),
            author: "@Stay_positive_Test_negative".into(),
            published_text: "17 hours ago".into(),
            text: "Truly a sad day to see Toyota go down this route".into(),
            like_count_text: "168".into(),
            reply_count: 3,
            replies_expanded: true,
            replies: vec![
                VideoComment {
                    id: "rep_1".into(),
                    author: "@audreymiller3056".into(),
                    published_text: "15 hours ago".into(),
                    text: "yep, just buy another brand at this point".into(),
                    like_count_text: "7".into(),
                    ..Default::default()
                },
                VideoComment {
                    id: "rep_2".into(),
                    author: "@toddbender3463".into(),
                    published_text: "13 hours ago".into(),
                    text: "@audreymiller3056 it is still sitting at the top".into(),
                    like_count_text: "6".into(),
                    ..Default::default()
                },
                VideoComment {
                    id: "rep_3".into(),
                    author: "@chicagotypewriter2094".into(),
                    published_text: "4 hours ago".into(),
                    text: "@toddbender3463 nah, the gap is shrinking".into(),
                    like_count_text: "0".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }];

        let rows = st.build_comment_tree();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].depth, 0);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[2].depth, 2);
        assert_eq!(rows[3].depth, 3);

        // Collapse middle sub-comment `rep_2`; hides `rep_3` while keeping `rep_1` & `rep_2`
        st.detail_comment_collapsed.insert("rep_2".into());
        let collapsed_rows = st.build_comment_tree();
        assert_eq!(collapsed_rows.len(), 3);
        assert!(collapsed_rows[2].collapsed);
        assert_eq!(collapsed_rows[2].child_count, 1);

        // Reply directly to nested `rep_2`; auto-expands `rep_2` and inserts beneath it
        assert!(st.insert_comment_reply(
            "root_1",
            "rep_2",
            VideoComment {
                id: "local_sub_1".into(),
                author: "@you".into(),
                text: "@toddbender3463 fair point".into(),
                is_self: true,
                ..Default::default()
            }
        ));
        let updated = st.build_comment_tree();
        assert_eq!(updated.len(), 5);
        assert_eq!(updated[3].comment.id, "local_sub_1");
        assert_eq!(updated[3].depth, 3);
    }

    #[test]
    fn test_search_query_parser_hybrid_rrf_ranking_and_thumb_backoff() {
        let parsed = parse_search_query("distributed \"event driven\" @gaurav -shorts is:4k is:unwatched");
        assert_eq!(parsed.tokens, vec!["distributed", "event", "driven"]);
        assert_eq!(parsed.exact_phrases, vec!["event driven"]);
        assert_eq!(parsed.channel_filter.as_deref(), Some("gaurav"));
        assert_eq!(parsed.excluded_terms, vec!["shorts"]);
        assert!(parsed.only_4k);
        assert!(parsed.only_unwatched);
        assert_eq!(parsed.api_query, "distributed \"event driven\" gaurav -shorts");

        let mut st = AppState::new(Config::default());
        st.search_query = "system architecture".into();
        st.search_results = vec![
            VideoItem {
                id: "highview_sht".into(),
                title: "Architecture in 50s".into(),
                duration: Some(45),
                duration_string: Some("SHORT".into()),
                view_count: Some(5_000_000),
                yt_rank: Some(4),
                ..Default::default()
            },
            VideoItem {
                id: "top_ml_video".into(),
                title: "Designing Scalable Production Backends".into(),
                uploader: Some("ByteByteGo".into()),
                duration: Some(1400),
                view_count: Some(400_000),
                channel_verified: true,
                yt_rank: Some(0),
                ..Default::default()
            },
        ];

        let ranked = st.combined_search_items();
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].id, "top_ml_video");

        // Thumbnail backoff & manual reset
        st.queue_thumb_with_priority("vid12345678", "", ThumbPriority::Visible);
        st.queue_thumb_with_priority("vid12345678", "https://i.ytimg.com/vi/vid12345678/hq720.jpg", ThumbPriority::Focused);
        assert_eq!(st.pending_thumb_requests.len(), 1);
        assert_eq!(st.pending_thumb_requests[0].priority, ThumbPriority::Focused);
        st.failed_thumbs.insert(
            "bad12345678".into(),
            FailedThumbEntry {
                attempts: 3,
                next_retry_at: Instant::now() + Duration::from_secs(30),
            },
        );
        assert!(st.is_thumb_failed("bad12345678"));
        st.retry_failed_thumbs();
        assert!(!st.is_thumb_failed("bad12345678"));
    }

    #[test]
    fn test_note_track_eof_stops_after_consecutive_instant_eofs() {
        let mut music = YtmMusicState::default();

        // Normal-length tracks always advance and reset the counter.
        assert!(music.note_track_eof(180.0));
        assert!(music.note_track_eof(0.0));
        assert!(music.note_track_eof(1.5));
        assert!(music.note_track_eof(200.0));
        assert_eq!(music.consecutive_instant_eofs, 0);

        // Three failed starts in a row stop auto-advance and reset.
        assert!(music.note_track_eof(0.0));
        assert!(music.note_track_eof(2.9));
        assert!(!music.note_track_eof(0.0));
        assert_eq!(music.consecutive_instant_eofs, 0);
        assert!(music.note_track_eof(0.0));
    }

    #[test]
    fn test_schedule_debounced_search_respects_scope_and_empty_query() {
        let mut st = AppState::new(Config::default());
        st.search_scope = SearchScope::All;
        st.search_query = "nightcore".to_string();
        st.schedule_debounced_search();
        assert_eq!(st.search_generation, 1);
        assert!(st.search_last_typed.is_some());
        assert!(st.search_pending_local);
        assert!(st.search_pending_suggest);
        assert!(st.search_pending_remote);
        assert!(!st.is_searching_remote);

        // Cached/Subscribed scopes must never queue remote suggestions or remote search.
        st.search_scope = SearchScope::Cached;
        st.search_query.push('!');
        st.schedule_debounced_search();
        assert_eq!(st.search_generation, 2);
        assert!(st.search_pending_local);
        assert!(!st.search_pending_suggest);
        assert!(!st.search_pending_remote);

        // Clearing the query clears remote/suggestions and only refreshes local cache after pause.
        st.search_scope = SearchScope::All;
        st.search_query.clear();
        st.search_suggestions = vec!["old".to_string()];
        st.schedule_debounced_search();
        assert_eq!(st.search_generation, 3);
        assert!(st.search_pending_local);
        assert!(!st.search_pending_suggest);
        assert!(!st.search_pending_remote);
        assert!(st.search_suggestions.is_empty());
    }

    #[test]
    fn test_members_only_toggle_filters_home_feed_and_keeps_short_standard_videos() {
        let mut st = AppState::new(Config::default());
        assert!(!st.config.show_members_only_videos);
        let rec_idx = st
            .categories
            .iter()
            .position(|(c, _)| *c == Category::Recommended)
            .unwrap();
        st.active_category = rec_idx;
        st.categories[rec_idx].1 = vec![
            VideoItem {
                id: "mem_vid_001".into(),
                title: "Members Only Perk".into(),
                duration: Some(900),
                is_members_only: true,
                ..Default::default()
            },
            VideoItem {
                id: "norm_short_".into(),
                title: "45s Trailer".into(),
                duration: Some(45),
                ..Default::default()
            },
            VideoItem {
                id: "real_short_".into(),
                title: "Vertical Short".into(),
                duration: Some(30),
                duration_string: Some("SHORT".into()),
                is_short_flag: true,
                ..Default::default()
            },
        ];

        // Default OFF: members-only & real Shorts hidden, regular 45s video kept.
        let hidden = st.current_filtered_videos();
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].id, "norm_short_");

        // Toggle ON: members-only revealed immediately; Shorts remain excluded.
        st.config.show_members_only_videos = true;
        let shown = st.current_filtered_videos();
        let ids: Vec<&str> = shown.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, vec!["mem_vid_001", "norm_short_"]);
    }

    #[test]
    fn test_live_chat_ring_buffer_dedup_deletions_and_follow_live() {
        let mut lc = LiveChatState::new();
        lc.begin_session("LIVEVID0001", LiveChatMode::LiveChat);
        assert!(lc.follow_live);

        lc.push_optimistic_self_message(LiveChatMessage {
            id: "optimistic-1".into(),
            author: "Me".into(),
            is_self: true,
            text: "hello live!".into(),
            ..Default::default()
        });
        assert_eq!(lc.messages.len(), 1);

        // Echoed server message with identical text replaces optimistic entry cleanly
        let added = lc.apply_poll_batch(LiveChatPollResult {
            messages: vec![
                LiveChatMessage {
                    id: "srv-1".into(),
                    author: "Me".into(),
                    text: "hello live!".into(),
                    ..Default::default()
                },
                LiveChatMessage {
                    id: "srv-2".into(),
                    author: "Troll".into(),
                    author_channel_id: "UC_TROLL".into(),
                    text: "bad msg".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        assert_eq!(added.len(), 2);
        assert_eq!(lc.messages.len(), 2);
        assert_eq!(lc.messages[0].id, "srv-1");
        assert!(lc.messages[0].is_self);

        // Scrolling up pauses follow_live; jump_to_live resumes
        lc.scroll_up(1);
        assert!(!lc.follow_live);
        lc.jump_to_live();
        assert!(lc.follow_live);

        // Moderation author deletion removes matching messages
        lc.apply_poll_batch(LiveChatPollResult {
            deleted_author_ids: vec!["UC_TROLL".into()],
            ..Default::default()
        });
        assert_eq!(lc.messages.len(), 1);
        assert_eq!(lc.messages[0].id, "srv-1");
    }

    #[test]
    fn test_history_subtabs_filter_counts_and_cursor_reset() {
        let mut st = AppState::new(Config::default());
        let hist_idx = st
            .categories
            .iter()
            .position(|(c, _)| *c == Category::History)
            .expect("History category");
        st.active_category = hist_idx;
        st.categories[hist_idx].1 = vec![
            VideoItem {
                id: "vid_regular_1".into(),
                title: "Regular Video".into(),
                duration: Some(900),
                ..Default::default()
            },
            VideoItem {
                id: "vid_short_flag".into(),
                title: "Short via flag".into(),
                is_short_flag: true,
                duration: Some(45),
                ..Default::default()
            },
            VideoItem {
                id: "vid_short_url".into(),
                title: "Short via URL".into(),
                webpage_url: Some("https://www.youtube.com/shorts/vid_short_url".into()),
                duration: Some(30),
                ..Default::default()
            },
        ];

        assert_eq!(st.history_subtab_counts(), (3, 1, 2));
        assert_eq!(st.current_filtered_videos().len(), 3);

        st.category_cursors[hist_idx] = 2;
        st.set_history_filter(HistoryFilter::Videos);
        assert_eq!(st.category_cursors[hist_idx], 0);
        let vids = st.current_filtered_videos();
        assert_eq!(vids.len(), 1);
        assert_eq!(vids[0].id, "vid_regular_1");

        st.set_history_filter(HistoryFilter::Shorts);
        // Explicit History subtab stays consistent even when global ContentFilter::Longform is active
        st.content_filter = ContentFilter::Longform;
        let shorts = st.current_filtered_videos();
        assert_eq!(shorts.len(), 2);
        assert!(shorts.iter().all(|v| v.is_shorts()));

        // Underlying raw History list stays untouched for SQLite persistence
        assert_eq!(st.categories[hist_idx].1.len(), 3);
    }
}
