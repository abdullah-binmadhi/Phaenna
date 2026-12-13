//! Proxy & Tunnel service for Phaenna:
//! - Unified `reqwest::Client` builders with SOCKS5 / HTTP / HTTPS & `no_proxy` bypass
//! - In-process Tokio HTTP CONNECT -> SOCKS5 local bridge so `mpv`/FFmpeg supports SOCKS5 natively
//! - One-click local/OS proxy auto-detection & live YouTube connectivity tester

use crate::config::{parse_proxy_url, ParsedProxyUrl, ProxyConfig, ProxyProtocol};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const YT_PROBE_URL: &str = "https://www.youtube.com/generate_204";

#[derive(Debug, Clone, Default)]
struct ActiveRuntimeProxies {
    app_proxy: Option<String>,
    no_proxy: String,
    ytdlp_proxy: Option<String>,
}

fn runtime_proxy_store() -> &'static RwLock<ActiveRuntimeProxies> {
    static STORE: OnceLock<RwLock<ActiveRuntimeProxies>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(ActiveRuntimeProxies::default()))
}

/// Publish the currently active runtime proxies so background subprocesses (`yt-dlp`, updater)
/// always stay hot-synced with `state.config.proxy`.
pub fn set_active_runtime_proxies(cfg: &ProxyConfig) {
    let app_proxy = resolve_app_proxy_with_env(cfg);
    let ytdlp_proxy = resolve_ytdlp_proxy_with_env(cfg);
    if let Ok(mut guard) = runtime_proxy_store().write() {
        guard.app_proxy = app_proxy;
        guard.no_proxy = cfg.no_proxy.clone();
        guard.ytdlp_proxy = ytdlp_proxy;
    }
}

/// Active proxy URL for `yt-dlp` subprocesses (feeds, metadata, downloads).
pub fn active_ytdlp_proxy() -> Option<String> {
    runtime_proxy_store()
        .read()
        .ok()
        .and_then(|g| g.ytdlp_proxy.clone())
}

/// Active App proxy URL and `no_proxy` bypass list for auxiliary clients (e.g. updater).
pub fn active_app_proxy() -> (Option<String>, String) {
    runtime_proxy_store()
        .read()
        .ok()
        .map(|g| (g.app_proxy.clone(), g.no_proxy.clone()))
        .unwrap_or_default()
}

/// A detected local/OS proxy candidate returned by One-Click Auto-Detect.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DetectedProxy {
    pub label: String,
    pub url: String,
    pub protocol: ProxyProtocol,
    pub latency_ms: u64,
    pub source: String,
}

/// Live connectivity & diagnostic report returned by `[t] Test`.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ProxyTestResult {
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub protocol_label: String,
    pub dns_mode: &'static str,
    pub message: String,
}

/// Build an arbitrary `reqwest::Client` configured with Phaenna's proxy settings.
pub fn build_configured_client(
    cfg: &ProxyConfig,
    timeout: Duration,
    connect_timeout: Option<Duration>,
    user_agent: &str,
) -> std::result::Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(user_agent);
    if let Some(ct) = connect_timeout {
        builder = builder.connect_timeout(ct);
    }

    let resolved_url = resolve_app_proxy_with_env(cfg);
    if let Some(ref proxy_url) = resolved_url {
        let mut proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|e| format!("Invalid proxy URL: {e}"))?;
        if !cfg.no_proxy.trim().is_empty() {
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&cfg.no_proxy));
        }
        builder = builder.proxy(proxy);
    } else if cfg.enabled && !cfg.scope.includes_app() {
        // Explicit mpv-only scope: keep App traffic strictly direct even if OS env vars are set
        builder = builder.no_proxy();
    }

    builder
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))
}

/// Build Phaenna's primary API client and thumbnail client from `ProxyConfig`.
/// Falls back to direct clients (returning a warning string) if a malformed proxy is saved.
pub fn build_http_clients(
    cfg: &ProxyConfig,
) -> (reqwest::Client, reqwest::Client, Option<String>) {
    let ua_main = concat!("phaenna/", env!("CARGO_PKG_VERSION"));
    let ua_thumb = crate::services::auth::PHAENNA_USER_AGENT;
    let main_timeout = Duration::from_millis(cfg.connect_timeout_ms.max(12_000));
    let thumb_connect = Duration::from_millis(
        if cfg.enabled {
            cfg.connect_timeout_ms.clamp(2500, 8000)
        } else {
            2500
        },
    );
    let thumb_timeout = Duration::from_millis(
        if cfg.enabled {
            cfg.connect_timeout_ms.clamp(4500, 12_000)
        } else {
            4500
        },
    );

    match (
        build_configured_client(cfg, main_timeout, None, ua_main),
        build_configured_client(cfg, thumb_timeout, Some(thumb_connect), ua_thumb),
    ) {
        (Ok(c), Ok(tc)) => (c, tc, None),
        (Err(e), _) | (_, Err(e)) => {
            let direct_main = reqwest::Client::builder()
                .timeout(Duration::from_secs(12))
                .user_agent(ua_main)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            let direct_thumb = reqwest::Client::builder()
                .connect_timeout(Duration::from_millis(2500))
                .timeout(Duration::from_millis(4500))
                .user_agent(ua_thumb)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            (direct_main, direct_thumb, Some(e))
        }
    }
}

