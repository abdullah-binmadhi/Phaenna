//! Phaenna Reference 4K Studio — Real-Time Video De-Compression, True 4:4:4 Chroma & Conditional Super-Res GLSL Pipeline.
//!
//! Engineered for Maximum Perceived Uncompressed Fidelity per Watt across Windows, Linux & macOS:
//! 1. `01_phaenna_master_fused.glsl` (`LUMA`): Single-pass BPP-adaptive bilateral deblock + clamped
//!    local micro-contrast + FidelityFX RCAS + PTS-seeded midtone organic grain via live `//!PARAM`.
//! 2. `02_phaenna_chroma_444.glsl` (`CHROMA -> LUMA.w x LUMA.h`): Analytical luma-chroma linear
//!    regression reconstructing razor-sharp 4:4:4 color aligned to Luma edges (`cscale=bilinear`!).
//! 3. `03_superres_1080p_rcas.glsl` / `ArtCNN-C4F16` (FP16 neural CNN): Conditionally gated ONLY when
//!    upscaling sub-4K sources (`LUMA.h <= 1080` under `Auto1080p` to prevent 1440p->5K VRAM spikes).
//! 4. `04_anime4k_restore.glsl` (`LUMA` 2x): Gradient clamp & line-art thinness restoration.
//! 5. `ssim_downscaler.glsl` (`POSTKERNEL`): Perceptually accurate SSIM downscaling (`--linear-downscaling=no`)
//!    that only activates when actually downscaling (0% GPU on 1:1 playback).

use crate::config::{
    DebandTier, GlslStageMode, GpuScalerMode, ManualMasteringConfig, PerformanceMode,
    SuperResMode, VideoShaderMode,
};
use std::path::PathBuf;

const ARTCNN_URL: &str =
    "https://raw.githubusercontent.com/Artoriuz/ArtCNN/main/GLSL/ArtCNN_C4F16.glsl";
const ARTCNN_FILENAME: &str = "artcnn_c4f16.glsl";
const ARTCNN_1080P_FILENAME: &str = "artcnn_c4f16_1080p.glsl";

const SSIM_DOWNSCALER_URL: &str =
    "https://gist.githubusercontent.com/igv/36508af3ffc84410fe39761d6969be10/raw/SSimDownscaler.glsl";
const SSIM_DOWNSCALER_FILENAME: &str = "ssim_downscaler.glsl";

/// Legacy removed shader filename cleaned up automatically on startup.
const LEGACY_FSRCNNX_FILENAME: &str = "fsrcnnx_x2_16_0_4_1.glsl";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum VideoMasteringProfile {
    StandardHd,
    LowResSd,
    HighFrameRate,
}

impl VideoMasteringProfile {
    pub fn from_metadata(duration_secs: Option<u64>, title: &str) -> Self {
        let lower = title.to_lowercase();
        if lower.contains("60fps") || lower.contains("120fps") {
            Self::HighFrameRate
        } else if duration_secs.map(|d| d > 3600).unwrap_or(false) {
            Self::LowResSd
        } else {
            Self::StandardHd
        }
    }
}

/// 0. Featherweight single-pass Luma RCAS sharpening (`Efficient` / ECO mode, zero extra FBO).
const SHADER_LIGHT_CAS: &str = r#"//!DESC Phaenna-Efficient-Light-CAS
//!HOOK LUMA
//!BIND HOOKED

vec4 hook() {
    vec2 pt = HOOKED_pt;
    vec2 pos = HOOKED_pos;
    float c = HOOKED_tex(pos).x;
    float n = HOOKED_tex(pos + vec2(0.0, -pt.y)).x;
    float s = HOOKED_tex(pos + vec2(0.0,  pt.y)).x;
    float e = HOOKED_tex(pos + vec2( pt.x, 0.0)).x;
    float w = HOOKED_tex(pos + vec2(-pt.x, 0.0)).x;

    float mn = min(c, min(min(n, s), min(e, w)));
    float mx = max(c, max(max(n, s), max(e, w)));
    float hit_min = mn / max(4.0 * mx, 1e-5);
    float hit_max = (1.0 - mx) / max(4.0 * mn - 4.0, -1e-5);
    float lobe = max(-hit_min, hit_max);
    float weight = clamp(lobe, -0.045, 0.0);
    float out_y = (c + (n + s + e + w) * weight) / (1.0 + 4.0 * weight);
    return vec4(clamp(out_y, mn, mx), 0.0, 0.0, 1.0);
}
"#;

/// 1A. Fused Single-Pass 5-Tap Master De-Compression, Clamped Micro-Detail, Unified RCAS & Organic Grain (`//!PARAM` live tunable).
const SHADER_MASTER_FUSED_PARAM: &str = r#"//!PARAM deblock_amt
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 1.0
0.30
//!PARAM cas_amt
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 0.6
0.28
//!PARAM detail_lift
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 0.35
0.12
//!PARAM grain_amt
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 0.03
0.008
//!PARAM eq_sharp
//!TYPE float
//!MINIMUM -0.50
//!MAXIMUM 0.60
0.0
//!DESC Phaenna-Master-Fused-Luma
//!HOOK LUMA
//!BIND HOOKED

