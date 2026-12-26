//! Fast HTTP/RSS client for zero-subprocess YouTube channel feed refreshes.
//! Fetches public Atom XML feeds in <150ms for the 7-day Upload Radar & channel checks.

use crate::db::cache::{is_valid_yt_video_id, normalize_thumb_url, Thumbnail, VideoChapter, VideoItem};
use crate::error::{AppError, Result};
use crate::services::auth::{now_unix_secs, GoogleAccountSession, PHAENNA_USER_AGENT};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, USER_AGENT};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use tokio::sync::RwLock;

const INNERTUBE_CLIENT_VERSION: &str = "2.20261206.00.00";
const INNERTUBE_CONTEXT_TTL_SECS: i64 = 6 * 3600;

/// Live browser-parity InnerTube `WEB` client context bootstrapped from `https://www.youtube.com/`.
#[derive(Debug, Clone)]
pub struct InnerTubeClientContext {
    pub client_version: String,
    pub visitor_data: Option<String>,
    pub gl: String,
    pub hl: String,
    pub session_index: String,
    pub utc_offset_minutes: i32,
    pub time_zone: Option<String>,
    pub fetched_at: i64,
}

impl Default for InnerTubeClientContext {
    fn default() -> Self {
        let (utc_offset_minutes, time_zone) = detect_local_timezone_and_offset();
        Self {
            client_version: INNERTUBE_CLIENT_VERSION.to_string(),
            visitor_data: None,
            gl: "US".to_string(),
            hl: "en".to_string(),
            session_index: "0".to_string(),
            utc_offset_minutes,
            time_zone,
            fetched_at: 0,
        }
    }
}

/// Home Feed topic filter chip extracted from `feedFilterChipBarRenderer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeTopicChip {
    pub label: String,
    pub continuation: Option<String>,
    pub selected: bool,
}

static INNERTUBE_CTX_CACHE: OnceLock<RwLock<HashMap<String, InnerTubeClientContext>>> =
    OnceLock::new();
static LOCAL_TZ_CACHE: OnceLock<(i32, Option<String>)> = OnceLock::new();

fn innertube_ctx_cache() -> &'static RwLock<HashMap<String, InnerTubeClientContext>> {
    INNERTUBE_CTX_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn detect_local_timezone_and_offset() -> (i32, Option<String>) {
    LOCAL_TZ_CACHE
        .get_or_init(|| {
            let tz = std::env::var("TZ")
                .ok()
                .map(|s| s.trim().trim_start_matches(':').to_string())
                .filter(|s| s.contains('/') && !s.starts_with('/'))
                .or_else(|| {
                    std::fs::read_link("/etc/localtime")
                        .ok()
                        .and_then(|p| {
                            let s = p.to_string_lossy().into_owned();
                            s.split("zoneinfo/").nth(1).map(|z| z.to_string())
                        })
                        .filter(|s| !s.is_empty())
                });

            let offset_mins = std::process::Command::new("date")
                .arg("+%z")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| parse_tz_offset_hhmm(s.trim()))
                .unwrap_or(0);

            (offset_mins, tz)
        })
        .clone()
}

fn parse_tz_offset_hhmm(raw: &str) -> Option<i32> {
    if raw.len() < 5 {
        return None;
    }
    let sign = match raw.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hh: i32 = raw[1..3].parse().ok()?;
    let mm: i32 = raw[3..5].parse().ok()?;
    if hh > 14 || mm >= 60 {
        return None;
    }
    Some(sign * (hh * 60 + mm))
}

fn context_cache_key(session: Option<&GoogleAccountSession>) -> String {
    match session {
        Some(s) => format!(
            "{}:{}",
            s.account_id,
            s.active_profile_page_id.as_deref().unwrap_or("personal")
        ),
        None => "guest".to_string(),
    }
}

/// Clear cached YouTube `ytcfg` client contexts (call on account/profile switch or sign-out).
pub async fn invalidate_innertube_context_cache() {
    let mut guard = innertube_ctx_cache().write().await;
    guard.clear();
}

fn extract_json_string_field(haystack: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search_from = 0usize;
    while let Some(rel) = haystack[search_from..].find(&needle) {
        let mut idx = search_from + rel + needle.len();
        let bytes = haystack.as_bytes();
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx < bytes.len() && bytes[idx] == b':' {
            idx += 1;
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < bytes.len() && bytes[idx] == b'"' {
                idx += 1;
                let mut out = String::new();
                let mut escaped = false;
                while idx < bytes.len() {
                    let b = bytes[idx];
                    idx += 1;
                    if escaped {
                        match b {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' if idx + 4 <= bytes.len() => {
                                if let Ok(hex_str) = std::str::from_utf8(&bytes[idx..idx + 4]) {
                                    if let Ok(code) = u32::from_str_radix(hex_str, 16) {
                                        if let Some(ch) = char::from_u32(code) {
                                            out.push(ch);
                                            idx += 4;
                                        }
                                    }
                                }
                            }
                            _ => out.push(b as char),
                        }
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        if !out.is_empty() {
                            return Some(out);
                        }
                        break;
                    } else {
                        out.push(b as char);
                    }
                }
            }
        }
        search_from = idx.min(haystack.len());
    }
    None
}

/// Parse live YouTube `ytcfg` bootstrap fields (`INNERTUBE_CLIENT_VERSION`, `VISITOR_DATA`, `GL`, `HL`, `SESSION_INDEX`) from HTML.
pub fn parse_ytcfg_from_html(html: &str) -> InnerTubeClientContext {
    let mut ctx = InnerTubeClientContext::default();
    if let Some(ver) = extract_json_string_field(html, "INNERTUBE_CLIENT_VERSION") {
        if ver.starts_with("2.") && ver.len() >= 10 && ver.len() <= 32 {
            ctx.client_version = ver;
        }
    }
    if let Some(vd) = extract_json_string_field(html, "VISITOR_DATA") {
        if vd.len() >= 8
            && vd.len() <= 2048
            && !vd.contains("u003")
            && vd.bytes().all(|b| b > 0x20 && b < 0x7F)
        {
            ctx.visitor_data = Some(vd);
        }
    }
    if let Some(gl) = extract_json_string_field(html, "GL") {
        if gl.len() == 2 && gl.chars().all(|c| c.is_ascii_alphabetic()) {
            ctx.gl = gl.to_ascii_uppercase();
        }
    }
    // Keep English UI strings for reliable metadata/badge parsing while preserving real `gl`, `visitorData`, timezone & cookies.
    if let Some(hl) = extract_json_string_field(html, "HL") {
        if hl.to_ascii_lowercase().starts_with("en") && hl.len() <= 8 {
            ctx.hl = hl;
        }
    }
    if let Some(si) = extract_json_string_field(html, "SESSION_INDEX") {
        if !si.is_empty() && si.chars().all(|c| c.is_ascii_digit()) {
            ctx.session_index = si;
        }
    }
    ctx.fetched_at = now_unix_secs();
    ctx
}

/// Resolve (or lazily bootstrap from `https://www.youtube.com/`) a live browser-parity InnerTube `WEB` context.
pub async fn resolve_innertube_context(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
) -> InnerTubeClientContext {
    let key = context_cache_key(session);
    let now = now_unix_secs();
    {
        let guard = innertube_ctx_cache().read().await;
        if let Some(cached) = guard.get(&key) {
            if now.saturating_sub(cached.fetched_at) < INNERTUBE_CONTEXT_TTL_SECS {
                return cached.clone();
            }
        }
    }

    let mut req = client
        .get("https://www.youtube.com/")
        .timeout(std::time::Duration::from_secs(10))
        .header(USER_AGENT, PHAENNA_USER_AGENT)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "en-US,en;q=0.9");

    if let Some(sess) = session {
        if let Some(cookie_hdr) = sess.cookie_header() {
            req = req.header(COOKIE, cookie_hdr);
        }
        if let Some(profile) = sess.active_profile() {
            req = req.header("X-Goog-PageId", &profile.page_id);
        }
    }

    let (mut ctx, ok_bootstrap) = match req.send().await {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(html) => {
                let parsed = parse_ytcfg_from_html(&html);
                let got_live = html.contains("INNERTUBE_CLIENT_VERSION");
                (parsed, got_live)
            }
            Err(_) => (InnerTubeClientContext::default(), false),
        },
        _ => (InnerTubeClientContext::default(), false),
    };
    ctx.fetched_at = now;

    if ok_bootstrap {
        let mut guard = innertube_ctx_cache().write().await;
        guard.insert(key, ctx.clone());
    }
    ctx
}

async fn update_cached_visitor_data(
    session: Option<&GoogleAccountSession>,
    visitor_data: Option<&str>,
) {
    let Some(vd) = visitor_data.filter(|s| !s.is_empty()) else {
        return;
    };
    let key = context_cache_key(session);
    let mut guard = innertube_ctx_cache().write().await;
    if let Some(entry) = guard.get_mut(&key) {
        entry.visitor_data = Some(vd.to_string());
    }
}

fn build_web_client_context(ctx: &InnerTubeClientContext) -> serde_json::Value {
    let mut client_obj = serde_json::json!({
        "clientName": "WEB",
        "clientVersion": ctx.client_version,
        "hl": ctx.hl,
        "gl": ctx.gl,
        "platform": "DESKTOP",
        "browserName": "Chrome",
        "browserVersion": "131.0.0.0",
        "userAgent": PHAENNA_USER_AGENT,
        "utcOffsetMinutes": ctx.utc_offset_minutes
    });
    if let Some(ref vd) = ctx.visitor_data {
        client_obj["visitorData"] = serde_json::Value::String(vd.clone());
    }
    if let Some(ref tz) = ctx.time_zone {
        client_obj["timeZone"] = serde_json::Value::String(tz.clone());
    }
    serde_json::json!({
        "client": client_obj
    })
}

/// Map Phaenna internal feed keys onto YouTube InnerTube `browseId` targets.
pub fn browse_id_for_feed_key(feed_key: &str) -> Option<&'static str> {
    match feed_key {
        "recommended" | "shorts_suggested" => Some("FEwhat_to_watch"),
        "subscriptions" => Some("FEsubscriptions"),
        "history" => Some("FEhistory"),
        "watch_later" => Some("VLWL"),
        _ => None,
    }
}

/// Extracted InnerTube shelf page containing deduplicated videos, Shorts, topic chips, resume progress, and optional next continuation token.
#[derive(Debug, Clone, Default)]
pub struct InnerTubeShelfPage {
    pub videos: Vec<VideoItem>,
    pub shorts: Vec<VideoItem>,
    pub topic_chips: Vec<HomeTopicChip>,
    pub continuation: Option<String>,
    pub watched_progress: Vec<(String, u8)>,
    pub visitor_data: Option<String>,
}

/// Spotlight channel metadata extracted from YouTube InnerTube search `channelRenderer`.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct SearchChannelCard {
    pub channel_id: String,
    pub title: String,
    pub handle: Option<String>,
    pub subscriber_text: Option<String>,
    pub video_count_text: Option<String>,
    pub description: Option<String>,
    pub verified: bool,
    pub avatar_url: Option<String>,
}

/// Structured InnerTube `/youtubei/v1/search` page preserving native `yt_rank` order and isolating Shorts & noise shelves.
#[derive(Debug, Clone, Default)]
pub struct InnerTubeSearchPage {
    pub videos: Vec<VideoItem>,
    pub shorts: Vec<VideoItem>,
    pub channels: Vec<SearchChannelCard>,
    pub did_you_mean: Option<String>,
    pub estimated_results: Option<u64>,
    pub continuation: Option<String>,
}

/// Apply either isolated `SAPISIDHASH` + cookie headers or OAuth `Bearer` authorization to an InnerTube request.
pub fn apply_innertube_auth_headers(
    req: reqwest::RequestBuilder,
    session: &GoogleAccountSession,
) -> reqwest::RequestBuilder {
    apply_innertube_auth_headers_with_ctx(req, session, None, true)
}

fn apply_innertube_auth_headers_with_ctx(
    mut req: reqwest::RequestBuilder,
    session: &GoogleAccountSession,
    ctx: Option<&InnerTubeClientContext>,
    allow_oauth_bearer: bool,
) -> reqwest::RequestBuilder {
    let client_ver = ctx
        .map(|c| c.client_version.as_str())
        .unwrap_or(INNERTUBE_CLIENT_VERSION);
    let auth_user = ctx.map(|c| c.session_index.as_str()).unwrap_or("0");

    req = req
        .header(USER_AGENT, PHAENNA_USER_AGENT)
        .header(CONTENT_TYPE, "application/json")
        .header("Origin", "https://www.youtube.com")
        .header("X-Origin", "https://www.youtube.com")
        .header("Referer", "https://www.youtube.com/")
        .header("X-YouTube-Client-Name", "1")
        .header("X-YouTube-Client-Version", client_ver);

    if let Some(vd) = ctx.and_then(|c| c.visitor_data.as_deref()) {
        req = req.header("X-Goog-Visitor-Id", vd);
    }

    if let (Some(auth_hdr), Some(cookie_hdr)) = (
        session.sapisid_authorization("https://www.youtube.com", now_unix_secs()),
        session.cookie_header(),
    ) {
        req = req
            .header(AUTHORIZATION, auth_hdr)
            .header(COOKIE, cookie_hdr)
            .header("X-Goog-AuthUser", auth_user)
            .header("X-Youtube-Bootstrap-Logged-In", "true");
        if let Some(profile) = session.active_profile() {
            req = req.header("X-Goog-PageId", &profile.page_id);
        }
    } else if allow_oauth_bearer {
        if let Some(ref token) = session.access_token {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
    }
    req
}

/// Fetch a personalized YouTube shelf directly over HTTP/2 InnerTube (`youtubei/v1/browse`).
pub async fn fetch_innertube_shelf(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    browse_id: &str,
    continuation: Option<&str>,
) -> Result<InnerTubeShelfPage> {
    let is_home = browse_id == "FEwhat_to_watch";
    let ctx = resolve_innertube_context(client, Some(session)).await;

    let mut payload = serde_json::json!({
        "context": build_web_client_context(&ctx)
    });

    if let Some(cont) = continuation.filter(|c| !c.is_empty()) {
        payload["continuation"] = serde_json::Value::String(cont.to_string());
    } else {
        payload["browseId"] = serde_json::Value::String(browse_id.to_string());
    }

    let req = client
        .post("https://www.youtube.com/youtubei/v1/browse?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(12))
        .json(&payload);

    // WEB InnerTube FEwhat_to_watch does not accept Data API OAuth Bearer tokens; only send cookies+SAPISIDHASH.
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), !is_home)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::Http(format!("InnerTube browse HTTP {status}")));
    }

    let root: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid InnerTube JSON: {e}")))?;

    let page = if is_home {
        parse_innertube_home_json(&root)
    } else {
        parse_innertube_browse_json(&root)
    };
    update_cached_visitor_data(Some(session), page.visitor_data.as_deref()).await;
    Ok(page)
}

/// Fetch an unauthenticated public YouTube browse page (no cookies / no `SAPISIDHASH`).
async fn fetch_public_innertube_browse(
    client: &reqwest::Client,
    browse_id: Option<&str>,
    continuation: Option<&str>,
    use_home_parser: bool,
) -> Result<InnerTubeShelfPage> {
    let ctx = resolve_innertube_context(client, None).await;
    let mut payload = serde_json::json!({
        "context": build_web_client_context(&ctx)
    });

    if let Some(cont) = continuation.filter(|c| !c.is_empty()) {
        payload["continuation"] = serde_json::Value::String(cont.to_string());
    } else if let Some(bid) = browse_id {
        payload["browseId"] = serde_json::Value::String(bid.to_string());
    }

    let mut req = client
        .post("https://www.youtube.com/youtubei/v1/browse?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(12))
        .header(USER_AGENT, PHAENNA_USER_AGENT)
        .header(CONTENT_TYPE, "application/json")
        .header("Origin", "https://www.youtube.com")
        .header("X-Origin", "https://www.youtube.com")
        .header("Referer", "https://www.youtube.com/")
        .header("X-YouTube-Client-Name", "1")
        .header("X-YouTube-Client-Version", &ctx.client_version);
    if let Some(ref vd) = ctx.visitor_data {
        req = req.header("X-Goog-Visitor-Id", vd);
    }

    let resp = req.json(&payload).send().await?;

    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::Http(format!("Public InnerTube browse HTTP {status}")));
    }

    let root: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid public InnerTube JSON: {e}")))?;

    let page = if use_home_parser {
        parse_innertube_home_json(&root)
    } else {
        parse_innertube_browse_json(&root)
    };
    update_cached_visitor_data(None, page.visitor_data.as_deref()).await;
    Ok(page)
}

/// Fetch a clean, unlogged-in public YouTube Home/Explore feed for Guest Mode.
/// Never sends user cookies or account auth headers.
pub async fn fetch_public_guest_home_feed(
    client: &reqwest::Client,
    continuation: Option<&str>,
) -> Result<InnerTubeShelfPage> {
    if let Some(tok) = continuation.filter(|c| !c.is_empty()) {
        return fetch_public_innertube_browse(client, None, Some(tok), true).await;
    }

    let mut last_err = None;
    for browse_id in ["FEwhat_to_watch", "FEexplore", "FEtrending"] {
        let use_home = browse_id == "FEwhat_to_watch";
        match fetch_public_innertube_browse(client, Some(browse_id), None, use_home).await {
            Ok(page) if !page.videos.is_empty() => return Ok(page),
            Ok(_) => continue,
            Err(e) => last_err = Some(e),
        }
    }

    if let Some(err) = last_err {
        Err(err)
    } else {
        Ok(InnerTubeShelfPage::default())
    }
}

/// Send a real YouTube recommendation feedback signal (`Not Interested` or `Don't Recommend Channel`)
/// via `/youtubei/v1/feedback` so YouTube's server-side algorithm learns from dismissals.
pub async fn send_innertube_feedback(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    feedback_token: &str,
) -> Result<()> {
    let tok = feedback_token.trim();
    if tok.is_empty() || !session.capabilities().innertube_cookies {
        return Ok(());
    }
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let payload = serde_json::json!({
        "context": build_web_client_context(&ctx),
        "feedbackTokens": [tok],
        "isFeedbackTokenUnencrypted": false
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/feedback?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(8))
        .json(&payload);
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), false)
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!(
            "InnerTube feedback HTTP {}",
            resp.status()
        )));
    }
    Ok(())
}

/// Sync a video to/from the user's real YouTube Watch Later playlist (`VLWL`).
pub async fn innertube_edit_watch_later(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    video_id: &str,
    add: bool,
) -> Result<()> {
    if session.sapisid().is_some() {
        let action = if add {
            serde_json::json!({
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": video_id
            })
        } else {
            serde_json::json!({
                "action": "ACTION_REMOVE_VIDEO_BY_VIDEO_ID",
                "removedVideoId": video_id
            })
        };

        let payload = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": INNERTUBE_CLIENT_VERSION
                }
            },
            "playlistId": "WL",
            "actions": [action]
        });

        let req = client
            .post("https://www.youtube.com/youtubei/v1/browse/edit_playlist")
            .timeout(std::time::Duration::from_secs(8))
            .json(&payload);
        let resp = apply_innertube_auth_headers(req, session).send().await?;
        if !resp.status().is_success() {
            return Err(AppError::Http(format!(
                "Watch Later edit HTTP {}",
                resp.status()
            )));
        }
        return Ok(());
    }

    if add {
        if let Some(ref token) = session.access_token {
            let body = serde_json::json!({
                "snippet": {
                    "playlistId": "WL",
                    "resourceId": {
                        "kind": "youtube#video",
                        "videoId": video_id
                    }
                }
            });
            let resp = client
                .post("https://www.googleapis.com/youtube/v3/playlistItems?part=snippet")
                .timeout(std::time::Duration::from_secs(8))
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .json(&body)
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(AppError::Http(format!(
                    "YouTube Data API Watch Later HTTP {}",
                    resp.status()
                )));
            }
        }
    }

    Ok(())
}


#[derive(Debug, Clone, Default)]
pub struct UserPlaylistSummary {
    pub id: String,
    pub title: String,
    pub privacy: String,
    pub contains_video: bool,
}

fn collect_add_to_playlist_options(v: &serde_json::Value, out: &mut Vec<UserPlaylistSummary>) {
    match v {
        serde_json::Value::Object(map) => {
            if let Some(opt) = map.get("playlistAddToOptionRenderer") {
                if let Some(pid) = opt
                    .get("playlistId")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !out.iter().any(|p| p.id == pid) {
                        let title = extract_yt_text(opt.get("title"))
                            .unwrap_or_else(|| if pid == "WL" { "Watch Later".into() } else { pid.to_string() });
                        let contains = opt
                            .get("containsSelectedVideos")
                            .and_then(|x| x.as_str())
                            .is_some_and(|s| s.eq_ignore_ascii_case("ALL"));
                        let privacy = opt
                            .pointer("/privacyIcon/iconType")
                            .and_then(|x| x.as_str())
                            .unwrap_or("PRIVATE")
                            .to_string();
                        out.push(UserPlaylistSummary {
                            id: pid.to_string(),
                            title,
                            privacy,
                            contains_video: contains,
                        });
                    }
                }
            }
            for val in map.values() {
                collect_add_to_playlist_options(val, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_add_to_playlist_options(item, out);
            }
        }
        _ => {}
    }
}

/// Fetch all of the signed-in user's YouTube playlists + whether `video_id` is in each.
pub async fn fetch_playlists_for_video(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    video_id: &str,
) -> Result<Vec<UserPlaylistSummary>> {
    if !session.capabilities().innertube_cookies {
        return Err(AppError::Auth(
            "Sign in with YouTube cookies ([L]) to manage YouTube playlists".into(),
        ));
    }
    let clean_id = video_id.trim_start_matches("RD");
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let payload = serde_json::json!({
        "context": build_web_client_context(&ctx),
        "videoIds": [clean_id],
        "excludeWatchLater": false
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/playlist/get_add_to_playlist?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), false)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::Http(format_innertube_http_error(status, &body)));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid playlists JSON: {e}")))?;
    let mut out = Vec::new();
    collect_add_to_playlist_options(&json, &mut out);
    Ok(out)
}

/// Add or remove a video/song from any YouTube / YouTube Music playlist (`playlist_id`)
/// via InnerTube `/browse/edit_playlist`, verifying YouTube's response status so phone sync
/// is guaranteed (never silently succeeding on `STATUS_FAILED`).
pub async fn edit_youtube_playlist(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    playlist_id: &str,
    video_id: &str,
    add: bool,
) -> Result<()> {
    if !session.capabilities().innertube_cookies {
        return Err(AppError::Auth(
            "Sign in with YouTube cookies ([L]) to sync playlists with YouTube".into(),
        ));
    }
    let clean_pl = playlist_id.trim().trim_start_matches("VL");
    let clean_id = video_id.trim().trim_start_matches("RD");
    if clean_pl.is_empty() || clean_id.is_empty() {
        return Err(AppError::Parse("Invalid playlist or video ID".into()));
    }
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let action = if add {
        serde_json::json!({
            "addedVideoId": clean_id,
            "action": "ACTION_ADD_VIDEO",
            "dedupeOption": "DEDUPE_OPTION_SKIP"
        })
    } else {
        serde_json::json!({
            "removedVideoId": clean_id,
            "action": "ACTION_REMOVE_VIDEO_BY_VIDEO_ID"
        })
    };
    let payload = serde_json::json!({
        "context": build_web_client_context(&ctx),
        "playlistId": clean_pl,
        "actions": [action]
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/browse/edit_playlist?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), false)
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AppError::Http(format_innertube_http_error(status, &body)));
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
        if let Some(err_msg) = json
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            return Err(AppError::Http(format!("YouTube rejected edit: {err_msg}")));
        }
        if let Some(st) = json.get("status").and_then(|v| v.as_str()) {
            if st.eq_ignore_ascii_case("STATUS_FAILED") {
                let detail = json
                    .pointer("/actions/0/addToToastAction/item/notificationTextRenderer/text/simpleText")
                    .or_else(|| {
                        json.pointer("/actions/0/addToToastAction/item/notificationTextRenderer/text/runs/0/text")
                    })
                    .and_then(|v| v.as_str())
                    .unwrap_or("YouTube returned STATUS_FAILED (check sign-in cookies or playlist permissions)");
                return Err(AppError::Http(detail.to_string()));
            }
        }
    }
    Ok(())
}

/// Create a new YouTube playlist (optionally seeded with `initial_video_ids`) via `/playlist/create`.
pub async fn create_youtube_playlist(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    title: &str,
    privacy_status: &str,
    initial_video_ids: &[String],
) -> Result<String> {
    if !session.capabilities().innertube_cookies {
        return Err(AppError::Auth(
            "Sign in with YouTube cookies ([L]) to create playlists".into(),
        ));
    }
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return Err(AppError::Parse("Playlist name cannot be empty".into()));
    }
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let vids: Vec<String> = initial_video_ids
        .iter()
        .map(|v| v.trim_start_matches("RD").to_string())
        .filter(|v| !v.is_empty())
        .collect();
    let mut payload = serde_json::json!({
        "context": build_web_client_context(&ctx),
        "title": clean_title,
        "privacyStatus": privacy_status
    });
    if !vids.is_empty() {
        payload["videoIds"] = serde_json::json!(vids);
    }
    let req = client
        .post("https://www.youtube.com/youtubei/v1/playlist/create?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), false)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::Http(format_innertube_http_error(status, &body)));
    }
    let json: serde_json::Value = resp.json().await.unwrap_or_default();
    Ok(json
        .get("playlistId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string())
}

/// Delete a user-owned YouTube playlist via `/playlist/delete`.
pub async fn delete_youtube_playlist(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    playlist_id: &str,
) -> Result<()> {
    if !session.capabilities().innertube_cookies {
        return Err(AppError::Auth(
            "Sign in with YouTube cookies ([L]) to delete playlists".into(),
        ));
    }
    if playlist_id == "WL" || playlist_id == "LL" {
        return Err(AppError::Parse("Built-in YouTube playlists cannot be deleted".into()));
    }
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let payload = serde_json::json!({
        "context": build_web_client_context(&ctx),
        "playlistId": playlist_id
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/playlist/delete?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), false)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::Http(format_innertube_http_error(status, &body)));
    }
    Ok(())
}

