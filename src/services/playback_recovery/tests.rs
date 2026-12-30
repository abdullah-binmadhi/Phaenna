use super::*;

const HOOK: &str = "[vo/gpu-next/libplacebo] pl_tex_recreate\nfor malloc: src/renderer.c:1092\nFailed dispatching hook: `get_tex` callback failed?\nFailed executing hook, disabling\n";

fn policy() -> Policy {
    Policy {
        next_surface: Some(WaylandCompatTier::SafeColorSurface),
        direct: true,
        renderer: true,
        independent: Some(Output::OpenGlOrShm),
    }
}

fn segv(output: &str) -> Exit {
    Exit {
        code: None,
        signal: Some(11),
        ms: 3430,
        output: output.into(),
    }
}

#[test]
fn issue_18_retries_only_verified_failures_and_stops() {
    let obs = Observation::default();
    let mut attempts = Attempts::default();
    let p = policy();
    assert_eq!(
        p.decide(attempts, &obs, &segv(HOOK)),
        Some(Retry::Renderer(RenderProfile::ShaderFree))
    );
    assert_eq!(
        p.decide(attempts, &obs, &segv("VK_ERROR_DEVICE_LOST")),
        None
    );
    let mut truncated =
        segv("Failed dispatching hook: get_tex failed\nFailed executing hook, disabling");
    truncated.signal = Some(6);
    assert_eq!(
        p.decide(attempts, &obs, &truncated),
        Some(Retry::Renderer(RenderProfile::ShaderFree))
    );
    attempts.profile = RenderProfile::ShaderFree;
    attempts.retries = 1;
    for missing in [
        "",
        "HTTP 403",
        "Library not loaded: libx265",
        "Error loading file",
        "get_tex",
    ] {
        assert_eq!(p.decide(attempts, &obs, &segv(missing)), None);
    }
    let device = segv("VK_ERROR_DEVICE_LOST");
    let fallback = RenderProfile::Independent(Output::OpenGlOrShm);
    assert_eq!(
        p.decide(attempts, &obs, &device),
        Some(Retry::Renderer(fallback))
    );
    let fatal = Exit {
        signal: None,
        code: Some(1),
        ..segv("Error opening/initializing the selected video_out (--vo) device.")
    };
    assert_eq!(
        p.decide(attempts, &obs, &fatal),
        Some(Retry::Renderer(fallback))
    );
    assert_eq!(
        Policy {
            independent: None,
            ..p
        }
        .decide(attempts, &obs, &device),
        None
    );
    attempts.profile = fallback;
    assert_eq!(p.decide(attempts, &obs, &device), None);
}

#[test]
fn cancellation_normal_teardown_and_missing_status_never_retry_hook() {
    let attempts = Attempts::default();
    let obs = Observation::default();
    let p = policy();
    for (code, signal) in [
        (None, None),
        (Some(0), None),
        (Some(1), None),
        (None, Some(9)),
        (None, Some(15)),
        (None, Some(2)),
    ] {
        assert_eq!(
            p.decide(
                attempts,
                &obs,
                &Exit {
                    code,
                    signal,
                    ..segv(HOOK)
                }
            ),
            None
        );
    }
    for tail in ["Exiting... (Quit)", "Exiting... (End of file)"] {
        assert_eq!(
            p.decide(attempts, &obs, &segv(&format!("{HOOK}{tail}"))),
            None
        );
    }
    for text in [
        "pl_tex_recreate",
        "Failed executing hook, disabling",
        "Failed dispatching hook: get_tex",
        "src/renderer.c:1092",
    ] {
        assert_eq!(p.decide(attempts, &obs, &segv(text)), None);
    }
    let exit = segv(HOOK);
    let auth = segv(&format!("{HOOK}\nHTTP error 403"));
    assert_eq!(p.decide(attempts, &obs, &auth), None);
    assert_eq!(
        Policy {
            renderer: false,
            ..p
        }
        .decide(attempts, &obs, &exit),
        None
    );
    assert_eq!(
        p.decide(
            attempts,
            &obs,
            &Exit {
                ms: 15000,
                ..segv(HOOK)
            }
        ),
        None
    );
    obs.sustained.store(true, Ordering::Release);
    assert_eq!(p.decide(attempts, &obs, &exit), None);
    obs.sustained.store(false, Ordering::Release);
    obs.ended.store(true, Ordering::Release);
    assert_eq!(p.decide(attempts, &obs, &exit), None);
    obs.ended.store(false, Ordering::Release);
    obs.cancel();
    assert_eq!(p.decide(attempts, &obs, &exit), None);
}