/// Resolve the active App proxy URL, honoring `follow_system_env` when primary `url` is empty.
pub fn resolve_app_proxy_with_env(cfg: &ProxyConfig) -> Option<String> {
    if let Some(u) = cfg.effective_app_proxy_url() {
        return Some(u);
    }
    if cfg.enabled && cfg.scope.includes_app() && cfg.follow_system_env {
        return detect_env_proxy_url(cfg.remote_dns);
    }
    None
}

/// Resolve the active `mpv` upstream proxy URL, honoring `follow_system_env` when empty.
pub fn resolve_mpv_proxy_with_env(cfg: &ProxyConfig) -> Option<String> {
    if let Some(u) = cfg.effective_mpv_proxy_url() {
        return Some(u);
    }
    if cfg.enabled && cfg.scope.includes_mpv() && cfg.follow_system_env {
        return detect_env_proxy_url(cfg.remote_dns);
    }
    None
}

/// Resolve the active `yt-dlp` proxy URL, honoring `follow_system_env`.
pub fn resolve_ytdlp_proxy_with_env(cfg: &ProxyConfig) -> Option<String> {
    if let Some(u) = cfg.effective_ytdlp_proxy_url() {
        return Some(u);
    }
    if cfg.enabled && cfg.follow_system_env {
        return match cfg.ytdlp_route {
            crate::config::YtdlpProxyRoute::FollowApp => resolve_app_proxy_with_env(cfg),
            crate::config::YtdlpProxyRoute::FollowMpv => resolve_mpv_proxy_with_env(cfg),
            crate::config::YtdlpProxyRoute::Direct => None,
        };
    }
    None
}

fn detect_env_proxy_url(remote_dns: bool) -> Option<String> {
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                if let Ok(parsed) = parse_proxy_url(trimmed, remote_dns) {
                    return Some(parsed.to_uri(true));
                }
            }
        }
    }
    None
}

// ============================================================================
// In-Process HTTP CONNECT -> SOCKS5 Bridge for mpv / FFmpeg
// ============================================================================

/// Lightweight local HTTP proxy (`127.0.0.1:<port>`) forwarding CONNECT & HTTP traffic
/// through a SOCKS5/SOCKS5h upstream so `mpv`/FFmpeg works with SOCKS5 out of the box.
pub struct SocksToHttpBridge {
    local_addr: SocketAddr,
    upstream_key: String,
    requested_port: u16,
    connect_timeout: Duration,
    task: JoinHandle<()>,
}

impl SocksToHttpBridge {
    /// Start a local HTTP->SOCKS5 bridge bound strictly to `127.0.0.1:<port>` (`0` = ephemeral).
    pub async fn start(
        upstream: ParsedProxyUrl,
        bind_port: u16,
        connect_timeout: Duration,
    ) -> std::result::Result<Self, String> {
        if !upstream.protocol.is_socks5() {
            return Err("Bridge is only needed for SOCKS5 upstreams".to_string());
        }
        let listener = TcpListener::bind(("127.0.0.1", bind_port))
            .await
            .map_err(|e| format!("Failed to bind local mpv bridge on 127.0.0.1:{bind_port}: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("Failed to inspect local bridge address: {e}"))?;

        let upstream_key = upstream.to_uri(true);
        let shared_upstream = Arc::new(upstream);

        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _peer)) => {
                        let up = Arc::clone(&shared_upstream);
                        tokio::spawn(async move {
                            let _ = handle_bridge_client(stream, up, connect_timeout).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            upstream_key,
            requested_port: bind_port,
            connect_timeout,
            task,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    #[allow(dead_code)]
    pub fn mpv_http_proxy_url(&self) -> String {
        format!("http://{}", self.local_addr)
    }

    pub fn matches(&self, upstream_uri: &str, bind_port: u16, connect_timeout: Duration) -> bool {
        self.upstream_key == upstream_uri
            && self.requested_port == bind_port
            && self.connect_timeout == connect_timeout
    }
}

impl Drop for SocksToHttpBridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Read HTTP request head up to `\r\n\r\n` (capped at 16 KiB).
async fn read_http_head(stream: &mut TcpStream) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "EOF before HTTP headers completed",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head_end = pos + 4;
            let rest = buf.split_off(head_end);
            return Ok((buf, rest));
        }
        if buf.len() > 16 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP header too large",
            ));
        }
    }
}