/// Fetch all of the signed-in user's YouTube playlists (Watch Later + Private/Unlisted/Public playlists).
pub async fn fetch_user_playlists_catalog(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
) -> Result<Vec<UserPlaylistSummary>> {
    // `/playlist/get_add_to_playlist` with a dummy videoId reliably returns ALL user playlists
    // (including Watch Later + newly created private playlists) in YouTube's native order.
    let mut list = fetch_playlists_for_video(client, session, "dQw4w9WgXcQ").await?;
    // Ensure Watch Later ("WL") is always first
    if let Some(pos) = list.iter().position(|p| p.id == "WL") {
        let wl = list.remove(pos);
        list.insert(0, wl);
    } else {
        list.insert(
            0,
            UserPlaylistSummary {
                id: "WL".to_string(),
                title: "Watch Later".to_string(),
                privacy: "PRIVATE".to_string(),
                contains_video: false,
            },
        );
    }
    Ok(list)
}

/// Fetch videos belonging to any YouTube playlist (`playlist_id`, e.g. `"WL"` or `"PL..."`).
pub async fn fetch_playlist_videos(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    playlist_id: &str,
) -> Result<Vec<VideoItem>> {
    if !session.capabilities().innertube_cookies {
        return Err(AppError::Auth(
            "Sign in with YouTube cookies ([L]) to browse playlists".into(),
        ));
    }
    let browse_id = if playlist_id.starts_with("VL") {
        playlist_id.to_string()
    } else {
        format!("VL{playlist_id}")
    };
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let payload = serde_json::json!({
        "context": build_web_client_context(&ctx),
        "browseId": browse_id
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/browse?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(12))
        .json(&payload);
    let resp = apply_innertube_auth_headers_with_ctx(req, session, Some(&ctx), false)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::Http(format_innertube_http_error(status, &body)));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid playlist browse JSON: {e}")))?;
    let page = parse_innertube_browse_json(&json);
    Ok(page.videos)
}

/// Recursively extract normalized `VideoItem`s, resume overlays, and pagination token from any InnerTube browse JSON payload.
pub fn parse_innertube_browse_json(root: &serde_json::Value) -> InnerTubeShelfPage {
    let mut page = InnerTubeShelfPage {
        visitor_data: root
            .pointer("/responseContext/visitorData")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        ..Default::default()
    };
    let mut seen = HashSet::new();
    let mut fallback_continuation = None;
    collect_innertube_nodes(
        root,
        &mut page.videos,
        &mut page.watched_progress,
        &mut seen,
        &mut fallback_continuation,
    );
    page.continuation = extract_primary_browse_continuation(root).or(fallback_continuation);
    page
}

fn is_members_only_badge_text(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    low.contains("members only")
        || low.contains("members-only")
        || low.contains("members first")
        || low.contains("early access for members")
        || low == "members"
}

fn is_paid_promo_badge_text(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    low.contains("buy or rent")
        || low.contains("free with ads")
        || low.contains("sponsored")
        || low == "ad"
}

fn is_members_home_shelf_title(title: &str) -> bool {
    let low = title.trim().to_ascii_lowercase();
    low.contains("member")
}

fn is_shorts_home_shelf_title(title: &str) -> bool {
    let low = title.trim().to_ascii_lowercase();
    low == "shorts" || low.contains("shorts")
}

fn is_noise_home_shelf_title(title: &str) -> bool {
    let low = title.trim().to_ascii_lowercase();
    low.contains("breaking news")
        || low.contains("top news")
        || low.contains("playable")
        || low.contains("primetime")
        || low.contains("movies")
        || low.contains("free with ads")
        || low.contains("posts")
        || low.contains("sponsored")
        || low.contains("mixes")
        || low.contains("courses")
        || low.contains("shopping")
}

fn collect_topic_chips_recursive(node: &serde_json::Value, chips: &mut Vec<HomeTopicChip>) {
    match node {
        serde_json::Value::Object(map) => {
            if let Some(chip) = map.get("chipCloudChipRenderer") {
                if let Some(label) = extract_yt_text(chip.get("text"))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    if !chips
                        .iter()
                        .any(|c: &HomeTopicChip| c.label.eq_ignore_ascii_case(&label))
                    {
                        let selected = chip
                            .get("isSelected")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let continuation = chip
                            .pointer("/navigationEndpoint/continuationCommand/token")
                            .or_else(|| {
                                chip.pointer(
                                    "/navigationEndpoint/commandExecutorCommand/commands/0/continuationCommand/token",
                                )
                            })
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        chips.push(HomeTopicChip {
                            label,
                            continuation,
                            selected,
                        });
                    }
                }
                return;
            }
            if let Some(cvm) = map.get("chipViewModel") {
                if let Some(label) = cvm
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !chips
                        .iter()
                        .any(|c: &HomeTopicChip| c.label.eq_ignore_ascii_case(label))
                    {
                        let selected = cvm
                            .get("selected")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let continuation = cvm
                            .pointer("/onTap/innertubeCommand/continuationCommand/token")
                            .or_else(|| {
                                cvm.pointer(
                                    "/onTap/serialCommand/commands/0/innertubeCommand/continuationCommand/token",
                                )
                            })
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        chips.push(HomeTopicChip {
                            label: label.to_string(),
                            continuation,
                            selected,
                        });
                    }
                }
                return;
            }
            for val in map.values() {
                collect_topic_chips_recursive(val, chips);
            }
        }
        serde_json::Value::Array(arr) => {
            for it in arr {
                collect_topic_chips_recursive(it, chips);
            }
        }
        _ => {}
    }
}

fn extract_home_topic_chips(root: &serde_json::Value) -> Vec<HomeTopicChip> {
    let mut chips = Vec::new();
    if let Some(tabs) = root
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs")
        .and_then(|v| v.as_array())
    {
        let selected_tab = tabs
            .iter()
            .find(|t| {
                t.pointer("/tabRenderer/selected")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            })
            .or_else(|| tabs.first());
        if let Some(hdr) = selected_tab.and_then(|t| t.pointer("/tabRenderer/content/richGridRenderer/header")) {
            collect_topic_chips_recursive(hdr, &mut chips);
        }
    }
    if chips.is_empty() {
        if let Some(hdr) = root.get("header") {
            collect_topic_chips_recursive(hdr, &mut chips);
        }
    }
    chips
}

fn collect_home_shelf_shorts(
    node: &serde_json::Value,
    shorts_out: &mut Vec<VideoItem>,
    seen_shorts: &mut HashSet<String>,
) {
    match node {
        serde_json::Value::Object(map) => {
            if let Some(sl) = map.get("shortsLockupViewModel") {
                if let Some(item) = extract_video_from_shorts_lockup(sl) {
                    if seen_shorts.insert(item.id.clone()) {
                        shorts_out.push(item);
                    }
                }
                return;
            }
            if let Some(ri) = map.get("reelItemRenderer") {
                if let Some(item) = extract_video_from_reel_item(ri) {
                    if seen_shorts.insert(item.id.clone()) {
                        shorts_out.push(item);
                    }
                }
                return;
            }
            if let Some(vr) = map.get("videoRenderer") {
                if let Some(mut item) = extract_video_from_renderer(vr) {
                    item.is_short_flag = true;
                    if seen_shorts.insert(item.id.clone()) {
                        shorts_out.push(item);
                    }
                }
                return;
            }
            for val in map.values() {
                collect_home_shelf_shorts(val, shorts_out, seen_shorts);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_home_shelf_shorts(item, shorts_out, seen_shorts);
            }
        }
        _ => {}
    }
}

fn collect_home_members_shelf_videos(
    node: &serde_json::Value,
    out: &mut Vec<VideoItem>,
    seen: &mut HashSet<String>,
) {
    match node {
        serde_json::Value::Object(map) => {
            if map.contains_key("adSlotRenderer")
                || map.contains_key("inFeedAdLayoutRenderer")
                || map.contains_key("promotedSparklesWebRenderer")
                || map.contains_key("displayAdRenderer")
            {
                return;
            }
            if let Some(vr) = map.get("videoRenderer") {
                if let Some(mut item) = extract_video_from_renderer(vr) {
                    item.is_members_only = true;
                    if !item.is_shorts() && seen.insert(item.id.clone()) {
                        out.push(item);
                    }
                }
                return;
            }
            if let Some(lk) = map.get("lockupViewModel") {
                if let Some(mut item) = extract_video_from_lockup(lk) {
                    item.is_members_only = true;
                    if !item.is_shorts() && seen.insert(item.id.clone()) {
                        out.push(item);
                    }
                }
                return;
            }
            for val in map.values() {
                collect_home_members_shelf_videos(val, out, seen);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_home_members_shelf_videos(item, out, seen);
            }
        }
        _ => {}
    }
}

fn extract_rich_section_title(sec_content: &serde_json::Value) -> String {
    if let Some(rs) = sec_content.get("richShelfRenderer") {
        if let Some(t) = extract_yt_text(rs.get("title")) {
            return t;
        }
    }
    if let Some(gs) = sec_content.get("gridShelfViewModel") {
        if let Some(t) = gs
            .pointer("/header/sectionHeaderViewModel/headline/content")
            .and_then(|v| v.as_str())
            .or_else(|| {
                gs.pointer("/header/shelfHeaderViewModel/title/content")
                    .and_then(|v| v.as_str())
            })
        {
            return t.to_string();
        }
    }
    if let Some(sh) = sec_content.get("shelfRenderer") {
        if let Some(t) = extract_yt_text(sh.get("title")) {
            return t;
        }
    }
    if let Some(rs) = sec_content.get("reelShelfRenderer") {
        if let Some(t) = extract_yt_text(rs.get("title")) {
            return t;
        }
        return "Shorts".to_string();
    }
    String::new()
}

fn collect_home_grid_items(
    items: &[serde_json::Value],
    page: &mut InnerTubeShelfPage,
    deferred_members_shelf: &mut Vec<VideoItem>,
    seen_videos: &mut HashSet<String>,
    seen_shorts: &mut HashSet<String>,
) {
    for entry in items {
        let Some(obj) = entry.as_object() else {
            continue;
        };

        // Primary Home Feed card (`richItemRenderer`)
        if let Some(rich_item) = obj.get("richItemRenderer") {
            let Some(content) = rich_item.get("content").and_then(|v| v.as_object()) else {
                continue;
            };
            // Skip in-feed ads, promos, and feed nudges
            if content.contains_key("adSlotRenderer")
                || content.contains_key("inFeedAdLayoutRenderer")
                || content.contains_key("promotedSparklesWebRenderer")
                || content.contains_key("displayAdRenderer")
                || content.contains_key("feedNudgeRenderer")
                || content.contains_key("radioRenderer")
                || content.contains_key("playlistRenderer")
            {
                continue;
            }

            if let Some(vr) = content.get("videoRenderer") {
                if let Some(item) = extract_video_from_renderer(vr) {
                    if item.is_shorts() {
                        if seen_shorts.insert(item.id.clone()) {
                            page.shorts.push(item);
                        }
                    } else if seen_videos.insert(item.id.clone()) {
                        if let Some(pct) = extract_renderer_watched_pct(vr) {
                            page.watched_progress.push((item.id.clone(), pct));
                        }
                        page.videos.push(item);
                    }
                }
                continue;
            }

            if let Some(lk) = content.get("lockupViewModel") {
                if let Some(item) = extract_video_from_lockup(lk) {
                    if item.is_shorts() {
                        if seen_shorts.insert(item.id.clone()) {
                            page.shorts.push(item);
                        }
                    } else if seen_videos.insert(item.id.clone()) {
                        if let Some(pct) = extract_lockup_watched_pct(lk) {
                            page.watched_progress.push((item.id.clone(), pct));
                        }
                        page.videos.push(item);
                    }
                }
                continue;
            }

            if let Some(sl) = content.get("shortsLockupViewModel") {
                if let Some(item) = extract_video_from_shorts_lockup(sl) {
                    if seen_shorts.insert(item.id.clone()) {
                        page.shorts.push(item);
                    }
                }
                continue;
            }

            if let Some(ri) = content.get("reelItemRenderer") {
                if let Some(item) = extract_video_from_reel_item(ri) {
                    if seen_shorts.insert(item.id.clone()) {
                        page.shorts.push(item);
                    }
                }
                continue;
            }

            continue;
        }

        // Injected Home Feed shelf (`richSectionRenderer`): isolate Shorts, defer Members-only shelves, drop noise shelves
        if let Some(sec) = obj.get("richSectionRenderer") {
            let Some(sec_content) = sec.get("content") else {
                continue;
            };
            let title = extract_rich_section_title(sec_content);
            let is_reel_shelf = sec_content.get("reelShelfRenderer").is_some()
                || sec_content
                    .pointer("/richShelfRenderer/isShorts")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                || is_shorts_home_shelf_title(&title);

            if is_reel_shelf {
                collect_home_shelf_shorts(sec_content, &mut page.shorts, seen_shorts);
                continue;
            }
            if is_members_home_shelf_title(&title) {
                collect_home_members_shelf_videos(sec_content, deferred_members_shelf, seen_videos);
                continue;
            }
            if is_noise_home_shelf_title(&title) {
                continue;
            }
            // Check if an untitled `gridShelfViewModel` or `richShelfRenderer` contains Shorts cards
            let before_shorts = page.shorts.len();
            if sec_content.get("gridShelfViewModel").is_some()
                || sec_content.get("richShelfRenderer").is_some()
            {
                let mut probe_shorts = Vec::new();
                let mut probe_seen = seen_shorts.clone();
                collect_home_shelf_shorts(sec_content, &mut probe_shorts, &mut probe_seen);
                if !probe_shorts.is_empty() && before_shorts == page.shorts.len() {
                    for sh in probe_shorts {
                        if seen_shorts.insert(sh.id.clone()) {
                            page.shorts.push(sh);
                        }
                    }
                }
            }
            continue;
        }

        // Direct fallback for `continuationItemRenderer` at the tail of the grid
        if let Some(cont_item) = obj.get("continuationItemRenderer") {
            if let Some(tok) = extract_continuation_item_token(cont_item) {
                page.continuation = Some(tok);
            }
            continue;
        }
    }
}

/// Structured parser for YouTube Home Feed (`FEwhat_to_watch`) responses and continuations:
/// preserves YouTube's primary `richItemRenderer` ranking order, drops in-feed ads & noise shelves,
/// isolates Shorts shelves into `page.shorts`, flags & defers Members-only shelves, and extracts topic chips.
pub fn parse_innertube_home_json(root: &serde_json::Value) -> InnerTubeShelfPage {
    let mut page = InnerTubeShelfPage {
        visitor_data: root
            .pointer("/responseContext/visitorData")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        topic_chips: extract_home_topic_chips(root),
        ..Default::default()
    };

    let mut seen_videos = HashSet::new();
    let mut seen_shorts = HashSet::new();
    let mut deferred_members_shelf = Vec::new();
    let mut found_structured_container = false;

    if let Some(tabs) = root
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs")
        .and_then(|v| v.as_array())
    {
        let selected_tab = tabs
            .iter()
            .find(|t| {
                t.pointer("/tabRenderer/selected")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            })
            .or_else(|| tabs.first());

        if let Some(contents) = selected_tab
            .and_then(|t| t.pointer("/tabRenderer/content/richGridRenderer/contents"))
            .and_then(|v| v.as_array())
        {
            found_structured_container = true;
            collect_home_grid_items(
                contents,
                &mut page,
                &mut deferred_members_shelf,
                &mut seen_videos,
                &mut seen_shorts,
            );
        }
    }

    if let Some(actions) = root
        .get("onResponseReceivedActions")
        .and_then(|v| v.as_array())
    {
        for act in actions {
            if let Some(items) = act
                .pointer("/appendContinuationItemsAction/continuationItems")
                .or_else(|| act.pointer("/reloadContinuationItemsCommand/continuationItems"))
                .and_then(|v| v.as_array())
            {
                found_structured_container = true;
                collect_home_grid_items(
                    items,
                    &mut page,
                    &mut deferred_members_shelf,
                    &mut seen_videos,
                    &mut seen_shorts,
                );
            }
        }
    }

    if !found_structured_container {
        return parse_innertube_browse_json(root);
    }

    // Append any Members-only shelf videos *after* primary recommendations so they never hijack top slots
    // even when the user enables "Show Members-Only Videos" in Settings.
    page.videos.extend(deferred_members_shelf);

    if page.continuation.is_none() {
        page.continuation = extract_primary_browse_continuation(root);
    }
    page
}

/// Reload Home Feed (`FEwhat_to_watch`) using a topic chip continuation token (`feedFilterChipBarRenderer`).
pub async fn fetch_innertube_home_chip(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    continuation: Option<&str>,
) -> Result<InnerTubeShelfPage> {
    if let Some(sess) = session {
        fetch_innertube_shelf(client, sess, "FEwhat_to_watch", continuation).await
    } else {
        fetch_public_guest_home_feed(client, continuation).await
    }
}

fn extract_continuation_item_token(cont_item: &serde_json::Value) -> Option<String> {
    if let Some(tok) = cont_item
        .pointer("/continuationEndpoint/continuationCommand/token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(tok.to_string());
    }
    if let Some(cmds) = cont_item
        .pointer("/continuationEndpoint/commandExecutorCommand/commands")
        .and_then(|v| v.as_array())
    {
        for cmd in cmds {
            if let Some(tok) = cmd
                .pointer("/continuationCommand/token")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_string());
            }
        }
    }
    None
}

fn extract_last_continuation_from_array(arr: &[serde_json::Value]) -> Option<String> {
    for item in arr.iter().rev() {
        if let Some(cont_item) = item.get("continuationItemRenderer") {
            if let Some(tok) = extract_continuation_item_token(cont_item) {
                return Some(tok);
            }
        }
    }
    None
}