#[test]
fn one_handler_per_child_with_a_shared_budget() {
    let obs = Observation::default();
    let p = policy();
    let attempts = Attempts {
        retries: 2,
        profile: RenderProfile::ShaderFree,
        ..Default::default()
    };
    let surface = Exit {
        code: Some(0),
        signal: None,
        ..segv("VK_ERROR_SURFACE_LOST_KHR\nExiting... (Quit)")
    };
    let source = Exit {
        code: Some(2),
        signal: None,
        ..segv(HOOK)
    };
    assert_eq!(
        p.decide(attempts, &obs, &surface),
        Some(Retry::Surface(WaylandCompatTier::SafeColorSurface))
    );
    assert_eq!(p.decide(attempts, &obs, &source), Some(Retry::Source));
    assert_eq!(
        Policy { direct: false, ..p }.decide(attempts, &obs, &source),
        None
    );
    assert_eq!(
        p.decide(
            Attempts {
                retries: 3,
                ..attempts
            },
            &obs,
            &surface
        ),
        None
    );
    obs.cancel();
    assert_eq!(p.decide(attempts, &obs, &surface), None);
}

#[test]
fn paused_and_jumping_clocks_are_not_advancing_video() {
    let mut video = VideoProgress::default();
    let start = Instant::now();
    let t = |n| start + Duration::from_secs(n);
    for n in 0..5 {
        assert_eq!(
            video.sample(t(n), 1800.0 + n as f64, false, 1.0),
            Duration::ZERO
        );
    }
    video.configured = true;
    video.sample(t(6), 1806.0, false, 1.0);
    assert_eq!(video.sample(t(7), 1807.0, true, 1.0), Duration::ZERO);
    video.sample(t(8), 1808.0, false, 1.0);
    assert_eq!(video.sample(t(9), 1899.0, false, 1.0), Duration::ZERO);
    video.seeking = true;
    assert_eq!(video.sample(t(10), 1900.0, false, 1.0), Duration::ZERO);
    video.seeking = false;
    for n in 0..=10 {
        assert_eq!(
            video.sample(t(n + 11), 1901.0 + 2.0 * n as f64, false, 2.0),
            Duration::from_secs(n)
        );
    }
}

