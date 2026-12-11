use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    watch_git_head_refs();

    let git_sha = std::env::var("GITHUB_SHA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| git_output(&["rev-parse", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_string());

    let commit_ts = git_output(&["show", "-s", "--format=%ct", "HEAD"])
        .and_then(|s| s.parse::<i64>().ok())
        .map(|ts| ts.to_string())
        .unwrap_or_else(|| "0".to_string());

    let recent_commits = git_output(&["log", "-n", "6", "--pretty=format:%s"])
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("||")
        })
        .unwrap_or_default();

    println!("cargo:rustc-env=PHAENNA_GIT_SHA={}", git_sha.trim());
    println!("cargo:rustc-env=PHAENNA_COMMIT_TS={}", commit_ts);
    println!("cargo:rustc-env=PHAENNA_RECENT_COMMITS={}", recent_commits);

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        compile_macos_webview_auth();
    }
}

/// Compile the native macOS `WKWebView` sign-in popup helper (`Cocoa` + `WebKit`) into a static
/// archive so macOS users (including Safari-only Macs) get an isolated one-step Google Sign-In
/// popup with zero runtime dependencies and zero impact on Linux/Windows builds.
fn compile_macos_webview_auth() {
    let src = Path::new("src/services/macos_webview_auth.m");
    println!("cargo:rerun-if-changed={}", src.display());

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj = out_dir.join("macos_webview_auth.o");
    let lib = out_dir.join("libphaenna_macos_webview.a");

    let (arch, default_min_ver) = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => ("arm64", "11.0"),
        Ok("x86_64") => ("x86_64", "10.13"),
        _ => ("arm64", "11.0"),
    };
    let min_ver = std::env::var("MACOSX_DEPLOYMENT_TARGET")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_min_ver.to_string());
    let min_ver_flag = format!("-mmacosx-version-min={}", min_ver.trim());

    let cc_status = Command::new("clang")
        .args([
            "-c",
            "-fobjc-arc",
            "-O2",
            "-Wall",
            "-Wextra",
            "-arch",
            arch,
        ])
        .arg(&min_ver_flag)
        .arg(src)
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("Failed to invoke clang to compile macos_webview_auth.m");
    assert!(
        cc_status.success(),
        "clang failed compiling src/services/macos_webview_auth.m (exit {cc_status})"
    );

    let ar_status = Command::new("ar")
        .arg("rcs")
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("Failed to invoke ar for libphaenna_macos_webview.a");
    assert!(
        ar_status.success(),
        "ar failed archiving libphaenna_macos_webview.a (exit {ar_status})"
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=phaenna_macos_webview");
    println!("cargo:rustc-link-lib=framework=Cocoa");
    println!("cargo:rustc-link-lib=framework=WebKit");
}

/// Watch `.git/HEAD`, active branch ref, and `packed-refs` so commits rebake metadata.
fn watch_git_head_refs() {
    let git_dir = git_output(&["rev-parse", "--git-dir"])
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".git"));

    let head_path = git_dir.join("HEAD");
    if head_path.exists() {
        println!("cargo:rerun-if-changed={}", head_path.display());
        if let Ok(head_contents) = std::fs::read_to_string(&head_path) {
            if let Some(rel_ref) = head_contents.trim().strip_prefix("ref:") {
                let ref_path = git_dir.join(rel_ref.trim());
                if ref_path.exists() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                }
            }
        }
    }

    let packed_refs = Path::new(&git_dir).join("packed-refs");
    if packed_refs.exists() {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
}

fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