/// Prefer the main feed's continuation token (at the tail of `appendContinuationItemsAction`,
/// `richGridRenderer`, `sectionListRenderer`, `itemSectionRenderer`, or `playlistVideoListRenderer`)
/// instead of a nested shelf's continuation token that may appear earlier in the JSON tree.
fn extract_primary_browse_continuation(root: &serde_json::Value) -> Option<String> {
    if let Some(actions) = root
        .get("onResponseReceivedActions")
        .and_then(|v| v.as_array())
    {
        for act in actions.iter().rev() {
            if let Some(items) = act
                .pointer("/appendContinuationItemsAction/continuationItems")
                .or_else(|| act.pointer("/reloadContinuationItemsCommand/continuationItems"))
                .and_then(|v| v.as_array())
            {
                if let Some(tok) = extract_last_continuation_from_array(items) {
                    return Some(tok);
                }
            }
        }
    }

    if let Some(tabs) = root
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs")
        .and_then(|v| v.as_array())
    {
        let selected_tab = tabs
            .iter()
            .find(|t| {
                t.pointer("/tabRenderer/selected")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            })
            .or_else(|| tabs.first());

        if let Some(tab) = selected_tab {
            if let Some(contents) = tab
                .pointer("/tabRenderer/content/richGridRenderer/contents")
                .and_then(|v| v.as_array())
            {
                if let Some(tok) = extract_last_continuation_from_array(contents) {
                    return Some(tok);
                }
            }
            if let Some(sections) = tab
                .pointer("/tabRenderer/content/sectionListRenderer/contents")
                .and_then(|v| v.as_array())
            {
                if let Some(tok) = extract_last_continuation_from_array(sections) {
                    return Some(tok);
                }
                for sec in sections.iter().rev() {
                    if let Some(items) = sec
                        .pointer("/itemSectionRenderer/contents")
                        .and_then(|v| v.as_array())
                    {
                        if let Some(tok) = extract_last_continuation_from_array(items) {
                            return Some(tok);
                        }
                        for inner in items.iter().rev() {
                            if let Some(pl) = inner
                                .pointer("/playlistVideoListRenderer/contents")
                                .and_then(|v| v.as_array())
                            {
                                if let Some(tok) = extract_last_continuation_from_array(pl) {
                                    return Some(tok);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    None
}

fn extract_renderer_watched_pct(renderer: &serde_json::Value) -> Option<u8> {
    let overlays = renderer.get("thumbnailOverlays")?.as_array()?;
    for ov in overlays {
        if let Some(pct) = ov
            .pointer("/thumbnailOverlayResumePlaybackRenderer/percentDurationWatched")
            .and_then(|v| v.as_u64())
        {
            if pct > 0 {
                return Some(pct.min(100) as u8);
            }
        }
    }
    None
}

fn extract_lockup_watched_pct(lockup: &serde_json::Value) -> Option<u8> {
    let overlays = lockup
        .pointer("/contentImage/thumbnailViewModel/overlays")?
        .as_array()?;
    for ov in overlays {
        let pct_val = ov
            .pointer("/thumbnailOverlayProgressBarViewModel/startPercent")
            .or_else(|| {
                ov.pointer(
                    "/thumbnailBottomOverlayViewModel/progressBar/thumbnailOverlayProgressBarViewModel/startPercent",
                )
            });
        if let Some(pct_f) = pct_val.and_then(|v| v.as_f64().or_else(|| v.as_u64().map(|n| n as f64))) {
            if pct_f > 0.0 {
                return Some(pct_f.round().clamp(1.0, 100.0) as u8);
            }
        }
    }
    None
}

fn collect_innertube_nodes(
    node: &serde_json::Value,
    out: &mut Vec<VideoItem>,
    watched_progress: &mut Vec<(String, u8)>,
    seen: &mut HashSet<String>,
    continuation: &mut Option<String>,
) {
    match node {
        serde_json::Value::Object(map) => {
            for key in [
                "videoRenderer",
                "gridVideoRenderer",
                "playlistVideoRenderer",
                "compactVideoRenderer",
            ] {
                if let Some(renderer) = map.get(key) {
                    if let Some(item) = extract_video_from_renderer(renderer) {
                        if seen.insert(item.id.clone()) {
                            if let Some(pct) = extract_renderer_watched_pct(renderer) {
                                watched_progress.push((item.id.clone(), pct));
                            }
                            out.push(item);
                        }
                    }
                }
            }
            if let Some(lockup) = map.get("lockupViewModel") {
                if let Some(item) = extract_video_from_lockup(lockup) {
                    if seen.insert(item.id.clone()) {
                        if let Some(pct) = extract_lockup_watched_pct(lockup) {
                            watched_progress.push((item.id.clone(), pct));
                        }
                        out.push(item);
                    }
                }
            }
            if let Some(sl) = map.get("shortsLockupViewModel") {
                if let Some(item) = extract_video_from_shorts_lockup(sl) {
                    if seen.insert(item.id.clone()) {
                        out.push(item);
                    }
                }
            }
            if let Some(ri) = map.get("reelItemRenderer") {
                if let Some(item) = extract_video_from_reel_item(ri) {
                    if seen.insert(item.id.clone()) {
                        out.push(item);
                    }
                }
            }

            if let Some(cont_item) = map.get("continuationItemRenderer") {
                if let Some(tok) = extract_continuation_item_token(cont_item) {
                    *continuation = Some(tok);
                }
            }
            if continuation.is_none() {
                if let Some(tok) = map
                    .get("nextContinuationData")
                    .and_then(|v| v.get("continuation"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    *continuation = Some(tok.to_string());
                }
            }

            for val in map.values() {
                collect_innertube_nodes(val, out, watched_progress, seen, continuation);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_innertube_nodes(item, out, watched_progress, seen, continuation);
            }
        }
        _ => {}
    }
}

fn needs_join_space(prev: &str, next: &str) -> bool {
    let Some(lc) = prev.chars().last() else {
        return false;
    };
    let Some(fc) = next.chars().next() else {
        return false;
    };
    if lc.is_whitespace() || fc.is_whitespace() {
        return false;
    }
    if matches!(fc, ',' | '.' | '!' | '?' | ':' | ';' | ')' | ']' | '}')
        || matches!(lc, '(' | '[' | '{' | '/' | '@')
    {
        return false;
    }
    (lc.is_alphanumeric() || matches!(lc, ')' | ']' | '%' | '"' | '\''))
        && (fc.is_alphanumeric() || matches!(fc, '@' | '#' | '(' | '['))
}

fn strip_zero_width(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{200B}' | '\u{FEFF}' | '\u{200E}' | '\u{200F}'))
        .collect()
}

fn extract_yt_text(val: Option<&serde_json::Value>) -> Option<String> {
    let obj = val?;
    if let Some(s) = obj.get("simpleText").and_then(|v| v.as_str()) {
        return Some(strip_zero_width(s));
    }
    if let Some(runs) = obj.get("runs").and_then(|v| v.as_array()) {
        let mut joined = String::new();
        for r in runs {
            if let Some(seg_raw) = r.get("text").and_then(|t| t.as_str()) {
                let seg = strip_zero_width(seg_raw);
                if seg.is_empty() {
                    continue;
                }
                if needs_join_space(&joined, &seg) {
                    joined.push(' ');
                }
                joined.push_str(&seg);
            }
        }
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

fn parse_duration_text(raw: &str) -> Option<u64> {
    let parts: Vec<u64> = raw
        .trim()
        .split(':')
        .map(|p| p.trim().parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    match parts.as_slice() {
        [m, s] => Some(m * 60 + s),
        [h, m, s] => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

pub fn parse_rough_views(raw: &str) -> Option<u64> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("no views") {
        return Some(0);
    }

    let mut num_buf = String::new();
    let mut suffix_char: Option<char> = None;
    let mut started = false;
    for ch in lower.chars() {
        if ch.is_ascii_digit() || (started && (ch == '.' || ch == ',')) {
            started = true;
            if ch != ',' {
                num_buf.push(ch);
            }
        } else if started {
            if matches!(ch, 'k' | 'm' | 'b') {
                suffix_char = Some(ch);
            }
            break;
        }
    }

    if num_buf.is_empty() {
        return None;
    }
    let val = num_buf.parse::<f64>().ok()?;
    let scale = match suffix_char {
        Some('k') => 1_000.0,
        Some('m') => 1_000_000.0,
        Some('b') => 1_000_000_000.0,
        _ if lower.contains("billion") => 1_000_000_000.0,
        _ if lower.contains("million") => 1_000_000.0,
        _ if lower.contains("thousand") => 1_000.0,
        _ => 1.0,
    };
    Some((val * scale).round() as u64)
}

/// Parse English YouTube `dateText` like `"Nov 4, 2026"` or `"Streamed live on Nov 4, 2026"` -> Unix seconds.
pub fn parse_english_short_date_to_unix(raw: &str) -> Option<i64> {
    let trimmed = raw
        .trim()
        .trim_start_matches("Premiered ")
        .trim_start_matches("Streamed live on ")
        .trim_start_matches("Published on ");
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() < 3 {
        return None;
    }
    let month: u32 = match parts[0].to_ascii_lowercase().as_str() {
        "jan" | "january" => 1,
        "feb" | "february" => 2,
        "mar" | "march" => 3,
        "apr" | "april" => 4,
        "may" => 5,
        "jun" | "june" => 6,
        "jul" | "july" => 7,
        "aug" | "august" => 8,
        "sep" | "sept" | "september" => 9,
        "oct" | "october" => 10,
        "nov" | "november" => 11,
        "dec" | "december" => 12,
        _ => return None,
    };
    let day: u32 = parts[1].trim_end_matches(',').parse().ok()?;
    let year: i64 = parts[2].trim_end_matches(',').parse().ok()?;
    let iso = format!("{year:04}-{month:02}-{day:02}T12:00:00Z");
    parse_iso8601_unix(&iso).map(|u| u as i64)
}

pub fn parse_relative_age_to_unix(raw: &str, now_unix: i64) -> Option<i64> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "new" {
        return None;
    }
    if lower.contains("just now") || lower.contains("moments ago") {
        return Some(now_unix);
    }
    let stripped = lower
        .trim_start_matches("streamed ")
        .trim_start_matches("premiered ")
        .trim_start_matches("scheduled for ");
    let mut n_opt: Option<i64> = None;
    let mut unit: Option<&str> = None;
    for tok in stripped.split_whitespace() {
        if n_opt.is_none() {
            if let Ok(n) = tok.parse::<i64>() {
                n_opt = Some(n);
                continue;
            }
        } else {
            unit = Some(tok);
            break;
        }
    }
    let n = n_opt?;
    let unit = unit?;
    let secs = if unit.starts_with("second") || unit.starts_with("sec") {
        n
    } else if unit.starts_with("minute") || unit.starts_with("min") {
        n * 60
    } else if unit.starts_with("hour") || unit.starts_with("hr") {
        n * 3_600
    } else if unit.starts_with("day") {
        n * 86_400
    } else if unit.starts_with("week") || unit.starts_with("wk") {
        n * 7 * 86_400
    } else if unit.starts_with("month") || unit.starts_with("mo") {
        n * 30 * 86_400
    } else if unit.starts_with("year") || unit.starts_with("yr") {
        n * 365 * 86_400
    } else {
        return None;
    };
    Some(now_unix.saturating_sub(secs))
}

fn extract_renderer_feedback_tokens(r: &serde_json::Value) -> (Option<String>, Option<String>) {
    let mut not_interested: Option<String> = None;
    let mut dont_rec: Option<String> = None;
    let Some(items) = r
        .pointer("/menu/menuRenderer/items")
        .and_then(|v| v.as_array())
    else {
        return (None, None);
    };
    for it in items {
        let Some(svc) = it.get("menuServiceItemRenderer") else {
            continue;
        };
        let tok = svc
            .pointer("/serviceEndpoint/feedbackEndpoint/feedbackToken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let Some(tok) = tok else {
            continue;
        };
        let label = extract_yt_text(svc.get("text"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let icon = svc
            .pointer("/icon/iconType")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if not_interested.is_none()
            && (label.contains("not interested") || icon == "NOT_INTERESTED")
        {
            not_interested = Some(tok.to_string());
        } else if dont_rec.is_none()
            && (label.contains("don't recommend")
                || label.contains("dont recommend")
                || icon == "REMOVE"
                || icon == "DO_NOT_DISTURB")
        {
            dont_rec = Some(tok.to_string());
        }
    }
    (not_interested, dont_rec)
}

fn collect_lockup_feedback_tokens(
    node: &serde_json::Value,
    not_interested: &mut Option<String>,
    dont_rec: &mut Option<String>,
) {
    if not_interested.is_some() && dont_rec.is_some() {
        return;
    }
    match node {
        serde_json::Value::Object(map) => {
            if let Some(lvm) = map.get("listItemViewModel") {
                let title = lvm
                    .pointer("/title/content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let tok = lvm
                    .pointer("/rendererContext/commandContext/onTap/innertubeCommand/feedbackEndpoint/feedbackToken")
                    .or_else(|| {
                        lvm.pointer("/rendererContext/commandContext/onTap/serialCommand/commands/0/innertubeCommand/feedbackEndpoint/feedbackToken")
                    })
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                if let Some(tok) = tok {
                    if not_interested.is_none() && title.contains("not interested") {
                        *not_interested = Some(tok.to_string());
                    } else if dont_rec.is_none()
                        && (title.contains("don't recommend") || title.contains("dont recommend"))
                    {
                        *dont_rec = Some(tok.to_string());
                    }
                }
            }
            if let Some(svc) = map.get("menuServiceItemRenderer") {
                let label = extract_yt_text(svc.get("text"))
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if let Some(tok) = svc
                    .pointer("/serviceEndpoint/feedbackEndpoint/feedbackToken")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    if not_interested.is_none() && label.contains("not interested") {
                        *not_interested = Some(tok.to_string());
                    } else if dont_rec.is_none()
                        && (label.contains("don't recommend") || label.contains("dont recommend"))
                    {
                        *dont_rec = Some(tok.to_string());
                    }
                }
            }
            for val in map.values() {
                collect_lockup_feedback_tokens(val, not_interested, dont_rec);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_lockup_feedback_tokens(item, not_interested, dont_rec);
            }
        }
        _ => {}
    }
}

fn extract_video_from_renderer(r: &serde_json::Value) -> Option<VideoItem> {
    let id = r.get("videoId").and_then(|v| v.as_str())?.to_string();
    if id.is_empty() {
        return None;
    }
    let title = extract_yt_text(r.get("title")).unwrap_or_else(|| "Untitled Video".to_string());

    let channel_node = r
        .get("ownerText")
        .or_else(|| r.get("shortBylineText"))
        .or_else(|| r.get("longBylineText"));
    let uploader = extract_yt_text(channel_node);
    let channel_id = channel_node
        .and_then(|n| n.pointer("/runs/0/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let duration_string_raw = extract_yt_text(r.get("lengthText"));
    let duration = duration_string_raw.as_deref().and_then(parse_duration_text);
    let is_reel = r.pointer("/navigationEndpoint/reelWatchEndpoint").is_some();
    let duration_string = if duration_string_raw.is_none() && is_reel {
        Some("SHORT".to_string())
    } else {
        duration_string_raw
    };

    let view_count = extract_yt_text(r.get("viewCountText"))
        .or_else(|| extract_yt_text(r.get("shortViewCountText")))
        .and_then(|s| parse_rough_views(&s));

    let badges = r.get("badges").and_then(|v| v.as_array());
    let mut is_members_only = false;
    let mut is_paid_promo = false;
    let mut is_live_flag = false;
    let mut has_new_badge = false;
    if let Some(arr) = badges {
        for b in arr {
            let style = b
                .pointer("/metadataBadgeRenderer/style")
                .and_then(|s| s.as_str())
                .unwrap_or("");
            let label = b
                .pointer("/metadataBadgeRenderer/label")
                .and_then(|s| s.as_str())
                .unwrap_or("");
            let icon = b
                .pointer("/metadataBadgeRenderer/icon/iconType")
                .and_then(|s| s.as_str())
                .unwrap_or("");
            if style == "BADGE_STYLE_TYPE_LIVE_NOW" {
                is_live_flag = true;
            }
            if label.eq_ignore_ascii_case("new") {
                has_new_badge = true;
            }
            if style.contains("MEMBERS_ONLY")
                || style.contains("MEMBERSHIP")
                || icon.contains("SPONSORSHIP")
                || icon.contains("MEMBERSHIP")
                || is_members_only_badge_text(label)
            {
                is_members_only = true;
            }
            if style == "BADGE_STYLE_TYPE_YPC" || is_paid_promo_badge_text(label) {
                is_paid_promo = true;
            }
        }
    }
    if is_paid_promo && !is_members_only {
        return None;
    }
    let is_live = is_live_flag.then_some(true);

    let channel_verified = r
        .get("ownerBadges")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter().any(|b| {
                let st = b
                    .pointer("/metadataBadgeRenderer/style")
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                let tip = b
                    .pointer("/metadataBadgeRenderer/tooltip")
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                st.contains("VERIFIED") || tip.eq_ignore_ascii_case("Verified")
            })
        })
        .unwrap_or(false);

    let search_snippet = r
        .pointer("/detailedMetadataSnippets/0/snippetText")
        .and_then(|v| extract_yt_text(Some(v)))
        .or_else(|| extract_yt_text(r.get("descriptionSnippet")))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut published_text = extract_yt_text(r.get("publishedTimeText"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if published_text.is_none() && has_new_badge {
        published_text = Some("New".to_string());
    }
    let timestamp = published_text
        .as_deref()
        .and_then(|s| parse_relative_age_to_unix(s, now_unix_secs()));

    let thumbnails = r
        .pointer("/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let url = normalize_thumb_url(t.get("url")?.as_str()?);
                    if url.is_empty() {
                        return None;
                    }
                    let width = t.get("width").and_then(|w| w.as_u64()).map(|n| n as u32);
                    let height = t.get("height").and_then(|h| h.as_u64()).map(|n| n as u32);
                    Some(Thumbnail { url, width, height })
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    let webpage_url = if is_reel {
        Some(format!("https://www.youtube.com/shorts/{id}"))
    } else {
        Some(format!("https://www.youtube.com/watch?v={id}"))
    };
    let (not_interested_token, dont_recommend_channel_token) = extract_renderer_feedback_tokens(r);

    Some(VideoItem {
        id,
        title,
        uploader: uploader.clone(),
        channel: uploader,
        channel_id,
        duration,
        duration_string,
        timestamp,
        published_text,
        view_count,
        webpage_url,
        thumbnails,
        is_live,
        search_snippet,
        channel_verified,
        is_members_only,
        is_short_flag: is_reel,
        not_interested_token,
        dont_recommend_channel_token,
        ..Default::default()
    })
}

fn classify_metadata_segment(
    seg: &str,
    row_idx: usize,
    uploader: &mut Option<String>,
    view_count: &mut Option<u64>,
    published_text: &mut Option<String>,
) {
    let t = seg.trim();
    if t.is_empty() {
        return;
    }
    let lower = t.to_ascii_lowercase();
    if lower.contains("view") || lower.contains("watching") {
        if view_count.is_none() {
            *view_count = parse_rough_views(t);
        }
    } else if lower.contains("ago")
        || lower.contains("just now")
        || lower.contains("streamed")
        || lower.contains("premiered")
        || lower == "new"
    {
        if published_text.is_none() {
            *published_text = Some(t.to_string());
        }
    } else if row_idx == 0
        && uploader.is_none()
        && !lower.eq_ignore_ascii_case("cc")
        && !lower.contains("4k")
        && !lower.contains("hd")
    {
        *uploader = Some(t.to_string());
    }
}

fn extract_video_from_lockup(l: &serde_json::Value) -> Option<VideoItem> {
    if let Some(ct) = l.get("contentType").and_then(|v| v.as_str()) {
        if ct != "LOCKUP_CONTENT_TYPE_VIDEO" {
            return None;
        }
    }
    let id = l.get("contentId").and_then(|v| v.as_str())?.trim().to_string();
    if id.is_empty()
        || id.starts_with("PL")
        || id.starts_with("OLAK")
        || id.starts_with("UU")
        || id.starts_with("LL")
        || id.starts_with("WL")
        || id.starts_with("FL")
        || (id.starts_with("RD") && id.len() > 13)
    {
        return None;
    }
    let title = l
        .pointer("/metadata/lockupMetadataViewModel/title/content")
        .and_then(|v| v.as_str())
        .or_else(|| {
            l.pointer("/metadata/lockupMetadataViewModel/title/simpleText")
                .and_then(|v| v.as_str())
        })
        .unwrap_or("Untitled Video")
        .to_string();

    let rows = l
        .pointer("/metadata/lockupMetadataViewModel/metadata/contentMetadataViewModel/metadataRows")
        .and_then(|v| v.as_array());

    let mut uploader: Option<String> = l
        .pointer("/metadata/lockupMetadataViewModel/image/decoratedAvatarViewModel/a11yLabel")
        .and_then(|v| v.as_str())
        .and_then(|s| s.strip_prefix("Go to channel "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let channel_id = l
        .pointer("/metadata/lockupMetadataViewModel/image/decoratedAvatarViewModel/rendererContext/commandContext/onTap/innertubeCommand/browseEndpoint/browseId")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut view_count: Option<u64> = None;
    let mut published_text: Option<String> = None;
    let mut has_new_badge = false;
    let mut is_members_only = false;
    let mut is_paid_promo = false;

    if let Some(rows_arr) = rows {
        for (idx, row) in rows_arr.iter().enumerate() {
            if let Some(badges) = row.get("badges").and_then(|b| b.as_array()) {
                for b in badges {
                    let bt = b
                        .pointer("/badgeViewModel/badgeText")
                        .or_else(|| b.pointer("/metadataBadgeRenderer/label"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    let bs = b
                        .pointer("/badgeViewModel/badgeStyle")
                        .or_else(|| b.pointer("/metadataBadgeRenderer/style"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    let icon = b
                        .pointer("/badgeViewModel/icon/sources/0/clientResource/imageName")
                        .or_else(|| b.pointer("/metadataBadgeRenderer/icon/iconType"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    if bt.trim().eq_ignore_ascii_case("new") {
                        has_new_badge = true;
                    }
                    if bs.contains("COMMERCE")
                        || bs.contains("MEMBERS")
                        || icon.contains("SPONSORSHIP")
                        || icon.contains("MEMBERSHIP")
                        || is_members_only_badge_text(bt)
                    {
                        is_members_only = true;
                    }
                    if bs == "BADGE_STYLE_TYPE_YPC" || is_paid_promo_badge_text(bt) {
                        is_paid_promo = true;
                    }
                }
            }
            let Some(parts) = row.get("metadataParts").and_then(|p| p.as_array()) else {
                continue;
            };
            for part in parts {
                if let Some(b_arr) = part.get("badges").and_then(|b| b.as_array()) {
                    for b in b_arr {
                        let bt = b
                            .pointer("/badgeViewModel/badgeText")
                            .or_else(|| b.pointer("/metadataBadgeRenderer/label"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("");
                        let bs = b
                            .pointer("/badgeViewModel/badgeStyle")
                            .or_else(|| b.pointer("/metadataBadgeRenderer/style"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("");
                        if bs.contains("COMMERCE")
                            || bs.contains("MEMBERS")
                            || is_members_only_badge_text(bt)
                        {
                            is_members_only = true;
                        }
                        if is_paid_promo_badge_text(bt) {
                            is_paid_promo = true;
                        }
                    }
                }
                let raw = part
                    .pointer("/text/content")
                    .and_then(|s| s.as_str())
                    .or_else(|| part.pointer("/text/accessibilityLabel").and_then(|s| s.as_str()));
                let Some(txt) = raw else {
                    continue;
                };
                if is_members_only_badge_text(txt) {
                    is_members_only = true;
                    continue;
                }
                if is_paid_promo_badge_text(txt) {
                    is_paid_promo = true;
                    continue;
                }
                for seg in txt.split(['•', '·', '\n']) {
                    if is_members_only_badge_text(seg) {
                        is_members_only = true;
                        continue;
                    }
                    classify_metadata_segment(
                        seg,
                        idx,
                        &mut uploader,
                        &mut view_count,
                        &mut published_text,
                    );
                }
            }
        }
    }

    if let Some(a11y) = l
        .pointer("/rendererContext/accessibilityContext/label")
        .or_else(|| l.pointer("/metadata/lockupMetadataViewModel/rendererContext/accessibilityContext/label"))
        .and_then(|v| v.as_str())
    {
        if is_members_only_badge_text(a11y) {
            is_members_only = true;
        }
        for seg in a11y.split(['•', '·', '-']) {
            classify_metadata_segment(
                seg,
                1,
                &mut uploader,
                &mut view_count,
                &mut published_text,
            );
        }
    }

    if is_paid_promo && !is_members_only {
        return None;
    }

    if published_text.is_none() && has_new_badge {
        published_text = Some("New".to_string());
    }

    let thumbnails = l
        .pointer("/contentImage/thumbnailViewModel/image/sources")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let url = normalize_thumb_url(t.get("url")?.as_str()?);
                    if url.is_empty() {
                        return None;
                    }
                    let width = t.get("width").and_then(|w| w.as_u64()).map(|n| n as u32);
                    let height = t.get("height").and_then(|h| h.as_u64()).map(|n| n as u32);
                    Some(Thumbnail { url, width, height })
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    let mut duration_string: Option<String> = None;
    let mut is_live: Option<bool> = None;
    let mut is_short_flag = false;
    if let Some(overlays) = l
        .pointer("/contentImage/thumbnailViewModel/overlays")
        .and_then(|v| v.as_array())
    {
        for ov in overlays {
            if let Some(txt) = ov
                .pointer("/thumbnailOverlayBadgeViewModel/thumbnailBadges/0/thumbnailBadgeViewModel/text")
                .and_then(|s| s.as_str())
                .or_else(|| ov.pointer("/thumbnailBottomOverlayViewModel/badges/0/thumbnailBadgeViewModel/text").and_then(|s| s.as_str()))
            {
                let trimmed = txt.trim();
                if trimmed.eq_ignore_ascii_case("LIVE") {
                    is_live = Some(true);
                    duration_string = Some("LIVE".to_string());
                } else if trimmed.eq_ignore_ascii_case("SHORTS") {
                    duration_string = Some("SHORT".to_string());
                    is_short_flag = true;
                } else if is_members_only_badge_text(trimmed) {
                    is_members_only = true;
                } else if trimmed.contains(':') {
                    duration_string = Some(trimmed.to_string());
                }
            }
        }
    }
    let duration = duration_string.as_deref().and_then(parse_duration_text);
    let timestamp = published_text
        .as_deref()
        .and_then(|s| parse_relative_age_to_unix(s, now_unix_secs()));
    let mut not_interested_token = None;
    let mut dont_recommend_channel_token = None;
    if let Some(menu_node) = l.pointer("/metadata/lockupMetadataViewModel/menuButton") {
        collect_lockup_feedback_tokens(
            menu_node,
            &mut not_interested_token,
            &mut dont_recommend_channel_token,
        );
    }

    Some(VideoItem {
        id: id.clone(),
        title,
        uploader: uploader.clone(),
        channel: uploader,
        channel_id,
        duration,
        duration_string,
        timestamp,
        published_text,
        view_count,
        webpage_url: Some(if is_short_flag {
            format!("https://www.youtube.com/shorts/{id}")
        } else {
            format!("https://www.youtube.com/watch?v={id}")
        }),
        thumbnails,
        is_live,
        is_members_only,
        is_short_flag,
        not_interested_token,
        dont_recommend_channel_token,
        ..Default::default()
    })
}

fn extract_video_from_shorts_lockup(sl: &serde_json::Value) -> Option<VideoItem> {
    let ep = sl.pointer("/onTap/innertubeCommand/reelWatchEndpoint");
    let id = ep
        .and_then(|e| e.get("videoId"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            sl.get("entityId")
                .and_then(|v| v.as_str())
                .and_then(|s| s.rsplit('-').next())
                .filter(|s| s.len() == 11)
        })?
        .trim()
        .to_string();
    if id.is_empty() {
        return None;
    }

    let title = sl
        .pointer("/overlayMetadata/primaryText/content")
        .and_then(|v| v.as_str())
        .or_else(|| {
            sl.get("accessibilityText")
                .and_then(|v| v.as_str())
                .map(|s| s.split(',').next().unwrap_or(s).trim())
        })
        .unwrap_or("YouTube Short")
        .to_string();

    let view_count = sl
        .pointer("/overlayMetadata/secondaryText/content")
        .and_then(|v| v.as_str())
        .and_then(parse_rough_views)
        .or_else(|| {
            sl.get("accessibilityText")
                .and_then(|v| v.as_str())
                .and_then(parse_rough_views)
        });

    let thumbnails = sl
        .pointer("/thumbnailViewModel/thumbnailViewModel/image/sources")
        .or_else(|| ep.and_then(|e| e.pointer("/thumbnail/thumbnails")))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let url = t.get("url")?.as_str()?.to_string();
                    let width = t.get("width").and_then(|w| w.as_u64()).map(|n| n as u32);
                    let height = t.get("height").and_then(|h| h.as_u64()).map(|n| n as u32);
                    Some(Thumbnail { url, width, height })
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    let mut not_interested_token = None;
    let mut dont_recommend_channel_token = None;
    if let Some(menu_node) = sl
        .get("menuOnTap")
        .or_else(|| sl.get("menuButton"))
        .or_else(|| sl.get("menu"))
    {
        collect_lockup_feedback_tokens(
            menu_node,
            &mut not_interested_token,
            &mut dont_recommend_channel_token,
        );
    }

    Some(VideoItem {
        id: id.clone(),
        title,
        duration: Some(60),
        duration_string: Some("SHORT".to_string()),
        view_count,
        webpage_url: Some(format!("https://www.youtube.com/shorts/{id}")),
        thumbnails,
        is_short_flag: true,
        not_interested_token,
        dont_recommend_channel_token,
        ..Default::default()
    })
}

fn extract_video_from_reel_item(r: &serde_json::Value) -> Option<VideoItem> {
    let id = r.get("videoId").and_then(|v| v.as_str())?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let title = extract_yt_text(r.get("headline")).unwrap_or_else(|| "YouTube Short".to_string());
    let view_count = extract_yt_text(r.get("viewCountText")).and_then(|s| parse_rough_views(&s));
    let published_text = extract_yt_text(r.get("publishedTimeText"));
    let timestamp = published_text
        .as_deref()
        .and_then(|s| parse_relative_age_to_unix(s, now_unix_secs()));
    let (not_interested_token, dont_recommend_channel_token) = extract_renderer_feedback_tokens(r);
    let thumbnails = r
        .pointer("/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let url = t.get("url")?.as_str()?.to_string();
                    let width = t.get("width").and_then(|w| w.as_u64()).map(|n| n as u32);
                    let height = t.get("height").and_then(|h| h.as_u64()).map(|n| n as u32);
                    Some(Thumbnail { url, width, height })
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    Some(VideoItem {
        id: id.clone(),
        title,
        duration: Some(60),
        duration_string: Some("SHORT".to_string()),
        timestamp,
        published_text,
        view_count,
        webpage_url: Some(format!("https://www.youtube.com/shorts/{id}")),
        thumbnails,
        is_short_flag: true,
        not_interested_token,
        dont_recommend_channel_token,
        ..Default::default()
    })
}

/// Fetch recent uploads from a YouTube channel via Atom XML RSS (`channel_id` starts with `UC`).
pub async fn fetch_channel_rss(
    client: &reqwest::Client,
    channel_id: &str,
) -> Result<Vec<VideoItem>> {
    let url = format!(
        "https://www.youtube.com/feeds/videos.xml?channel_id={}",
        channel_id.trim()
    );
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(AppError::Http(format!("RSS HTTP {}", resp.status())));
    }
    let body = resp.text().await?;
    Ok(parse_youtube_rss_xml(&body))
}

fn extract_tag(slice: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = slice.find(&open)? + open.len();
    let end = slice[start..].find(&close)? + start;
    Some(xml_unescape(slice[start..end].trim()))
}

fn extract_attr(slice: &str, tag_prefix: &str, attr: &str) -> Option<String> {
    let pos = slice.find(tag_prefix)?;
    let tail = &slice[pos..];
    let tag_end = tail.find('>')?;
    let tag_slice = &tail[..tag_end];
    let key = format!("{}=\"", attr);
    let a_start = tag_slice.find(&key)? + key.len();
    let a_end = tag_slice[a_start..].find('"')? + a_start;
    Some(xml_unescape(&tag_slice[a_start..a_end]))
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// Minimal RFC 3339 timestamp parser (`2026-11-14T18:30:00+00:00` or `Z`) -> Unix seconds.
pub fn parse_iso8601_unix(ts: &str) -> Option<u64> {
    let t = ts.trim();
    if t.len() < 19 {
        return None;
    }
    let year: i64 = t.get(0..4)?.parse().ok()?;
    let month: i64 = t.get(5..7)?.parse().ok()?;
    let day: i64 = t.get(8..10)?.parse().ok()?;
    let hour: i64 = t.get(11..13)?.parse().ok()?;
    let min: i64 = t.get(14..16)?.parse().ok()?;
    let sec: i64 = t.get(17..19)?.parse().ok()?;

    // Howard Hinnant civil-from-days inverse (UTC)
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_adj = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let mut epoch = days * 86_400 + hour * 3_600 + min * 60 + sec;

    // Parse optional trailing offset like +03:00 or -05:00
    let rest = &t[19..];
    if let Some(sign) = rest.chars().next() {
        if (sign == '+' || sign == '-') && rest.len() >= 6 {
            if let (Ok(oh), Ok(om)) = (rest[1..3].parse::<i64>(), rest[4..6].parse::<i64>()) {
                let offset_secs = (oh * 3_600 + om * 60) * if sign == '+' { 1 } else { -1 };
                epoch -= offset_secs;
            }
        }
    }

    Some(epoch.max(0) as u64)
}

pub fn parse_youtube_rss_xml(xml: &str) -> Vec<VideoItem> {
    let channel_name = extract_tag(xml, "name");
    let mut items = Vec::new();
    let mut cursor = xml;

    while let Some(entry_start) = cursor.find("<entry>") {
        let after_start = &cursor[entry_start + 7..];
        let Some(entry_end) = after_start.find("</entry>") else {
            break;
        };
        let entry = &after_start[..entry_end];
        cursor = &after_start[entry_end + 8..];

        let Some(id) = extract_tag(entry, "yt:videoId") else {
            continue;
        };
        let title = extract_tag(entry, "title").unwrap_or_else(|| "Untitled".to_string());
        let ch_id = extract_tag(entry, "yt:channelId");
        let entry_author = extract_tag(entry, "name").or_else(|| channel_name.clone());
        let published = extract_tag(entry, "published").and_then(|p| parse_iso8601_unix(&p));
        let description = extract_tag(entry, "media:description");
        let thumb_url = extract_attr(entry, "<media:thumbnail", "url");
        let views = extract_attr(entry, "<media:statistics", "views")
            .and_then(|v| v.parse::<u64>().ok());

        items.push(VideoItem {
            id: id.clone(),
            title,
            uploader: entry_author.clone(),
            channel: entry_author,
            channel_id: ch_id,
            duration: None,
            duration_string: None,
            timestamp: published.map(|u| u as i64),
            view_count: views,
            like_count: None,
            dislike_count: None,
            description,
            webpage_url: Some(format!("https://www.youtube.com/watch?v={}", id)),
            thumbnails: thumb_url.map(|u| {
                vec![Thumbnail {
                    url: u,
                    width: None,
                    height: None,
                }]
            }),
            chapters: None,
            tags: None,
            is_live: None,
            ..Default::default()
        });
    }

    items
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum VideoVote {
    #[default]
    None,
    Liked,
    Disliked,
}

impl VideoVote {
    pub const fn as_db_int(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Liked => 1,
            Self::Disliked => -1,
        }
    }

    pub const fn from_db_int(v: i64) -> Self {
        match v {
            1 => Self::Liked,
            -1 => Self::Disliked,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommentMedia {
    pub key: String,
    pub label: String,
    pub url: String,
    pub is_animated: bool,
}

impl CommentMedia {
    /// Deterministic short cache key for a comment image/GIF URL.
    pub fn key_for_url(url: &str) -> String {
        use sha1::{Digest, Sha1};
        let mut hasher = Sha1::new();
        hasher.update(url.as_bytes());
        let dig = hasher.finalize();
        format!(
            "cm:{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            dig[0], dig[1], dig[2], dig[3], dig[4], dig[5], dig[6], dig[7]
        )
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct VideoComment {
    pub id: String,
    pub author: String,
    pub published_text: String,
    pub text: String,
    pub like_count_text: String,
    pub reply_count: u32,
    pub is_pinned: bool,
    pub is_self: bool,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub create_reply_params: Option<String>,
    #[serde(default)]
    pub replies_continuation: Option<String>,
    #[serde(default)]
    pub replies: Vec<VideoComment>,
    #[serde(default)]
    pub replies_expanded: bool,
    #[serde(default)]
    pub replies_loading: bool,
    #[serde(default)]
    pub media: Vec<CommentMedia>,
}

#[derive(Debug, Clone, Default)]
pub struct CommentsPage {
    pub comments: Vec<VideoComment>,
    pub continuation: Option<String>,
    pub create_comment_params: Option<String>,
}

fn apply_innertube_web_headers(
    req: reqwest::RequestBuilder,
    session: Option<&GoogleAccountSession>,
) -> reqwest::RequestBuilder {
    if let Some(s) = session {
        apply_innertube_auth_headers(req, s)
    } else {
        req.header(USER_AGENT, PHAENNA_USER_AGENT)
            .header(CONTENT_TYPE, "application/json")
            .header("Origin", "https://www.youtube.com")
            .header("X-Origin", "https://www.youtube.com")
            .header("X-YouTube-Client-Name", "1")
            .header("X-YouTube-Client-Version", INNERTUBE_CLIENT_VERSION)
    }
}

fn first_string_by_key<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    match v {
        serde_json::Value::Object(map) => {
            if let Some(s) = map.get(key).and_then(|val| val.as_str()) {
                if !s.is_empty() {
                    return Some(s);
                }
            }
            for val in map.values() {
                if let Some(found) = first_string_by_key(val, key) {
                    return Some(found);
                }
            }
            None
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(found) = first_string_by_key(item, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_comments_continuation_in_next(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Object(map) => {
            if let Some(sec) = map.get("itemSectionRenderer").and_then(|x| x.as_object()) {
                let is_comments = sec
                    .get("sectionIdentifier")
                    .and_then(|x| x.as_str())
                    .map(|s| s == "comment-item-section")
                    .unwrap_or(false)
                    || sec
                        .get("targetId")
                        .and_then(|x| x.as_str())
                        .map(|s| s.contains("comment"))
                        .unwrap_or(false);
                if is_comments {
                    if let Some(tok) = first_string_by_key(&serde_json::Value::Object(sec.clone()), "token") {
                        return Some(tok.to_string());
                    }
                }
            }
            if let Some(panel) = map
                .get("engagementPanelSectionListRenderer")
                .and_then(|x| x.as_object())
            {
                let is_comments = panel
                    .get("panelIdentifier")
                    .and_then(|x| x.as_str())
                    .map(|s| s.contains("comments"))
                    .unwrap_or(false);
                if is_comments {
                    if let Some(tok) =
                        first_string_by_key(&serde_json::Value::Object(panel.clone()), "token")
                    {
                        return Some(tok.to_string());
                    }
                }
            }
            for val in map.values() {
                if let Some(found) = find_comments_continuation_in_next(val) {
                    return Some(found);
                }
            }
            None
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_comments_continuation_in_next(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn clean_comment_body(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .replace('\u{FFFC}', "")
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn best_url_from_sources_or_thumbs(val: &serde_json::Value) -> Option<String> {
    let arr = val
        .get("sources")
        .or_else(|| val.get("thumbnails"))
        .and_then(|x| x.as_array())?;
    arr.iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(|u| u.as_str())?.trim();
            if url.is_empty() {
                return None;
            }
            let w = item.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            Some((w, normalize_media_url(url)))
        })
        .max_by_key(|(w, _)| *w)
        .map(|(_, u)| u)
}

fn normalize_media_url(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_string()
    }
}

fn push_unique_media(out: &mut Vec<CommentMedia>, url: String, label: String) {
    if url.is_empty() || out.iter().any(|m| m.url == url) || out.len() >= 4 {
        return;
    }
    let low = url.to_ascii_lowercase();
    let is_animated = low.contains(".gif")
        || low.contains("format=gif")
        || low.contains("animated")
        || label.eq_ignore_ascii_case("[GIF]");
    let key = CommentMedia::key_for_url(&url);
    out.push(CommentMedia {
        key,
        label,
        url,
        is_animated,
    });
}

fn collect_media_urls_recursive(v: &serde_json::Value, out: &mut Vec<CommentMedia>) {
    match v {
        serde_json::Value::Object(map) => {
            if let Some(emoji) = map.get("emoji") {
                if let Some(url) = emoji
                    .get("image")
                    .and_then(best_url_from_sources_or_thumbs)
                {
                    let label = emoji
                        .pointer("/shortcuts/0")
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| "[Sticker]".to_string());
                    push_unique_media(out, url, label);
                }
            }
            if let Some(img) = map
                .get("image")
                .or_else(|| map.get("thumbnail"))
                .or_else(|| map.get("sticker"))
                .or_else(|| map.get("animatedImage"))
                .or_else(|| map.get("gif"))
            {
                if let Some(url) = best_url_from_sources_or_thumbs(img) {
                    let low = url.to_ascii_lowercase();
                    // Skip static Noto Unicode emoji PNGs (they already render natively as Unicode text)
                    let is_static_noto = low.contains("fonts.gstatic.com/s/e/notoemoji")
                        && !low.contains(".gif")
                        && !low.contains(".webp");
                    if !is_static_noto {
                        let lbl = if low.contains("gif") || map.contains_key("animatedImage") {
                            "[GIF]".to_string()
                        } else if map.contains_key("sticker") {
                            "[Sticker]".to_string()
                        } else {
                            "[Image]".to_string()
                        };
                        push_unique_media(out, url, lbl);
                    }
                }
            }
            if let Some(s) = map.get("url").and_then(|u| u.as_str()) {
                let sl = s.to_ascii_lowercase();
                if sl.starts_with("http")
                    && (sl.contains(".gif")
                        || sl.contains("tenor")
                        || sl.contains("giphy")
                        || sl.contains("yt3.ggpht.com")
                        || sl.contains("googleusercontent.com"))
                {
                    let lbl = if sl.contains("gif") {
                        "[GIF]"
                    } else {
                        "[Image]"
                    };
                    push_unique_media(out, normalize_media_url(s), lbl.to_string());
                }
            }
            for (k, val) in map {
                if k != "thumbnails" && k != "sources" && k != "avatar" {
                    collect_media_urls_recursive(val, out);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_media_urls_recursive(item, out);
            }
        }
        _ => {}
    }
}

fn extract_comment_media_from_entity(cep: &serde_json::Value) -> Vec<CommentMedia> {
    let mut out = Vec::new();
    if let Some(content) = cep.pointer("/properties/content") {
        if let Some(runs) = content.get("attachmentRuns") {
            collect_media_urls_recursive(runs, &mut out);
        }
        if let Some(emojis) = content.get("customEmojis") {
            collect_media_urls_recursive(emojis, &mut out);
        }
    }
    if let Some(att) = cep.get("attachment") {
        collect_media_urls_recursive(att, &mut out);
    }
    out
}

fn extract_comment_media_from_classic(cr: &serde_json::Value) -> Vec<CommentMedia> {
    let mut out = Vec::new();
    if let Some(runs) = cr.pointer("/contentText/runs").and_then(|r| r.as_array()) {
        for run in runs {
            if let Some(emoji) = run.get("emoji") {
                let is_custom = emoji
                    .get("isCustomEmoji")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_custom || emoji.pointer("/image/thumbnails").is_some() {
                    if let Some(url) = emoji
                        .get("image")
                        .and_then(best_url_from_sources_or_thumbs)
                    {
                        let label = emoji
                            .pointer("/shortcuts/0")
                            .and_then(|s| s.as_str())
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| "[Sticker]".to_string());
                        push_unique_media(&mut out, url, label);
                    }
                }
            }
        }
    }
    if let Some(att) = cr.get("attachment") {
        collect_media_urls_recursive(att, &mut out);
    }
    out
}

fn parse_reply_count_val(val: Option<&serde_json::Value>) -> u32 {
    match val {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
        Some(serde_json::Value::String(s)) => s
            .trim()
            .replace(',', "")
            .parse::<u32>()
            .unwrap_or(0),
        _ => 0,
    }
}

fn extract_reply_continuation_from_replies_node(replies_node: &serde_json::Value) -> Option<String> {
    let crr = replies_node.get("commentRepliesRenderer").unwrap_or(replies_node);
    if let Some(contents) = crr.get("contents").and_then(|v| v.as_array()) {
        for item in contents {
            if let Some(tok) = item
                .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
                .or_else(|| {
                    item.pointer("/continuationItemRenderer/button/buttonRenderer/command/continuationCommand/token")
                })
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_string());
            }
        }
    }
    if let Some(tok) = crr
        .pointer("/viewReplies/buttonRenderer/command/continuationCommand/token")
        .or_else(|| crr.pointer("/subThreads/0/continuationItemRenderer/continuationEndpoint/continuationCommand/token"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(tok.to_string());
    }
    first_string_by_key(crr, "token").map(str::to_string)
}

fn normalize_like_count(raw: Option<&str>) -> String {
    let trimmed = raw.unwrap_or("").trim();
    if trimmed.is_empty() || trimmed == "0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn extract_reply_params_from_node(node: &serde_json::Value) -> Option<String> {
    first_string_by_key(node, "createReplyParams")
        .or_else(|| first_string_by_key(node, "createCommentParams"))
        .map(str::to_string)
}

fn parse_comment_renderer_node(cr: &serde_json::Value) -> Option<VideoComment> {
    let id = cr.get("commentId").and_then(|x| x.as_str())?;
    if id.is_empty() {
        return None;
    }
    let author = extract_yt_text(cr.get("authorText")).unwrap_or_else(|| "Viewer".to_string());
    let published_text = extract_yt_text(cr.get("publishedTimeText")).unwrap_or_default();
    let mut text = extract_yt_text(cr.get("contentText"))
        .map(|s| clean_comment_body(&s))
        .unwrap_or_default();
    let media = extract_comment_media_from_classic(cr);
    if text.is_empty() && media.is_empty() {
        return None;
    }
    if text.is_empty() {
        text = media
            .first()
            .map(|m| m.label.clone())
            .unwrap_or_else(|| "[GIF]".to_string());
    }
    let like_raw = extract_yt_text(cr.get("voteCount"));
    let like_count_text = normalize_like_count(like_raw.as_deref());
    let reply_count = parse_reply_count_val(cr.get("replyCount"));
    let is_pinned = cr.get("pinnedCommentBadge").is_some();
    let create_reply_params = extract_reply_params_from_node(cr);
    Some(VideoComment {
        id: id.to_string(),
        author,
        published_text,
        text,
        like_count_text,
        reply_count,
        is_pinned,
        is_self: false,
        create_reply_params,
        media,
        ..Default::default()
    })
}

#[derive(Default)]
struct CommentParseCtx {
    out: Vec<VideoComment>,
    seen: HashSet<String>,
    continuation: Option<String>,
    create_params: Option<String>,
    reply_tokens: std::collections::HashMap<String, String>,
    create_reply_params_by_id: std::collections::HashMap<String, String>,
    inline_replies: std::collections::HashMap<String, Vec<VideoComment>>,
    ordered_ids: Vec<String>,
    ordered_seen: HashSet<String>,
    pinned_ids: HashSet<String>,
}

fn collect_comments_nodes(
    v: &serde_json::Value,
    ctx: &mut CommentParseCtx,
    inside_replies_branch: bool,
) {
    match v {
        serde_json::Value::Object(map) => {
            if ctx.create_params.is_none() {
                if let Some(p) = map.get("createCommentParams").and_then(|x| x.as_str()) {
                    if !p.is_empty() {
                        ctx.create_params = Some(p.to_string());
                    }
                }
            }

            if let Some(ctr) = map.get("commentThreadRenderer") {
                let parent_id = ctr
                    .pointer("/comment/commentRenderer/commentId")
                    .or_else(|| ctr.pointer("/commentViewModel/commentViewModel/commentId"))
                    .or_else(|| ctr.pointer("/comment/commentViewModel/commentId"))
                    .and_then(|x| x.as_str())
                    .or_else(|| {
                        ctr.pointer("/replies/commentRepliesRenderer/targetId")
                            .and_then(|v| v.as_str())
                            .and_then(|s| s.strip_prefix("comment-replies-item-"))
                    })
                    .map(str::to_string);

                if let Some(ref pid) = parent_id {
                    if !pid.is_empty() && ctx.ordered_seen.insert(pid.clone()) {
                        ctx.ordered_ids.push(pid.clone());
                    }
                    if ctr
                        .pointer("/commentViewModel/commentViewModel/pinnedText")
                        .or_else(|| ctr.pointer("/comment/commentViewModel/pinnedText"))
                        .is_some()
                    {
                        ctx.pinned_ids.insert(pid.clone());
                    }
                }

                if let (Some(pid), Some(replies_node)) = (parent_id.as_ref(), ctr.get("replies")) {
                    if let Some(tok) = extract_reply_continuation_from_replies_node(replies_node) {
                        ctx.reply_tokens.insert(pid.clone(), tok);
                    }
                    if let Some(contents) = replies_node
                        .get("commentRepliesRenderer")
                        .and_then(|c| c.get("contents"))
                        .and_then(|c| c.as_array())
                    {
                        let mut extracted = Vec::new();
                        for item in contents {
                            if let Some(cr) = item.get("commentRenderer") {
                                if let Some(rc) = parse_comment_renderer_node(cr) {
                                    ctx.seen.insert(rc.id.clone());
                                    extracted.push(rc);
                                }
                            }
                        }
                        if !extracted.is_empty() {
                            ctx.inline_replies.insert(pid.clone(), extracted);
                        }
                    }
                }

                if let Some(comment_node) = ctr
                    .get("comment")
                    .or_else(|| ctr.get("commentViewModel"))
                {
                    collect_comments_nodes(comment_node, ctx, false);
                }
                return;
            }

            if let Some(cvm) = map.get("commentViewModel") {
                if let Some(cid) = cvm
                    .get("commentId")
                    .or_else(|| cvm.pointer("/commentViewModel/commentId"))
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                {
                    if ctx.ordered_seen.insert(cid.to_string()) {
                        ctx.ordered_ids.push(cid.to_string());
                    }
                    if cvm
                        .get("pinnedText")
                        .or_else(|| cvm.pointer("/commentViewModel/pinnedText"))
                        .is_some()
                    {
                        ctx.pinned_ids.insert(cid.to_string());
                    }
                    if let Some(rp) = extract_reply_params_from_node(cvm) {
                        ctx.create_reply_params_by_id
                            .insert(cid.to_string(), rp);
                    }
                }
            }

            if let Some(cr) = map.get("commentRenderer") {
                if let Some(mut cmt) = parse_comment_renderer_node(cr) {
                    if ctx.seen.insert(cmt.id.clone()) {
                        if ctx.ordered_seen.insert(cmt.id.clone()) {
                            ctx.ordered_ids.push(cmt.id.clone());
                        }
                        cmt.replies_continuation = ctx.reply_tokens.remove(&cmt.id);
                        if let Some(reps) = ctx.inline_replies.remove(&cmt.id) {
                            cmt.replies = reps;
                        }
                        ctx.out.push(cmt);
                    }
                }
            }

            if let Some(cep) = map.get("commentEntityPayload") {
                let id = cep
                    .get("properties")
                    .and_then(|p| p.get("commentId"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if !id.is_empty() && ctx.seen.insert(id.to_string()) {
                    let author = cep
                        .get("author")
                        .and_then(|a| a.get("displayName"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("Viewer")
                        .to_string();
                    let published_text = cep
                        .get("properties")
                        .and_then(|p| p.get("publishedTime"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let mut text = cep
                        .get("properties")
                        .and_then(|p| p.get("content"))
                        .and_then(|c| c.get("content"))
                        .and_then(|x| x.as_str())
                        .map(clean_comment_body)
                        .unwrap_or_default();
                    let media = extract_comment_media_from_entity(cep);
                    let like_count_text = normalize_like_count(
                        cep.get("toolbar")
                            .and_then(|t| t.get("likeCountNotliked"))
                            .and_then(|x| x.as_str()),
                    );
                    let reply_count = parse_reply_count_val(
                        cep.get("toolbar").and_then(|t| t.get("replyCount")),
                    );
                    let create_reply_params = extract_reply_params_from_node(cep)
                        .or_else(|| ctx.create_reply_params_by_id.remove(id));
                    if !text.is_empty() || !media.is_empty() {
                        if text.is_empty() {
                            text = media
                                .first()
                                .map(|m| m.label.clone())
                                .unwrap_or_else(|| "[GIF]".to_string());
                        }
                        let replies_continuation = ctx.reply_tokens.remove(id);
                        let replies = ctx.inline_replies.remove(id).unwrap_or_default();
                        ctx.out.push(VideoComment {
                            id: id.to_string(),
                            author,
                            published_text,
                            text,
                            like_count_text,
                            reply_count,
                            is_pinned: ctx.pinned_ids.contains(id),
                            is_self: false,
                            create_reply_params,
                            replies_continuation,
                            replies,
                            media,
                            ..Default::default()
                        });
                    }
                }
            }

            if !inside_replies_branch && ctx.continuation.is_none() {
                if let Some(ci) = map.get("continuationItemRenderer") {
                    if let Some(tok) = ci
                        .pointer("/continuationEndpoint/continuationCommand/token")
                        .or_else(|| {
                            ci.pointer("/button/buttonRenderer/command/continuationCommand/token")
                        })
                        .and_then(|t| t.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        ctx.continuation = Some(tok.to_string());
                    }
                }
            }

            for (k, val) in map {
                let child_in_replies =
                    inside_replies_branch || k == "replies" || k == "commentRepliesRenderer";
                collect_comments_nodes(val, ctx, child_in_replies);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_comments_nodes(item, ctx, inside_replies_branch);
            }
        }
        _ => {}
    }
}

pub fn parse_innertube_comments_json(root: &serde_json::Value) -> CommentsPage {
    let mut ctx = CommentParseCtx::default();
    if let Some(endpoints) = root.get("onResponseReceivedEndpoints") {
        collect_comments_nodes(endpoints, &mut ctx, false);
    }
    collect_comments_nodes(root, &mut ctx, false);

    let order_map: std::collections::HashMap<String, usize> = ctx
        .ordered_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.clone(), i))
        .collect();
    for c in &mut ctx.out {
        if let Some(tok) = ctx.reply_tokens.remove(&c.id) {
            if c.replies_continuation.is_none() {
                c.replies_continuation = Some(tok);
            }
        }
        if c.create_reply_params.is_none() {
            c.create_reply_params = ctx.create_reply_params_by_id.remove(&c.id);
        }
        if ctx.pinned_ids.contains(&c.id) {
            c.is_pinned = true;
        }
    }
    ctx.out
        .sort_by_key(|c| order_map.get(&c.id).copied().unwrap_or(usize::MAX));

    CommentsPage {
        comments: ctx.out,
        continuation: ctx.continuation,
        create_comment_params: ctx.create_params,
    }
}

fn find_newest_comments_continuation(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Object(map) => {
            if let Some(items) = map
                .get("sortFilterSubMenuRenderer")
                .and_then(|s| s.get("subMenuItems"))
                .and_then(|a| a.as_array())
            {
                // Prefer item explicitly labeled "Newest" (case-insensitive), else fall back to 2nd item
                let newest_item = items
                    .iter()
                    .find(|it| {
                        it.get("title")
                            .and_then(|t| t.as_str())
                            .is_some_and(|s| s.to_ascii_lowercase().contains("newest"))
                    })
                    .or_else(|| items.get(1));
                if let Some(tok) = newest_item.and_then(|it| {
                    it.pointer("/serviceEndpoint/continuationCommand/token")
                        .or_else(|| it.pointer("/continuation/reloadContinuationData/continuation"))
                        .and_then(|t| t.as_str())
                }) {
                    if !tok.is_empty() {
                        return Some(tok.to_string());
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = find_newest_comments_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        serde_json::Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_newest_comments_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// Fetch YouTube comments for a video via InnerTube `/next` + multi-page continuation payload.
pub async fn fetch_video_comments(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    video_id: &str,
) -> Result<CommentsPage> {
    fetch_video_comments_with_options(client, session, video_id, false, 12).await
}

/// Fetch multiple pages of YouTube comments (up to `max_pages`, optionally sorted by Newest first).
pub async fn fetch_video_comments_with_options(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    video_id: &str,
    sort_newest: bool,
    max_pages: usize,
) -> Result<CommentsPage> {
    let clean_id = video_id.trim_start_matches("RD");
    let init_payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "videoId": clean_id
    });

    let init_req = client
        .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&init_payload);
    let init_resp = apply_innertube_web_headers(init_req, session).send().await?;
    if !init_resp.status().is_success() {
        return Err(AppError::Http(format!(
            "InnerTube comments /next HTTP {}",
            init_resp.status()
        )));
    }
    let init_json: serde_json::Value = init_resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid /next comments JSON: {e}")))?;

    let mut page = parse_innertube_comments_json(&init_json);
    let init_create_params = first_string_by_key(&init_json, "createCommentParams").map(str::to_string);
    if page.create_comment_params.is_none() {
        page.create_comment_params = init_create_params;
    }

    let mut seen_ids: HashSet<String> = page.comments.iter().map(|c| c.id.clone()).collect();
    let mut next_tok = find_comments_continuation_in_next(&init_json);
    let mut switched_to_newest = false;
    let limit = max_pages.clamp(1, 20);

    for _ in 0..limit {
        let Some(cont_tok) = next_tok.take() else {
            break;
        };
        let cont_payload = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": INNERTUBE_CLIENT_VERSION,
                    "hl": "en",
                    "gl": "US"
                }
            },
            "continuation": cont_tok
        });
        let cont_req = client
            .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
            .timeout(std::time::Duration::from_secs(10))
            .json(&cont_payload);
        let Ok(cont_resp) = apply_innertube_web_headers(cont_req, session).send().await else {
            break;
        };
        if !cont_resp.status().is_success() {
            break;
        }
        let Ok(cont_json) = cont_resp.json::<serde_json::Value>().await else {
            break;
        };

        // On page 1, if caller asked for Newest first and YouTube returned a Newest sort token, switch to it!
        if sort_newest && !switched_to_newest {
            if let Some(newest_tok) = find_newest_comments_continuation(&cont_json) {
                switched_to_newest = true;
                page.comments.clear();
                seen_ids.clear();
                next_tok = Some(newest_tok);
                continue;
            }
            switched_to_newest = true;
        }

        let next_page = parse_innertube_comments_json(&cont_json);
        if next_page.create_comment_params.is_some() {
            page.create_comment_params = next_page.create_comment_params;
        }
        let mut added = 0usize;
        for c in next_page.comments {
            if seen_ids.insert(c.id.clone()) {
                page.comments.push(c);
                added += 1;
            }
        }
        page.continuation = next_page.continuation.clone();
        if added == 0 {
            break;
        }
        next_tok = next_page.continuation;
    }

    Ok(page)
}

/// Fetch a subscribed channel's `/shorts` tab directly via InnerTube `browse` (`EgZzaG9ydHPyBgUKA5oBAA%3D%3D`).
pub async fn fetch_channel_shorts(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    channel_id: &str,
) -> Result<Vec<VideoItem>> {
    let clean_ch = channel_id.trim();
    if clean_ch.is_empty() {
        return Ok(Vec::new());
    }
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "browseId": clean_ch,
        "params": "EgZzaG9ydHPyBgUKA5oBAA%3D%3D"
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/browse?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_web_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Ok(Vec::new());
    }
    let root: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid channel shorts JSON: {e}")))?;

    let ch_name = root
        .pointer("/metadata/channelMetadataRenderer/title")
        .or_else(|| root.pointer("/header/c4TabbedHeaderRenderer/title"))
        .or_else(|| root.pointer("/header/pageHeaderRenderer/pageTitle"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut page = parse_innertube_browse_json(&root);
    for v in &mut page.videos {
        if v.channel_id.is_none() {
            v.channel_id = Some(clean_ch.to_string());
        }
        if v.display_uploader() == "Unknown" {
            if let Some(ref name) = ch_name {
                v.uploader = Some(name.clone());
                v.channel = Some(name.clone());
            }
        }
        if v.duration.is_none() {
            v.duration = Some(60);
        }
        if v.duration_string.is_none() {
            v.duration_string = Some("SHORT".to_string());
        }
    }
    Ok(page.videos)
}

/// Fetch algorithm-suggested Shorts from YouTube `FEwhat_to_watch` shelves / continuations.
pub async fn fetch_suggested_shorts(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    continuation: Option<&str>,
) -> Result<InnerTubeShelfPage> {
    let mut page = if let Some(sess) = session {
        fetch_innertube_shelf(client, sess, "FEwhat_to_watch", continuation).await?
    } else {
        fetch_public_guest_home_feed(client, continuation).await?
    };

    if !page.shorts.is_empty() {
        page.videos = std::mem::take(&mut page.shorts);
    } else {
        page.videos.retain(|v| v.is_shorts());
    }
    Ok(page)
}

/// Encode YouTube InnerTube `search` protobuf `params` token for server-side Sort / Upload Date / Duration / Feature flags.
/// `sort_code`: 0=Relevance, 1=Rating, 2=Newest, 3=Views
/// `date_code`: 0=Any, 1=Hour, 2=Today, 3=Week, 4=Month, 5=Year
/// `dur_code`: 0=Any, 1=<4m, 3=4-20m, 2=>20m
pub fn encode_search_params_ex(
    sort_code: u8,
    date_code: u8,
    dur_code: u8,
    videos_only: bool,
    is_hd: bool,
    is_4k: bool,
    is_live: bool,
) -> Option<String> {
    if sort_code == 0
        && date_code == 0
        && dur_code == 0
        && !videos_only
        && !is_hd
        && !is_4k
        && !is_live
    {
        return None;
    }
    let mut sub = Vec::new();
    if date_code > 0 {
        sub.push(1 << 3); // field 1, varint: upload date
        sub.push(date_code);
    }
    if videos_only || date_code > 0 || dur_code > 0 || is_hd || is_4k || is_live {
        sub.push(2 << 3); // field 2, varint: type = Video
        sub.push(1);
    }
    if dur_code > 0 {
        sub.push(3 << 3); // field 3, varint: duration bucket
        sub.push(dur_code);
    }
    if is_hd {
        sub.push(4 << 3); // field 4, varint: HD
        sub.push(1);
    }
    if is_live {
        sub.push(8 << 3); // field 8, varint: Live stream
        sub.push(1);
    }
    if is_4k {
        sub.push(14 << 3); // field 14, varint: 4K
        sub.push(1);
    }

    let mut msg = Vec::new();
    if sort_code > 0 {
        msg.push(1 << 3); // field 1, varint
        msg.push(sort_code);
    }
    if !sub.is_empty() {
        msg.push((2 << 3) | 2); // field 2, length-delimited
        msg.push(sub.len() as u8);
        msg.extend_from_slice(&sub);
    }
    Some(URL_SAFE_NO_PAD.encode(msg))
}

#[allow(dead_code)]
pub fn encode_search_params(
    sort_code: u8,
    date_code: u8,
    dur_code: u8,
    videos_only: bool,
) -> Option<String> {
    encode_search_params_ex(sort_code, date_code, dur_code, videos_only, false, false, false)
}

fn is_noise_search_shelf(title: &str) -> bool {
    let low = title.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    [
        "people also watched",
        "for you",
        "previously watched",
        "channels new to you",
        "related to your search",
        "explore more",
        "from related searches",
        "others watched",
    ]
    .iter()
    .any(|pat| low.contains(pat))
}

fn extract_channel_from_renderer(c: &serde_json::Value) -> Option<SearchChannelCard> {
    let channel_id = c.get("channelId")?.as_str()?.trim().to_string();
    if channel_id.is_empty() {
        return None;
    }
    let title = extract_yt_text(c.get("title")).unwrap_or_else(|| "Channel".to_string());
    let canonical = c
        .pointer("/navigationEndpoint/browseEndpoint/canonicalBaseUrl")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_start_matches('/').to_string());

    // InnerTube swapped subscriberCountText / videoCountText across layout experiments
    let raw_sub = extract_yt_text(c.get("subscriberCountText"));
    let raw_vid = extract_yt_text(c.get("videoCountText"));
    let (handle, subscriber_text) = match (raw_sub, canonical) {
        (Some(s), can) if s.starts_with('@') => (Some(s), raw_vid.clone().or(can)),
        (sub, can) => (can, sub),
    };
    let video_count_text = if subscriber_text.as_deref() == raw_vid.as_deref() {
        None
    } else {
        raw_vid
    };
    let description = extract_yt_text(c.get("descriptionSnippet"));
    let verified = c
        .get("ownerBadges")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter().any(|b| {
                let st = b
                    .pointer("/metadataBadgeRenderer/style")
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                st.contains("VERIFIED")
            })
        })
        .unwrap_or(false);
    let avatar_url = c
        .pointer("/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(normalize_thumb_url)
        .filter(|s| !s.is_empty());

    Some(SearchChannelCard {
        channel_id,
        title,
        handle,
        subscriber_text,
        video_count_text,
        description,
        verified,
        avatar_url,
    })
}

fn collect_search_container_items(
    items: &[serde_json::Value],
    page: &mut InnerTubeSearchPage,
    seen_videos: &mut HashSet<String>,
    seen_shorts: &mut HashSet<String>,
    seen_channels: &mut HashSet<String>,
) {
    for entry in items {
        let Some(obj) = entry.as_object() else {
            continue;
        };

        // Skip promoted ads / unrelated recommendation cards
        if obj.contains_key("adSlotRenderer")
            || obj.contains_key("promotedSparklesWebRenderer")
            || obj.contains_key("promotedSparklesTextSearchRenderer")
            || obj.contains_key("searchPyvRenderer")
        {
            continue;
        }

        if let Some(did) = obj.get("didYouMeanRenderer") {
            if page.did_you_mean.is_none() {
                page.did_you_mean = extract_yt_text(did.get("correctedQuery"));
            }
            continue;
        }
        if let Some(showing) = obj.get("showingResultsForRenderer") {
            if page.did_you_mean.is_none() {
                page.did_you_mean = extract_yt_text(showing.get("correctedQuery"));
            }
            continue;
        }

        if let Some(ch) = obj.get("channelRenderer").and_then(extract_channel_from_renderer) {
            if seen_channels.insert(ch.channel_id.clone()) {
                page.channels.push(ch);
            }
            continue;
        }

        if let Some(vr) = obj.get("videoRenderer") {
            if let Some(mut v) = extract_video_from_renderer(vr) {
                if is_valid_yt_video_id(v.clean_id()) {
                    if v.is_shorts() {
                        if seen_shorts.insert(v.id.clone()) {
                            page.shorts.push(v);
                        }
                    } else if seen_videos.insert(v.id.clone()) {
                        v.yt_rank = Some(page.videos.len());
                        page.videos.push(v);
                    }
                }
            }
            continue;
        }

        if let Some(lk) = obj.get("lockupViewModel") {
            if let Some(mut v) = extract_video_from_lockup(lk) {
                if is_valid_yt_video_id(v.clean_id()) {
                    if v.is_shorts() {
                        if seen_shorts.insert(v.id.clone()) {
                            page.shorts.push(v);
                        }
                    } else if seen_videos.insert(v.id.clone()) {
                        v.yt_rank = Some(page.videos.len());
                        page.videos.push(v);
                    }
                }
            }
            continue;
        }

        if let Some(sl) = obj.get("shortsLockupViewModel") {
            if let Some(v) = extract_video_from_shorts_lockup(sl) {
                if is_valid_yt_video_id(v.clean_id()) && seen_shorts.insert(v.id.clone()) {
                    page.shorts.push(v);
                }
            }
            continue;
        }

        if let Some(ri) = obj.get("reelItemRenderer") {
            if let Some(v) = extract_video_from_reel_item(ri) {
                if is_valid_yt_video_id(v.clean_id()) && seen_shorts.insert(v.id.clone()) {
                    page.shorts.push(v);
                }
            }
            continue;
        }

        // Isolate Shorts carousels (`reelShelfRenderer` / `gridShelfViewModel`) into `page.shorts`
        if let Some(reel) = obj.get("reelShelfRenderer") {
            if let Some(arr) = reel.get("items").and_then(|v| v.as_array()) {
                collect_search_container_items(arr, page, seen_videos, seen_shorts, seen_channels);
            }
            continue;
        }
        if let Some(grid_shelf) = obj.get("gridShelfViewModel") {
            if let Some(arr) = grid_shelf.pointer("/contents/gridShelfViewModel/contents")
                .or_else(|| grid_shelf.get("contents"))
                .and_then(|v| v.as_array())
            {
                collect_search_container_items(arr, page, seen_videos, seen_shorts, seen_channels);
            }
            continue;
        }

        // Filter out algorithmic noise shelves ("People also watched", "For you", "Previously watched")
        if let Some(shelf) = obj.get("shelfRenderer") {
            let shelf_title = extract_yt_text(shelf.get("title")).unwrap_or_default();
            if is_noise_search_shelf(&shelf_title) {
                continue;
            }
            if let Some(arr) = shelf
                .pointer("/content/verticalListRenderer/items")
                .or_else(|| shelf.pointer("/content/horizontalListRenderer/items"))
                .and_then(|v| v.as_array())
            {
                collect_search_container_items(arr, page, seen_videos, seen_shorts, seen_channels);
            }
            continue;
        }

        if let Some(sec) = obj.get("itemSectionRenderer") {
            if let Some(arr) = sec.get("contents").and_then(|v| v.as_array()) {
                collect_search_container_items(arr, page, seen_videos, seen_shorts, seen_channels);
            }
            continue;
        }

        if page.continuation.is_none() {
            if let Some(cont) = obj.get("continuationItemRenderer") {
                if let Some(tok) = cont
                    .pointer("/continuationEndpoint/continuationCommand/token")
                    .and_then(|v| v.as_str())
                {
                    page.continuation = Some(tok.to_string());
                }
            }
        }
    }
}

/// Structured parser for `/youtubei/v1/search` responses:
/// preserves YouTube ranking order (`yt_rank`), rejects playlists & recommendation noise,
/// isolates Shorts into `page.shorts`, and extracts channel spotlight + match snippets.
pub fn parse_innertube_search_json(root: &serde_json::Value) -> InnerTubeSearchPage {
    let mut page = InnerTubeSearchPage {
        estimated_results: root
            .get("estimatedResults")
            .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())),
        ..Default::default()
    };
    let mut seen_videos = HashSet::new();
    let mut seen_shorts = HashSet::new();
    let mut seen_channels = HashSet::new();

    if let Some(sections) = root
        .pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
        .and_then(|v| v.as_array())
    {
        collect_search_container_items(
            sections,
            &mut page,
            &mut seen_videos,
            &mut seen_shorts,
            &mut seen_channels,
        );
    }

    if let Some(cmds) = root
        .get("onResponseReceivedCommands")
        .and_then(|v| v.as_array())
    {
        for cmd in cmds {
            if let Some(cont_items) = cmd
                .pointer("/appendContinuationItemsAction/continuationItems")
                .and_then(|v| v.as_array())
            {
                collect_search_container_items(
                    cont_items,
                    &mut page,
                    &mut seen_videos,
                    &mut seen_shorts,
                    &mut seen_channels,
                );
            }
        }
    }

    page
}

/// Fast HTTP InnerTube `/youtubei/v1/search` with server-side filters and continuation pagination (~150-350ms).
pub async fn search_innertube(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    query: &str,
    params: Option<&str>,
    continuation: Option<&str>,
) -> Result<InnerTubeSearchPage> {
    let trimmed = query.trim();
    if trimmed.is_empty() && continuation.is_none() {
        return Ok(InnerTubeSearchPage::default());
    }
    let mut payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        }
    });
    if let Some(cont) = continuation.filter(|c| !c.is_empty()) {
        payload["continuation"] = serde_json::Value::String(cont.to_string());
    } else {
        payload["query"] = serde_json::Value::String(trimmed.to_string());
        if let Some(sp) = params.filter(|p| !p.is_empty()) {
            payload["params"] = serde_json::Value::String(sp.to_string());
        }
    }

    let req = client
        .post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_web_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!("InnerTube search HTTP {}", resp.status())));
    }
    let root: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid search JSON: {e}")))?;
    Ok(parse_innertube_search_json(&root))
}

/// Fetch YouTube live search autocomplete suggestions cleanly (`<120ms`).
pub async fn fetch_search_suggestions(client: &reqwest::Client, query: &str) -> Vec<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(resp) = client
        .get("https://suggestqueries.google.com/complete/search")
        .query(&[("client", "firefox"), ("ds", "yt"), ("q", trimmed)])
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
    else {
        return Vec::new();
    };
    let Ok(arr) = resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    arr.get(1)
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|x| x.as_str().map(str::trim))
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(trimmed))
                .take(6)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Fetch missing `(uploader, view_count, published_text, timestamp)` for any video via InnerTube `/next`.
pub async fn fetch_video_card_enrichment(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    video_id: &str,
) -> Option<(Option<String>, Option<u64>, Option<String>, Option<i64>)> {
    let clean_id = video_id.trim_start_matches("RD");
    if clean_id.is_empty() {
        return None;
    }
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "videoId": clean_id
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(8))
        .json(&payload);
    let resp = apply_innertube_web_headers(req, session).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;

    let mut primary: Option<&serde_json::Value> = None;
    let mut secondary: Option<&serde_json::Value> = None;
    let mut reel_hdr: Option<&serde_json::Value> = None;
    if let Some(arr) = json
        .pointer("/contents/twoColumnWatchNextResults/results/results/contents")
        .and_then(|v| v.as_array())
    {
        for item in arr {
            if primary.is_none() {
                primary = item.get("videoPrimaryInfoRenderer");
            }
            if secondary.is_none() {
                secondary = item.get("videoSecondaryInfoRenderer");
            }
            if reel_hdr.is_none() {
                reel_hdr = item.get("reelPlayerHeaderRenderer");
            }
        }
    }

    let uploader = secondary
        .and_then(|s| extract_yt_text(s.pointer("/owner/videoOwnerRenderer/title")))
        .or_else(|| reel_hdr.and_then(|r| extract_yt_text(r.get("channelTitleText"))));

    let view_count = primary
        .and_then(|p| {
            p.pointer("/viewCount/videoViewCountRenderer/originalViewCount")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| {
                    extract_yt_text(p.pointer("/viewCount/videoViewCountRenderer/viewCount"))
                        .and_then(|s| parse_rough_views(&s))
                })
        })
        .or_else(|| {
            first_string_by_key(&json, "originalViewCount")
                .and_then(|s| s.parse::<u64>().ok())
        });

    let rel_text = primary
        .and_then(|p| extract_yt_text(p.get("relativeDateText")))
        .or_else(|| reel_hdr.and_then(|r| extract_yt_text(r.get("timestampText"))));
    let date_text = primary.and_then(|p| extract_yt_text(p.get("dateText")));
    let published_text = rel_text.clone().or_else(|| date_text.clone());

    let now = now_unix_secs();
    let timestamp = rel_text
        .as_deref()
        .and_then(|s| parse_relative_age_to_unix(s, now))
        .or_else(|| date_text.as_deref().and_then(parse_english_short_date_to_unix));

    if uploader.is_none() && view_count.is_none() && published_text.is_none() && timestamp.is_none()
    {
        return None;
    }
    Some((uploader, view_count, published_text, timestamp))
}

/// Fast InnerTube watch-page metadata: full synopsis description, chapters, hashtags, and channel info.
#[derive(Debug, Clone, Default)]
pub struct InnerTubeVideoDetails {
    pub description: Option<String>,
    pub chapters: Vec<VideoChapter>,
    pub tags: Vec<String>,
    pub uploader: Option<String>,
    pub channel_id: Option<String>,
    pub view_count: Option<u64>,
    pub published_text: Option<String>,
    pub timestamp: Option<i64>,
}

fn collect_macro_markers(val: &serde_json::Value, out: &mut Vec<(String, f64)>) {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(m) = map.get("macroMarkersListItemRenderer") {
                if let Some(title) = extract_yt_text(m.get("title")) {
                    if let Some(time_str) = extract_yt_text(m.get("timeDescription")) {
                        if let Some(start) = crate::services::subsync::parse_timestamp(&time_str) {
                            if !title.is_empty() && start.is_finite() && start >= 0.0 {
                                out.push((title, start));
                            }
                        }
                    }
                }
            }
            for child in map.values() {
                collect_macro_markers(child, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for child in arr {
                collect_macro_markers(child, out);
            }
        }
        _ => {}
    }
}

/// Parse synopsis description, chapters, hashtags, and uploader metadata from InnerTube `/youtubei/v1/next` JSON.
pub fn parse_innertube_video_details_json(
    json: &serde_json::Value,
    duration_hint: Option<u64>,
) -> Option<InnerTubeVideoDetails> {
    let mut primary: Option<&serde_json::Value> = None;
    let mut secondary: Option<&serde_json::Value> = None;
    let mut reel_hdr: Option<&serde_json::Value> = None;
    if let Some(arr) = json
        .pointer("/contents/twoColumnWatchNextResults/results/results/contents")
        .and_then(|v| v.as_array())
    {
        for item in arr {
            if primary.is_none() {
                primary = item.get("videoPrimaryInfoRenderer");
            }
            if secondary.is_none() {
                secondary = item.get("videoSecondaryInfoRenderer");
            }
            if reel_hdr.is_none() {
                reel_hdr = item.get("reelPlayerHeaderRenderer");
            }
        }
    }

    let description = secondary
        .and_then(|s| s.pointer("/attributedDescription/content"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            secondary
                .and_then(|s| extract_yt_text(s.get("description")))
                .map(|s| s.trim_end().to_string())
                .filter(|s| !s.is_empty())
        });

    let mut raw_markers: Vec<(String, f64)> = Vec::new();
    collect_macro_markers(json, &mut raw_markers);
    raw_markers.sort_by(|a, b| a.1.total_cmp(&b.1));
    raw_markers.dedup_by(|a, b| (a.1 - b.1).abs() < 0.5 && a.0 == b.0);

    let total_dur = duration_hint.unwrap_or(0) as f64;
    let mut chapters = Vec::with_capacity(raw_markers.len());
    for (idx, (title, start)) in raw_markers.iter().enumerate() {
        let next_start = raw_markers
            .get(idx + 1)
            .map(|x| x.1)
            .unwrap_or_else(|| total_dur.max(*start));
        chapters.push(VideoChapter {
            title: title.clone(),
            start_time: *start,
            end_time: next_start.max(*start),
        });
    }
    if chapters.is_empty() {
        if let Some(ref desc) = description {
            let parsed = crate::api::ytdlp::parse_description_chapters(desc, total_dur);
            if !parsed.is_empty() {
                chapters = parsed;
            }
        }
    }

    let mut tags: Vec<String> = Vec::new();
    if let Some(runs) = primary
        .and_then(|p| p.pointer("/superTitleLink/runs"))
        .and_then(|v| v.as_array())
    {
        for run in runs {
            if let Some(txt) = run.get("text").and_then(|v| v.as_str()) {
                for tok in txt.split_whitespace() {
                    if let Some(tag) = tok.strip_prefix('#') {
                        if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
                            tags.push(tag.to_string());
                        }
                    }
                }
            }
        }
    }

    let owner = secondary.and_then(|s| s.pointer("/owner/videoOwnerRenderer"));
    let uploader = owner
        .and_then(|o| extract_yt_text(o.get("title")))
        .or_else(|| reel_hdr.and_then(|r| extract_yt_text(r.get("channelTitleText"))));
    let channel_id = owner
        .and_then(|o| o.pointer("/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let view_count = primary
        .and_then(|p| {
            p.pointer("/viewCount/videoViewCountRenderer/originalViewCount")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| {
                    extract_yt_text(p.pointer("/viewCount/videoViewCountRenderer/viewCount"))
                        .and_then(|s| parse_rough_views(&s))
                })
        })
        .or_else(|| {
            first_string_by_key(json, "originalViewCount").and_then(|s| s.parse::<u64>().ok())
        });

    let rel_text = primary
        .and_then(|p| extract_yt_text(p.get("relativeDateText")))
        .or_else(|| reel_hdr.and_then(|r| extract_yt_text(r.get("timestampText"))));
    let date_text = primary.and_then(|p| extract_yt_text(p.get("dateText")));
    let published_text = rel_text.clone().or_else(|| date_text.clone());

    let now = now_unix_secs();
    let timestamp = rel_text
        .as_deref()
        .and_then(|s| parse_relative_age_to_unix(s, now))
        .or_else(|| date_text.as_deref().and_then(parse_english_short_date_to_unix));

    if description.is_none()
        && chapters.is_empty()
        && tags.is_empty()
        && uploader.is_none()
        && channel_id.is_none()
        && view_count.is_none()
        && published_text.is_none()
    {
        return None;
    }

    Some(InnerTubeVideoDetails {
        description,
        chapters,
        tags,
        uploader,
        channel_id,
        view_count,
        published_text,
        timestamp,
    })
}

/// Fetch synopsis description, chapters, hashtags, and uploader metadata quickly (~250ms) via InnerTube `/next`.
pub async fn fetch_innertube_video_details(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    video_id: &str,
    duration_hint: Option<u64>,
) -> Option<InnerTubeVideoDetails> {
    let clean_id = video_id.trim_start_matches("RD");
    if clean_id.is_empty() {
        return None;
    }
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "videoId": clean_id
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_web_headers(req, session).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;
    parse_innertube_video_details_json(&json, duration_hint)
}

/// Fetch replies for a parent comment thread using its InnerTube continuation token.
pub async fn fetch_comment_replies(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    continuation_token: &str,
) -> Result<CommentsPage> {
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "continuation": continuation_token
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_web_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!(
            "InnerTube comment replies HTTP {}",
            resp.status()
        )));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid /next replies JSON: {e}")))?;
    Ok(parse_innertube_comments_json(&json))
}

/// Post a comment to YouTube via InnerTube `/comment/create_comment`.
pub async fn post_video_comment(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    video_id: &str,
    cached_params: Option<&str>,
    text: &str,
) -> Result<()> {
    let params = if let Some(p) = cached_params.filter(|s| !s.is_empty()) {
        p.to_string()
    } else {
        let page = fetch_video_comments(client, Some(session), video_id).await?;
        page.create_comment_params.ok_or_else(|| {
            AppError::Http("YouTube createCommentParams unavailable for this session".to_string())
        })?
    };

    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "createCommentParams": params,
        "commentText": text
    });

    let req = client
        .post("https://www.youtube.com/youtubei/v1/comment/create_comment?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!(
            "Create comment HTTP {}",
            resp.status()
        )));
    }
    Ok(())
}

/// Reply to a comment or nested sub-comment via InnerTube `/comment/create_comment_reply`.
pub async fn post_comment_reply(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    video_id: &str,
    reply_params: Option<&str>,
    text: &str,
) -> Result<()> {
    let params = match reply_params.filter(|s| !s.trim().is_empty()) {
        Some(p) => p.to_string(),
        None => {
            let page = fetch_video_comments(client, Some(session), video_id).await?;
            page.create_comment_params.ok_or_else(|| {
                AppError::Http("YouTube createReplyParams unavailable for this thread".to_string())
            })?
        }
    };

    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "createReplyParams": params,
        "commentText": text
    });

    let req = client
        .post("https://www.youtube.com/youtubei/v1/comment/create_comment_reply?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!(
            "Create reply HTTP {}",
            resp.status()
        )));
    }
    Ok(())
}

/// Submit Like, Dislike, or Remove Vote to YouTube InnerTube `/like/{like,dislike,removelike}`.
pub async fn send_video_vote(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    video_id: &str,
    vote: VideoVote,
) -> Result<()> {
    let clean_id = video_id.trim_start_matches("RD");
    let action = match vote {
        VideoVote::Liked => "like",
        VideoVote::Disliked => "dislike",
        VideoVote::None => "removelike",
    };
    let endpoint = format!("https://www.youtube.com/youtubei/v1/like/{action}?prettyPrint=false");
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION,
                "hl": "en",
                "gl": "US"
            }
        },
        "target": {
            "videoId": clean_id
        }
    });

    let req = client
        .post(&endpoint)
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_innertube_auth_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!(
            "InnerTube vote ({action}) HTTP {}",
            resp.status()
        )));
    }
    Ok(())
}

/// Generate a deterministic 16-character URL-safe YouTube client playback nonce (`cpn`).
pub fn generate_cpn(video_id: &str, now_unix: u64) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ now_unix.rotate_left(17);
    for &b in video_id.as_bytes() {
        state = state.wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ (b as u64);
    }
    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let idx = ((state >> 32) as usize) % ALPHABET.len();
        out.push(ALPHABET[idx] as char);
    }
    out
}

fn normalize_tracking_url(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    }
}

/// Extract `(videostatsPlaybackUrl, videostatsWatchtimeUrl, ptrackingUrl)` from InnerTube `/player` JSON.
pub fn extract_playback_tracking_urls(
    player_json: &serde_json::Value,
) -> (Option<String>, Option<String>, Option<String>) {
    let playback = player_json
        .pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(normalize_tracking_url);
    let watchtime = player_json
        .pointer("/playbackTracking/videostatsWatchtimeUrl/baseUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(normalize_tracking_url);
    let ptracking = player_json
        .pointer("/playbackTracking/ptrackingUrl/baseUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(normalize_tracking_url);
    (playback, watchtime, ptracking)
}

fn append_query(base: &str, params: &str) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{params}")
}

/// Build YouTube HTML5 `videostats/watchtime` query string syncing the red watched progress bar & resume timestamp.
#[allow(clippy::too_many_arguments)]
pub fn build_watchtime_query(
    cpn: &str,
    st_secs: f64,
    et_secs: f64,
    cmt_secs: f64,
    duration_secs: Option<f64>,
    wall_rt_secs: f64,
    is_paused: bool,
    is_final: bool,
) -> String {
    let st = st_secs.max(0.0);
    let et = et_secs.max(st);
    let cmt = cmt_secs.max(0.0);
    let rt = wall_rt_secs.max(0.5);
    let rtn = rt + 30.0;
    let state = if is_paused || is_final {
        "paused"
    } else {
        "playing"
    };
    let mut q = format!(
        "ver=2&c=WEB&cver={INNERTUBE_CLIENT_VERSION}&cpn={cpn}&st={st:.1}&et={et:.1}&cmt={cmt:.1}&rt={rt:.1}&rtn={rtn:.1}&lact={:.0}&state={state}&volume=100&muted=0",
        rt * 1000.0
    );
    if let Some(dur) = duration_secs.filter(|d| *d > 0.0) {
        q.push_str(&format!("&len={dur:.1}"));
    }
    if is_final {
        q.push_str("&final=1");
    }
    q
}

/// Persistent YouTube playback tracking session holding one `cpn` + `/player` beacon URLs for the entire video lifecycle.
#[derive(Debug, Clone)]
pub struct YouTubeWatchSession {
    client: reqwest::Client,
    session: GoogleAccountSession,
    video_id: String,
    cpn: String,
    watchtime_url: Option<String>,
    duration_secs: Option<f64>,
    started_at: std::time::Instant,
    last_flush_at: std::time::Instant,
    last_reported_pos: f64,
    pub completed_flushed: bool,
}

impl YouTubeWatchSession {
    /// Initialize one persistent tracking session from `/youtubei/v1/player` and send `ptracking` + `playback` + initial `watchtime`.
    pub async fn start(
        client: reqwest::Client,
        session: GoogleAccountSession,
        video_id: &str,
        initial_pos_secs: f64,
        duration_hint_secs: Option<f64>,
    ) -> Option<Self> {
        let clean_id = video_id.trim_start_matches("RD").to_string();
        if clean_id.is_empty() {
            return None;
        }
        let cpn = generate_cpn(&clean_id, now_unix_secs().max(0) as u64);
        let player_payload = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": INNERTUBE_CLIENT_VERSION,
                    "hl": "en",
                    "gl": "US"
                }
            },
            "videoId": clean_id,
            "playbackContext": {
                "contentPlaybackContext": {
                    "html5Preference": "HTML5_PREF_WANTS"
                }
            }
        });

        let player_req = client
            .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
            .timeout(std::time::Duration::from_secs(10))
            .json(&player_payload);

        let resp = apply_innertube_web_headers(player_req, Some(&session))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let player_json: serde_json::Value = resp.json().await.ok()?;
        let (playback_url, watchtime_url, ptracking_url) =
            extract_playback_tracking_urls(&player_json);
        let json_dur = player_json
            .pointer("/videoDetails/lengthSeconds")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|&d| d > 0.0);
        let duration_secs = duration_hint_secs.filter(|d| *d > 0.0).or(json_dur);

        let referer = format!("https://www.youtube.com/watch?v={clean_id}");
        let start_pos = initial_pos_secs.max(0.0);

        if let Some(ref p_url) = ptracking_url {
            let url = append_query(p_url, &format!("cpn={cpn}"));
            let _ = apply_innertube_web_headers(
                client.get(&url).timeout(std::time::Duration::from_secs(6)),
                Some(&session),
            )
            .header("Referer", &referer)
            .send()
            .await;
        }
        if let Some(ref pb_url) = playback_url {
            let url = append_query(
                pb_url,
                &format!(
                    "ver=2&c=WEB&cver={INNERTUBE_CLIENT_VERSION}&cpn={cpn}&cmt={start_pos:.1}&volume=100&muted=0&rtn=1"
                ),
            );
            let _ = apply_innertube_web_headers(
                client.get(&url).timeout(std::time::Duration::from_secs(6)),
                Some(&session),
            )
            .header("Referer", &referer)
            .send()
            .await;
        }

        let now = std::time::Instant::now();
        let mut sess = Self {
            client,
            session,
            video_id: clean_id,
            cpn,
            watchtime_url,
            duration_secs,
            started_at: now,
            last_flush_at: now,
            last_reported_pos: start_pos,
            completed_flushed: false,
        };
        let _ = sess.flush_progress(start_pos, false, false, false).await;
        Some(sess)
    }

    pub fn update_duration_hint(&mut self, duration_secs: f64) {
        if duration_secs > 0.0 && self.duration_secs.is_none() {
            self.duration_secs = Some(duration_secs);
        }
    }

    /// Flush cumulative watchtime progress using the same `cpn` and `/player` `watchtime_url` so YouTube updates the red bar.
    pub async fn flush_progress(
        &mut self,
        current_secs: f64,
        is_paused: bool,
        is_final: bool,
        mark_complete: bool,
    ) -> bool {
        let Some(ref wt_url) = self.watchtime_url else {
            return false;
        };
        let target_pos = if mark_complete {
            self.duration_secs
                .unwrap_or(current_secs)
                .max(current_secs)
        } else {
            current_secs.max(0.0)
        };
        let wall_rt = self.started_at.elapsed().as_secs_f64();
        let since_flush = self.last_flush_at.elapsed().as_secs_f64().max(1.0);

        // Keep interval physically plausible if the user scrubbed far ahead mid-playback.
        let mut st = self.last_reported_pos.min(target_pos);
        if !mark_complete && (target_pos - st) > (since_flush * 2.0 + 18.0) {
            st = (target_pos - since_flush).max(0.0);
        }

        let q = build_watchtime_query(
            &self.cpn,
            st,
            target_pos,
            target_pos,
            self.duration_secs,
            wall_rt,
            is_paused,
            is_final,
        );
        let url = append_query(wt_url, &q);
        let referer = format!("https://www.youtube.com/watch?v={}", self.video_id);
        let ok = match apply_innertube_web_headers(
            self.client.get(&url).timeout(std::time::Duration::from_secs(6)),
            Some(&self.session),
        )
        .header("Referer", &referer)
        .send()
        .await
        {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        };

        if ok {
            self.last_reported_pos = target_pos;
            self.last_flush_at = std::time::Instant::now();
            if mark_complete {
                self.completed_flushed = true;
            }
        }
        ok
    }
}