#[test]
fn split_lines_and_large_backtraces_retain_evidence() {
    let mut data = Capture::default();
    data.push(b"VK_ERROR_OUT_OF_DEVICE_MEMORY\n");
    for part in HOOK.as_bytes().chunks(3) {
        data.push(part);
    }
    for _ in 0..64 {
        data.push(&[b'a'; 4096]);
    }
    let text = data.finish();
    assert!(hook_failure(&text));
    assert_eq!(segv(&text).cause(), "VK_ERROR_OUT_OF_DEVICE_MEMORY");
    assert!(text.len() < 32768);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn file_only_crash_is_isolated_and_inherited_pipe_is_bounded() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let last = dir.path().join("mpv-last.log");
    let first = ChildLog::create(&last).unwrap();
    let second = ChildLog::create(&last).unwrap();
    std::fs::write(second.path(), "unrelated").unwrap();
    let mut child = tokio::process::Command::new("sh")
        .args([
            "-c",
            "ulimit -c 0; printf '%s' \"$HOOK\" > \"$1\"; sleep 2 & kill -SEGV $$",
            "test",
        ])
        .arg(first.path())
        .env("HOOK", HOOK)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pipe = child.stdout.take();
    let exit = tokio::time::timeout(
        Duration::from_secs(1),
        wait_for_exit(child, pipe, Some(first), Instant::now()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(exit.signal, Some(11));
    assert!(hook_failure(&exit.output));
    assert_eq!(std::fs::read_to_string(&last).unwrap(), "unrelated");
    drop(second);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

fn capabilities() -> PlayerCapabilities {
    crate::services::platform::parse_mpv_capabilities(
        "mpv",
        "mpv v0.42.0",
        "gpu-next  gpu test description\ngpu  shader-based GPU Renderer\nwlshm  Wayland SHM",
        "opengl\nvulkan",
        "--glsl-shaders-clr\n--glsl-shader-opts\n--glsl-shader-opts-clr",
    )
}

#[test]
fn exact_vo_capabilities_pins_and_eligible_windows() {
    let mut caps = capabilities();
    let mut opts = player::tests::wayland_opts();
    opts.manual_mastering.hwdec = HwdecMode::AutoZeroCopy;
    let build = |o: &PlayOptions| Policy::new(o, &caps, true, false);
    assert_eq!(build(&opts).independent, Some(Output::OpenGlOrShm));
    assert!(build(&opts).renderer);
    assert!(!Policy::new(&opts, &caps, false, false).renderer);
    assert!(!Policy::new(&opts, &caps, true, true).renderer);
    opts.gpu_backend = GpuBackendPreference::Vulkan;
    assert!(build(&opts).independent.is_none());
    opts.gpu_backend = GpuBackendPreference::Auto;
    opts.manual_mastering.hwdec = HwdecMode::FullGpu;
    assert!(build(&opts).independent.is_none());
    opts.audio_headless = true;
    assert!(!build(&opts).renderer);
    opts.audio_headless = false;
    opts.is_live = true;
    assert!(!build(&opts).renderer);
    opts.is_live = false;
    opts.terminal_box = player::TerminalBoxVo::GpuOverlay;
    assert!(!build(&opts).renderer);
    opts.terminal_box = player::TerminalBoxVo::Off;
    caps.has_shader_opts_clear = false;
    assert!(!Policy::new(&opts, &caps, true, false).renderer);
    caps.has_opengl = false;
    assert_eq!(Output::select(&caps), Some(Output::Shm));
    let caps = crate::services::platform::parse_mpv_capabilities(
        "mpv",
        "mpv v0.42.0",
        "gpu-next gpu wlshm",
        "opengl",
        "--glsl-shaders-clr",
    );
    assert!(caps.has_gpu_next);
    assert_eq!(Output::select(&caps), None);
}

#[test]
fn retries_preserve_media_and_controls_and_remove_only_unsafe_flags() {
    let mut opts = player::tests::wayland_opts();
    opts.start_pos = Some(900.0);
    opts.auto_fullscreen = true;
    opts.motion_mode = crate::config::MotionMode::Smooth120Hz;
    opts.shader_mode = crate::config::VideoShaderMode::Balanced;
    opts.direct_stream = Some(crate::api::ytdlp::SelectedStreamPair {
        primary_url: "https://example.invalid/video".into(),
        audio_url: Some("https://example.invalid/audio".into()),
        height: 1080,
        fps: 30.0,
        tbr_kbps: 2000.0,
        vcodec: "av1".into(),
        user_agent: None,
        sub_url: None,
    });
    let key = ProfileKey::new(&opts).unwrap();
    let normal = player::build_profile_args(&opts, RenderProfile::Normal);
    let cleared = player::build_profile_args(&opts, RenderProfile::ShaderFree);
    assert!(!normal
        .iter()
        .any(|arg| arg.contains("phaenna_recovery") || arg.ends_with("-clr")));
    assert!(cleared.iter().any(|a| a.contains("phaenna_recovery=1")));
    for flag in [
        "--vo=",
        "--gpu-api=",
        "--hwdec=",
        "--video-sync=",
        "--force-window=",
    ] {
        assert_eq!(
            normal.iter().find(|a| a.starts_with(flag)),
            cleared.iter().find(|a| a.starts_with(flag))
        );
    }
    for profile in [
        RenderProfile::ShaderFree,
        RenderProfile::Independent(Output::OpenGlOrShm),
        RenderProfile::Independent(Output::Shm),
    ] {
        let args = player::build_profile_args(&opts, profile);
        assert_eq!(args.last().unwrap(), "https://example.invalid/video");
        for flag in [
            "--start=900.0",
            "--fullscreen=yes",
            "--audio-file=https://example.invalid/audio",
            "--glsl-shaders-clr",
        ] {
            assert!(args.iter().any(|a| a == flag), "{flag}");
        }
        assert!(!args
            .iter()
            .any(|a| a.starts_with("--glsl-shaders=") || a.starts_with("--glsl-shader-opts=")));
        if let RenderProfile::Independent(output) = profile {
            for flag in [
                "--video-sync=audio",
                "--hwdec=no",
                "--force-window=yes",
                "--interpolation=no",
            ] {
                assert!(args.iter().any(|a| a == flag));
            }
            assert!(args.contains(&format!("--vo={}", output.vo())));
            assert_eq!(
                args.iter().any(|a| a.starts_with("--gpu-api=")),
                output.uses_gpu()
            );
            assert_eq!(args.iter().filter(|a| a.starts_with("--hwdec=")).count(), 1);
        }
    }
    assert_eq!(key, ProfileKey::new(&opts).unwrap());
    opts.direct_stream.as_mut().unwrap().height = 2160;
    assert_ne!(key, ProfileKey::new(&opts).unwrap());
    opts.direct_stream.as_mut().unwrap().height = 1080;
    opts.shader_mode = crate::config::VideoShaderMode::Off;
    assert_ne!(key, ProfileKey::new(&opts).unwrap());
    let mut attempts = Attempts::default();
    attempts.advance(&mut opts, Retry::Renderer(RenderProfile::ShaderFree));
    attempts.advance(
        &mut opts,
        Retry::Surface(WaylandCompatTier::SafeColorSurface),
    );
    assert!(opts.direct_stream.is_some());
    attempts.advance(&mut opts, Retry::Source);
    assert!(opts.direct_stream.is_none());
    assert_eq!(attempts.profile, RenderProfile::ShaderFree);
    assert_eq!(attempts.retries, 3);
}

/// Run in a fresh process to isolate executable discovery, environment and diagnostic globals.
/// Set PHAENNA_TEST_VIDEO to a local clip on a test compositor to use real mpv on retry.
#[cfg(target_os = "linux")]
#[test]
fn supervisor_replaces_one_failed_child() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("PHAENNA_FIXTURE_CHILD").is_some() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(20), run_supervisor())
                    .await
                    .unwrap()
            });
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mpv = dir.path().join("mpv");
    let fixture = r#"#!/bin/sh
