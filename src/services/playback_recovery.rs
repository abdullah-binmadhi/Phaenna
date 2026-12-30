//! One decision per mpv child. A retry keeps the original media, audio and window options.
pub mod cache;

use crate::api::player::{self, PlayOptions, WaylandCompatTier};
use crate::config::{GpuBackendPreference, HwdecMode};
use crate::services::platform::PlayerCapabilities;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderProfile {
    #[default]
    Normal,
    ShaderFree,
    Independent(Output),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    OpenGl,
    OpenGlOrShm,
    Shm,
}

impl Output {
    pub fn vo(self) -> &'static str {
        match self {
            Self::OpenGl => "gpu",
            Self::OpenGlOrShm => "gpu,wlshm",
            Self::Shm => "wlshm",
        }
    }

    pub fn uses_gpu(self) -> bool {
        self != Self::Shm
    }

    fn select(caps: &PlayerCapabilities) -> Option<Self> {
        match (caps.has_gpu && caps.has_opengl, caps.has_wlshm) {
            (true, true) => Some(Self::OpenGlOrShm),
            (true, false) => Some(Self::OpenGl),
            (false, true) => Some(Self::Shm),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    Surface(WaylandCompatTier),
    Source,
    Renderer(RenderProfile),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Attempts {
    pub request_id: u64,
    pub retries: u8,
    pub profile: RenderProfile,
    pub recovered_hook: bool,
}

/// Every transition strictly increases the surface tier or renderer restriction, or
/// drops the direct stream permanently. Thus a profile cannot be revisited.
impl Attempts {
    pub fn advance(&mut self, opts: &mut PlayOptions, retry: Retry) {
        self.retries += 1;
        match retry {
            Retry::Renderer(profile) => {
                self.profile = profile;
                self.recovered_hook = profile == RenderProfile::ShaderFree;
            }
            Retry::Surface(tier) => {
                self.recovered_hook = false;
                opts.wayland_compat_tier = tier;
                opts.disable_colorspace_hint = true;
            }
            Retry::Source => {
                self.recovered_hook = false;
                opts.direct_stream = None;
            }
        }
    }
}

#[derive(Default, Debug)]
pub struct Observation {
    cancelled: AtomicBool,
    pub ended: AtomicBool,
    pub sustained: AtomicBool,
    pub disconnected: tokio::sync::Notify,
}

impl Observation {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Accumulate real time only while frames advance at a plausible playback rate.
/// A large initial resume position, a seek, or a paused/loading frame earns no time.
#[derive(Default)]
pub struct VideoProgress {
    pub configured: bool,
    pub seeking: bool,
    previous: Option<(Instant, f64)>,
    advancing: Duration,
}

impl VideoProgress {
    pub fn reset(&mut self) {
        self.previous = None;
        self.advancing = Duration::ZERO;
    }

    pub fn sample(&mut self, now: Instant, pos: f64, paused: bool, speed: f64) -> Duration {
        if !self.configured || self.seeking || paused || !pos.is_finite() {
            self.reset();
            return Duration::ZERO;
        }
        if let Some((last, prior)) = self.previous.replace((now, pos)) {
            let wall = now.duration_since(last);
            let media = (pos - prior) / speed.clamp(0.25, 4.0);
            if wall > Duration::from_secs(2) || media <= 0.0 || media > wall.as_secs_f64() + 0.4 {
                self.advancing = Duration::ZERO;
            } else {
                self.advancing += wall;
            }
        }
        self.advancing
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub next_surface: Option<WaylandCompatTier>,
    pub direct: bool,
    pub renderer: bool,
    pub independent: Option<Output>,
}

impl Policy {
    pub fn new(
        opts: &PlayOptions,
        caps: &PlayerCapabilities,
        wayland: bool,
        music_or_audio: bool,
    ) -> Self {
        let window = wayland && !opts.audio_headless && !opts.terminal_box.is_piped_terminal();
        let renderer = window
            && !music_or_audio
            && !opts.terminal_box.is_active()
            && !opts.is_live
            && !opts.quality_format.starts_with("bestaudio")
            && caps.has_gpu_next
            && caps.has_shader_clear
            && (!caps.has_shader_opts || caps.has_shader_opts_clear);
        let automatic = opts.gpu_backend == GpuBackendPreference::Auto
            && opts.manual_mastering.hwdec == HwdecMode::AutoZeroCopy;
        Self {
            next_surface: if window {
                opts.wayland_compat_tier.next_fallback_for(opts.gpu_backend)
            } else {
                None
            },
            direct: opts.direct_stream.is_some(),
            renderer,
            independent: if automatic {
                Output::select(caps)
            } else {
                None
            },
        }
    }

    pub fn decide(self, attempts: Attempts, obs: &Observation, exit: &Exit) -> Option<Retry> {
        let text = &exit.output;
        if obs.cancelled()
            || attempts.retries >= 3
            || exit.ms >= 15_000
            || matches!(exit.signal, Some(2 | 9 | 15))
            || matches!(attempts.profile, RenderProfile::Independent(_))
        {
            return None;
        }
        let sustained = obs.sustained.load(Ordering::Acquire);
        if player::is_wayland_color_surface_crash_with_elapsed(text, Some(exit.ms)) {
            return self
                .next_surface
                .filter(|_| !sustained || player::is_hard_wayland_protocol_error(text))
                .map(Retry::Surface);
        }
        if obs.ended.load(Ordering::Acquire)
            || text.contains("Exiting... (Quit)")
            || text.contains("Exiting... (End of file)")
            || exit.code == Some(0)
        {
            return None;
        }
        if self.direct && exit.code == Some(2) && exit.ms < 12_000 {
            return Some(Retry::Source);
        }
        if !self.renderer || sustained || !exit.renderer_failure() {
            return None;
        }
        match attempts.profile {
            RenderProfile::Normal if hook_failure(text) => {
                Some(Retry::Renderer(RenderProfile::ShaderFree))
            }
            RenderProfile::ShaderFree => self
                .independent
                .map(|o| Retry::Renderer(RenderProfile::Independent(o))),
            _ => None,
        }
    }
}

pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub ms: u64,
    pub output: String,
}

fn hook_failure(text: &str) -> bool {
    text.lines()
        .any(|line| line.contains("Failed dispatching hook") && line.contains("get_tex"))
        && (text.contains("pl_tex_recreate")
            || text.contains("for malloc: src/renderer.c")
            || text.contains("for texture: src/renderer.c")
            || text.contains("Failed executing hook, disabling"))
}

impl Exit {
    pub fn renderer_failure(&self) -> bool {
        let text = &self.output;
        let fatal_vo = text.contains("Error opening/initializing the selected video_out")
            || text.contains("Failed initializing any suitable GPU context")
            || text.contains("Could not initialize video output");
        // A hook warning can precede an unrelated extractor or media error.
        // Never turn that error into a second renderer attempt.
        if [
            "HTTP error ",
            "HTTP Error ",
            "Sign in to confirm",
            "Failed to recognize file format",
            "Requested format is not available",
            "error while loading shared libraries",
            "Library not loaded:",
        ]
        .iter()
        .any(|marker| text.contains(marker))
        {
            return false;
        }
        let crashed = matches!(self.signal, Some(6 | 7 | 11));
        let fatal = matches!(self.code, Some(1 | 3 | 4))
            && (fatal_vo || text.contains("Exiting... (Fatal error)"));
        (crashed || fatal)
            && (fatal_vo
                || hook_failure(text)
                || text.contains("VK_ERROR_DEVICE_LOST")
                || text.contains("VK_ERROR_OUT_OF_DEVICE_MEMORY")
                || text.contains("VK_ERROR_OUT_OF_HOST_MEMORY")
                || text.contains("for malloc: src/renderer.c")
                || text.contains("for texture: src/renderer.c"))
    }

    /// Only export known tokens, never arbitrary lines from the log.
    pub fn cause(&self) -> &'static str {
        for marker in [
            "VK_ERROR_OUT_OF_DEVICE_MEMORY",
            "VK_ERROR_OUT_OF_HOST_MEMORY",
            "VK_ERROR_DEVICE_LOST",
            "VK_ERROR_SURFACE_LOST_KHR",
            "pl_tex_recreate",
            "for malloc: src/renderer.c",
            "get_tex",
        ] {
            if self.output.contains(marker) {
                return marker;
            }
        }
        if self.renderer_failure() {
            "VO initialization"
        } else {
            ""
        }
    }
}

/// Keep high-signal startup lines even when a long backtrace pushes them out of the tail.
#[derive(Default)]
struct Capture {
    tail: Vec<u8>,
    partial: Vec<u8>,
    evidence: String,
}

impl Capture {
    fn push(&mut self, buf: &[u8]) {
        self.tail.extend_from_slice(buf);
        if self.tail.len() > 16384 {
            self.tail.drain(..self.tail.len() - 12288);
        }
        for piece in buf.split_inclusive(|b| *b == b'\n' || *b == b'\r') {
            let n = piece.len().min(4096 - self.partial.len());
            self.partial.extend_from_slice(&piece[..n]);
            if matches!(piece.last(), Some(b'\n' | b'\r')) {
                let line = String::from_utf8_lossy(&self.partial);
                if self.evidence.len() < 8192
                    && [
                        "VK_ERROR_",
                        "pl_tex_recreate",
                        "src/renderer.c",
                        "Failed dispatching hook",
                        "Failed executing hook",
                        "video_out",
                        "Failed initializing any suitable GPU context",
                        "Could not initialize video output",
                    ]
                    .iter()
                    .any(|token| line.contains(token))
                {
                    self.evidence.push_str(&line);
                    self.evidence.push('\n');
                }
                self.partial.clear();
            }
        }
    }

    async fn drain<R: AsyncRead + Unpin>(&mut self, pipe: Option<R>) {
        let Some(mut pipe) = pipe else { return };
        let mut buf = [0; 4096];
        while let Ok(n) = pipe.read(&mut buf).await {
            if n == 0 {
                break;
            }
            self.push(&buf[..n]);
        }
    }

    fn finish(self) -> String {
        format!("{}\n{}", self.evidence, String::from_utf8_lossy(&self.tail))
    }
}

/// mpv opens its log by name. Give every child its own inode and atomically publish
/// a hard link for doctor. Older children can neither truncate nor classify the new log.
pub struct ChildLog(std::path::PathBuf);

impl ChildLog {
    pub fn create(last: &std::path::Path) -> std::io::Result<Self> {
        if let Some(parent) = last.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path = last.with_file_name(format!("mpv-{:016x}.log", rand::random::<u64>()));
        let mut opts = std::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&path)?;
        let log = Self(path);
        let link = log.0.with_extension("link");
        std::fs::hard_link(&log.0, &link)?;
        if let Err(error) = std::fs::rename(&link, last) {
            let _ = std::fs::remove_file(link);
            return Err(error);
        }
        Ok(log)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for ChildLog {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub async fn wait_for_exit(
    mut child: tokio::process::Child,
    stdout: Option<tokio::process::ChildStdout>,
    log: Option<ChildLog>,
    start: Instant,
) -> std::io::Result<Exit> {
    let mut out = Capture::default();
    let mut err = Capture::default();
    let stderr = child.stderr.take();
    let (status, ms) = {
        let pipes = async {
            tokio::join!(out.drain(stdout), err.drain(stderr));
        };
        tokio::pin!(pipes);
        tokio::select! {
            status = child.wait() => {
                let ms = start.elapsed().as_millis() as u64;
                // A descendant may have inherited the write end.
                let _ = tokio::time::timeout(Duration::from_millis(150), pipes).await;
                (status?, ms)
            }
            _ = &mut pipes => (child.wait().await?, start.elapsed().as_millis() as u64)
        }
    };
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let signal = None;
    let mut output = format!("{}\n{}", out.finish(), err.finish());
    if ms < 15_000 {
        if let Some(log) = log {
            if let Ok(file) = tokio::fs::File::open(log.path()).await {
                let mut capture = Capture::default();
                let mut file = file;
                let limit = 2 * 1024 * 1024;
                capture.drain(Some((&mut file).take(limit))).await;
                if file.metadata().await.is_ok_and(|meta| meta.len() > limit) {
                    use tokio::io::AsyncSeekExt;
                    if file.seek(std::io::SeekFrom::End(-65536)).await.is_ok() {
                        capture.push(b"\n");
                        capture.drain(Some(file.take(65536))).await;
                    }
                }
                output.push('\n');
                output.push_str(&capture.finish());
            }
        }
    }
    Ok(Exit {
        code: status.code(),
        signal,
        ms,
        output,
    })
}

/// In-memory matching assumes the same device and mpv build for this process.
/// Unknown source dimensions never match, and no media identifiers are stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileKey {
    height: u16,
    codec: String,
    fps: u16,
    tier: WaylandCompatTier,
    backend: GpuBackendPreference,
    mode: crate::config::PerformanceMode,
    mastering: crate::config::ManualMasteringConfig,
    shader: crate::config::VideoShaderMode,
    motion: crate::config::MotionMode,
    desktop: Option<String>,
    display: Option<String>,
}

impl ProfileKey {
    pub fn new(opts: &PlayOptions) -> Option<Self> {
        let stream = opts.direct_stream.as_ref()?;
        let height = stream.height;
        (height > 0).then(|| Self {
            height,
            codec: stream.vcodec.clone(),
            fps: stream.fps.round() as u16,
            tier: opts.wayland_compat_tier,
            backend: opts.gpu_backend,
            mode: opts.performance_mode,
            mastering: opts.manual_mastering,
            shader: opts.shader_mode,
            motion: opts.motion_mode,
            desktop: std::env::var("XDG_CURRENT_DESKTOP").ok(),
            display: std::env::var("WAYLAND_DISPLAY").ok(),
        })
    }
}

#[cfg(test)]
mod tests;