/// Register video view & watchtime progress directly in YouTube watch history (one-shot fallback).
#[allow(clippy::too_many_arguments)]
/// Subscribe or unsubscribe from a YouTube channel via authenticated InnerTube API.
pub async fn set_youtube_subscription(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    channel_id: &str,
    subscribe: bool,
) -> Result<()> {
    let cid = channel_id.trim();
    if cid.is_empty() || session.sapisid().is_none() {
        return Ok(());
    }
    let endpoint = if subscribe {
        "https://www.youtube.com/youtubei/v1/subscription/subscribe"
    } else {
        "https://www.youtube.com/youtubei/v1/subscription/unsubscribe"
    };
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": INNERTUBE_CLIENT_VERSION
            }
        },
        "channelIds": [cid]
    });
    let req = client
        .post(endpoint)
        .timeout(std::time::Duration::from_secs(8))
        .json(&payload);
    let resp = apply_innertube_auth_headers(req, session).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::Http(format!(
            "Subscription {} HTTP {}",
            if subscribe { "subscribe" } else { "unsubscribe" },
            resp.status()
        )));
    }
    Ok(())
}

pub async fn report_youtube_watch_progress(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    cookies_path: Option<&std::path::Path>,
    video_id: &str,
    start_secs: f64,
    current_secs: f64,
    duration_secs: Option<f64>,
    is_initial_start: bool,
) -> Result<bool> {
    let clean_id = video_id.trim_start_matches("RD");
    if clean_id.is_empty() {
        return Ok(false);
    }

    let mut reported = false;

    if let Some(sess) = session {
        let player_payload = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": INNERTUBE_CLIENT_VERSION,
                    "hl": "en",
                    "gl": "US"
                }
            },
            "videoId": clean_id,
            "playbackContext": {
                "contentPlaybackContext": {
                    "html5Preference": "HTML5_PREF_WANTS"
                }
            }
        });

        let player_req = client
            .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
            .timeout(std::time::Duration::from_secs(10))
            .json(&player_payload);

        if let Ok(resp) = apply_innertube_web_headers(player_req, Some(sess)).send().await {
            if resp.status().is_success() {
                if let Ok(player_json) = resp.json::<serde_json::Value>().await {
                    let (playback_url, watchtime_url, ptracking_url) =
                        extract_playback_tracking_urls(&player_json);
                    let cpn = generate_cpn(clean_id, now_unix_secs().max(0) as u64);
                    let referer = format!("https://www.youtube.com/watch?v={clean_id}");
                    let st = start_secs.max(0.0);
                    let et = current_secs.max(st);

                    if is_initial_start {
                        if let Some(ref p_url) = ptracking_url {
                            let url = append_query(p_url, &format!("cpn={cpn}"));
                            let r = apply_innertube_web_headers(
                                client.get(&url).timeout(std::time::Duration::from_secs(6)),
                                Some(sess),
                            )
                            .header("Referer", &referer)
                            .send()
                            .await;
                            if let Ok(ok_r) = r {
                                if ok_r.status().is_success() {
                                    reported = true;
                                }
                            }
                        }
                    }

                    if let Some(ref pb_url) = playback_url {
                        let url = append_query(
                            pb_url,
                            &format!(
                                "ver=2&c=WEB&cver={INNERTUBE_CLIENT_VERSION}&cpn={cpn}&cmt={et:.1}&volume=100&muted=0&rtn=1"
                            ),
                        );
                        let r = apply_innertube_web_headers(
                            client.get(&url).timeout(std::time::Duration::from_secs(6)),
                            Some(sess),
                        )
                        .header("Referer", &referer)
                        .send()
                        .await;
                        if let Ok(ok_r) = r {
                            if ok_r.status().is_success() {
                                reported = true;
                            }
                        }
                    }

                    if let Some(ref wt_url) = watchtime_url {
                        let q = build_watchtime_query(
                            &cpn,
                            st,
                            et,
                            et,
                            duration_secs,
                            (et - st).max(1.0),
                            !is_initial_start,
                            !is_initial_start,
                        );
                        let url = append_query(wt_url, &q);
                        let r = apply_innertube_web_headers(
                            client.get(&url).timeout(std::time::Duration::from_secs(6)),
                            Some(sess),
                        )
                        .header("Referer", &referer)
                        .send()
                        .await;
                        if let Ok(ok_r) = r {
                            if ok_r.status().is_success() {
                                reported = true;
                            }
                        }
                    }
                }
            }
        }
    }

    let has_brand_profile = session.and_then(|s| s.active_profile()).is_some();
    if is_initial_start && !reported && !has_brand_profile {
        if let Some(cpath) = cookies_path.filter(|p| p.exists()) {
            if let Some(ytdlp_bin) = crate::api::player::find_binary("yt-dlp") {
                if let Ok(_permit) = crate::api::ytdlp::YTDLP_SEM.acquire().await {
                    let watch_url = format!("https://www.youtube.com/watch?v={clean_id}");
                    let mut cmd = tokio::process::Command::new(ytdlp_bin);
                    if let Some(proxy_url) = crate::services::proxy::active_ytdlp_proxy() {
                        cmd.arg("--proxy").arg(proxy_url);
                    }
                    cmd.arg("--ignore-config")
                        .arg("--no-warnings")
                        .arg("--simulate")
                        .arg("--skip-download")
                        .arg("--mark-watched")
                        .arg("--cookies")
                        .arg(cpath)
                        .arg(&watch_url)
                        .kill_on_drop(true)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    if let Ok(Ok(st)) = tokio::time::timeout(
                        std::time::Duration::from_secs(20),
                        cmd.status(),
                    )
                    .await
                    {
                        if st.success() {
                            reported = true;
                        }
                    }
                }
            }
        }
    }

    Ok(reported)
}