async fn handle_bridge_client(
    mut client: TcpStream,
    upstream: Arc<ParsedProxyUrl>,
    timeout: Duration,
) -> std::io::Result<()> {
    let _ = client.set_nodelay(true);
    let (head_bytes, leftover) =
        tokio::time::timeout(timeout, read_http_head(&mut client))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "client read timeout"))??;

    let head_str = String::from_utf8_lossy(&head_bytes);
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_host_port(target, 443) else {
            let _ = client
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        let mut remote = match tokio::time::timeout(
            timeout,
            socks5_connect(&upstream, &host, port),
        )
        .await
        {
            Ok(Ok(s)) => s,
            _ => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                    .await;
                return Ok(());
            }
        };
        let _ = remote.set_nodelay(true);
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !leftover.is_empty() {
            remote.write_all(&leftover).await?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
        return Ok(());
    }

    // Plain HTTP proxy forwarding (e.g. `GET http://host:port/path HTTP/1.1`)
    let Some((host, port, origin_path)) = parse_http_proxy_target(target) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    let mut remote = match tokio::time::timeout(
        timeout,
        socks5_connect(&upstream, &host, port),
    )
    .await
    {
        Ok(Ok(s)) => s,
        _ => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };
    let _ = remote.set_nodelay(true);

    let mut rebuilt = format!("{method} {origin_path} {version}\r\n");
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:")
            || lower.starts_with("proxy-authorization:")
            || lower.starts_with("connection:")
        {
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    // Force Connection: close so each plain HTTP request opens cleanly to its target host
    rebuilt.push_str("Connection: close\r\n\r\n");

    remote.write_all(rebuilt.as_bytes()).await?;
    if !leftover.is_empty() {
        remote.write_all(&leftover).await?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
    Ok(())
}

fn parse_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = authority.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('[') {
        let end = trimmed.find(']')?;
        let host = trimmed[1..end].to_string();
        let rest = &trimmed[end + 1..];
        let port = match rest.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok()?,
            None => default_port,
        };
        return Some((host, port));
    }
    if let Some((h, p)) = trimmed.rsplit_once(':') {
        let port = p.parse::<u16>().ok()?;
        return Some((h.to_string(), port));
    }
    Some((trimmed.to_string(), default_port))
}

fn parse_http_proxy_target(target: &str) -> Option<(String, u16, String)> {
    let rest = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = parse_host_port(authority, 80)?;
    Some((host, port, path.to_string()))
}