ulimit -c 0
case "$1" in
    --version) echo 'mpv v0.42.0'; exit ;;
    --vo=help) printf 'gpu-next\ngpu\nwlshm\n'; exit ;;
    --vo=gpu-next|--gpu-api=help) printf 'opengl\nvulkan\n'; exit ;;
    --list-options) printf '%s\n' --glsl-shaders-clr --glsl-shader-opts --glsl-shader-opts-clr; exit ;;
esac
case " $* " in
    *" --glsl-shaders-clr "*)
        case "$PHAENNA_TEST_SECOND_FAILURE $*" in
            "1 "*"--vo=gpu-next "*)
                echo 'VK_ERROR_DEVICE_LOST' >&2
                kill -ABRT $$ ;;
        esac
        if [ -n "$PHAENNA_TEST_VIDEO" ]; then
            exec /usr/bin/mpv --no-config --gpu-sw --no-audio "$@"
        fi
        sleep 1
        exit 0 ;;
    *)
        echo 'for malloc: src/renderer.c:1092' >&2
        echo 'Failed dispatching hook: get_tex callback failed?' >&2
        kill -SEGV $$ ;;
esac
"#;
    std::fs::write(&mpv, fixture).unwrap();
    std::fs::set_permissions(mpv, std::fs::Permissions::from_mode(0o700)).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "services::playback_recovery::tests::supervisor_replaces_one_failed_child",
            "--nocapture",
        ])
        .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
        .env("PHAENNA_FIXTURE_CHILD", "1")
        .env("XDG_SESSION_TYPE", "wayland")
        .env("XDG_CURRENT_DESKTOP", "test")
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .env_remove("SWAYSOCK")
        .env("XDG_CACHE_HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_DATA_HOME", dir.path())
        .env("TMPDIR", dir.path())
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(target_os = "linux")]
async fn run_supervisor() {
    use crate::{AppMessage, AppState, Config};
    use tokio::io::AsyncWriteExt;
    let pool = crate::db::init(":memory:").await.unwrap();
    let mut state = AppState::new(Config::default());
    state.config.sponsorblock_mode = crate::config::SponsorBlockMode::Off;
    state.is_fetching_more = true;
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
        .build()
        .unwrap();
    let mut opts = player::tests::wayland_opts();
    let real = std::env::var_os("PHAENNA_TEST_VIDEO");
    opts.local_file = Some(real.clone().unwrap_or_else(|| "fixture.mp4".into()).into());
    opts.loading_art_dir = None;
    opts.shader_mode = crate::config::VideoShaderMode::Balanced;
    let request = test_request(opts);
    crate::launch_attempt(request, &mut state, &pool, &tx, &client).await;
    let expected = if std::env::var("PHAENNA_TEST_SECOND_FAILURE").as_deref() == Ok("1") {
        3
    } else {
        2
    };
    let mut sockets = Vec::new();
    let mut connected = false;
    let mut progress = false;
    loop {
        let msg = rx.recv().await.unwrap();
        match &msg {
            AppMessage::PlaybackStarted { sock_path, .. } => {
                sockets.push(sock_path.clone());
                if sockets.len() == expected && real.is_none() {
                    let listener = tokio::net::UnixListener::bind(sock_path).unwrap();
                    tokio::spawn(async move {
                        let (mut stream, _) = listener.accept().await.unwrap();
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        stream.write_all(b"{\"event\":\"property-change\",\"name\":\"time-pos\",\"data\":1.0}\n").await.unwrap();
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    });
                }
            }
            AppMessage::PlaybackRetry {
                session_id, retry, ..
            } => {
                let target = match *session_id {
                    1 => RenderProfile::ShaderFree,
                    2 if expected == 3 => RenderProfile::Independent(Output::OpenGlOrShm),
                    _ => panic!("unexpected retry"),
                };
                assert_eq!(*retry, Retry::Renderer(target));
            }
            AppMessage::PlaybackCommandReady { session_id, .. }
                if *session_id as usize == expected =>
            {
                connected = true
            }
            AppMessage::PlaybackProgressUpdated {
                session_id, pos, ..
            } if *session_id as usize == expected && *pos > 0.0 => progress = true,
            AppMessage::PlaybackDone(id) => {
                assert_eq!(*id as usize, expected);
                break;
            }
            AppMessage::PlaybackFailure { message, .. } => panic!("{message}"),
            _ => {}
        }
        crate::handle_app_message(msg, &mut state, &pool, &tx, &client).await;
    }
    assert_eq!(sockets.len(), expected);
    assert_ne!(sockets[0], sockets[1]);
    assert!(
        connected && progress,
        "connected={connected} progress={progress}"
    );
    let snapshot = crate::services::diagnostics::snapshot_last_playback().unwrap();
    assert_eq!(snapshot.exit_code, Some(0));
    assert_eq!(snapshot.fallback_transitions.len(), expected - 1);
    assert!(snapshot.fallback_transitions[0].contains("signal 11"));
    assert!(snapshot.fallback_transitions[0].contains("src/renderer.c"));
    if real.is_some() {
        assert!(state.playback_observation.sustained.load(Ordering::Acquire));
    }
}