// ═══════════════════════════════════════════════════════════════════════════════
// YouTube Live Video Chat (InnerTube `live_chat/get_live_chat` & `send_message`)
// ═══════════════════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveChatMode {
    #[default]
    LiveChat,
    TopChat,
}

impl LiveChatMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::LiveChat => "Live Chat",
            Self::TopChat => "Top Chat",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::LiveChat => "Live",
            Self::TopChat => "Top",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::LiveChat => Self::TopChat,
            Self::TopChat => Self::LiveChat,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveChatAuthorRole {
    #[default]
    Normal,
    Member,
    Moderator,
    Owner,
    Verified,
}

impl LiveChatAuthorRole {
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Owner => "OWNER",
            Self::Moderator => "MOD",
            Self::Member => "MEMBER",
            Self::Verified => "✓",
            Self::Normal => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LiveChatItemKind {
    #[default]
    Text,
    SuperChat {
        amount: String,
        color_hex: String,
    },
    SuperSticker {
        amount: String,
        sticker_label: String,
    },
    Membership {
        header: String,
    },
    MembershipGift {
        header: String,
    },
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct LiveChatMessage {
    pub id: String,
    pub author: String,
    pub author_channel_id: String,
    pub role: LiveChatAuthorRole,
    pub is_member: bool,
    pub is_verified: bool,
    pub is_self: bool,
    pub text: String,
    pub kind: LiveChatItemKind,
    pub media: Vec<CommentMedia>,
    pub timestamp_usec: i64,
    pub timestamp_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChatPinnedBanner {
    pub id: String,
    pub author: String,
    pub role: LiveChatAuthorRole,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct LiveChatBootstrap {
    pub continuation: String,
    pub top_chat_continuation: Option<String>,
    pub live_chat_continuation: Option<String>,
    pub active_mode: LiveChatMode,
    pub is_replay: bool,
    pub send_params: Option<String>,
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LiveChatPollResult {
    pub messages: Vec<LiveChatMessage>,
    pub deleted_ids: Vec<String>,
    pub deleted_author_ids: Vec<String>,
    /// `None` = unchanged, `Some(Some(b))` = pin banner, `Some(None)` = unpin banner.
    pub pinned_banner: Option<Option<LiveChatPinnedBanner>>,
    pub next_continuation: Option<String>,
    pub timeout_ms: u64,
    pub send_params: Option<String>,
    pub disabled_reason: Option<String>,
    pub top_chat_continuation: Option<String>,
    pub live_chat_continuation: Option<String>,
    pub active_mode: Option<LiveChatMode>,
    pub chat_ended: bool,
}

fn argb_u64_to_hex(argb: u64) -> String {
    let r = (argb >> 16) & 0xFF;
    let g = (argb >> 8) & 0xFF;
    let b = argb & 0xFF;
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn extract_live_chat_runs_text(val: Option<&serde_json::Value>) -> String {
    let Some(obj) = val else {
        return String::new();
    };
    if let Some(s) = obj.get("simpleText").and_then(|v| v.as_str()) {
        return strip_zero_width(s).trim().to_string();
    }
    let Some(runs) = obj.get("runs").and_then(|v| v.as_array()) else {
        return String::new();
    };
    let mut out = String::new();
    for r in runs {
        if let Some(txt) = r.get("text").and_then(|v| v.as_str()) {
            let cleaned = strip_zero_width(txt);
            if !cleaned.is_empty() {
                out.push_str(&cleaned);
            }
        } else if let Some(em) = r.get("emoji") {
            let is_custom = em
                .get("isCustomEmoji")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let em_str = if is_custom {
                em.pointer("/shortcuts/0")
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        em.pointer("/image/accessibility/accessibilityData/label")
                            .and_then(|v| v.as_str())
                    })
                    .or_else(|| em.get("emojiId").and_then(|v| v.as_str()))
            } else {
                em.get("emojiId")
                    .and_then(|v| v.as_str())
                    .filter(|s| s.chars().count() <= 8)
                    .or_else(|| em.pointer("/shortcuts/0").and_then(|v| v.as_str()))
                    .or_else(|| {
                        em.pointer("/image/accessibility/accessibilityData/label")
                            .and_then(|v| v.as_str())
                    })
            };
            if let Some(s) = em_str {
                let s_clean = strip_zero_width(s);
                if !s_clean.is_empty() {
                    if !out.is_empty() && !out.ends_with(' ') && s_clean.starts_with(':') {
                        out.push(' ');
                    }
                    out.push_str(&s_clean);
                }
            }
        }
    }
    out.trim().to_string()
}

/// Extract custom channel emotes, animated stickers, and GIF images from Live Chat `message.runs`.
fn extract_live_chat_media_from_runs(val: Option<&serde_json::Value>) -> Vec<CommentMedia> {
    let mut out = Vec::new();
    let Some(runs) = val
        .and_then(|o| o.get("runs"))
        .and_then(|v| v.as_array())
    else {
        return out;
    };
    for r in runs {
        if let Some(em) = r.get("emoji") {
            let is_custom = em
                .get("isCustomEmoji")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if let Some(url) = em.get("image").and_then(best_url_from_sources_or_thumbs) {
                let low = url.to_ascii_lowercase();
                let is_rich_media = is_custom
                    || low.contains("yt3.ggpht.com")
                    || low.contains("googleusercontent.com")
                    || low.contains(".gif")
                    || low.contains(".webp")
                    || low.contains("tenor")
                    || low.contains("giphy");
                if is_rich_media {
                    let label = em
                        .pointer("/shortcuts/0")
                        .and_then(|v| v.as_str())
                        .or_else(|| {
                            em.pointer("/image/accessibility/accessibilityData/label")
                                .and_then(|v| v.as_str())
                        })
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("[Sticker]")
                        .to_string();
                    push_unique_media(&mut out, url, label);
                }
            }
        }
    }
    out
}

fn parse_live_chat_author_badges(
    badges_val: Option<&serde_json::Value>,
) -> (LiveChatAuthorRole, bool, bool) {
    let mut is_owner = false;
    let mut is_mod = false;
    let mut is_member = false;
    let mut is_verified = false;
    if let Some(arr) = badges_val.and_then(|v| v.as_array()) {
        for b in arr {
            let Some(br) = b.get("liveChatAuthorBadgeRenderer") else {
                continue;
            };
            let icon = br
                .pointer("/icon/iconType")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let tip = br
                .get("tooltip")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let has_custom = br.get("customThumbnail").is_some();

            if icon == "OWNER" || tip.contains("owner") {
                is_owner = true;
            } else if icon == "MODERATOR" || tip.contains("moderator") {
                is_mod = true;
            } else if icon == "VERIFIED" || tip.contains("verified") {
                is_verified = true;
            } else if has_custom || tip.contains("member") {
                is_member = true;
            }
        }
    }
    let role = if is_owner {
        LiveChatAuthorRole::Owner
    } else if is_mod {
        LiveChatAuthorRole::Moderator
    } else if is_member {
        LiveChatAuthorRole::Member
    } else if is_verified {
        LiveChatAuthorRole::Verified
    } else {
        LiveChatAuthorRole::Normal
    };
    (role, is_member, is_verified)
}

fn extract_live_chat_view_selector(
    node: &serde_json::Value,
) -> (Option<String>, Option<String>, Option<LiveChatMode>, bool) {
    let mut top_tok = None;
    let mut live_tok = None;
    let mut active = None;
    let mut is_replay_selector = false;
    let Some(items) = node
        .pointer("/header/liveChatHeaderRenderer/viewSelector/sortFilterSubMenuRenderer/subMenuItems")
        .and_then(|v| v.as_array())
    else {
        return (None, None, None, false);
    };
    for it in items {
        let title = it
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if title.contains("replay") {
            is_replay_selector = true;
        }
        let selected = it.get("selected").and_then(|v| v.as_bool()).unwrap_or(false);
        let tok = it
            .pointer("/continuation/reloadContinuationData/continuation")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if title.contains("top") {
            top_tok = tok;
            if selected {
                active = Some(LiveChatMode::TopChat);
            }
        } else if title.contains("live") {
            live_tok = tok;
            if selected {
                active = Some(LiveChatMode::LiveChat);
            }
        }
    }
    (top_tok, live_tok, active, is_replay_selector)
}

fn extract_live_chat_action_panel(
    cont: &serde_json::Value,
) -> (Option<String>, Option<String>) {
    let send_params = cont
        .pointer("/actionPanel/liveChatMessageInputRenderer/sendButton/buttonRenderer/serviceEndpoint/sendLiveChatMessageEndpoint/params")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let disabled_reason = cont
        .pointer("/actionPanel/liveChatRestrictedParticipationRenderer/message")
        .map(|v| extract_live_chat_runs_text(Some(v)))
        .filter(|s| !s.is_empty());
    (send_params, disabled_reason)
}

fn parse_live_chat_item(item: &serde_json::Value) -> Option<LiveChatMessage> {
    if let Some(r) = item.get("liveChatTextMessageRenderer") {
        let id = r.get("id").and_then(|v| v.as_str())?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let author = extract_yt_text(r.get("authorName")).unwrap_or_else(|| "Viewer".to_string());
        let author_channel_id = r
            .get("authorExternalChannelId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (role, is_member, is_verified) = parse_live_chat_author_badges(r.get("authorBadges"));
        let text = extract_live_chat_runs_text(r.get("message"));
        let media = extract_live_chat_media_from_runs(r.get("message"));
        if text.is_empty() && media.is_empty() {
            return None;
        }
        let timestamp_usec = r
            .get("timestampUsec")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let timestamp_text = extract_yt_text(r.get("timestampText")).unwrap_or_default();
        return Some(LiveChatMessage {
            id,
            author,
            author_channel_id,
            role,
            is_member,
            is_verified,
            is_self: false,
            text,
            kind: LiveChatItemKind::Text,
            media,
            timestamp_usec,
            timestamp_text,
        });
    }

    if let Some(r) = item.get("liveChatPaidMessageRenderer") {
        let id = r.get("id").and_then(|v| v.as_str())?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let author = extract_yt_text(r.get("authorName")).unwrap_or_else(|| "Supporter".to_string());
        let author_channel_id = r
            .get("authorExternalChannelId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (role, is_member, is_verified) = parse_live_chat_author_badges(r.get("authorBadges"));
        let amount = extract_yt_text(r.get("purchaseAmountText")).unwrap_or_else(|| "Super Chat".into());
        let color_hex = r
            .get("bodyBackgroundColor")
            .or_else(|| r.get("headerBackgroundColor"))
            .and_then(|v| v.as_u64())
            .map(argb_u64_to_hex)
            .unwrap_or_else(|| "#FFB300".to_string());
        let text = extract_live_chat_runs_text(r.get("message"));
        let media = extract_live_chat_media_from_runs(r.get("message"));
        let timestamp_usec = r
            .get("timestampUsec")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let timestamp_text = extract_yt_text(r.get("timestampText")).unwrap_or_default();
        return Some(LiveChatMessage {
            id,
            author,
            author_channel_id,
            role,
            is_member,
            is_verified,
            is_self: false,
            text,
            kind: LiveChatItemKind::SuperChat { amount, color_hex },
            media,
            timestamp_usec,
            timestamp_text,
        });
    }

    if let Some(r) = item.get("liveChatPaidStickerRenderer") {
        let id = r.get("id").and_then(|v| v.as_str())?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let author = extract_yt_text(r.get("authorName")).unwrap_or_else(|| "Supporter".to_string());
        let author_channel_id = r
            .get("authorExternalChannelId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (role, is_member, is_verified) = parse_live_chat_author_badges(r.get("authorBadges"));
        let amount = extract_yt_text(r.get("purchaseAmountText")).unwrap_or_else(|| "Sticker".into());
        let sticker_label = r
            .pointer("/sticker/accessibility/accessibilityData/label")
            .and_then(|v| v.as_str())
            .unwrap_or("Super Sticker")
            .to_string();
        let mut media = Vec::new();
        if let Some(url) = r.get("sticker").and_then(best_url_from_sources_or_thumbs) {
            push_unique_media(&mut media, url, sticker_label.clone());
        }
        let timestamp_usec = r
            .get("timestampUsec")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        return Some(LiveChatMessage {
            id,
            author,
            author_channel_id,
            role,
            is_member,
            is_verified,
            is_self: false,
            text: sticker_label.clone(),
            kind: LiveChatItemKind::SuperSticker {
                amount,
                sticker_label,
            },
            media,
            timestamp_usec,
            timestamp_text: String::new(),
        });
    }

    if let Some(r) = item.get("liveChatMembershipItemRenderer") {
        let id = r.get("id").and_then(|v| v.as_str())?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let author = extract_yt_text(r.get("authorName")).unwrap_or_else(|| "Member".to_string());
        let author_channel_id = r
            .get("authorExternalChannelId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let header = extract_live_chat_runs_text(r.get("headerPrimaryText"))
            .is_empty()
            .then(|| extract_live_chat_runs_text(r.get("headerSubtext")))
            .unwrap_or_else(|| extract_live_chat_runs_text(r.get("headerPrimaryText")));
        let header = if header.is_empty() {
            "Joined channel membership".to_string()
        } else {
            header
        };
        let text = extract_live_chat_runs_text(r.get("message"));
        let media = extract_live_chat_media_from_runs(r.get("message"));
        let timestamp_usec = r
            .get("timestampUsec")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        return Some(LiveChatMessage {
            id,
            author,
            author_channel_id,
            role: LiveChatAuthorRole::Member,
            is_member: true,
            is_verified: false,
            is_self: false,
            text,
            kind: LiveChatItemKind::Membership { header },
            media,
            timestamp_usec,
            timestamp_text: String::new(),
        });
    }

    if let Some(r) = item.get("liveChatSponsorshipsGiftPurchaseAnnouncementRenderer") {
        let id = r.get("id").and_then(|v| v.as_str())?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let hdr = r.pointer("/header/liveChatSponsorshipsHeaderRenderer");
        let author = hdr
            .and_then(|h| extract_yt_text(h.get("authorName")))
            .unwrap_or_else(|| "Supporter".to_string());
        let header = hdr
            .map(|h| extract_live_chat_runs_text(h.get("primaryText")))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Gifted memberships".to_string());
        let timestamp_usec = r
            .get("timestampUsec")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        return Some(LiveChatMessage {
            id,
            author,
            author_channel_id: r
                .get("authorExternalChannelId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            role: LiveChatAuthorRole::Member,
            is_member: true,
            is_verified: false,
            is_self: false,
            text: String::new(),
            kind: LiveChatItemKind::MembershipGift { header },
            media: Vec::new(),
            timestamp_usec,
            timestamp_text: String::new(),
        });
    }

    if let Some(r) = item.get("giftMessageViewModel") {
        let id = r.get("id").and_then(|v| v.as_str())?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let author = r
            .pointer("/authorName/content")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Supporter")
            .to_string();
        let header = r
            .pointer("/text/content")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Sent a gift")
            .to_string();
        return Some(LiveChatMessage {
            id,
            author,
            author_channel_id: String::new(),
            role: LiveChatAuthorRole::Member,
            is_member: true,
            is_verified: false,
            is_self: false,
            text: String::new(),
            kind: LiveChatItemKind::MembershipGift { header },
            media: Vec::new(),
            timestamp_usec: 0,
            timestamp_text: String::new(),
        });
    }

    None
}

fn parse_live_chat_pinned_banner(cmd: &serde_json::Value) -> Option<LiveChatPinnedBanner> {
    let br = cmd.pointer("/bannerRenderer/liveChatBannerRenderer")?;
    let id = br
        .get("actionId")
        .or_else(|| br.get("targetId"))
        .and_then(|v| v.as_str())
        .unwrap_or("pinned")
        .to_string();
    let msg_r = br.pointer("/contents/liveChatTextMessageRenderer")?;
    let author = extract_yt_text(msg_r.get("authorName")).unwrap_or_else(|| "Pinned".to_string());
    let (role, _, _) = parse_live_chat_author_badges(msg_r.get("authorBadges"));
    let text = extract_live_chat_runs_text(msg_r.get("message"));
    if text.is_empty() {
        return None;
    }
    Some(LiveChatPinnedBanner {
        id,
        author,
        role,
        text,
    })
}

/// Extract initial Live Chat continuation & Top/Live view tokens from InnerTube `/next` or popout `ytInitialData`.
pub fn parse_live_chat_bootstrap_from_json(root: &serde_json::Value) -> Option<LiveChatBootstrap> {
    if let Some(lcr) = root.pointer("/contents/twoColumnWatchNextResults/conversationBar/liveChatRenderer")
    {
        let mut cont = None;
        let mut is_replay = lcr
            .get("isReplay")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if let Some(arr) = lcr.get("continuations").and_then(|v| v.as_array()) {
            for c in arr {
                if let Some(tok) = c
                    .pointer("/reloadContinuationData/continuation")
                    .or_else(|| c.pointer("/invalidationContinuationData/continuation"))
                    .or_else(|| c.pointer("/timedContinuationData/continuation"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    cont = Some(tok.to_string());
                    break;
                }
                if let Some(tok) = c
                    .pointer("/liveChatReplayContinuationData/continuation")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    cont = Some(tok.to_string());
                    is_replay = true;
                    break;
                }
            }
        }
        let (_top_tok, _live_tok, active_mode_opt, is_replay_sel) =
            extract_live_chat_view_selector(lcr);
        if is_replay_sel {
            is_replay = true;
        }
        // NOTE: `/next`'s `liveChatRenderer.header.viewSelector` carries short (~42-char)
        // video-less template tokens that `/live_chat/get_live_chat` rejects with HTTP 400.
        // Always start with `lcr.continuations[0]` (`cont`) and obtain the real (~326-char)
        // Top/Live view-selector tokens from the first `get_live_chat` response.
        let continuation = cont?;
        return Some(LiveChatBootstrap {
            continuation,
            top_chat_continuation: None,
            live_chat_continuation: None,
            active_mode: active_mode_opt.unwrap_or(LiveChatMode::TopChat),
            is_replay,
            send_params: None,
            disabled_reason: None,
        });
    }

    if let Some(lcc) = root.pointer("/continuationContents/liveChatContinuation") {
        let mut cont = None;
        let mut is_replay = lcc
            .get("isReplay")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if let Some(arr) = lcc.get("continuations").and_then(|v| v.as_array()) {
            for c in arr {
                if let Some(tok) = c
                    .pointer("/invalidationContinuationData/continuation")
                    .or_else(|| c.pointer("/timedContinuationData/continuation"))
                    .or_else(|| c.pointer("/reloadContinuationData/continuation"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    cont = Some(tok.to_string());
                    break;
                }
                if let Some(tok) = c
                    .pointer("/liveChatReplayContinuationData/continuation")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    cont = Some(tok.to_string());
                    is_replay = true;
                    break;
                }
            }
        }
        let (top_tok, live_tok, active_mode_opt, is_replay_sel) =
            extract_live_chat_view_selector(lcc);
        if is_replay_sel {
            is_replay = true;
        }
        let (send_params, disabled_reason) = extract_live_chat_action_panel(lcc);
        let continuation = cont
            .or_else(|| live_tok.clone())
            .or_else(|| top_tok.clone())?;
        return Some(LiveChatBootstrap {
            continuation,
            top_chat_continuation: top_tok,
            live_chat_continuation: live_tok,
            active_mode: active_mode_opt.unwrap_or(LiveChatMode::LiveChat),
            is_replay,
            send_params,
            disabled_reason,
        });
    }

    None
}

/// Parse one `/youtubei/v1/live_chat/get_live_chat` response into incremental messages, deletions,
/// pinned banner updates, next continuation token + `timeoutMs`, and composer state.
pub fn parse_live_chat_poll_json(root: &serde_json::Value) -> LiveChatPollResult {
    let mut res = LiveChatPollResult {
        timeout_ms: 3000,
        ..Default::default()
    };
    let Some(lcc) = root.pointer("/continuationContents/liveChatContinuation") else {
        res.chat_ended = true;
        return res;
    };

    let (top_tok, live_tok, active_mode, _) = extract_live_chat_view_selector(lcc);
    res.top_chat_continuation = top_tok;
    res.live_chat_continuation = live_tok;
    res.active_mode = active_mode;

    let (send_params, disabled_reason) = extract_live_chat_action_panel(lcc);
    res.send_params = send_params;
    res.disabled_reason = disabled_reason;

    if let Some(actions) = lcc.get("actions").and_then(|v| v.as_array()) {
        for act in actions {
            if let Some(add) = act.get("addChatItemAction") {
                if let Some(item) = add.get("item") {
                    if let Some(msg) = parse_live_chat_item(item) {
                        res.messages.push(msg);
                    }
                }
            } else if let Some(del) = act.get("markChatItemAsDeletedAction") {
                if let Some(tid) = del
                    .get("targetItemId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    res.deleted_ids.push(tid.to_string());
                }
            } else if let Some(del_auth) = act.get("markChatItemsByAuthorAsDeletedAction") {
                if let Some(cid) = del_auth
                    .get("externalChannelId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    res.deleted_author_ids.push(cid.to_string());
                }
            } else if let Some(pin_cmd) = act.get("addBannerToLiveChatCommand") {
                if let Some(banner) = parse_live_chat_pinned_banner(pin_cmd) {
                    res.pinned_banner = Some(Some(banner));
                }
            } else if act.get("removeBannerForLiveChatCommand").is_some() {
                res.pinned_banner = Some(None);
            }
        }
    }

    if let Some(conts) = lcc.get("continuations").and_then(|v| v.as_array()) {
        for c in conts {
            for key in [
                "invalidationContinuationData",
                "timedContinuationData",
                "reloadContinuationData",
            ] {
                if let Some(obj) = c.get(key) {
                    if let Some(tok) = obj
                        .get("continuation")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        res.next_continuation = Some(tok.to_string());
                        if let Some(ms) = obj.get("timeoutMs").and_then(|v| v.as_u64()) {
                            res.timeout_ms = ms;
                        }
                        break;
                    }
                }
            }
            if res.next_continuation.is_some() {
                break;
            }
        }
    }

    if res.next_continuation.is_none() {
        res.chat_ended = true;
    }
    res
}

fn extract_yt_initial_data_json(html: &str) -> Option<serde_json::Value> {
    for marker in [
        "window[\"ytInitialData\"] = ",
        "var ytInitialData = ",
        "ytInitialData = ",
    ] {
        if let Some(pos) = html.find(marker) {
            let slice = &html[pos + marker.len()..];
            let mut depth = 0i32;
            let mut in_str = false;
            let mut esc = false;
            let mut start_idx = None;
            for (i, b) in slice.bytes().enumerate() {
                if start_idx.is_none() {
                    if b == b'{' {
                        start_idx = Some(i);
                        depth = 1;
                    }
                    continue;
                }
                if in_str {
                    if esc {
                        esc = false;
                    } else if b == b'\\' {
                        esc = true;
                    } else if b == b'"' {
                        in_str = false;
                    }
                } else {
                    match b {
                        b'"' => in_str = true,
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                let json_str = &slice[start_idx.unwrap()..=i];
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
                                    return Some(v);
                                }
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    None
}

/// Discover an active YouTube Live Chat session via InnerTube `/next` (auth then public fallback)
/// and popout HTML (`ytInitialData`) fallback.
pub async fn bootstrap_live_chat(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    video_id: &str,
) -> Result<Option<LiveChatBootstrap>> {
    let clean_id = video_id.trim_start_matches("RD");
    if clean_id.is_empty() {
        return Ok(None);
    }

    // 1. Try InnerTube `/next` (signed-in first when cookies exist, then public fallback)
    let attempts: Vec<Option<&GoogleAccountSession>> = if let Some(sess) = session {
        if sess.capabilities().innertube_cookies {
            vec![Some(sess), None]
        } else {
            vec![None]
        }
    } else {
        vec![None]
    };

    for sess_opt in &attempts {
        let ctx = resolve_innertube_context(client, *sess_opt).await;
        let payload = serde_json::json!({
            "context": build_live_chat_client_context(&ctx),
            "videoId": clean_id
        });
        let req = client
            .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
            .timeout(std::time::Duration::from_secs(10))
            .json(&payload);
        let resp = apply_live_chat_headers(req, *sess_opt, &ctx).send().await;
        if let Ok(r) = resp {
            if r.status().is_success() {
                if let Ok(json) = r.json::<serde_json::Value>().await {
                    if let Some(boot) = parse_live_chat_bootstrap_from_json(&json) {
                        return Ok(Some(boot));
                    }
                }
            }
        }
    }

    // 2. Fallback: popout live chat HTML (`ytInitialData`), trying signed-in then public
    let popout_url = format!("https://www.youtube.com/live_chat?v={clean_id}&is_popout=1");
    for sess_opt in &attempts {
        let mut pop_req = client
            .get(&popout_url)
            .timeout(std::time::Duration::from_secs(10))
            .header(USER_AGENT, PHAENNA_USER_AGENT)
            .header("Referer", format!("https://www.youtube.com/watch?v={clean_id}"));
        if let Some(sess) = sess_opt {
            if let Some(cookie_hdr) = sess.cookie_header() {
                pop_req = pop_req.header(COOKIE, cookie_hdr);
            }
            if let Some(profile) = sess.active_profile() {
                pop_req = pop_req.header("X-Goog-PageId", &profile.page_id);
            }
        }
        if let Ok(r) = pop_req.send().await {
            if r.status().is_success() {
                if let Ok(html) = r.text().await {
                    if let Some(init_json) = extract_yt_initial_data_json(&html) {
                        if let Some(boot) = parse_live_chat_bootstrap_from_json(&init_json) {
                            return Ok(Some(boot));
                        }
                    }
                }
            }
        }
    }

    Ok(None)
}

fn build_live_chat_client_context(ctx: &InnerTubeClientContext) -> serde_json::Value {
    serde_json::json!({
        "client": {
            "clientName": "WEB",
            "clientVersion": ctx.client_version,
            "hl": ctx.hl,
            "gl": ctx.gl
        }
    })
}

fn apply_live_chat_headers(
    mut req: reqwest::RequestBuilder,
    session: Option<&GoogleAccountSession>,
    ctx: &InnerTubeClientContext,
) -> reqwest::RequestBuilder {
    req = req
        .header(USER_AGENT, PHAENNA_USER_AGENT)
        .header(CONTENT_TYPE, "application/json")
        .header("Origin", "https://www.youtube.com")
        .header("X-Origin", "https://www.youtube.com")
        .header("Referer", "https://www.youtube.com/")
        .header("X-YouTube-Client-Name", "1")
        .header("X-YouTube-Client-Version", &ctx.client_version);

    if let Some(sess) = session {
        if let (Some(auth_hdr), Some(cookie_hdr)) = (
            sess.sapisid_authorization("https://www.youtube.com", now_unix_secs()),
            sess.cookie_header(),
        ) {
            req = req
                .header(AUTHORIZATION, auth_hdr)
                .header(COOKIE, cookie_hdr)
                .header("X-Goog-AuthUser", &ctx.session_index);
            if let Some(profile) = sess.active_profile() {
                req = req.header("X-Goog-PageId", &profile.page_id);
            }
        }
    }
    req
}

fn format_innertube_http_error(status: reqwest::StatusCode, body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = val
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return format!("HTTP {} ({msg})", status.as_u16());
        }
    }
    format!("HTTP {status}")
}

/// Poll one batch of live chat actions from `/youtubei/v1/live_chat/get_live_chat`
/// (automatically falling back to public read-only poll if cookie-auth headers fail).
pub async fn poll_live_chat(
    client: &reqwest::Client,
    session: Option<&GoogleAccountSession>,
    continuation: &str,
) -> Result<LiveChatPollResult> {
    let use_auth = session.filter(|s| s.capabilities().innertube_cookies);
    let ctx = resolve_innertube_context(client, use_auth).await;
    let payload = serde_json::json!({
        "context": build_live_chat_client_context(&ctx),
        "continuation": continuation
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/live_chat/get_live_chat?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(12))
        .json(&payload);
    let resp = apply_live_chat_headers(req, use_auth, &ctx).send().await;

    let ok_resp = match resp {
        Ok(r) if r.status().is_success() => r,
        other => {
            if use_auth.is_some() {
                // Retry unauthenticated with clean WEB context (no visitorData/auth mismatch)
                let pub_ctx = resolve_innertube_context(client, None).await;
                let pub_payload = serde_json::json!({
                    "context": build_live_chat_client_context(&pub_ctx),
                    "continuation": continuation
                });
                let pub_req = client
                    .post("https://www.youtube.com/youtubei/v1/live_chat/get_live_chat?prettyPrint=false")
                    .timeout(std::time::Duration::from_secs(12))
                    .json(&pub_payload);
                let pub_resp = apply_live_chat_headers(pub_req, None, &pub_ctx)
                    .send()
                    .await?;
                let st = pub_resp.status();
                if !st.is_success() {
                    let body = pub_resp.text().await.unwrap_or_default();
                    return Err(AppError::Http(format_innertube_http_error(st, &body)));
                }
                pub_resp
            } else {
                let r = other?;
                let st = r.status();
                let body = r.text().await.unwrap_or_default();
                return Err(AppError::Http(format_innertube_http_error(st, &body)));
            }
        }
    };

    let root: serde_json::Value = ok_resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid live_chat JSON: {e}")))?;
    Ok(parse_live_chat_poll_json(&root))
}

/// Send a live chat message via `/youtubei/v1/live_chat/send_message` using active session cookies + `SAPISIDHASH`.
pub async fn send_live_chat_message(
    client: &reqwest::Client,
    session: &GoogleAccountSession,
    send_params: &str,
    message_text: &str,
) -> Result<Option<LiveChatMessage>> {
    let text = message_text.trim();
    if text.is_empty() {
        return Err(AppError::Parse("Live chat message cannot be empty".into()));
    }
    if !session.capabilities().innertube_cookies {
        return Err(AppError::Auth(
            "Sign in with YouTube browser cookies ([L]) to send Live Chat messages".into(),
        ));
    }
    let ctx = resolve_innertube_context(client, Some(session)).await;
    let client_msg_id = format!("phaenna-{}-{}", now_unix_secs(), rand::random::<u32>());
    let payload = serde_json::json!({
        "context": build_live_chat_client_context(&ctx),
        "params": send_params,
        "clientMessageId": client_msg_id,
        "richMessage": {
            "textRuns": [{ "text": text }]
        }
    });
    let req = client
        .post("https://www.youtube.com/youtubei/v1/live_chat/send_message?prettyPrint=false")
        .timeout(std::time::Duration::from_secs(10))
        .json(&payload);
    let resp = apply_live_chat_headers(req, Some(session), &ctx)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::Http(format!(
            "Live chat send rejected ({})",
            format_innertube_http_error(status, &body)
        )));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::Parse(format!("Invalid send_message JSON: {e}")))?;

    if let Some(actions) = json.get("actions").and_then(|v| v.as_array()) {
        for act in actions {
            if let Some(err_txt) = act
                .pointer("/addChatItemAction/item/liveChatErrorMessageRenderer/errorText")
                .or_else(|| act.pointer("/showLiveChatActionPanelAction/panelToOpen/liveChatActionPanelRenderer/contents/liveChatErrorMessageRenderer/errorText"))
                .map(|v| extract_live_chat_runs_text(Some(v)))
                .filter(|s| !s.is_empty())
            {
                return Err(AppError::Http(err_txt));
            }
            if let Some(item) = act.pointer("/addChatItemAction/item") {
                if let Some(mut msg) = parse_live_chat_item(item) {
                    msg.is_self = true;
                    return Ok(Some(msg));
                }
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_youtube_rss_xml() {
        let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/">
          <author><name>Veritasium</name></author>
          <entry>
            <yt:videoId>abc123XYZ00</yt:videoId>
            <yt:channelId>UCHnyfMqiRRG1u-2MsSQLbXA</yt:channelId>
            <title>Why No One Measured The Speed Of Light &amp; Physics</title>
            <published>2026-11-10T15:00:00+00:00</published>
            <media:group>
              <media:thumbnail url="https://i.ytimg.com/vi/abc123XYZ00/hqdefault.jpg" width="480" height="360"/>
              <media:description>Deep dive description</media:description>
              <media:community><media:statistics views="1234567"/></media:community>
            </media:group>
          </entry>
        </feed>"#;

        let vids = parse_youtube_rss_xml(sample);
        assert_eq!(vids.len(), 1);
        assert_eq!(vids[0].id, "abc123XYZ00");
        assert_eq!(
            vids[0].title,
            "Why No One Measured The Speed Of Light & Physics"
        );
        assert_eq!(vids[0].uploader.as_deref(), Some("Veritasium"));
        assert_eq!(vids[0].view_count, Some(1_234_567));
        assert!(vids[0].timestamp.unwrap_or(0) > 1_700_000_000);
    }

    #[test]
    fn test_parse_innertube_browse_json_extracts_renderers_and_continuation() {
        let sample = serde_json::json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "richGridRenderer": {
                                    "contents": [
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "videoRenderer": {
                                                        "videoId": "vid_001",
                                                        "title": { "runs": [{ "text": "Phaenna Rust 2026" }] },
                                                        "ownerText": {
                                                            "runs": [{
                                                                "text": "DevChannel",
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": { "browseId": "UCdev123" }
                                                                }
                                                            }]
                                                        },
                                                        "lengthText": { "simpleText": "12:34" },
                                                        "viewCountText": { "simpleText": "42,100 views" },
                                                        "thumbnail": {
                                                            "thumbnails": [{ "url": "https://i.ytimg.com/vi/vid_001/hqdefault.jpg", "width": 480, "height": 360 }]
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "gridVideoRenderer": {
                                                "videoId": "vid_001",
                                                "title": { "simpleText": "Duplicate Should Dedupe" }
                                            }
                                        },
                                        {
                                            "playlistVideoRenderer": {
                                                "videoId": "vid_002",
                                                "title": { "simpleText": "Watch Later Entry" },
                                                "lengthText": { "simpleText": "1:02:03" }
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": { "token": "CONT_TOKEN_ABC" }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let page = parse_innertube_browse_json(&sample);
        assert_eq!(page.videos.len(), 2);
        assert_eq!(page.videos[0].id, "vid_001");
        assert_eq!(page.videos[0].title, "Phaenna Rust 2026");
        assert_eq!(page.videos[0].uploader.as_deref(), Some("DevChannel"));
        assert_eq!(page.videos[0].channel_id.as_deref(), Some("UCdev123"));
        assert_eq!(page.videos[0].duration, Some(754));
        assert_eq!(page.videos[0].view_count, Some(42_100));
        assert_eq!(page.videos[1].id, "vid_002");
        assert_eq!(page.videos[1].duration, Some(3723));
        assert_eq!(page.continuation.as_deref(), Some("CONT_TOKEN_ABC"));
    }

    #[test]
    fn test_parse_rough_views_and_relative_age_and_lockup() {
        assert_eq!(parse_rough_views("1.4M views"), Some(1_400_000));
        assert_eq!(parse_rough_views("27.5K views"), Some(27_500));
        assert_eq!(parse_rough_views("42,100 views"), Some(42_100));
        assert_eq!(parse_rough_views("No views"), Some(0));

        let now = 1_763_200_000;
        assert_eq!(
            parse_relative_age_to_unix("3 hours ago", now),
            Some(now - 10_800)
        );
        assert_eq!(
            parse_relative_age_to_unix("Streamed 2 days ago", now),
            Some(now - 172_800)
        );

        let lockup = serde_json::json!({
            "lockupViewModel": {
                "contentId": "lk_001",
                "metadata": {
                    "lockupMetadataViewModel": {
                        "title": { "content": "Modern 2026 Lockup Card" },
                        "metadata": {
                            "contentMetadataViewModel": {
                                "metadataRows": [
                                    { "metadataParts": [{ "text": { "content": "Channel Four" } }] },
                                    { "metadataParts": [
                                        { "text": { "content": "128K views" } },
                                        { "text": { "content": "3 hours ago" } }
                                    ]}
                                ]
                            }
                        }
                    }
                },
                "contentImage": {
                    "thumbnailViewModel": {
                        "image": { "sources": [{ "url": "https://i.ytimg.com/vi/lk_001/hqdefault.jpg", "width": 480, "height": 360 }] },
                        "overlays": [
                            { "thumbnailOverlayBadgeViewModel": { "thumbnailBadges": [{ "thumbnailBadgeViewModel": { "text": "14:22" } }] } }
                        ]
                    }
                }
            }
        });
        let page = parse_innertube_browse_json(&lockup);
        assert_eq!(page.videos.len(), 1);
        assert_eq!(page.videos[0].id, "lk_001");
        assert_eq!(page.videos[0].view_count, Some(128_000));
        assert_eq!(page.videos[0].published_text.as_deref(), Some("3 hours ago"));
        assert_eq!(page.videos[0].duration, Some(862));
        assert!(page.videos[0].is_new_release(now_unix_secs()));
    }

    #[test]
    fn test_parse_innertube_comments_classic_and_entity_payload() {
        let sample = serde_json::json!({
            "onResponseReceivedEndpoints": [{
                "reloadContinuationItemsCommand": {
                    "continuationItems": [{
                        "commentThreadRenderer": {
                            "comment": {
                                "commentRenderer": {
                                    "commentId": "cmt_classic_1",
                                    "authorText": { "simpleText": "@audiofan" },
                                    "publishedTimeText": { "runs": [{ "text": "2 hours ago" }] },
                                    "contentText": { "runs": [
                                        { "text": "Great breakdown of the driver layout " },
                                        { "text": "at 2:47!" }
                                    ]},
                                    "voteCount": { "simpleText": "142" },
                                    "replyCount": 4,
                                    "pinnedCommentBadge": { "pinnedCommentBadgeRenderer": {} }
                                }
                            },
                            "replies": {
                                "commentRepliesRenderer": {
                                    "contents": [{
                                        "continuationItemRenderer": {
                                            "continuationEndpoint": {
                                                "continuationCommand": { "token": "reply_tok_classic_1" }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }, {
                        "commentThreadRenderer": {
                            "commentViewModel": {
                                "commentViewModel": {
                                    "commentId": "cmt_entity_2",
                                    "pinnedText": "Pinned"
                                }
                            },
                            "replies": {
                                "commentRepliesRenderer": {
                                    "targetId": "comment-replies-item-cmt_entity_2",
                                    "contents": [{
                                        "continuationItemRenderer": {
                                            "continuationEndpoint": {
                                                "continuationCommand": { "token": "reply_tok_entity_2" }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }, {
                        "continuationItemRenderer": {
                            "continuationEndpoint": {
                                "continuationCommand": { "token": "top_level_next_page" }
                            }
                        }
                    }]
                }
            }],
            "frameworkUpdates": {
                "entityBatchUpdate": {
                    "mutations": [{
                        "payload": {
                            "commentEntityPayload": {
                                "properties": {
                                    "commentId": "cmt_entity_2",
                                    "publishedTime": "18 minutes ago",
                                    "content": { "content": "Zero word concatenation on wrapped lines please." }
                                },
                                "author": { "displayName": "@rust_listener" },
                                "toolbar": {
                                    "likeCountNotliked": "29",
                                    "replyCount": "2"
                                }
                            }
                        }
                    }]
                }
            }
        });

        let parsed = parse_innertube_comments_json(&sample);
        assert_eq!(parsed.comments.len(), 2);
        assert_eq!(parsed.continuation.as_deref(), Some("top_level_next_page"));
        assert_eq!(parsed.comments[0].author, "@audiofan");
        assert!(parsed.comments[0].is_pinned);
        assert_eq!(parsed.comments[0].text, "Great breakdown of the driver layout at 2:47!");
        assert_eq!(
            parsed.comments[0].replies_continuation.as_deref(),
            Some("reply_tok_classic_1")
        );
        assert_eq!(parsed.comments[1].author, "@rust_listener");
        assert_eq!(parsed.comments[1].like_count_text, "29");
        assert_eq!(parsed.comments[1].reply_count, 2);
        assert_eq!(
            parsed.comments[1].replies_continuation.as_deref(),
            Some("reply_tok_entity_2")
        );

        let spaced_runs = serde_json::json!({
            "runs": [
                {"text": "Watch"},
                {"text": "@rust_listener"},
                {"text": "check"},
                {"text": "https://example.com"}
            ]
        });
        assert_eq!(
            extract_yt_text(Some(&spaced_runs)).as_deref(),
            Some("Watch @rust_listener check https://example.com")
        );
        assert_eq!(normalize_like_count(Some("   ")), "0");
        assert_eq!(normalize_like_count(Some(" 42 ")), "42");

        // Verify GIF/sticker media parsing on both entity comments & classic GIF-only subcomments
        let media_sample = serde_json::json!({
            "onResponseReceivedEndpoints": [{
                "reloadContinuationItemsCommand": {
                    "continuationItems": [{
                        "commentThreadRenderer": {
                            "commentViewModel": {
                                "commentViewModel": { "commentId": "cmt_gif_root" }
                            },
                            "replies": {
                                "commentRepliesRenderer": {
                                    "contents": [{
                                        "commentRenderer": {
                                            "commentId": "sub_gif_only",
                                            "authorText": { "simpleText": "@gif_replier" },
                                            "contentText": {
                                                "runs": [{
                                                    "emoji": {
                                                        "shortcuts": [":hype:"],
                                                        "isCustomEmoji": true,
                                                        "image": { "thumbnails": [{ "url": "https://yt3.ggpht.com/sticker_hype.gif", "width": 48, "height": 48 }] }
                                                    }
                                                }]
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }],
            "frameworkUpdates": {
                "entityBatchUpdate": {
                    "mutations": [{
                        "payload": {
                            "commentEntityPayload": {
                                "properties": {
                                    "commentId": "cmt_gif_root",
                                    "publishedTime": "1m ago",
                                    "content": {
                                        "content": "W moment \u{FFFC}",
                                        "attachmentRuns": [{
                                            "element": {
                                                "type": {
                                                    "imageType": {
                                                        "image": {
                                                            "sources": [{ "url": "https://yt3.ggpht.com/custom_emote.gif", "width": 64, "height": 64 }]
                                                        }
                                                    }
                                                }
                                            }
                                        }]
                                    }
                                },
                                "author": { "displayName": "@meme_fan" },
                                "toolbar": { "likeCountNotliked": "7", "replyCount": "1" }
                            }
                        }
                    }]
                }
            }
        });
        let parsed_media = parse_innertube_comments_json(&media_sample);
        assert_eq!(parsed_media.comments.len(), 1);
        assert_eq!(parsed_media.comments[0].text, "W moment");
        assert_eq!(parsed_media.comments[0].media.len(), 1);
        assert!(parsed_media.comments[0].media[0].is_animated);
        assert_eq!(parsed_media.comments[0].replies.len(), 1);
        assert_eq!(parsed_media.comments[0].replies[0].media.len(), 1);
        assert_eq!(parsed_media.comments[0].replies[0].text, ":hype:");
    }

    #[test]
    fn test_extract_playback_tracking_urls_and_watched_overlays() {
        let player = serde_json::json!({
            "playbackTracking": {
                "videostatsPlaybackUrl": { "baseUrl": "http://s.youtube.com/api/stats/playback?cl=123" },
                "videostatsWatchtimeUrl": { "baseUrl": "https://s.youtube.com/api/stats/watchtime?cl=123" },
                "ptrackingUrl": { "baseUrl": "https://www.youtube.com/ptracking?html=1" }
            }
        });
        let (pb, wt, pt) = extract_playback_tracking_urls(&player);
        assert_eq!(pb.as_deref(), Some("https://s.youtube.com/api/stats/playback?cl=123"));
        assert_eq!(wt.as_deref(), Some("https://s.youtube.com/api/stats/watchtime?cl=123"));
        assert_eq!(pt.as_deref(), Some("https://www.youtube.com/ptracking?html=1"));

        let cpn = generate_cpn("dQw4w9WgXcQ", 1_700_000_000);
        assert_eq!(cpn.len(), 16);
        assert!(cpn
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));

        let browse = serde_json::json!({
            "items": [
                {
                    "videoRenderer": {
                        "videoId": "vid_classic_90",
                        "title": { "simpleText": "Classic Watched" },
                        "thumbnailOverlays": [
                            { "thumbnailOverlayResumePlaybackRenderer": { "percentDurationWatched": 90 } }
                        ]
                    }
                },
                {
                    "lockupViewModel": {
                        "contentId": "vid_lockup_64",
                        "metadata": { "lockupMetadataViewModel": { "title": { "content": "Lockup Watched" } } },
                        "contentImage": {
                            "thumbnailViewModel": {
                                "overlays": [
                                    { "thumbnailOverlayProgressBarViewModel": { "startPercent": 64 } }
                                ]
                            }
                        }
                    }
                }
            ]
        });
        let page = parse_innertube_browse_json(&browse);
        assert_eq!(page.videos.len(), 2);
        assert_eq!(
            page.watched_progress,
            vec![
                ("vid_classic_90".to_string(), 90),
                ("vid_lockup_64".to_string(), 64)
            ]
        );
    }

    #[test]
    fn test_lockup_combined_delimiter_and_new_badge_and_shorts_lockup() {
        let combined_lockup = serde_json::json!({
            "items": [
                {
                    "lockupViewModel": {
                        "contentId": "comb_001",
                        "metadata": {
                            "lockupMetadataViewModel": {
                                "title": { "content": "Continuation Card Title" },
                                "image": { "decoratedAvatarViewModel": { "a11yLabel": "Go to channel SystemsLab" } },
                                "metadata": {
                                    "contentMetadataViewModel": {
                                        "metadataRows": [
                                            { "metadataParts": [{ "text": { "content": "42K views • 2 hours ago" } }] },
                                            { "badges": [{ "badgeViewModel": { "badgeText": "New" } }] }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                },
                {
                    "shortsLockupViewModel": {
                        "entityId": "shorts-shelf-item-V8rT6UI3Crg",
                        "accessibilityText": "Making Gunpowder From Scratch, 805 thousand views - play Short",
                        "overlayMetadata": {
                            "primaryText": { "content": "Making Gunpowder From Scratch" },
                            "secondaryText": { "content": "805K views" }
                        },
                        "onTap": {
                            "innertubeCommand": {
                                "reelWatchEndpoint": {
                                    "videoId": "V8rT6UI3Crg"
                                }
                            }
                        }
                    }
                }
            ]
        });

        let page = parse_innertube_browse_json(&combined_lockup);
        assert_eq!(page.videos.len(), 2);

        let v0 = &page.videos[0];
        assert_eq!(v0.id, "comb_001");
        assert_eq!(v0.display_uploader(), "SystemsLab");
        assert_eq!(v0.view_count, Some(42_000));
        assert_eq!(v0.published_text.as_deref(), Some("2 hours ago"));
        assert!(v0.timestamp.is_some());
        assert!(v0.is_new_release(now_unix_secs()));

        let v1 = &page.videos[1];
        assert_eq!(v1.id, "V8rT6UI3Crg");
        assert_eq!(v1.view_count, Some(805_000));
        assert!(v1.is_shorts());
        assert_eq!(v1.duration_string.as_deref(), Some("SHORT"));

        assert!(parse_english_short_date_to_unix("Nov 15, 2026").is_some());
        assert!(encode_search_params(0, 0, 0, false).is_none());
        let sp = encode_search_params(2, 3, 1, true).unwrap();
        assert!(!sp.is_empty());
        assert!(encode_search_params_ex(0, 0, 0, false, false, true, false).is_some());
    }

    #[test]
    fn test_parse_innertube_search_json_filters_playlists_shelves_and_ranks() {
        let search_json = serde_json::json!({
            "estimatedResults": "42000",
            "contents": {
                "twoColumnSearchResultsRenderer": {
                    "primaryContents": {
                        "sectionListRenderer": {
                            "contents": [
                                {
                                    "itemSectionRenderer": {
                                        "contents": [
                                            {
                                                "didYouMeanRenderer": {
                                                    "correctedQuery": { "simpleText": "system architecture patterns" }
                                                }
                                            },
                                            {
                                                "channelRenderer": {
                                                    "channelId": "UCn1f2k3m4n5p",
                                                    "title": { "simpleText": "Gaurav Sen" },
                                                    "subscriberCountText": { "simpleText": "612K subscribers" },
                                                    "ownerBadges": [{ "metadataBadgeRenderer": { "style": "BADGE_STYLE_TYPE_VERIFIED" } }]
                                                }
                                            },
                                            {
                                                "lockupViewModel": {
                                                    "contentId": "PLMC9KNkIncKtPzgY-5rmhvj7fax8XcWcQ",
                                                    "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                                                    "metadata": { "lockupMetadataViewModel": { "title": { "content": "System Design Playlist" } } }
                                                }
                                            },
                                            {
                                                "videoRenderer": {
                                                    "videoId": "dQw4w9WgXcQ",
                                                    "title": { "simpleText": "System Architecture Patterns Explained" },
                                                    "ownerText": { "simpleText": "ByteByteGo" },
                                                    "lengthText": { "simpleText": "18:42" },
                                                    "viewCountText": { "simpleText": "1.4M views" },
                                                    "ownerBadges": [{ "metadataBadgeRenderer": { "style": "BADGE_STYLE_TYPE_VERIFIED" } }],
                                                    "detailedMetadataSnippets": [{
                                                        "snippetText": { "runs": [{ "text": "Compare layered and hexagonal architecture." }] }
                                                    }]
                                                }
                                            },
                                            {
                                                "reelShelfRenderer": {
                                                    "items": [{
                                                        "shortsLockupViewModel": {
                                                            "onTap": { "innertubeCommand": { "reelWatchEndpoint": { "videoId": "V8rT6UI3Crg" } } },
                                                            "overlayMetadata": {
                                                                "primaryText": { "content": "Uber Architecture in 50s" },
                                                                "secondaryText": { "content": "959K views" }
                                                            }
                                                        }
                                                    }]
                                                }
                                            },
                                            {
                                                "shelfRenderer": {
                                                    "title": { "simpleText": "People also watched" },
                                                    "content": {
                                                        "verticalListRenderer": {
                                                            "items": [{
                                                                "videoRenderer": {
                                                                    "videoId": "9bZkp7q19f0",
                                                                    "title": { "simpleText": "Unrelated Noise Video" }
                                                                }
                                                            }]
                                                        }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                },
                                {
                                    "continuationItemRenderer": {
                                        "continuationEndpoint": { "continuationCommand": { "token": "SEARCH_CONT_2" } }
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });

        let page = parse_innertube_search_json(&search_json);
        assert_eq!(page.estimated_results, Some(42_000));
        assert_eq!(page.did_you_mean.as_deref(), Some("system architecture patterns"));
        assert_eq!(page.channels.len(), 1);
        assert_eq!(page.channels[0].title, "Gaurav Sen");
        assert!(page.channels[0].verified);
        assert_eq!(page.videos.len(), 1);
        assert_eq!(page.videos[0].id, "dQw4w9WgXcQ");
        assert_eq!(page.videos[0].yt_rank, Some(0));
        assert!(page.videos[0].channel_verified);
        assert_eq!(
            page.videos[0].search_snippet.as_deref(),
            Some("Compare layered and hexagonal architecture.")
        );
        assert_eq!(page.shorts.len(), 1);
        assert_eq!(page.shorts[0].id, "V8rT6UI3Crg");
        assert_eq!(page.continuation.as_deref(), Some("SEARCH_CONT_2"));
    }

    #[test]
    fn test_parse_innertube_video_details_json() {
        let next_json = serde_json::json!({
            "contents": {
                "twoColumnWatchNextResults": {
                    "results": {
                        "results": {
                            "contents": [
                                {
                                    "videoPrimaryInfoRenderer": {
                                        "superTitleLink": {
                                            "runs": [
                                                { "text": "#Foldable" },
                                                { "text": " " },
                                                { "text": "#TechReview" }
                                            ]
                                        },
                                        "viewCount": {
                                            "videoViewCountRenderer": {
                                                "originalViewCount": "7942"
                                            }
                                        },
                                        "relativeDateText": { "simpleText": "4 hours ago" }
                                    }
                                },
                                {
                                    "videoSecondaryInfoRenderer": {
                                        "attributedDescription": {
                                            "content": "Hands-on hardware deep dive.\n00:00 Intro\n01:30 Display"
                                        },
                                        "owner": {
                                            "videoOwnerRenderer": {
                                                "title": { "runs": [{ "text": "Shane Craig" }] },
                                                "navigationEndpoint": {
                                                    "browseEndpoint": { "browseId": "UCtestChannel" }
                                                }
                                            }
                                        }
                                    }
                                }
                            ]
                        }
                    }
                }
            },
            "engagementPanels": [
                {
                    "engagementPanelSectionListRenderer": {
                        "content": {
                            "macroMarkersListRenderer": {
                                "contents": [
                                    {
                                        "macroMarkersListItemRenderer": {
                                            "title": { "simpleText": "Overview" },
                                            "timeDescription": { "simpleText": "0:00" }
                                        }
                                    },
                                    {
                                        "macroMarkersListItemRenderer": {
                                            "title": { "runs": [{ "text": "Hinge Mechanics" }] },
                                            "timeDescription": { "simpleText": "2:15" }
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }
            ]
        });

        let parsed = parse_innertube_video_details_json(&next_json, Some(441)).unwrap();
        assert!(parsed
            .description
            .as_deref()
            .unwrap()
            .contains("Hands-on hardware deep dive."));
        assert_eq!(parsed.chapters.len(), 2);
        assert_eq!(parsed.chapters[0].title, "Overview");
        assert_eq!(parsed.chapters[0].start_time, 0.0);
        assert_eq!(parsed.chapters[1].title, "Hinge Mechanics");
        assert_eq!(parsed.chapters[1].start_time, 135.0);
        assert_eq!(parsed.chapters[1].end_time, 441.0);
        assert_eq!(parsed.tags, vec!["Foldable", "TechReview"]);
        assert_eq!(parsed.uploader.as_deref(), Some("Shane Craig"));
        assert_eq!(parsed.channel_id.as_deref(), Some("UCtestChannel"));
        assert_eq!(parsed.view_count, Some(7942));

        // Description timestamp fallback when native macroMarkers are absent
        let fallback_json = serde_json::json!({
            "contents": {
                "twoColumnWatchNextResults": {
                    "results": {
                        "results": {
                            "contents": [
                                {
                                    "videoSecondaryInfoRenderer": {
                                        "attributedDescription": {
                                            "content": "Quick test\n00:00 Start\n01:00 End"
                                        }
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        });
        let fb = parse_innertube_video_details_json(&fallback_json, Some(120)).unwrap();
        assert_eq!(fb.chapters.len(), 2);
        assert_eq!(fb.chapters[0].title, "Start");
    }

    #[test]
    fn test_build_watchtime_query_heartbeats_and_final() {
        let mid = build_watchtime_query("ABC1234567890XYZ", 10.0, 30.0, 30.0, Some(600.0), 20.0, false, false);
        assert!(mid.contains("cpn=ABC1234567890XYZ"));
        assert!(mid.contains("st=10.0&et=30.0&cmt=30.0"));
        assert!(mid.contains("rt=20.0&rtn=50.0"));
        assert!(mid.contains("state=playing"));
        assert!(mid.contains("len=600.0"));
        assert!(!mid.contains("final=1"));

        let fin = build_watchtime_query("ABC1234567890XYZ", 510.0, 600.0, 600.0, Some(600.0), 580.0, true, true);
        assert!(fin.contains("state=paused"));
        assert!(fin.contains("final=1"));
        assert!(fin.contains("et=600.0&cmt=600.0"));
    }

    #[test]
    fn test_parse_innertube_browse_prefers_primary_grid_continuation_over_nested_shelf() {
        let payload = serde_json::json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "richGridRenderer": {
                                    "contents": [
                                        {
                                            "richSectionRenderer": {
                                                "content": {
                                                    "continuationItemRenderer": {
                                                        "continuationEndpoint": {
                                                            "continuationCommand": { "token": "NESTED_SHELF_TOKEN" }
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "commandExecutorCommand": {
                                                        "commands": [
                                                            { "continuationCommand": { "token": "MAIN_GRID_TOKEN" } }
                                                        ]
                                                    }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let page = parse_innertube_browse_json(&payload);
        assert_eq!(page.continuation.as_deref(), Some("MAIN_GRID_TOKEN"));
    }

    #[test]
    fn test_parse_ytcfg_from_html_extracts_live_client_context() {
        let html = r#"<script>ytcfg.set({"INNERTUBE_CLIENT_VERSION":"2.20261209.05.00","VISITOR_DATA":"CgtBQkNERUZHSElKSw\u003d\u003d","GL":"SA","HL":"ar","SESSION_INDEX":"1"});</script>"#;
        let ctx = parse_ytcfg_from_html(html);
        assert_eq!(ctx.client_version, "2.20261209.05.00");
        assert_eq!(ctx.visitor_data.as_deref(), Some("CgtBQkNERUZHSElKSw=="));
        assert_eq!(ctx.gl, "SA");
        assert_eq!(ctx.hl, "en");
        assert_eq!(ctx.session_index, "1");
    }

    #[tokio::test]
    #[ignore]
    async fn test_live_chat_network_smoke() {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .user_agent("phaenna/2.5.2")
            .build()
            .unwrap();
        let search = search_innertube(&client, None, "live gaming", Some("EgJAAQ%3D%3D"), None)
            .await
            .expect("live search");
        let live_vid = search
            .videos
            .iter()
            .find(|v| v.is_live_stream())
            .or_else(|| search.videos.first())
            .expect("at least one live video")
            .id
            .clone();
        eprintln!("SMOKE live_vid={live_vid}");
        let boot = bootstrap_live_chat(&client, None, &live_vid)
            .await
            .expect("bootstrap ok")
            .expect("bootstrap found");
        eprintln!("SMOKE boot cont len={}", boot.continuation.len());
        let p1 = poll_live_chat(&client, None, &boot.continuation)
            .await
            .expect("poll1 ok");
        eprintln!(
            "SMOKE poll1 msgs={} ended={} next={}",
            p1.messages.len(),
            p1.chat_ended,
            p1.next_continuation.is_some()
        );
        assert!(!p1.chat_ended);
        let tok2 = p1
            .live_chat_continuation
            .or(p1.next_continuation)
            .expect("next tok");
        let p2 = poll_live_chat(&client, None, &tok2)
            .await
            .expect("poll2 ok");
        eprintln!("SMOKE poll2 msgs={} ended={}", p2.messages.len(), p2.chat_ended);
    }

    #[test]
    fn test_parse_innertube_home_json_structured_members_ads_shorts_chips_and_feedback() {
        let payload = serde_json::json!({
            "responseContext": { "visitorData": "CgtWT19URVNU" },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "richGridRenderer": {
                                    "header": {
                                        "feedFilterChipBarRenderer": {
                                            "contents": [
                                                { "chipCloudChipRenderer": { "text": { "simpleText": "All" }, "isSelected": true } },
                                                { "chipCloudChipRenderer": { "text": { "simpleText": "New to you" }, "navigationEndpoint": { "continuationCommand": { "token": "CHIP_NEW" } } } }
                                            ]
                                        }
                                    },
                                    "contents": [
                                        {
                                            "richSectionRenderer": {
                                                "content": {
                                                    "richShelfRenderer": {
                                                        "title": { "runs": [{ "text": "Members-only videos" }] },
                                                        "contents": [{
                                                            "richItemRenderer": {
                                                                "content": {
                                                                    "videoRenderer": {
                                                                        "videoId": "MEMSHELF001",
                                                                        "title": { "runs": [{ "text": "Early Access Podcast" }] },
                                                                        "lengthText": { "simpleText": "42:10" }
                                                                    }
                                                                }
                                                            }
                                                        }]
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "adSlotRenderer": {
                                                        "fulfillmentContent": {
                                                            "videoRenderer": { "videoId": "ADVID000001", "title": { "simpleText": "Sponsored Ad" } }
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "videoRenderer": {
                                                        "videoId": "NORMALVID01",
                                                        "title": { "runs": [{ "text": "Normal Recommended Video" }] },
                                                        "lengthText": { "simpleText": "0:45" },
                                                        "menu": {
                                                            "menuRenderer": {
                                                                "items": [
                                                                    {
                                                                        "menuServiceItemRenderer": {
                                                                            "text": { "runs": [{ "text": "Not interested" }] },
                                                                            "serviceEndpoint": { "feedbackEndpoint": { "feedbackToken": "FB_NI_1" } }
                                                                        }
                                                                    },
                                                                    {
                                                                        "menuServiceItemRenderer": {
                                                                            "text": { "runs": [{ "text": "Don't recommend channel" }] },
                                                                            "serviceEndpoint": { "feedbackEndpoint": { "feedbackToken": "FB_DRC_1" } }
                                                                        }
                                                                    }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "richItemRenderer": {
                                                "content": {
                                                    "lockupViewModel": {
                                                        "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                                                        "contentId": "MEMLOCKUP01",
                                                        "metadata": {
                                                            "lockupMetadataViewModel": {
                                                                "title": { "content": "Paid Member Bonus" },
                                                                "metadata": {
                                                                    "contentMetadataViewModel": {
                                                                        "metadataRows": [
                                                                            { "badges": [{ "badgeViewModel": { "badgeText": "Members only", "badgeStyle": "BADGE_COMMERCE" } }] }
                                                                        ]
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "richSectionRenderer": {
                                                "content": {
                                                    "reelShelfRenderer": {
                                                        "title": { "simpleText": "Shorts" },
                                                        "items": [{
                                                            "shortsLockupViewModel": {
                                                                "onTap": { "innertubeCommand": { "reelWatchEndpoint": { "videoId": "SHORTVID001" } } },
                                                                "overlayMetadata": { "primaryText": { "content": "Cool Short" } }
                                                            }
                                                        }]
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": { "continuationCommand": { "token": "HOME_NEXT_TOK" } }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let page = parse_innertube_home_json(&payload);
        assert_eq!(page.visitor_data.as_deref(), Some("CgtWT19URVNU"));
        assert_eq!(page.topic_chips.len(), 2);
        assert_eq!(page.topic_chips[1].label, "New to you");
        assert_eq!(page.topic_chips[1].continuation.as_deref(), Some("CHIP_NEW"));
        assert_eq!(page.continuation.as_deref(), Some("HOME_NEXT_TOK"));

        // Ad dropped, Shorts isolated, normal video ranked FIRST ahead of deferred members-only shelf!
        assert_eq!(page.shorts.len(), 1);
        assert_eq!(page.shorts[0].id, "SHORTVID001");
        assert!(page.shorts[0].is_shorts());

        let ids: Vec<&str> = page.videos.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, vec!["NORMALVID01", "MEMLOCKUP01", "MEMSHELF001"]);
        assert!(!page.videos[0].is_members_only);
        assert!(!page.videos[0].is_shorts()); // 45s regular video must NOT be treated as a Short
        assert_eq!(page.videos[0].not_interested_token.as_deref(), Some("FB_NI_1"));
        assert_eq!(
            page.videos[0].dont_recommend_channel_token.as_deref(),
            Some("FB_DRC_1")
        );
        assert!(page.videos[1].is_members_only);
        assert!(page.videos[2].is_members_only);
    }

    #[test]
    fn test_parse_live_chat_bootstrap_and_poll_actions() {
        let next_payload = serde_json::json!({
            "contents": {
                "twoColumnWatchNextResults": {
                    "conversationBar": {
                        "liveChatRenderer": {
                            "continuations": [{
                                "reloadContinuationData": { "continuation": "LC_INIT_TOK" }
                            }],
                            "header": {
                                "liveChatHeaderRenderer": {
                                    "viewSelector": {
                                        "sortFilterSubMenuRenderer": {
                                            "subMenuItems": [
                                                { "title": "Top chat", "selected": true, "continuation": { "reloadContinuationData": { "continuation": "LC_TOP_TOK" } } },
                                                { "title": "Live chat", "selected": false, "continuation": { "reloadContinuationData": { "continuation": "LC_ALL_TOK" } } }
                                            ]
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        let boot = parse_live_chat_bootstrap_from_json(&next_payload).expect("bootstrap");
        assert_eq!(boot.continuation, "LC_INIT_TOK");
        // `/next` viewSelector tokens are video-less stubs rejected with HTTP 400 by get_live_chat;
        // real Top/Live selector tokens are delivered on the first get_live_chat poll.
        assert_eq!(boot.top_chat_continuation, None);
        assert_eq!(boot.live_chat_continuation, None);
        assert!(!boot.is_replay);

        let poll_payload = serde_json::json!({
            "continuationContents": {
                "liveChatContinuation": {
                    "continuations": [{
                        "invalidationContinuationData": {
                            "continuation": "LC_NEXT_2",
                            "timeoutMs": 2500
                        }
                    }],
                    "actionPanel": {
                        "liveChatMessageInputRenderer": {
                            "sendButton": {
                                "buttonRenderer": {
                                    "serviceEndpoint": {
                                        "sendLiveChatMessageEndpoint": { "params": "SEND_PARAMS_123" }
                                    }
                                }
                            }
                        }
                    },
                    "actions": [
                        {
                            "addBannerToLiveChatCommand": {
                                "bannerRenderer": {
                                    "liveChatBannerRenderer": {
                                        "actionId": "pin_1",
                                        "contents": {
                                            "liveChatTextMessageRenderer": {
                                                "authorName": { "simpleText": "StreamerHost" },
                                                "authorBadges": [{ "liveChatAuthorBadgeRenderer": { "icon": { "iconType": "OWNER" } } }],
                                                "message": { "runs": [{ "text": "Welcome to the stream!" }] }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                        {
                            "addChatItemAction": {
                                "item": {
                                    "liveChatTextMessageRenderer": {
                                        "id": "m1",
                                        "authorName": { "simpleText": "ModUser" },
                                        "authorExternalChannelId": "UC_MOD",
                                        "authorBadges": [{ "liveChatAuthorBadgeRenderer": { "icon": { "iconType": "MODERATOR" } } }],
                                        "message": { "runs": [{ "text": "Hey everyone " }, { "emoji": { "shortcuts": [":wave:"] } }] },
                                        "timestampUsec": "1700000000000000"
                                    }
                                }
                            }
                        },
                        {
                            "addChatItemAction": {
                                "item": {
                                    "liveChatPaidMessageRenderer": {
                                        "id": "sc1",
                                        "authorName": { "simpleText": "BigFan" },
                                        "purchaseAmountText": { "simpleText": "$20.00" },
                                        "bodyBackgroundColor": 4294953984u64,
                                        "message": { "runs": [{ "text": "Amazing live show!" }] },
                                        "timestampUsec": "1700000001000000"
                                    }
                                }
                            }
                        },
                        {
                            "markChatItemAsDeletedAction": { "targetItemId": "spam_99" }
                        }
                    ]
                }
            }
        });

        let poll = parse_live_chat_poll_json(&poll_payload);
        assert_eq!(poll.next_continuation.as_deref(), Some("LC_NEXT_2"));
        assert_eq!(poll.timeout_ms, 2500);
        assert_eq!(poll.send_params.as_deref(), Some("SEND_PARAMS_123"));
        assert!(!poll.chat_ended);
        assert_eq!(poll.deleted_ids, vec!["spam_99"]);
        let pin = poll.pinned_banner.unwrap().unwrap();
        assert_eq!(pin.author, "StreamerHost");
        assert_eq!(pin.role, LiveChatAuthorRole::Owner);
        assert_eq!(poll.messages.len(), 2);
        assert_eq!(poll.messages[0].role, LiveChatAuthorRole::Moderator);
        assert_eq!(poll.messages[0].text, "Hey everyone :wave:");
        assert!(matches!(
            poll.messages[1].kind,
            LiveChatItemKind::SuperChat { ref amount, .. } if amount == "$20.00"
        ));
    }

    #[test]
    fn test_parse_live_chat_bootstrap_detects_is_replay_with_reload_continuation() {
        // Real YouTube ended-stream shape: `isReplay: true` with `reloadContinuationData`
        let ended_payload = serde_json::json!({
            "contents": {
                "twoColumnWatchNextResults": {
                    "conversationBar": {
                        "liveChatRenderer": {
                            "isReplay": true,
                            "continuations": [{
                                "reloadContinuationData": {
                                    "continuation": "REPLAY_RELOAD_TOK_400"
                                }
                            }],
                            "header": {
                                "liveChatHeaderRenderer": {
                                    "viewSelector": {
                                        "sortFilterSubMenuRenderer": {
                                            "subMenuItems": [
                                                {
                                                    "title": "Top chat replay",
                                                    "selected": true,
                                                    "continuation": { "reloadContinuationData": { "continuation": "REPLAY_TOP_TOK" } }
                                                },
                                                {
                                                    "title": "Live chat replay",
                                                    "selected": false,
                                                    "continuation": { "reloadContinuationData": { "continuation": "REPLAY_ALL_TOK" } }
                                                }
                                            ]
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        let boot = parse_live_chat_bootstrap_from_json(&ended_payload).expect("bootstrap");
        assert!(boot.is_replay, "isReplay: true with reloadContinuationData must be flagged as replay");

        // Also test replay detection when `isReplay` is omitted but selector says "Top chat replay"
        let selector_only_replay = serde_json::json!({
            "contents": {
                "twoColumnWatchNextResults": {
                    "conversationBar": {
                        "liveChatRenderer": {
                            "continuations": [{
                                "reloadContinuationData": {
                                    "continuation": "REPLAY_RELOAD_TOK_2"
                                }
                            }],
                            "header": {
                                "liveChatHeaderRenderer": {
                                    "viewSelector": {
                                        "sortFilterSubMenuRenderer": {
                                            "subMenuItems": [
                                                {
                                                    "title": "Top chat replay",
                                                    "selected": true,
                                                    "continuation": { "reloadContinuationData": { "continuation": "REPLAY_TOP_2" } }
                                                }
                                            ]
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        let boot2 = parse_live_chat_bootstrap_from_json(&selector_only_replay).expect("bootstrap2");
        assert!(boot2.is_replay, "Replay selector title must also flag is_replay = true");

        // Error formatting helper should surface YouTube's JSON error.message
        let msg = format_innertube_http_error(
            reqwest::StatusCode::BAD_REQUEST,
            r#"{"error":{"code":400,"message":"Request contains an invalid argument.","status":"INVALID_ARGUMENT"}}"#,
        );
        assert!(msg.contains("400"));
        assert!(msg.contains("Request contains an invalid argument."));
    }
}