/// Perform RFC 1928 (+ optional RFC 1929 username/password) SOCKS5 handshake to `target_host:target_port`.
async fn socks5_connect(
    upstream: &ParsedProxyUrl,
    target_host: &str,
    target_port: u16,
) -> std::io::Result<TcpStream> {
    let mut stream = TcpStream::connect((upstream.host.as_str(), upstream.port)).await?;
    let _ = stream.set_nodelay(true);

    let has_auth = upstream
        .username
        .as_deref()
        .map(|u| !u.is_empty())
        .unwrap_or(false);

    // 1. Greeting
    if has_auth {
        stream.write_all(&[0x05, 0x02, 0x00, 0x02]).await?;
    } else {
        stream.write_all(&[0x05, 0x01, 0x00]).await?;
    }

    let mut method_resp = [0u8; 2];
    stream.read_exact(&mut method_resp).await?;
    if method_resp[0] != 0x05 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid SOCKS5 version in server reply",
        ));
    }

    // 2. Optional RFC 1929 Username/Password sub-negotiation
    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let user = upstream.username.as_deref().unwrap_or("");
            let pass = upstream.password.as_deref().unwrap_or("");
            if user.len() > 255 || pass.len() > 255 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "SOCKS5 credentials exceed 255 bytes",
                ));
            }
            let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
            auth_req.push(0x01);
            auth_req.push(user.len() as u8);
            auth_req.extend_from_slice(user.as_bytes());
            auth_req.push(pass.len() as u8);
            auth_req.extend_from_slice(pass.as_bytes());
            stream.write_all(&auth_req).await?;

            let mut auth_resp = [0u8; 2];
            stream.read_exact(&mut auth_resp).await?;
            if auth_resp[0] != 0x01 || auth_resp[1] != 0x00 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "SOCKS5 username/password authentication rejected",
                ));
            }
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "SOCKS5 server rejected authentication method",
            ));
        }
    }

    // 3. CONNECT request
    let mut req = Vec::with_capacity(6 + target_host.len() + 1);
    req.extend_from_slice(&[0x05, 0x01, 0x00]); // VER=5, CMD=CONNECT, RSV=0

    let parsed_ip: Option<IpAddr> = target_host.parse().ok().or_else(|| {
        // When using local DNS (`socks5://`), we'll resolve below if needed
        None
    });

    if let Some(ip) = parsed_ip {
        push_socks5_ip(&mut req, ip);
    } else if upstream.protocol == ProxyProtocol::Socks5 {
        // Local DNS requested: attempt async local resolution first, fall back to domain ATYP 0x03
        if let Ok(mut addrs) = tokio::net::lookup_host((target_host, target_port)).await {
            if let Some(first) = addrs.next() {
                push_socks5_ip(&mut req, first.ip());
            } else {
                push_socks5_domain(&mut req, target_host)?;
            }
        } else {
            push_socks5_domain(&mut req, target_host)?;
        }
    } else {
        // Remote DNS (`socks5h://`): send hostname directly via ATYP 0x03
        push_socks5_domain(&mut req, target_host)?;
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req).await?;

    // 4. CONNECT reply
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 CONNECT failed with reply code 0x{:02x}", head[1]),
        ));
    }
    match head[3] {
        0x01 => {
            let mut skip = [0u8; 6]; // 4 IPv4 + 2 port
            stream.read_exact(&mut skip).await?;
        }
        0x03 => {
            let mut len_b = [0u8; 1];
            stream.read_exact(&mut len_b).await?;
            let mut skip = vec![0u8; len_b[0] as usize + 2];
            stream.read_exact(&mut skip).await?;
        }
        0x04 => {
            let mut skip = [0u8; 18]; // 16 IPv6 + 2 port
            stream.read_exact(&mut skip).await?;
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Invalid SOCKS5 ATYP in reply",
            ));
        }
    }

    Ok(stream)
}

fn push_socks5_ip(buf: &mut Vec<u8>, ip: IpAddr) {
    match ip {
        IpAddr::V4(v4) => {
            buf.push(0x01);
            buf.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            buf.push(0x04);
            buf.extend_from_slice(&v6.octets());
        }
    }
}

fn push_socks5_domain(buf: &mut Vec<u8>, domain: &str) -> std::io::Result<()> {
    let bytes = domain.as_bytes();
    if bytes.is_empty() || bytes.len() > 255 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid SOCKS5 domain length",
        ));
    }
    buf.push(0x03);
    buf.push(bytes.len() as u8);
    buf.extend_from_slice(bytes);
    Ok(())
}

// ============================================================================
// One-Click Auto-Detect & Live Connection Tester
// ============================================================================

#[derive(Debug, Clone)]
struct RawCandidate {
    label: String,
    url: String,
    protocol: ProxyProtocol,
    source: String,
}

const COMMON_LOCAL_PORTS: &[(u16, &str)] = &[
    (10808, "V2Ray / Xray / v2rayN"),
    (10809, "V2Ray HTTP"),
    (7890, "Clash / Mihomo"),
    (7891, "Clash SOCKS"),
    (2080, "Sing-box / Nekoray"),
    (2081, "Sing-box HTTP"),
    (12334, "Hiddify"),
    (1080, "SOCKS5 / SSH Tunnel"),
    (9050, "Tor Daemon"),
    (9150, "Tor Browser"),
    (8080, "Local HTTP Proxy"),
    (8118, "Privoxy"),
    (3128, "Squid / HTTP Proxy"),
];

/// Probe a local TCP port to see if it accepts SOCKS5 greeting (`[0x05, 0x01, 0x00]`) or HTTP.
async fn probe_local_port(port: u16, label: &'static str, remote_dns: bool) -> Option<RawCandidate> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut stream = tokio::time::timeout(Duration::from_millis(220), TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;

    // Try a 3-byte SOCKS5 greeting first
    if stream.write_all(&[0x05, 0x01, 0x00]).await.is_ok() {
        let mut resp = [0u8; 2];
        if let Ok(Ok(_)) = tokio::time::timeout(
            Duration::from_millis(220),
            stream.read_exact(&mut resp),
        )
        .await
        {
            if resp[0] == 0x05 {
                let (scheme, protocol) = if remote_dns {
                    ("socks5h", ProxyProtocol::Socks5h)
                } else {
                    ("socks5", ProxyProtocol::Socks5)
                };
                return Some(RawCandidate {
                    label: label.to_string(),
                    url: format!("{scheme}://127.0.0.1:{port}"),
                    protocol,
                    source: format!("Local port :{port}"),
                });
            }
        }
    }

    // Fallback: classify as HTTP proxy on that open port (verified live against YouTube next)
    Some(RawCandidate {
        label: label.to_string(),
        url: format!("http://127.0.0.1:{port}"),
        protocol: ProxyProtocol::Http,
        source: format!("Local port :{port}"),
    })
}

