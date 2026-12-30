//! Only persist a shader-free recovery on an unambiguous, versioned device.
//! A second independent recovery must confirm it before it affects a launch.
use super::ProfileKey;
use crate::services::platform;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const LIFETIME: i64 = 7 * 86400;

#[derive(Serialize, Deserialize)]
struct Entry {
    fingerprint: String,
    confirmed: bool,
    timestamp: i64,
}

impl Entry {
    fn after_success(previous: Option<Self>, fingerprint: String, now: i64) -> Self {
        let confirmed = previous.is_some_and(|entry| entry.matches(&fingerprint, now));
        Self {
            fingerprint,
            confirmed,
            timestamp: now,
        }
    }

    fn matches(&self, key: &str, now: i64) -> bool {
        self.fingerprint == key && (0..LIFETIME).contains(&now.saturating_sub(self.timestamp))
    }
}

fn path() -> Option<PathBuf> {
    Some(
        crate::config::Config::cache_dir()
            .ok()?
            .join("mpv-recovery.json"),
    )
}

pub fn clear() {
    if let Some(path) = path() {
        let _ = std::fs::remove_file(path);
    }
}

fn read() -> Option<Entry> {
    let path = path()?;
    if std::fs::metadata(&path).ok()?.len() > 512 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn fingerprint(key: &ProfileKey) -> Option<String> {
    let dev = platform::detect_device_profile();
    let caps = platform::detect_player_capabilities();
    let placebo = caps.libplacebo_version.as_deref()?;
    if dev.gpu_vendor != platform::GpuVendor::Nvidia
        || caps.version_str == "unknown"
        || key.desktop.as_deref().is_none_or(str::is_empty)
        || key.display.as_deref().is_none_or(str::is_empty)
    {
        return None;
    }
    // Do not assume the first GPU reported by nvidia-smi is the active one on
    // hybrid laptops. Those still get automatic recovery and process-local reuse.
    let mut nodes = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"));
    let node = nodes.next()?.path();
    if nodes.next().is_some()
        || std::fs::read_to_string(node.join("device/vendor"))
            .ok()?
            .trim()
            != "0x10de"
    {
        return None;
    }
    let driver = std::fs::read_to_string("/sys/module/nvidia/version").ok()?;
    let device = std::fs::read_to_string(node.join("device/device")).ok()?;
    let id = format!(
        "{} {} {key:?} {} {} {placebo} {} {device} {driver} {} {}",
        env!("CARGO_PKG_VERSION"),
        env!("PHAENNA_GIT_SHA"),
        caps.binary_name,
        caps.version_str,
        dev.gpu_label,
        caps.effective_gpu_api(dev),
        key.mastering.hwdec.resolve_mpv_hwdec(dev, caps)
    );
    Some(format!("{:x}", Sha256::digest(id)))
}

pub fn confirmed(key: &ProfileKey, now: i64) -> bool {
    let Some(entry) = read().filter(|e| e.confirmed) else {
        return false;
    };
    fingerprint(key).is_some_and(|id| entry.matches(&id, now))
}

pub fn record(key: &ProfileKey, now: i64) {
    let (Some(path), Some(id)) = (path(), fingerprint(key)) else {
        return;
    };
    let entry = Entry::after_success(read(), id, now);
    if let Ok(bytes) = serde_json::to_vec(&entry) {
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&temp, bytes).is_ok() && std::fs::rename(&temp, &path).is_err() {
            let _ = std::fs::remove_file(temp);
        }
    }
}

#[test]
fn stale_future_mismatched_and_corrupt_entries_are_not_reused() {
    let first = Entry::after_success(None, "profile".into(), 100);
    assert!(!first.confirmed);
    let entry = Entry::after_success(Some(first), "profile".into(), 120);
    assert!(entry.confirmed);
    assert!(entry.matches("profile", 121));
    assert!(!entry.matches("other", 121));
    assert!(!entry.matches("profile", 119));
    assert!(!entry.matches("profile", 120 + LIFETIME));
    assert!(!Entry::after_success(Some(entry), "other".into(), 121).confirmed);
    assert!(serde_json::from_slice::<Entry>(b"{}").is_err());
}