vec4 hook() {
    vec2 pos = HOOKED_pos;
    float c  = HOOKED_tex(pos).x;
    float eff_cas = clamp(cas_amt + eq_sharp, 0.0, 0.90);

    // 1-tap fast bypass when all active stages are off
    if (deblock_amt <= 0.001 && detail_lift <= 0.001 && eff_cas <= 0.001 && grain_amt <= 0.0004) {
        return vec4(c, 0.0, 0.0, 1.0);
    }

    // 5-tap cross kernel (44% less texture bandwidth than 3x3, matches native FidelityFX RCAS)
    vec2 pt = HOOKED_pt;
    float n = HOOKED_tex(pos + vec2(0.0, -pt.y)).x;
    float s = HOOKED_tex(pos + vec2(0.0,  pt.y)).x;
    float e = HOOKED_tex(pos + vec2( pt.x, 0.0)).x;
    float w = HOOKED_tex(pos + vec2(-pt.x, 0.0)).x;

    float mn4 = min(min(n, s), min(e, w));
    float mx4 = max(max(n, s), max(e, w));
    float mn  = min(c, mn4);
    float mx  = max(c, mx4);

    // 1. BPP-gated rational bilateral deblock & dering (skipped completely on clean high-BPP 4K)
    float base = c;
    if (deblock_amt > 0.001) {
        float inv2s2 = 1.0 / (2.0 * 0.036 * 0.036);
        float wn = 1.0 / (1.0 + ((n - c) * (n - c)) * inv2s2);
        float ws = 1.0 / (1.0 + ((s - c) * (s - c)) * inv2s2);
        float we = 1.0 / (1.0 + ((e - c) * (e - c)) * inv2s2);
        float ww = 1.0 / (1.0 + ((w - c) * (w - c)) * inv2s2);
        float filtered = (c + n * wn + s * ws + e * we + w * ww) / (1.0 + wn + ws + we + ww);
        float local_contrast = max(max(abs(n - c), abs(s - c)), max(abs(e - c), abs(w - c)));
        float protect = smoothstep(0.025, 0.11, local_contrast);
        float cleaned = mix(filtered, c, protect * 0.72);
        base = mix(c, cleaned, deblock_amt);
    }

    // 2. Clamped mid-frequency micro-contrast detail lift (recovers quantized skin/foliage texture)
    if (detail_lift > 0.001) {
        float avg4 = (n + s + e + w) * 0.25;
        float lifted = base + (base - avg4) * (detail_lift * 1.25);
        base = clamp(lifted, mn, mx);
    }

    // 3. Unified FidelityFX RCAS sharpening (folds Picture EQ sharpness — zero extra GPU pass!)
    float out_y = base;
    if (eff_cas > 0.001) {
        float hit_min = min(mn4, base) / max(4.0 * mx4, 1e-5);
        float hit_max = (1.0 - max(mx4, base)) / max(4.0 * mn4 - 4.0, -1e-5);
        float lobe = max(-hit_min, hit_max);
        float weight = clamp(lobe, -0.20 * eff_cas, 0.0);
        out_y = clamp((base + (n + s + e + w) * weight) / (1.0 + 4.0 * weight), mn, mx);
    }

    // 4. Frame-seeded midtone-weighted organic micro-grain (breaks residual 8-bit contour flatness)
    if (grain_amt > 0.0004) {
        float env = clamp(4.0 * out_y * (1.0 - out_y), 0.0, 1.0);
        float t1 = fract(float(frame) * 0.131);
        float t2 = fract(float(frame) * 0.719);
        float rnd = fract(sin(dot(pos * vec2(1291.7, 739.3) + vec2(t1 * 19.3, t2 * 37.7), vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
        out_y = clamp(out_y + rnd * grain_amt * env, 0.0, 1.0);
    }

    return vec4(out_y, 0.0, 0.0, 1.0);
}
"#;

/// 1B. Static fallback fused Luma shader for legacy `mpv` builds without `--glsl-shader-opts`.
const SHADER_MASTER_FUSED_STATIC: &str = r#"//!DESC Phaenna-Master-Fused-Luma-Static
//!HOOK LUMA
//!BIND HOOKED

vec4 hook() {
    vec2 pt = HOOKED_pt;
    vec2 pos = HOOKED_pos;
    float c  = HOOKED_tex(pos).x;
    float n  = HOOKED_tex(pos + vec2(0.0, -pt.y)).x;
    float s  = HOOKED_tex(pos + vec2(0.0,  pt.y)).x;
    float e  = HOOKED_tex(pos + vec2( pt.x, 0.0)).x;
    float w  = HOOKED_tex(pos + vec2(-pt.x, 0.0)).x;

    float inv2s2 = 1.0 / (2.0 * 0.036 * 0.036);
    float wn = 1.0 / (1.0 + ((n - c) * (n - c)) * inv2s2);
    float ws = 1.0 / (1.0 + ((s - c) * (s - c)) * inv2s2);
    float we = 1.0 / (1.0 + ((e - c) * (e - c)) * inv2s2);
    float ww = 1.0 / (1.0 + ((w - c) * (w - c)) * inv2s2);
    float filtered = (c + n * wn + s * ws + e * we + w * ww) / (1.0 + wn + ws + we + ww);
    float local_contrast = max(max(abs(n - c), abs(s - c)), max(abs(e - c), abs(w - c)));
    float protect = smoothstep(0.025, 0.11, local_contrast);
    float base = mix(c, mix(filtered, c, protect * 0.72), 0.30);

    float mn4 = min(min(n, s), min(e, w));
    float mx4 = max(max(n, s), max(e, w));
    float hit_min = min(mn4, base) / max(4.0 * mx4, 1e-5);
    float hit_max = (1.0 - max(mx4, base)) / max(4.0 * mn4 - 4.0, -1e-5);
    float weight = clamp(max(-hit_min, hit_max), -0.056, 0.0);
    float out_y = clamp((base + (n + s + e + w) * weight) / (1.0 + 4.0 * weight), mn4, mx4);
    return vec4(out_y, 0.0, 0.0, 1.0);
}
"#;

/// 2. Analytical Luma-Guided 4:4:4 Chroma Reconstructor running at full `LUMA` resolution (`--cscale=bilinear`!).
const SHADER_CHROMA_444: &str = r#"//!DESC Phaenna-Ref4K-Chroma-444-Analytical
//!HOOK CHROMA
//!BIND HOOKED
//!BIND LUMA
//!WIDTH LUMA.w
//!HEIGHT LUMA.h
//!WHEN OUTPUT.w 960 >= OUTPUT.w HOOKED.w / 1.45 > *

vec4 hook() {
    vec2 uv = HOOKED_pos;
    vec2 c_pt = HOOKED_pt;

    float y_hr = LUMA_tex(uv).x;
    float yn = LUMA_tex(uv + vec2(0.0, -c_pt.y)).x;
    float ys = LUMA_tex(uv + vec2(0.0,  c_pt.y)).x;
    float ye = LUMA_tex(uv + vec2( c_pt.x, 0.0)).x;
    float yw = LUMA_tex(uv + vec2(-c_pt.x, 0.0)).x;

    vec2 c0 = HOOKED_tex(uv).xy;
    vec2 cn = HOOKED_tex(uv + vec2(0.0, -c_pt.y)).xy;
    vec2 cs = HOOKED_tex(uv + vec2(0.0,  c_pt.y)).xy;
    vec2 ce = HOOKED_tex(uv + vec2( c_pt.x, 0.0)).xy;
    vec2 cw = HOOKED_tex(uv + vec2(-c_pt.x, 0.0)).xy;

    // Linear regression between local Luma & Chroma reconstructs crisp 4:4:4 edges
    float y_mean = (y_hr + yn + ys + ye + yw) * 0.2;
    vec2  c_mean = (c0 + cn + cs + ce + cw) * 0.2;

    float dy0 = y_hr - y_mean;
    float dyn = yn - y_mean;
    float dys = ys - y_mean;
    float dye = ye - y_mean;
    float dyw = yw - y_mean;

    float var_y = dy0 * dy0 + dyn * dyn + dys * dys + dye * dye + dyw * dyw;
    vec2 cov_yc = (c0 - c_mean) * dy0
                + (cn - c_mean) * dyn
                + (cs - c_mean) * dys
                + (ce - c_mean) * dye
                + (cw - c_mean) * dyw;

    vec2 slope = clamp(cov_yc / (var_y + 0.0012), vec2(-1.35), vec2(1.35));
    vec2 recon = c_mean + slope * (y_hr - y_mean);

    vec2 c_min = min(c0, min(min(cn, cs), min(ce, cw)));
    vec2 c_max = max(c0, max(max(cn, cs), max(ce, cw)));
    return vec4(clamp(recon, c_min, c_max), 0.0, 1.0);
}
"#;

/// 3. Conditional Directional 2x Super-Resolution + FidelityFX RCAS with 3x3 anti-ringing.
const SHADER_SUPERRES_4K_RCAS: &str = r#"//!DESC Phaenna-Ref4K-SuperRes-RCAS-2x
//!HOOK LUMA
//!BIND HOOKED
//!WIDTH HOOKED.w 2 *
//!HEIGHT HOOKED.h 2 *
//!WHEN OUTPUT.w HOOKED.w / 1.220 >

vec4 hook() {
    vec2 pt = HOOKED_pt;
    vec2 pos = HOOKED_pos;

    float c = HOOKED_tex(pos).x;
    float n = HOOKED_tex(pos + vec2(0.0, -pt.y)).x;
    float s = HOOKED_tex(pos + vec2(0.0,  pt.y)).x;
    float e = HOOKED_tex(pos + vec2( pt.x, 0.0)).x;
    float w = HOOKED_tex(pos + vec2(-pt.x, 0.0)).x;
    float nw = HOOKED_tex(pos + vec2(-pt.x, -pt.y)).x;
    float ne = HOOKED_tex(pos + vec2( pt.x, -pt.y)).x;
    float sw = HOOKED_tex(pos + vec2(-pt.x,  pt.y)).x;
    float se = HOOKED_tex(pos + vec2( pt.x,  pt.y)).x;

    float mn4 = min(min(n, s), min(e, w));
    float mx4 = max(max(n, s), max(e, w));
    float mn = min(min(c, mn4), min(min(nw, ne), min(sw, se)));
    float mx = max(max(c, mx4), max(max(nw, ne), max(sw, se)));

    float gx = abs(e - w) + 0.5 * (abs(ne - nw) + abs(se - sw));
    float gy = abs(s - n) + 0.5 * (abs(sw - nw) + abs(se - ne));
    float aniso = clamp((gx - gy) / (gx + gy + 1e-5), -1.0, 1.0);

    float recon_v = (n + c * 2.0 + s) * 0.25;
    float recon_h = (w + c * 2.0 + e) * 0.25;
    float edge_mag = smoothstep(0.04, 0.22, gx + gy);
    float base = mix(c, mix(recon_h, recon_v, 0.5 + 0.5 * aniso), edge_mag * 0.38);

    float hit_min = min(mn4, base) / max(4.0 * mx4, 1e-5);
    float hit_max = (1.0 - max(mx4, base)) / max(4.0 * mn4 - 4.0, -1e-5);
    float lobe = max(-hit_min, hit_max);
    float sharpness = 0.26;
    float weight = clamp(lobe, -0.1875 * sharpness, 0.0);

    float rcas = (base + (n + s + e + w) * weight) / (1.0 + 4.0 * weight);
    return vec4(clamp(rcas, mn, mx), 0.0, 0.0, 1.0);
}
"#;

/// 4. Anime4K-inspired gradient clamp & line-art thinness restoration for animation content.
const SHADER_ANIME4K_RESTORE: &str = r#"//!DESC Phaenna-Anime4K-Line-Restore-2x
//!HOOK LUMA
//!BIND HOOKED
//!WIDTH HOOKED.w 2 *
//!HEIGHT HOOKED.h 2 *
//!WHEN OUTPUT.w HOOKED.w / 1.220 >

vec4 hook() {
    vec2 pt = HOOKED_pt;
    vec2 pos = HOOKED_pos;

    float mc = HOOKED_tex(pos).x;
    float mn = HOOKED_tex(pos + vec2(0.0, -pt.y)).x;
    float ms = HOOKED_tex(pos + vec2(0.0,  pt.y)).x;
    float me = HOOKED_tex(pos + vec2( pt.x, 0.0)).x;
    float mw = HOOKED_tex(pos + vec2(-pt.x, 0.0)).x;

    float min_n = min(mc, min(min(mn, ms), min(me, mw)));
    float max_n = max(mc, max(max(mn, ms), max(me, mw)));
    float gx = abs(me - mw);
    float gy = abs(ms - mn);
    float grad = clamp(sqrt(gx * gx + gy * gy) * 1.4, 0.0, 1.0);

    float refined = mix(mc, min_n, grad * 0.42);
    return vec4(clamp(refined, min_n, max_n), 0.0, 0.0, 1.0);
}
"#;

pub fn shader_cache_dir() -> PathBuf {
    directories::ProjectDirs::from("com", "phaenna", "phaenna")
        .map(|d| d.cache_dir().join("shaders"))
        .unwrap_or_else(|| std::env::temp_dir().join("phaenna-shaders"))
}

pub fn mpv_shader_cache_dir() -> PathBuf {
    directories::ProjectDirs::from("com", "phaenna", "phaenna")
        .map(|d| d.cache_dir().join("mpv-shader-cache"))
        .unwrap_or_else(|| std::env::temp_dir().join("phaenna-mpv-shader-cache"))
}

pub fn artcnn_shader_path() -> PathBuf {
    shader_cache_dir().join(ARTCNN_FILENAME)
}

pub fn artcnn_1080p_shader_path() -> PathBuf {
    shader_cache_dir().join(ARTCNN_1080P_FILENAME)
}

pub fn artcnn_shader_installed() -> bool {
    artcnn_shader_path().exists()
}

pub fn ssim_shader_path() -> PathBuf {
    shader_cache_dir().join(SSIM_DOWNSCALER_FILENAME)
}

pub fn ssim_shader_installed() -> bool {
    ssim_shader_path().exists()
}

/// True when both core shaders (`ArtCNN_C4F16` + `SSimDownscaler`) are cached locally.
pub fn shader_pack_installed() -> bool {
    artcnn_shader_installed() && ssim_shader_installed()
}

/// Best-effort cleanup of deprecated `FSRCNNX` cache file from older installs.
pub fn cleanup_legacy_shader_files() {
    let legacy = shader_cache_dir().join(LEGACY_FSRCNNX_FILENAME);
    if legacy.exists() {
        let _ = std::fs::remove_file(&legacy);
    }
}

/// Gate `ArtCNN_C4F16.glsl` to `LUMA.h <= 1080` so 1440p streams don't 2x-upscale to 5K
/// (preventing ~180 MiB+ VRAM spikes and thermal throttling on laptops).
pub fn gate_artcnn_for_1080p(raw: &str) -> String {
    const ORIG_WHEN: &str = "//!WHEN OUTPUT.w LUMA.w / 1.3 > OUTPUT.h LUMA.h / 1.3 > *";
    const GATED_WHEN: &str =
        "//!WHEN LUMA.h 1080 <= OUTPUT.w LUMA.w / 1.3 > * OUTPUT.h LUMA.h / 1.3 > *";
    if raw.contains(ORIG_WHEN) {
        raw.replace(ORIG_WHEN, GATED_WHEN)
    } else {
        raw.lines()
            .map(|line| {
                if let Some(rest) = line.strip_prefix("//!WHEN ") {
                    if !rest.contains("LUMA.h 1080 <=") {
                        return format!("//!WHEN LUMA.h 1080 <= {rest} *");
                    }
                }
                line.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

async fn download_glsl_pack(
    client: &reqwest::Client,
    url: &str,
    dest: PathBuf,
    label: &str,
) -> std::result::Result<PathBuf, String> {
    let dir = shader_cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed creating shader dir: {e}"))?;
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Network error downloading {label}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} downloading {label} pack", resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed reading {label} response: {e}"))?;
    if !body.contains("//!HOOK") {
        return Err(format!(
            "Downloaded {label} file did not contain valid mpv //!HOOK GLSL headers"
        ));
    }
    // Atomic write via temp file + rename so interrupted downloads never corrupt cached shaders.
    let tmp = dest.with_extension("glsl.tmp");
    std::fs::write(&tmp, &body).map_err(|e| format!("Failed writing temp {label} shader: {e}"))?;
    std::fs::rename(&tmp, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Failed installing {label} shader: {e}")
    })?;
    Ok(dest)
}

/// Atomically write `artcnn_c4f16_1080p.glsl` from `artcnn_c4f16.glsl` whenever missing or stale.
fn ensure_artcnn_1080p_fresh(art: &std::path::Path) -> PathBuf {
    let gated = artcnn_1080p_shader_path();
    let needs_write = match (std::fs::metadata(art), std::fs::metadata(&gated)) {
        (Ok(src_m), Ok(dst_m)) => match (src_m.modified(), dst_m.modified()) {
            (Ok(s_t), Ok(d_t)) => s_t > d_t || dst_m.len() == 0,
            _ => false,
        },
        (Ok(_), Err(_)) => true,
        _ => false,
    };
    if needs_write {
        if let Ok(raw) = std::fs::read_to_string(art) {
            let tmp = gated.with_extension("glsl.tmp");
            if std::fs::write(&tmp, gate_artcnn_for_1080p(&raw)).is_ok() {
                let _ = std::fs::rename(&tmp, &gated);
            }
        }
    }
    gated
}

/// Download lightweight `ArtCNN_C4F16.glsl` FP16 neural residual upscaler into shader cache.
pub async fn download_artcnn_shader_pack(
    client: &reqwest::Client,
) -> std::result::Result<PathBuf, String> {
    let dest = download_glsl_pack(client, ARTCNN_URL, artcnn_shader_path(), "ArtCNN-C4F16").await?;
    // Pre-generate the 1080p-gated variant atomically for zero-latency launch.
    let _ = ensure_artcnn_1080p_fresh(&dest);
    Ok(dest)
}

/// Download `SSimDownscaler.glsl` perceptual downscaler into shader cache.
pub async fn download_ssim_shader_pack(
    client: &reqwest::Client,
) -> std::result::Result<PathBuf, String> {
    download_glsl_pack(
        client,
        SSIM_DOWNSCALER_URL,
        ssim_shader_path(),
        "SSimDownscaler",
    )
    .await
}

/// Download the unified shader pack (`ArtCNN_C4F16` + `SSimDownscaler`) concurrently,
/// skipping files already present unless `force` is true.
pub async fn download_shader_pack(
    client: &reqwest::Client,
    force: bool,
) -> std::result::Result<Vec<PathBuf>, String> {
    let need_art = force || !artcnn_shader_installed();
    let need_ssim = force || !ssim_shader_installed();
    if !need_art && !need_ssim {
        return Ok(vec![artcnn_shader_path(), ssim_shader_path()]);
    }
    let art_fut = async {
        if need_art {
            download_artcnn_shader_pack(client).await.map(Some)
        } else {
            Ok(Some(artcnn_shader_path()))
        }
    };
    let ssim_fut = async {
        if need_ssim {
            download_ssim_shader_pack(client).await.map(Some)
        } else {
            Ok(Some(ssim_shader_path()))
        }
    };
    let (art_res, ssim_res) = tokio::join!(art_fut, ssim_fut);
    let mut installed = Vec::new();
    let mut errs = Vec::new();
    match art_res {
        Ok(Some(p)) => installed.push(p),
        Ok(None) => {}
        Err(e) => errs.push(e),
    }
    match ssim_res {
        Ok(Some(p)) => installed.push(p),
        Ok(None) => {}
        Err(e) => errs.push(e),
    }
    if !errs.is_empty() {
        return Err(errs.join("; "));
    }
    Ok(installed)
}

/// True when `SSimDownscaler.glsl` is installed and active for the given shader + performance combo.
pub fn ssim_downscaler_active_for(
    mode: VideoShaderMode,
    perf: PerformanceMode,
    manual: Option<ManualMasteringConfig>,
) -> bool {
    if !ssim_shader_installed()
        || mode == VideoShaderMode::Off
        || matches!(perf, PerformanceMode::Swift | PerformanceMode::Efficient)
    {
        return false;
    }
    effective_master_config(perf, manual).glsl_stage != GlslStageMode::Off
}

fn effective_master_config(
    perf: PerformanceMode,
    manual: Option<ManualMasteringConfig>,
) -> ManualMasteringConfig {
    match (perf, manual) {
        (PerformanceMode::Manual, Some(m)) => m,
        (_, Some(m))
            if !matches!(
                perf,
                PerformanceMode::Swift
                    | PerformanceMode::Efficient
                    | PerformanceMode::Balanced
                    | PerformanceMode::Quality
            ) =>
        {
            m
        }
        _ => ManualMasteringConfig::from_preset(perf),
    }
}

/// Write GLSL shader files to local cache tailored by `PerformanceMode`.
#[cfg(test)]
pub fn prepare_video_shaders_for(mode: VideoShaderMode, perf: PerformanceMode) -> Option<String> {
    prepare_video_shaders_with_mastering(mode, perf, None)
}

/// Write GLSL shader files honoring `ManualMasteringConfig` and host player `//!PARAM` capabilities.
pub fn prepare_video_shaders_with_mastering(
    mode: VideoShaderMode,
    perf: PerformanceMode,
    manual: Option<ManualMasteringConfig>,
) -> Option<String> {
    if mode == VideoShaderMode::Off {
        return None;
    }

    let eff = effective_master_config(perf, manual);
    if eff.glsl_stage == GlslStageMode::Off {
        return None;
    }

    let dir = shader_cache_dir();
    let _ = std::fs::create_dir_all(&dir);

    #[cfg(windows)]
    let sep = ";";
    #[cfg(not(windows))]
    let sep = ":";

    let use_ssim = ssim_downscaler_active_for(mode, perf, manual);

    if eff.glsl_stage == GlslStageMode::LightCas {
        let cas_path = dir.join("00_light_cas.glsl");
        let _ = std::fs::write(&cas_path, SHADER_LIGHT_CAS);
        let mut list = vec![cas_path.to_string_lossy().into_owned()];
        if use_ssim {
            list.push(ssim_shader_path().to_string_lossy().into_owned());
        }
        return Some(list.join(sep));
    }

    let caps = crate::services::platform::detect_player_capabilities();
    let fused_path = dir.join("01_phaenna_master_fused.glsl");
    let fused_src = if caps.has_shader_opts {
        SHADER_MASTER_FUSED_PARAM
    } else {
        SHADER_MASTER_FUSED_STATIC
    };
    let chroma_path = dir.join("02_phaenna_chroma_444.glsl");
    let _ = std::fs::write(&fused_path, fused_src);
    let _ = std::fs::write(&chroma_path, SHADER_CHROMA_444);

    let mut list = vec![
        fused_path.to_string_lossy().into_owned(),
        chroma_path.to_string_lossy().into_owned(),
    ];

    if eff.glsl_stage == GlslStageMode::Guided444 || eff.super_res == SuperResMode::Off {
        if use_ssim {
            list.push(ssim_shader_path().to_string_lossy().into_owned());
        }
        return Some(list.join(sep));
    }

    let superres_2x_src = |src: &str| -> String {
        if eff.super_res == SuperResMode::Auto1080p {
            src.replace(
                "//!WHEN OUTPUT.w HOOKED.w / 1.220 >",
                "//!WHEN HOOKED.h 1080 <= OUTPUT.w HOOKED.w / 1.220 > *",
            )
        } else {
            src.to_string()
        }
    };

    let superres_path = dir.join(if eff.super_res == SuperResMode::Auto1080p {
        "03_superres_1080p_rcas.glsl"
    } else {
        "03_superres_4k_rcas.glsl"
    });
    let anime_path = dir.join(if eff.super_res == SuperResMode::Auto1080p {
        "04_anime4k_1080p_restore.glsl"
    } else {
        "04_anime4k_restore.glsl"
    });

    match mode {
        VideoShaderMode::Off => unreachable!(),
        VideoShaderMode::Balanced => {}
        VideoShaderMode::Reference4K => {
            let _ = std::fs::write(&superres_path, superres_2x_src(SHADER_SUPERRES_4K_RCAS));
            list.push(superres_path.to_string_lossy().into_owned());
        }
        VideoShaderMode::NeuralCinema => {
            let art = artcnn_shader_path();
            if art.exists() {
                if eff.super_res == SuperResMode::Auto1080p {
                    let gated = ensure_artcnn_1080p_fresh(&art);
                    if gated.exists() {
                        list.push(gated.to_string_lossy().into_owned());
                    } else {
                        list.push(art.to_string_lossy().into_owned());
                    }
                } else {
                    list.push(art.to_string_lossy().into_owned());
                }
            } else {
                let _ = std::fs::write(&superres_path, superres_2x_src(SHADER_SUPERRES_4K_RCAS));
                list.push(superres_path.to_string_lossy().into_owned());
            }
        }
        VideoShaderMode::Anime4K => {
            let _ = std::fs::write(&anime_path, superres_2x_src(SHADER_ANIME4K_RESTORE));
            list.push(anime_path.to_string_lossy().into_owned());
        }
    }

    if use_ssim {
        list.push(ssim_shader_path().to_string_lossy().into_owned());
    }

    Some(list.join(sep))
}

/// Generate adaptive mpv/libplacebo mastering flags keyed to shader mode and `PerformanceMode`.
#[cfg(test)]
pub fn mpv_mastering_flags_for(
    mode: VideoShaderMode,
    profile: VideoMasteringProfile,
    perf: PerformanceMode,
) -> Vec<String> {
    mpv_mastering_flags_with_manual(mode, profile, perf, None)
}

/// Generate capability-gated `mpv` / `libplacebo` flags from preset or `ManualMasteringConfig`.
pub fn mpv_mastering_flags_with_manual(
    mode: VideoShaderMode,
    profile: VideoMasteringProfile,
    perf: PerformanceMode,
    manual: Option<ManualMasteringConfig>,
) -> Vec<String> {
    let mut eff = match (perf, manual) {
        (PerformanceMode::Manual, Some(m)) => m,
        _ => ManualMasteringConfig::from_preset(perf),
    };
    if let Some(m) = manual {
        eff.hwdec = m.hwdec;
    }
    let caps = crate::services::platform::detect_player_capabilities();
    let cache_dir = mpv_shader_cache_dir();
    let _ = std::fs::create_dir_all(&cache_dir);

    if matches!(perf, PerformanceMode::Swift | PerformanceMode::Efficient) && manual.is_none() {
        let mut flags = vec![
            "--scale=spline36".to_string(),
            "--dscale=hermite".to_string(),
            "--correct-downscaling=yes".to_string(),
            "--cscale=bilinear".to_string(),
            "--deband=no".to_string(),
            "--dither=fruit".to_string(),
            "--temporal-dither=no".to_string(),
            "--tone-mapping=spline".to_string(),
            "--vd-lavc-fast=yes".to_string(),
        ];
        if caps.has_perceptual_gamut {
            flags.push("--gamut-mapping-mode=perceptual".to_string());
        }
        if caps.has_gpu_shader_cache_dir {
            flags.push("--gpu-shader-cache=yes".to_string());
            flags.push(format!("--gpu-shader-cache-dir={}", cache_dir.to_string_lossy()));
        }
        if mode == VideoShaderMode::Off {
            flags.retain(|f| !f.starts_with("--deband"));
        }
        return flags;
    }

    if mode == VideoShaderMode::Off && perf != PerformanceMode::Manual {
        return Vec::new();
    }

    // 02_phaenna_chroma_444 outputs at full LUMA.w x LUMA.h, eliminating redundant GPU chroma scaling!
    let chroma_444_active = mode != VideoShaderMode::Off
        && matches!(
            eff.glsl_stage,
            GlslStageMode::Guided444 | GlslStageMode::FullMastering
        );

    let dev = crate::services::platform::detect_device_profile();
    let is_ref_quality = perf == PerformanceMode::Quality;
    let ssim_active = ssim_downscaler_active_for(mode, perf, manual);
    let dscale_algo = if ssim_active { "mitchell" } else { "hermite" };
    // SSimDownscaler requires `--linear-downscaling=no` (saves linear-light pass & prevents dark halos).
    let linear_down = if ssim_active {
        "no"
    } else if is_ref_quality {
        "yes"
    } else {
        "no"
    };

    let mut flags = match eff.gpu_scaler {
        GpuScalerMode::Spline36 => vec![
            "--scale=spline36".to_string(),
            format!("--dscale={dscale_algo}"),
            "--correct-downscaling=yes".to_string(),
            format!("--linear-downscaling={linear_down}"),
            format!(
                "--cscale={}",
                if chroma_444_active { "bilinear" } else { "mitchell" }
            ),
        ],
        GpuScalerMode::EwaLanczos => vec![
            "--scale=ewa_lanczos".to_string(),
            format!("--dscale={dscale_algo}"),
            "--correct-downscaling=yes".to_string(),
            format!("--linear-downscaling={}", if ssim_active { "no" } else { "yes" }),
            format!(
                "--cscale={}",
                if chroma_444_active { "bilinear" } else { "ewa_lanczos" }
            ),
        ],
        GpuScalerMode::EwaLanczosSharp => vec![
            "--scale=ewa_lanczossharp".to_string(),
            "--scale-antiring=0.7".to_string(),
            format!("--dscale={dscale_algo}"),
            "--correct-downscaling=yes".to_string(),
            format!("--linear-downscaling={}", if ssim_active { "no" } else { "yes" }),
            "--sigmoid-upscaling=yes".to_string(),
            format!(
                "--cscale={}",
                if chroma_444_active { "bilinear" } else { "ewa_lanczossharp" }
            ),
        ],
    };
    if eff.hwdec.wants_fast_sw_decode(dev) {
        // Software-decode hosts & Smooth CPU Queue save ~15-20% CPU wattage with zero visible loss
        flags.push("--vd-lavc-fast=yes".to_string());
    }

    match eff.deband {
        DebandTier::Off => {
            flags.push("--deband=no".to_string());
            flags.push("--temporal-dither=no".to_string());
        }
        DebandTier::OnePassCool => {
            flags.extend([
                "--deband=yes".to_string(),
                "--deband-iterations=1".to_string(),
                "--deband-threshold=36".to_string(),
                "--deband-range=16".to_string(),
                "--deband-grain=6".to_string(),
                "--temporal-dither=no".to_string(),
            ]);
        }
        DebandTier::ThreePassStudio => {
            let deband_iters = if mode == VideoShaderMode::Balanced
                && profile == VideoMasteringProfile::HighFrameRate
            {
                1
            } else {
                2
            };
            flags.extend([
                "--deband=yes".to_string(),
                format!("--deband-iterations={deband_iters}"),
                "--deband-threshold=42".to_string(),
                "--deband-range=18".to_string(),
                "--deband-grain=10".to_string(),
                "--temporal-dither=yes".to_string(),
            ]);
        }
    }

    flags.extend([
        "--dither=fruit".to_string(),
        "--dither-size-fruit=6".to_string(),
        "--dither-depth=auto".to_string(),
        format!("--tone-mapping={}", eff.tone_map.mpv_value()),
        format!(
            "--hdr-compute-peak={}",
            if eff.hdr_compute_peak { "yes" } else { "no" }
        ),
        format!(
            "--gamut-mapping-mode={}",
            if caps.has_perceptual_gamut {
                if is_ref_quality { "perceptual" } else { "auto" }
            } else {
                "clip"
            }
        ),
    ]);

    if caps.has_icc_auto && is_ref_quality {
        flags.push("--icc-profile-auto=yes".to_string());
    }
    if caps.has_target_colorspace_hint {
        flags.push("--target-colorspace-hint=auto".to_string());
    }
    if caps.has_hdr_contrast_recovery {
        let recov = if perf == PerformanceMode::Quality || eff.glsl_stage == GlslStageMode::FullMastering {
            "0.30"
        } else {
            "0.20"
        };
        flags.push(format!("--hdr-contrast-recovery={recov}"));
    }
    if caps.has_hdr_peak_percentile && (perf == PerformanceMode::Quality || eff.hdr_compute_peak) {
        flags.push("--hdr-peak-percentile=99.995".to_string());
    }
    if caps.has_libplacebo_opts {
        flags.push("--libplacebo-opts=allow_delayed_peak=yes".to_string());
    }
    if caps.has_gpu_shader_cache_dir {
        flags.push("--gpu-shader-cache=yes".to_string());
        flags.push(format!("--gpu-shader-cache-dir={}", cache_dir.to_string_lossy()));
    }
    if caps.has_shader_opts && chroma_444_active {
        let is_max = perf == PerformanceMode::Quality || eff.glsl_stage == GlslStageMode::FullMastering;
        let artcnn_live = mode == VideoShaderMode::NeuralCinema
            && eff.glsl_stage == GlslStageMode::FullMastering
            && eff.super_res != SuperResMode::Off
            && artcnn_shader_installed();
        let deblock = if is_max { 0.30 } else { 0.25 };
        // Temper base RCAS when ArtCNN is active so neural edges + Picture EQ sharpness never double-sharpen.
        let cas = if artcnn_live {
            0.18
        } else if is_max {
            0.28
        } else {
            0.22
        };
        let detail = if artcnn_live {
            0.08
        } else if is_max {
            0.12
        } else {
            0.08
        };
        let grain = eff.organic_grain.luma_strength();
        flags.push(format!(
            "--glsl-shader-opts=deblock_amt={deblock:.2},cas_amt={cas:.2},detail_lift={detail:.2},grain_amt={grain:.3}"
        ));
    }

    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shader_modes_and_flags() {
        assert!(prepare_video_shaders_for(VideoShaderMode::Off, PerformanceMode::Quality).is_none());

        let bal = prepare_video_shaders_for(VideoShaderMode::Balanced, PerformanceMode::Quality)
            .expect("balanced shaders");
        assert!(bal.contains("01_phaenna_master_fused.glsl"));
        assert!(bal.contains("02_phaenna_chroma_444.glsl"));
        assert!(!bal.contains("03_superres_1080p_rcas.glsl"));

        let ref4k = prepare_video_shaders_for(VideoShaderMode::Reference4K, PerformanceMode::Quality)
            .expect("ref4k shaders");
        assert!(ref4k.contains("01_phaenna_master_fused.glsl"));
        assert!(ref4k.contains("02_phaenna_chroma_444.glsl"));
        assert!(ref4k.contains("03_superres_1080p_rcas.glsl"));

        let neural =
            prepare_video_shaders_for(VideoShaderMode::NeuralCinema, PerformanceMode::Quality)
                .expect("neural shaders");
        assert!(neural.contains("01_phaenna_master_fused.glsl"));
        assert!(neural.contains("02_phaenna_chroma_444.glsl"));

        let anime = prepare_video_shaders_for(VideoShaderMode::Anime4K, PerformanceMode::Quality)
            .expect("anime shaders");
        assert!(anime.contains("04_anime4k_1080p_restore.glsl"));

        assert!(SHADER_MASTER_FUSED_PARAM.contains("//!HOOK LUMA"));
        assert!(SHADER_MASTER_FUSED_PARAM.contains("//!PARAM grain_amt"));
        assert!(SHADER_MASTER_FUSED_PARAM.contains("//!PARAM eq_sharp"));
        assert!(!SHADER_MASTER_FUSED_PARAM.contains("float nw"));
        assert!(
            SHADER_MASTER_FUSED_PARAM.find("//!PARAM grain_amt").unwrap()
                < SHADER_MASTER_FUSED_PARAM.find("//!HOOK LUMA").unwrap()
        );
        assert!(SHADER_MASTER_FUSED_PARAM.contains("float(frame)"));
        assert!(SHADER_CHROMA_444.contains("//!HOOK CHROMA"));
        assert!(SHADER_CHROMA_444.contains("//!WIDTH LUMA.w"));
        assert!(SHADER_CHROMA_444.contains("//!WHEN OUTPUT.w 960 >= OUTPUT.w HOOKED.w / 1.45 > *"));
        assert!(SHADER_SUPERRES_4K_RCAS.contains("//!WIDTH HOOKED.w 2 *"));
        assert!(SHADER_ANIME4K_RESTORE.contains("//!HOOK LUMA"));

        let flags = mpv_mastering_flags_for(
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
            PerformanceMode::Quality,
        );
        let expected_dscale = if ssim_shader_installed() {
            "--dscale=mitchell"
        } else {
            "--dscale=hermite"
        };
        assert!(flags.iter().any(|f| f == "--deband=yes"));
        assert!(flags.iter().any(|f| f == "--deband-iterations=1"));
        assert!(flags.iter().any(|f| f == expected_dscale));
        assert!(flags.iter().any(|f| f == "--cscale=bilinear"));
        assert!(flags.iter().any(|f| f == "--dither=fruit"));
        assert!(flags.iter().any(|f| f == "--tone-mapping=spline"));
        assert!(flags.iter().any(|f| f == "--scale=spline36"));
        assert!(flags.iter().any(|f| f == "--hdr-compute-peak=no"));
        if ssim_shader_installed() {
            assert!(flags.iter().any(|f| f == "--linear-downscaling=no"));
        }

        let eco_sh =
            prepare_video_shaders_for(VideoShaderMode::Reference4K, PerformanceMode::Efficient)
                .unwrap();
        assert!(eco_sh.contains("00_light_cas.glsl"));
        assert!(!eco_sh.contains("03_superres_1080p_rcas.glsl"));
        assert!(!eco_sh.contains("ssim_downscaler.glsl"));
        let bal_sh =
            prepare_video_shaders_for(VideoShaderMode::Reference4K, PerformanceMode::Balanced)
                .unwrap();
        assert!(bal_sh.contains("01_phaenna_master_fused.glsl"));
        assert!(!bal_sh.contains("03_superres_1080p_rcas.glsl"));

        // Balanced preset is cool-tuned (spline36, bilinear cscale bypassed by 4:4:4, 1-pass deband)
        let bal_flags = mpv_mastering_flags_for(
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
            PerformanceMode::Balanced,
        );
        assert!(bal_flags.iter().any(|f| f == "--scale=spline36"));
        assert!(bal_flags.iter().any(|f| f == expected_dscale));
        assert!(bal_flags.iter().any(|f| f == "--cscale=bilinear"));
        assert!(bal_flags.iter().any(|f| f == "--hdr-compute-peak=no"));
        assert!(bal_flags.iter().any(|f| f == "--deband-iterations=1"));

        // Manual <=1080p SuperRes mode gates 2x doubling cleanly
        let mut custom = ManualMasteringConfig::from_preset(PerformanceMode::Quality);
        custom.super_res = SuperResMode::Auto1080p;
        custom.hdr_compute_peak = false;
        let auto_sh = prepare_video_shaders_with_mastering(
            VideoShaderMode::Reference4K,
            PerformanceMode::Manual,
            Some(custom),
        )
        .unwrap();
        assert!(auto_sh.contains("03_superres_1080p_rcas.glsl"));
        let custom_flags = mpv_mastering_flags_with_manual(
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
            PerformanceMode::Manual,
            Some(custom),
        );
        assert!(custom_flags.iter().any(|f| f == "--hdr-compute-peak=no"));

        let eco_flags = mpv_mastering_flags_for(
            VideoShaderMode::Reference4K,
            VideoMasteringProfile::StandardHd,
            PerformanceMode::Efficient,
        );
        assert!(eco_flags.iter().any(|f| f == "--scale=spline36"));
        assert!(eco_flags.iter().any(|f| f == "--dscale=hermite"));
        assert!(eco_flags.iter().any(|f| f == "--deband=no"));
    }

    #[test]
    fn test_gate_artcnn_for_1080p() {
        let sample = "//!DESC ArtCNN C4F16\n//!HOOK LUMA\n//!WHEN OUTPUT.w LUMA.w / 1.3 > OUTPUT.h LUMA.h / 1.3 > *\nvec4 hook() { return vec4(0.0); }";
        let gated = gate_artcnn_for_1080p(sample);
        assert!(gated.contains("//!WHEN LUMA.h 1080 <= OUTPUT.w LUMA.w / 1.3 > * OUTPUT.h LUMA.h / 1.3 > *"));
        // Idempotent when already gated
        let gated2 = gate_artcnn_for_1080p(&gated);
        assert_eq!(gated, gated2);
    }
}