/// Inspect OS system proxy settings (macOS `scutil`, Linux `gsettings`, Windows registry).
async fn detect_os_system_proxies(remote_dns: bool) -> Vec<RawCandidate> {
    let mut out = Vec::new();

    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = tokio::process::Command::new("scutil")
            .arg("--proxy")
            .output()
            .await
        {
            let text = String::from_utf8_lossy(&output.stdout);
            let get_val = |key: &str| -> Option<String> {
                text.lines().find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim() == key {
                        Some(v.trim().to_string())
                    } else {
                        None
                    }
                })
            };
            if get_val("SOCKSEnable").as_deref() == Some("1") {
                if let (Some(h), Some(p)) = (get_val("SOCKSProxy"), get_val("SOCKSPort")) {
                    let scheme = if remote_dns { "socks5h" } else { "socks5" };
                    let url = format!("{scheme}://{h}:{p}");
                    if let Ok(parsed) = parse_proxy_url(&url, remote_dns) {
                        out.push(RawCandidate {
                            label: "macOS System SOCKS".to_string(),
                            url: parsed.to_uri(true),
                            protocol: parsed.protocol,
                            source: "macOS System Settings".to_string(),
                        });
                    }
                }
            }
            if get_val("HTTPEnable").as_deref() == Some("1")
                || get_val("HTTPSEnable").as_deref() == Some("1")
            {
                let h = get_val("HTTPSProxy").or_else(|| get_val("HTTPProxy"));
                let p = get_val("HTTPSPort").or_else(|| get_val("HTTPPort"));
                if let (Some(h), Some(p)) = (h, p) {
                    let url = format!("http://{h}:{p}");
                    if let Ok(parsed) = parse_proxy_url(&url, remote_dns) {
                        out.push(RawCandidate {
                            label: "macOS System HTTP".to_string(),
                            url: parsed.to_uri(true),
                            protocol: parsed.protocol,
                            source: "macOS System Settings".to_string(),
                        });
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mode = tokio::process::Command::new("gsettings")
            .args(["get", "org.gnome.system.proxy", "mode"])
            .output()
            .await
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_string());
        if mode.as_deref() == Some("manual") {
            async fn gget(schema: &str, key: &str) -> Option<String> {
                tokio::process::Command::new("gsettings")
                    .args(["get", schema, key])
                    .output()
                    .await
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .trim()
                            .trim_matches('\'')
                            .to_string()
                    })
            }
            if let (Some(h), Some(p)) = (
                gget("org.gnome.system.proxy.socks", "host").await,
                gget("org.gnome.system.proxy.socks", "port").await,
            ) {
                if !h.is_empty() && p != "0" {
                    let scheme = if remote_dns { "socks5h" } else { "socks5" };
                    if let Ok(parsed) = parse_proxy_url(&format!("{scheme}://{h}:{p}"), remote_dns) {
                        out.push(RawCandidate {
                            label: "GNOME System SOCKS".to_string(),
                            url: parsed.to_uri(true),
                            protocol: parsed.protocol,
                            source: "Desktop System Proxy".to_string(),
                        });
                    }
                }
            }
            if let (Some(h), Some(p)) = (
                gget("org.gnome.system.proxy.http", "host").await,
                gget("org.gnome.system.proxy.http", "port").await,
            ) {
                if !h.is_empty() && p != "0" {
                    if let Ok(parsed) = parse_proxy_url(&format!("http://{h}:{p}"), remote_dns) {
                        out.push(RawCandidate {
                            label: "GNOME System HTTP".to_string(),
                            url: parsed.to_uri(true),
                            protocol: parsed.protocol,
                            source: "Desktop System Proxy".to_string(),
                        });
                    }
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(output) = tokio::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            ])
            .output()
            .await
        {
            let text = String::from_utf8_lossy(&output.stdout);
            let enabled = text.lines().any(|l| l.contains("ProxyEnable") && l.contains("0x1"));
            if enabled {
                if let Some(server) = text.lines().find_map(|l| {
                    if l.contains("ProxyServer") {
                        l.split_whitespace().last().map(str::to_string)
                    } else {
                        None
                    }
                }) {
                    // Windows ProxyServer can be `127.0.0.1:7890` or `socks=127.0.0.1:1080;http=...`
                    for part in server.split(';') {
                        let (raw, is_socks) = if let Some(s) = part.strip_prefix("socks=") {
                            (format!("socks5h://{s}"), true)
                        } else if let Some(s) = part.strip_prefix("https=") {
                            (format!("http://{s}"), false)
                        } else if let Some(s) = part.strip_prefix("http=") {
                            (format!("http://{s}"), false)
                        } else {
                            (format!("http://{part}"), false)
                        };
                        if let Ok(parsed) = parse_proxy_url(&raw, remote_dns) {
                            out.push(RawCandidate {
                                label: if is_socks {
                                    "Windows System SOCKS".to_string()
                                } else {
                                    "Windows System HTTP".to_string()
                                },
                                url: parsed.to_uri(true),
                                protocol: parsed.protocol,
                                source: "Windows System Proxy".to_string(),
                            });
                        }
                    }
                }
            }
        }
    }

    out
}