#[cfg(target_os = "linux")]
fn test_request(opts: PlayOptions) -> Box<crate::PlaybackRequest> {
    use crate::{PlaybackRequest, VideoItem};
    Box::new(PlaybackRequest {
        video: VideoItem {
            id: opts.video_id.clone(),
            title: opts.title.clone(),
            ..Default::default()
        },
        opts,
        force_audio_radio: false,
        is_music_category: false,
        audio_only: false,
        terminal_box_badge: "",
        term_rect: Default::default(),
        font_size: (10, 20),
        attempts: Attempts {
            request_id: 1,
            ..Default::default()
        },
        tracking_session: Default::default(),
    })
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn stale_retry_and_stop_after_decision_do_not_reopen_the_window() {
    use crate::{AppMessage, AppState, Config, PlayerCommand};
    let pool = crate::db::init(":memory:").await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let mut state = AppState::new(Config::default());
    let client = reqwest::Client::new();
    state.active_session_id = 2;
    state.active_playback_video_id = Some("new".into());
    let retry = |session_id| AppMessage::PlaybackRetry {
        session_id,
        request: test_request(player::tests::wayland_opts()),
        retry: Retry::Renderer(RenderProfile::ShaderFree),
    };
    crate::handle_app_message(retry(1), &mut state, &pool, &tx, &client).await;
    assert_eq!(state.active_playback_video_id.as_deref(), Some("new"));
    let queued = retry(2);
    // There is no IPC command channel during an immediate crash.
    assert!(!state.send_player_cmd(PlayerCommand::Stop));
    crate::handle_app_message(queued, &mut state, &pool, &tx, &client).await;
    assert!(state.active_playback_video_id.is_none());
    assert_eq!(state.active_session_id, 2);
    assert!(rx.try_recv().is_err());
}