/// Probe a single candidate URL live against YouTube (`generate_204`) and measure latency.
async fn verify_candidate_live(cand: RawCandidate, timeout: Duration) -> Option<DetectedProxy> {
    let proxy = reqwest::Proxy::all(&cand.url).ok()?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(timeout)
        .connect_timeout(timeout)
        .user_agent(concat!("phaenna/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()?;
    let started = Instant::now();
    let resp = client.head(YT_PROBE_URL).send().await.ok()?;
    if resp.status().is_success() || resp.status().is_redirection() {
        Some(DetectedProxy {
            label: cand.label,
            url: cand.url,
            protocol: cand.protocol,
            latency_ms: started.elapsed().as_millis().max(1) as u64,
            source: cand.source,
        })
    } else {
        None
    }
}

/// One-Click Auto-Detect: scans env vars, OS system proxy, and common local ports in parallel,
/// tests candidates live against YouTube, and returns working proxies sorted by lowest latency.
pub async fn auto_detect_proxies(remote_dns: bool) -> Vec<DetectedProxy> {
    let mut raw: Vec<RawCandidate> = Vec::new();

    // 1. Environment variables
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(key) {
            if let Ok(parsed) = parse_proxy_url(&val, remote_dns) {
                raw.push(RawCandidate {
                    label: format!("Env ({key})"),
                    url: parsed.to_uri(true),
                    protocol: parsed.protocol,
                    source: format!("Environment ${key}"),
                });
            }
        }
    }

    // 2. OS System proxy + 3. Common local ports in parallel
    let os_fut = detect_os_system_proxies(remote_dns);
    let mut port_handles = Vec::with_capacity(COMMON_LOCAL_PORTS.len());
    for &(port, label) in COMMON_LOCAL_PORTS {
        port_handles.push(tokio::spawn(probe_local_port(port, label, remote_dns)));
    }

    raw.extend(os_fut.await);
    for h in port_handles {
        if let Ok(Some(cand)) = h.await {
            raw.push(cand);
        }
    }

    // Deduplicate by URL while preserving priority order
    let mut seen = std::collections::HashSet::new();
    raw.retain(|c| seen.insert(c.url.clone()));

    if raw.is_empty() {
        return Vec::new();
    }

    // Verify all discovered candidates concurrently against YouTube (3.5s cap)
    let verify_timeout = Duration::from_millis(3500);
    let mut verify_handles = Vec::with_capacity(raw.len());
    for cand in raw {
        verify_handles.push(tokio::spawn(verify_candidate_live(cand, verify_timeout)));
    }

    let mut verified = Vec::new();
    for h in verify_handles {
        if let Ok(Some(ok)) = h.await {
            verified.push(ok);
        }
    }

    // Prefer SOCKS5 when latencies are close, otherwise fastest first
    verified.sort_by_key(|d| d.latency_ms);
    verified
}

/// Live connectivity test for the currently configured `ProxyConfig`.
pub async fn test_proxy_connection(cfg: &ProxyConfig) -> ProxyTestResult {
    let primary_or_mpv = if cfg.scope == crate::config::ProxyScope::MpvOnly {
        cfg.parsed_mpv().or_else(|| cfg.parsed_primary())
    } else {
        cfg.parsed_primary().or_else(|| cfg.parsed_mpv())
    };
    let target_url = primary_or_mpv
        .map(|p| p.to_uri(true))
        .or_else(|| {
            if cfg.follow_system_env {
                detect_env_proxy_url(cfg.remote_dns)
            } else {
                None
            }
        });

    let Some(proxy_url) = target_url else {
        return ProxyTestResult {
            ok: false,
            latency_ms: None,
            protocol_label: "None".to_string(),
            dns_mode: "Direct",
            message: "No proxy address configured. Press [a] to Auto-Detect or enter an address."
                .to_string(),
        };
    };

    let parsed = parse_proxy_url(&proxy_url, cfg.remote_dns).ok();
    let protocol_label = parsed
        .as_ref()
        .map(|p| p.protocol.label().to_string())
        .unwrap_or_else(|| "Custom".to_string());
    let dns_mode = match parsed.as_ref().map(|p| p.protocol) {
        Some(ProxyProtocol::Socks5h) => "Remote DNS",
        Some(ProxyProtocol::Socks5) => "Local DNS",
        Some(ProxyProtocol::Http | ProxyProtocol::Https) => "Proxy DNS",
        None => "Unknown",
    };

    let timeout = Duration::from_millis(cfg.connect_timeout_ms.clamp(1500, 30_000));
    let proxy = match reqwest::Proxy::all(&proxy_url) {
        Ok(p) => p,
        Err(e) => {
            return ProxyTestResult {
                ok: false,
                latency_ms: None,
                protocol_label,
                dns_mode,
                message: format!("Invalid proxy URL: {e}"),
            };
        }
    };

    let client = match reqwest::Client::builder()
        .proxy(proxy)
        .timeout(timeout)
        .connect_timeout(timeout)
        .user_agent(concat!("phaenna/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return ProxyTestResult {
                ok: false,
                latency_ms: None,
                protocol_label,
                dns_mode,
                message: format!("Client build failed: {e}"),
            };
        }
    };

    let started = Instant::now();
    match client.head(YT_PROBE_URL).send().await {
        Ok(resp) if resp.status().is_success() || resp.status().is_redirection() => {
            let ms = started.elapsed().as_millis().max(1) as u64;
            ProxyTestResult {
                ok: true,
                latency_ms: Some(ms),
                protocol_label,
                dns_mode,
                message: format!("YouTube reachable in {ms}ms ({dns_mode})"),
            }
        }
        Ok(resp) => {
            let code = resp.status().as_u16();
            ProxyTestResult {
                ok: false,
                latency_ms: Some(started.elapsed().as_millis() as u64),
                protocol_label,
                dns_mode,
                message: format!("Proxy returned HTTP {code} from YouTube (check auth or exit node)"),
            }
        }
        Err(e) => {
            let raw_err = e.to_string();
            let friendly = if raw_err.contains("Connection refused") || raw_err.contains("actively refused") {
                if let Some(ref p) = parsed {
                    format!(
                        "Port {} refused connection on {} — is your proxy client running?",
                        p.port, p.host
                    )
                } else {
                    "Proxy refused connection — is your proxy client running?".to_string()
                }
            } else if e.is_timeout() {
                format!(
                    "Timed out after {}ms reaching YouTube through proxy",
                    timeout.as_millis()
                )
            } else if raw_err.to_ascii_lowercase().contains("auth")
                || raw_err.contains("407")
            {
                "Proxy authentication failed — verify Username & Password".to_string()
            } else {
                format!("Connection failed: {raw_err}")
            };
            ProxyTestResult {
                ok: false,
                latency_ms: None,
                protocol_label,
                dns_mode,
                message: friendly,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spawn a tiny local echo TCP server for end-to-end bridge verification.
    async fn spawn_echo_server() -> (SocketAddr, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let h = tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 64];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                }
            }
        });
        (addr, h)
    }

    /// Spawn a minimal RFC 1928 / RFC 1929 SOCKS5 server forwarding to `target_addr`.
    async fn spawn_mock_socks5_server(
        expected_auth: Option<(&'static str, &'static str)>,
        override_target: SocketAddr,
    ) -> (SocketAddr, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let h = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut g = [0u8; 2];
            s.read_exact(&mut g).await.unwrap();
            assert_eq!(g[0], 0x05);
            let mut methods = vec![0u8; g[1] as usize];
            s.read_exact(&mut methods).await.unwrap();

            if let Some((eu, ep)) = expected_auth {
                assert!(methods.contains(&0x02));
                s.write_all(&[0x05, 0x02]).await.unwrap();
                let mut ver = [0u8; 2];
                s.read_exact(&mut ver).await.unwrap();
                assert_eq!(ver[0], 0x01);
                let mut u = vec![0u8; ver[1] as usize];
                s.read_exact(&mut u).await.unwrap();
                let mut plen = [0u8; 1];
                s.read_exact(&mut plen).await.unwrap();
                let mut p = vec![0u8; plen[0] as usize];
                s.read_exact(&mut p).await.unwrap();
                assert_eq!(String::from_utf8(u).unwrap(), eu);
                assert_eq!(String::from_utf8(p).unwrap(), ep);
                s.write_all(&[0x01, 0x00]).await.unwrap();
            } else {
                s.write_all(&[0x05, 0x00]).await.unwrap();
            }

            let mut req_head = [0u8; 4];
            s.read_exact(&mut req_head).await.unwrap();
            assert_eq!(req_head[0], 0x05);
            assert_eq!(req_head[1], 0x01);
            match req_head[3] {
                0x01 => {
                    let mut rest = [0u8; 6];
                    s.read_exact(&mut rest).await.unwrap();
                }
                0x03 => {
                    let mut dlen = [0u8; 1];
                    s.read_exact(&mut dlen).await.unwrap();
                    let mut rest = vec![0u8; dlen[0] as usize + 2];
                    s.read_exact(&mut rest).await.unwrap();
                }
                0x04 => {
                    let mut rest = [0u8; 18];
                    s.read_exact(&mut rest).await.unwrap();
                }
                other => panic!("unexpected atyp {other}"),
            }

            let mut target = TcpStream::connect(override_target).await.unwrap();
            // Reply success with bind 127.0.0.1:0
            s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut s, &mut target).await;
        });
        (addr, h)
    }

    #[tokio::test]
    async fn bridge_tunnels_http_connect_through_socks5_no_auth() {
        let (echo_addr, echo_task) = spawn_echo_server().await;
        let (socks_addr, socks_task) = spawn_mock_socks5_server(None, echo_addr).await;

        let upstream = ParsedProxyUrl {
            protocol: ProxyProtocol::Socks5h,
            host: socks_addr.ip().to_string(),
            port: socks_addr.port(),
            username: None,
            password: None,
        };
        let bridge = SocksToHttpBridge::start(upstream, 0, Duration::from_secs(3))
            .await
            .unwrap();

        let mut client = TcpStream::connect(bridge.local_addr()).await.unwrap();
        client
            .write_all(b"CONNECT rr1.googlevideo.com:443 HTTP/1.1\r\nHost: rr1.googlevideo.com:443\r\n\r\n")
            .await
            .unwrap();

        let (resp_head, _) = read_http_head(&mut client).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_head).starts_with("HTTP/1.1 200"));

        client.write_all(b"phaenna-tunnel-ok").await.unwrap();
        let mut echoed = [0u8; 17];
        client.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"phaenna-tunnel-ok");

        drop(bridge);
        echo_task.abort();
        socks_task.abort();
    }

    #[tokio::test]
    async fn bridge_tunnels_http_connect_through_socks5_with_user_pass_auth() {
        let (echo_addr, echo_task) = spawn_echo_server().await;
        let (socks_addr, socks_task) =
            spawn_mock_socks5_server(Some(("prouser", "p@ssword")), echo_addr).await;

        let upstream = ParsedProxyUrl {
            protocol: ProxyProtocol::Socks5h,
            host: socks_addr.ip().to_string(),
            port: socks_addr.port(),
            username: Some("prouser".to_string()),
            password: Some("p@ssword".to_string()),
        };
        let bridge = SocksToHttpBridge::start(upstream, 0, Duration::from_secs(3))
            .await
            .unwrap();

        let mut client = TcpStream::connect(bridge.local_addr()).await.unwrap();
        client
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
            .await
            .unwrap();

        let (resp_head, _) = read_http_head(&mut client).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_head).starts_with("HTTP/1.1 200"));

        client.write_all(b"auth-ok").await.unwrap();
        let mut echoed = [0u8; 7];
        client.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"auth-ok");

        drop(bridge);
        echo_task.abort();
        socks_task.abort();
    }

    #[test]
    fn build_http_clients_accepts_socks5h_and_http() {
        let mut cfg = ProxyConfig::default();
        cfg.enabled = true;
        cfg.url = "socks5h://127.0.0.1:10808".to_string();
        let (_c, _tc, warn) = build_http_clients(&cfg);
        assert!(warn.is_none(), "expected no warning, got {warn:?}");

        cfg.url = "http://user:pass@127.0.0.1:7890".to_string();
        let (_c2, _tc2, warn2) = build_http_clients(&cfg);
        assert!(warn2.is_none(), "expected no warning, got {warn2:?}");
    }
}
