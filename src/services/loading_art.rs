//! 19-Plate Bespoke Anime Fine-Art Exhibition Generator for `mpv` `overlay-add` OSD loading &
//! buffering screens.
//!
//! Each of the 19 curated plates (spanning *Tokyo Ghoul*, *Hunter x Hunter*, *Blue Lock*,
//! *Death Note*, and *Serial Experiments Lain*) is baked once into `portraits_v3/plate_0.bgra`
//! .. `plate_18.bgra` at its own custom `(plate_w, plate_h)` dimensions in premultiplied-alpha
//! BGRA, using a bespoke character-authentic frame/edge engine:
//! - `StitchedSlash` (Juuzou Sumi), `VerticalDrop` (Illumi Falling), `WatercolorBleed`
//!   (Juuzou Impasto / Young Jump / Lain Pastel), `SwissMonograph` (Illumi Turtleneck),
//!   `MangaInkSplatter` (Kaneki Hatching), `EgoistPolygon` (Nagi Blue Lock),
//!   `FilmStrip35mm` (Feitan Corridor), `ArcanaPlayingCard` (Hisoka Tower),
//!   `NeedlePinned` (Illumi Needles), `BaroqueGilded` (Chrollo Throne),
//!   `GrimoireEmber` (Feitan Grimoire), `NoirAlleyManga` (Feitan Noir),
//!   `VoidThreadDissolve` (Kaneki Threads), `GothicLancetArch` (Misa & Rem),
//!   `WatercolorDeckle` (L Lawliet), `CurvedCrtTube` (Lain NAVI), and
//!   `ChromaticGlitchCrt` (Lain Protocol 7).

use image::{imageops, DynamicImage, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameStyle {
    StitchedSlash,
    VerticalDrop,
    WatercolorBleed,
    SwissMonograph,
    MangaInkSplatter,
    EgoistPolygon,
    FilmStrip35mm,
    ArcanaPlayingCard,
    NeedlePinned,
    BaroqueGilded,
    GrimoireEmber,
    NoirAlleyManga,
    VoidThreadDissolve,
    GothicLancetArch,
    WatercolorDeckle,
    CurvedCrtTube,
    ChromaticGlitchCrt,
}

#[derive(Clone, Copy)]
struct PlateSpec {
    bytes: &'static [u8],
    plate_w: u32,
    plate_h: u32,
    accent_rgb: [u8; 3],
    accent2_rgb: [u8; 3],
    bg_rgb: [u8; 3],
    frame: FrameStyle,
    focal_x: f32,
    focal_y: f32,
    zoom: f32,
    paper_soften: bool,
    uncropped_wide: bool,
}

const PLATE_SPECS: [PlateSpec; 19] = [
    // 0: Plate I — Juuzou Suzuya (Black Hair Sumi Ink) · Tokyo Ghoul:re
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_0.jpg"),
        plate_w: 480,
        plate_h: 540,
        accent_rgb: [225, 29, 72],
        accent2_rgb: [244, 240, 238],
        bg_rgb: [13, 10, 12],
        frame: FrameStyle::StitchedSlash,
        focal_x: 0.50,
        focal_y: 0.50,
        zoom: 1.00,
        paper_soften: true,
        uncropped_wide: false,
    },
    // 1: Plate II — Illumi Zoldyck (Falling Upside-Down) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_1.jpg"),
        plate_w: 480,
        plate_h: 560,
        accent_rgb: [45, 212, 191],
        accent2_rgb: [204, 251, 241],
        bg_rgb: [8, 14, 16],
        frame: FrameStyle::VerticalDrop,
        focal_x: 0.50,
        focal_y: 0.68,
        zoom: 1.00,
        paper_soften: true,
        uncropped_wide: false,
    },
    // 2: Plate III — Juuzou Suzuya (Painterly Impasto) · Tokyo Ghoul:re
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_2.jpg"),
        plate_w: 500,
        plate_h: 560,
        accent_rgb: [251, 113, 133],
        accent2_rgb: [203, 213, 225],
        bg_rgb: [16, 11, 14],
        frame: FrameStyle::WatercolorBleed,
        focal_x: 0.50,
        focal_y: 0.44,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 3: Plate IV — Illumi Zoldyck (Black Turtleneck Ink) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_3.jpg"),
        plate_w: 470,
        plate_h: 550,
        accent_rgb: [203, 213, 225],
        accent2_rgb: [148, 163, 184],
        bg_rgb: [11, 12, 15],
        frame: FrameStyle::SwissMonograph,
        focal_x: 0.50,
        focal_y: 0.24,
        zoom: 1.00,
        paper_soften: true,
        uncropped_wide: false,
    },
    // 4: Plate V — Ken Kaneki (Monochrome Hatching) · Tokyo Ghoul
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_4.jpg"),
        plate_w: 490,
        plate_h: 530,
        accent_rgb: [240, 240, 242],
        accent2_rgb: [225, 29, 72],
        bg_rgb: [10, 10, 12],
        frame: FrameStyle::MangaInkSplatter,
        focal_x: 0.50,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 5: Plate VI — Nagi Seishiro (Glowing Eyes) · Blue Lock
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_5.jpg"),
        plate_w: 490,
        plate_h: 510,
        accent_rgb: [96, 165, 250],
        accent2_rgb: [240, 249, 255],
        bg_rgb: [8, 11, 18],
        frame: FrameStyle::EgoistPolygon,
        focal_x: 0.50,
        focal_y: 0.50,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 6: Plate VII — Feitan Portor (Straitjacket Corridor) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_6.jpg"),
        plate_w: 610,
        plate_h: 430,
        accent_rgb: [214, 194, 143],
        accent2_rgb: [158, 139, 96],
        bg_rgb: [15, 13, 9],
        frame: FrameStyle::FilmStrip35mm,
        focal_x: 0.46,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: true,
    },
    // 7: Plate VIII — Hisoka Morow (Moonlit Tower) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_7.jpg"),
        plate_w: 600,
        plate_h: 400,
        accent_rgb: [96, 165, 250],
        accent2_rgb: [232, 121, 249],
        bg_rgb: [8, 12, 21],
        frame: FrameStyle::ArcanaPlayingCard,
        focal_x: 0.50,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: true,
    },
    // 8: Plate IX — Illumi Zoldyck (Silver Needles) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_8.jpg"),
        plate_w: 480,
        plate_h: 550,
        accent_rgb: [165, 180, 252],
        accent2_rgb: [226, 232, 240],
        bg_rgb: [10, 11, 17],
        frame: FrameStyle::NeedlePinned,
        focal_x: 0.50,
        focal_y: 0.26,
        zoom: 1.00,
        paper_soften: true,
        uncropped_wide: false,
    },
    // 9: Plate X — Chrollo Lucilfer (Obsidian Throne) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_9.jpg"),
        plate_w: 660,
        plate_h: 390,
        accent_rgb: [245, 158, 11],
        accent2_rgb: [253, 224, 158],
        bg_rgb: [16, 12, 7],
        frame: FrameStyle::BaroqueGilded,
        focal_x: 0.50,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: true,
    },
    // 10: Plate XI — Feitan Portor (Crimson Grimoire) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_10.jpg"),
        plate_w: 480,
        plate_h: 550,
        accent_rgb: [239, 68, 68],
        accent2_rgb: [245, 158, 11],
        bg_rgb: [17, 9, 9],
        frame: FrameStyle::GrimoireEmber,
        focal_x: 0.48,
        focal_y: 0.36,
        zoom: 1.00,
        paper_soften: true,
        uncropped_wide: false,
    },
    // 11: Plate XII — Feitan Portor (Noir Charcoal Sketch) · Hunter x Hunter
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_11.jpg"),
        plate_w: 480,
        plate_h: 540,
        accent_rgb: [148, 163, 184],
        accent2_rgb: [241, 245, 249],
        bg_rgb: [12, 13, 15],
        frame: FrameStyle::NoirAlleyManga,
        focal_x: 0.50,
        focal_y: 0.38,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 12: Plate XIII — Juuzou Suzuya (Young Jump Watercolor) · Tokyo Ghoul:re
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_12.jpg"),
        plate_w: 500,
        plate_h: 560,
        accent_rgb: [244, 63, 94],
        accent2_rgb: [184, 169, 201],
        bg_rgb: [16, 10, 13],
        frame: FrameStyle::WatercolorBleed,
        focal_x: 0.58,
        focal_y: 0.36,
        zoom: 1.24,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 13: Plate XIV — Ken Kaneki / Haise (Obsidian Threads) · Tokyo Ghoul
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_13.jpg"),
        plate_w: 680,
        plate_h: 400,
        accent_rgb: [248, 250, 252],
        accent2_rgb: [148, 163, 184],
        bg_rgb: [5, 5, 7],
        frame: FrameStyle::VoidThreadDissolve,
        focal_x: 0.50,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: true,
    },
    // 14: Plate XV — Misa Amane & Rem (Gothic Arch & Scythe) · Death Note
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_14.jpg"),
        plate_w: 490,
        plate_h: 580,
        accent_rgb: [212, 180, 131],
        accent2_rgb: [190, 18, 60],
        bg_rgb: [10, 9, 11],
        frame: FrameStyle::GothicLancetArch,
        focal_x: 0.50,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 15: Plate XVI — L Lawliet (Indigo Watercolor Detective) · Death Note
    // Slight focal zoom (1.14x, focal_x=0.46, focal_y=0.54) cleanly crops out top-right watermark.
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_15.jpg"),
        plate_w: 480,
        plate_h: 560,
        accent_rgb: [124, 150, 184],
        accent2_rgb: [248, 250, 252],
        bg_rgb: [8, 10, 15],
        frame: FrameStyle::WatercolorDeckle,
        focal_x: 0.46,
        focal_y: 0.54,
        zoom: 1.14,
        paper_soften: false,
        uncropped_wide: false,
    },
    // 16: Plate XVII — Lain Iwakura (Fisheye Wired Rig) · Serial Experiments Lain
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_16.jpg"),
        plate_w: 580,
        plate_h: 450,
        accent_rgb: [232, 168, 96],
        accent2_rgb: [245, 230, 204],
        bg_rgb: [13, 10, 7],
        frame: FrameStyle::CurvedCrtTube,
        focal_x: 0.50,
        focal_y: 0.50,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: true,
    },
    // 17: Plate XVIII — Lain Iwakura (Ethereal Pastel Gouache) · Serial Experiments Lain
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_17.jpg"),
        plate_w: 480,
        plate_h: 560,
        accent_rgb: [201, 169, 152],
        accent2_rgb: [237, 228, 216],
        bg_rgb: [18, 16, 14],
        frame: FrameStyle::WatercolorBleed,
        focal_x: 0.50,
        focal_y: 0.48,
        zoom: 1.00,
        paper_soften: true,
        uncropped_wide: false,
    },
    // 18: Plate XIX — Lain Iwakura (Cyber CRT Chromatic Shadow) · Serial Experiments Lain
    PlateSpec {
        bytes: include_bytes!("../../assets/loading/plate_18.jpg"),
        plate_w: 500,
        plate_h: 500,
        accent_rgb: [34, 211, 238],
        accent2_rgb: [244, 63, 94],
        bg_rgb: [6, 7, 16],
        frame: FrameStyle::ChromaticGlitchCrt,
        focal_x: 0.50,
        focal_y: 0.50,
        zoom: 1.00,
        paper_soften: false,
        uncropped_wide: false,
    },
];

/// Total number of bundled bespoke loading plates.
pub const LOADING_ART_COUNT: usize = PLATE_SPECS.len();

/// Returns the `(width, height)` in pixels of the baked BGRA plate for `idx`.
#[allow(dead_code)]
pub fn plate_dimensions(idx: usize) -> (u32, u32) {
    let spec = &PLATE_SPECS[idx % PLATE_SPECS.len()];
    (spec.plate_w, spec.plate_h)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LoadingDeckState {
    remaining: Vec<usize>,
    last_shown: Option<usize>,
    #[serde(default)]
    deck_size: usize,
}

static DECK_LOCK: Mutex<Option<LoadingDeckState>> = Mutex::new(None);

fn deck_state_path() -> PathBuf {
    crate::config::Config::cache_dir()
        .map(|d| d.join("loading").join("deck_state.json"))
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("phaenna-loading")
                .join("deck_state.json")
        })
}

fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn build_shuffled_deck(count: usize, last_shown: Option<usize>, seed: u64) -> Vec<usize> {
    let mut deck: Vec<usize> = (0..count).collect();
    if count <= 1 {
        return deck;
    }
    let mut rng = seed ^ 0xA5A5_5A5A_1234_5678;
    for i in (1..deck.len()).rev() {
        let j = (splitmix64_next(&mut rng) as usize) % (i + 1);
        deck.swap(i, j);
    }
    if let Some(prev) = last_shown {
        if deck.last().copied() == Some(prev) {
            let swap_idx = (splitmix64_next(&mut rng) as usize) % (deck.len() - 1);
            let last_idx = deck.len() - 1;
            deck.swap(swap_idx, last_idx);
        }
    }
    deck
}

fn step_deck(st: &mut LoadingDeckState, count: usize, seed: u64) -> usize {
    if count == 0 {
        return 0;
    }
    if st.deck_size != count {
        st.remaining.clear();
        st.last_shown = None;
        st.deck_size = count;
    }

    let mut seen = vec![false; count];
    st.remaining.retain(|&idx| {
        if idx < count && !seen[idx] {
            seen[idx] = true;
            true
        } else {
            false
        }
    });

    if st.remaining.is_empty() {
        st.remaining = build_shuffled_deck(count, st.last_shown, seed);
    }
    let next = st.remaining.pop().unwrap_or(0);
    st.last_shown = Some(next);
    next
}

#[allow(dead_code)]
fn draw_from_deck_file(path: &Path, count: usize, seed: u64) -> usize {
    let mut st: LoadingDeckState = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let next = step_deck(&mut st, count, seed);

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(&st) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
    next
}

/// Returns the next loading plate index (`0..19`) from a persisted Fisher-Yates no-repeat bag.
pub fn next_loading_variant_index() -> usize {
    let mut guard = DECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = deck_state_path();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5EED_CAFE)
        ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B1);

    let st = guard.get_or_insert_with(|| {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    });

    let next = step_deck(st, LOADING_ART_COUNT, seed);

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(st) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
    next
}

/// Ensures all 19 bespoke premultiplied-alpha BGRA plates exist in cache
/// (`portraits_v3/plate_0.bgra` .. `plate_18.bgra`) and returns their directory for `mpv`.
pub fn ensure_loading_art_pack() -> Option<PathBuf> {
    let loading_root = crate::config::Config::cache_dir()
        .map(|d| d.join("loading"))
        .unwrap_or_else(|_| std::env::temp_dir().join("phaenna-loading"));
    let dir = loading_root.join("portraits_v3");
    std::fs::create_dir_all(&dir).ok()?;

    // Prune obsolete legacy Y2K loading art caches (~9-23 MB) on upgrade.
    for legacy in ["portraits_v1", "portraits_v2"] {
        let old = loading_root.join(legacy);
        if old.is_dir() {
            let _ = std::fs::remove_dir_all(&old);
        }
    }

    for (idx, spec) in PLATE_SPECS.iter().enumerate() {
        let expected_bytes = (spec.plate_w * spec.plate_h * 4) as u64;
        let out_path = dir.join(format!("plate_{idx}.bgra"));
        let already_valid = std::fs::metadata(&out_path)
            .map(|m| m.is_file() && m.len() == expected_bytes)
            .unwrap_or(false);
        if already_valid {
            continue;
        }

        let plate = render_bespoke_plate(idx, spec)?;
        let mut bgra = Vec::with_capacity(expected_bytes as usize);
        for px in plate.pixels() {
            let a = px[3] as u16;
            let pb = ((px[2] as u16 * a + 127) / 255) as u8;
            let pg = ((px[1] as u16 * a + 127) / 255) as u8;
            let pr = ((px[0] as u16 * a + 127) / 255) as u8;
            bgra.push(pb);
            bgra.push(pg);
            bgra.push(pr);
            bgra.push(px[3]);
        }

        let tmp_path = dir.join(format!("plate_{idx}.bgra.tmp"));
        std::fs::write(&tmp_path, &bgra).ok()?;
        let _ = std::fs::rename(&tmp_path, &out_path);
    }

    Some(dir)
}

fn render_bespoke_plate(idx: usize, spec: &PlateSpec) -> Option<RgbaImage> {
    let src = image::load_from_memory(spec.bytes).ok()?;
    let plate = match spec.frame {
        FrameStyle::StitchedSlash => bake_stitched_slash(idx, &src, spec),
        FrameStyle::VerticalDrop => bake_vertical_drop(idx, &src, spec),
        FrameStyle::WatercolorBleed => bake_watercolor_bleed(idx, &src, spec),
        FrameStyle::SwissMonograph => bake_swiss_monograph(idx, &src, spec),
        FrameStyle::MangaInkSplatter => bake_manga_ink_splatter(idx, &src, spec),
        FrameStyle::EgoistPolygon => bake_egoist_polygon(idx, &src, spec),
        FrameStyle::FilmStrip35mm => bake_film_strip_35mm(idx, &src, spec),
        FrameStyle::ArcanaPlayingCard => bake_arcana_playing_card(idx, &src, spec),
        FrameStyle::NeedlePinned => bake_needle_pinned(idx, &src, spec),
        FrameStyle::BaroqueGilded => bake_baroque_gilded(idx, &src, spec),
        FrameStyle::GrimoireEmber => bake_grimoire_ember(idx, &src, spec),
        FrameStyle::NoirAlleyManga => bake_noir_alley_manga(idx, &src, spec),
        FrameStyle::VoidThreadDissolve => bake_void_thread_dissolve(idx, &src, spec),
        FrameStyle::GothicLancetArch => bake_gothic_lancet_arch(idx, &src, spec),
        FrameStyle::WatercolorDeckle => bake_watercolor_deckle(idx, &src, spec),
        FrameStyle::CurvedCrtTube => bake_curved_crt_tube(idx, &src, spec),
        FrameStyle::ChromaticGlitchCrt => bake_chromatic_glitch_crt(idx, &src, spec),
    };
    Some(plate)
}

// =============================================================================
// Shared Sampling & Fine-Art Surface Helpers
// =============================================================================

fn crop_focal_aspect(
    src: &DynamicImage,
    target_w: u32,
    target_h: u32,
    focal_x: f32,
    focal_y: f32,
    zoom: f32,
) -> DynamicImage {
    let sw = src.width().max(1) as f32;
    let sh = src.height().max(1) as f32;
    let target_aspect = target_w as f32 / target_h as f32;
    let src_aspect = sw / sh;

    let (base_cw, base_ch) = if src_aspect > target_aspect {
        (sh * target_aspect, sh)
    } else {
        (sw, sw / target_aspect)
    };

    let z = zoom.max(1.0);
    let cw = (base_cw / z).clamp(1.0, sw);
    let ch = (base_ch / z).clamp(1.0, sh);

    let cx = focal_x.clamp(0.0, 1.0) * sw;
    let cy = focal_y.clamp(0.0, 1.0) * sh;

    let x0 = (cx - cw * 0.5).clamp(0.0, (sw - cw).max(0.0)).round() as u32;
    let y0 = (cy - ch * 0.5).clamp(0.0, (sh - ch).max(0.0)).round() as u32;
    let crop_w = (cw.round() as u32).clamp(1, src.width().saturating_sub(x0).max(1));
    let crop_h = (ch.round() as u32).clamp(1, src.height().saturating_sub(y0).max(1));

    src.crop_imm(x0, y0, crop_w, crop_h)
}

fn prepare_art_surface(
    src: &DynamicImage,
    w: u32,
    h: u32,
    idx: usize,
    spec: &PlateSpec,
    scan_strength: f32,
) -> RgbaImage {
    let mut img = if spec.uncropped_wide {
        // Fit full uncropped width/height without chopping off edges
        let sw = src.width().max(1) as f32;
        let sh = src.height().max(1) as f32;
        let scale = (w as f32 / sw).max(h as f32 / sh);
        let rw = (sw * scale).round().max(w as f32) as u32;
        let rh = (sh * scale).round().max(h as f32) as u32;
        let resized = src.resize_exact(rw, rh, imageops::FilterType::Lanczos3);
        let x0 = rw.saturating_sub(w) / 2;
        let y0 = rh.saturating_sub(h) / 2;
        resized.crop_imm(x0, y0, w, h).to_rgba8()
    } else {
        crop_focal_aspect(src, w, h, spec.focal_x, spec.focal_y, spec.zoom)
            .resize_exact(w, h, imageops::FilterType::Lanczos3)
            .to_rgba8()
    };

    let bg = spec.bg_rgb;
    let wf = w as f32;
    let hf = h as f32;

    for y in 0..h {
        let ny = ((y as f32 + 0.5) / hf) * 2.0 - 1.0;
        let scan_mul = if y % 3 == 0 { 1.0 - scan_strength } else { 1.0 };
        for x in 0..w {
            let nx = ((x as f32 + 0.5) / wf) * 2.0 - 1.0;
            let px = img.get_pixel_mut(x, y);
            let mut r = px[0] as f32;
            let mut g = px[1] as f32;
            let mut b = px[2] as f32;

            if spec.paper_soften {
                r = compress_alabaster(r, 234.0);
                g = compress_alabaster(g, 231.0);
                b = compress_alabaster(b, 225.0);
            }

            let r2 = (nx * nx * 0.88 + ny * ny * 0.94).clamp(0.0, 2.0);
            let edge = ((r2 - 0.36).max(0.0) / 1.46).clamp(0.0, 1.0);
            let vig_strength = if spec.paper_soften { 0.25 } else { 0.12 };
            let vig = 1.0 - vig_strength * edge * edge;
            if spec.paper_soften {
                let tint_mix = 0.16 * edge * edge;
                r = r * vig * (1.0 - tint_mix) + bg[0] as f32 * tint_mix;
                g = g * vig * (1.0 - tint_mix) + bg[1] as f32 * tint_mix;
                b = b * vig * (1.0 - tint_mix) + bg[2] as f32 * tint_mix;
            } else {
                r *= vig;
                g *= vig;
                b *= vig;
            }

            let grain = deterministic_grain(x, y, idx);
            px[0] = (r * scan_mul + grain).clamp(0.0, 255.0).round() as u8;
            px[1] = (g * scan_mul + grain).clamp(0.0, 255.0).round() as u8;
            px[2] = (b * scan_mul + grain).clamp(0.0, 255.0).round() as u8;
            px[3] = 255;
        }
    }
    img
}

#[inline]
fn compress_alabaster(v: f32, ceiling: f32) -> f32 {
    if v <= 202.0 {
        v
    } else {
        let t = (v - 202.0) / 53.0;
        202.0 + t * (ceiling - 202.0)
    }
}

#[inline]
fn deterministic_grain(x: u32, y: u32, idx: usize) -> f32 {
    let mut h = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add((idx as u32).wrapping_mul(1_442_695_041));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    ((h & 0xFF) as f32 / 255.0) * 4.0 - 2.0
}

#[inline]
fn hash2d(ix: i32, iy: i32, seed: u32) -> f32 {
    let mut h = (ix as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((iy as u32).wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(2_246_822_519));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 / 65535.0
}

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2d(ix, iy, seed);
    let b = hash2d(ix + 1, iy, seed);
    let c = hash2d(ix, iy + 1, seed);
    let d = hash2d(ix + 1, iy + 1, seed);
    lerp(lerp(a, b, ux), lerp(c, d, ux), uy)
}

fn fbm2(x: f32, y: f32, seed: u32) -> f32 {
    let n1 = value_noise(x, y, seed);
    let n2 = value_noise(x * 2.13 + 7.3, y * 2.13 - 4.1, seed.wrapping_add(31));
    let n3 = value_noise(x * 4.27 - 3.7, y * 4.27 + 9.2, seed.wrapping_add(97));
    n1 * 0.56 + n2 * 0.30 + n3 * 0.14
}

#[inline]
fn rounded_box_sdf(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let out_dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_dist = qx.max(qy).min(0.0);
    out_dist + in_dist - r
}

#[inline]
fn chamfer_box_sdf(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, c: f32) -> f32 {
    let dx = (px - cx).abs() - hw;
    let dy = (py - cy).abs() - hh;
    let rect_d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0);
    let diag_d = ((px - cx).abs() + (py - cy).abs() - (hw + hh - c)) * 0.707_106_77;
    rect_d.max(diag_d)
}

#[inline]
fn dist_to_segment(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let vx = x1 - x0;
    let vy = y1 - y0;
    let wx = px - x0;
    let wy = py - y0;
    let len2 = (vx * vx + vy * vy).max(1e-6);
    let t = ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0);
    let dx = wx - vx * t;
    let dy = wy - vy * t;
    (dx * dx + dy * dy).sqrt()
}

fn draw_aa_segment(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    half_w: f32,
    col: [u8; 3],
    opacity: f32,
) {
    let pad = half_w + 2.0;
    let min_x = (x0.min(x1) - pad).floor().max(0.0) as u32;
    let max_x = (x0.max(x1) + pad).ceil().min((img.width() - 1) as f32) as u32;
    let min_y = (y0.min(y1) - pad).floor().max(0.0) as u32;
    let max_y = (y0.max(y1) + pad).ceil().min((img.height() - 1) as f32) as u32;
    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let d = dist_to_segment(px, py, x0, y0, x1, y1);
            let cov = (half_w + 0.8 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                alpha_over(img, x, y, col, cov * opacity);
            }
        }
    }
}

fn draw_stitch_x(img: &mut RgbaImage, cx: f32, cy: f32, arm: f32, col: [u8; 3]) {
    // Soft dark shadow underneath crimson stitch so it pops over both white and black
    draw_aa_segment(img, cx - arm, cy - arm + 1.2, cx + arm, cy + arm + 1.2, 1.9, [8, 4, 6], 0.65);
    draw_aa_segment(img, cx - arm, cy + arm + 1.2, cx + arm, cy - arm + 1.2, 1.9, [8, 4, 6], 0.65);
    draw_aa_segment(img, cx - arm, cy - arm, cx + arm, cy + arm, 1.45, col, 0.96);
    draw_aa_segment(img, cx - arm, cy + arm, cx + arm, cy - arm, 1.45, col, 0.96);
}

#[inline]
fn alpha_over(img: &mut RgbaImage, x: u32, y: u32, src_rgb: [u8; 3], src_a: f32) {
    let sa = src_a.clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let dst = *img.get_pixel(x, y);
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0001 {
        return;
    }
    let out_r = (src_rgb[0] as f32 * sa + dst[0] as f32 * da * (1.0 - sa)) / out_a;
    let out_g = (src_rgb[1] as f32 * sa + dst[1] as f32 * da * (1.0 - sa)) / out_a;
    let out_b = (src_rgb[2] as f32 * sa + dst[2] as f32 * da * (1.0 - sa)) / out_a;
    img.put_pixel(
        x,
        y,
        Rgba([
            out_r.clamp(0.0, 255.0).round() as u8,
            out_g.clamp(0.0, 255.0).round() as u8,
            out_b.clamp(0.0, 255.0).round() as u8,
            (out_a * 255.0).clamp(0.0, 255.0).round() as u8,
        ]),
    );
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn blend_u8(a: u8, b: u8, t: f32) -> u8 {
    lerp(a as f32, b as f32, t).clamp(0.0, 255.0).round() as u8
}

// =============================================================================
// 1. StitchedSlash — Juuzou Sumi Ink (Razor Frame + Crimson Surgical X-Stitches)
// =============================================================================
fn bake_stitched_slash(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 26u32;
    let mat = 12u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;

    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.04);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let acc = spec.accent_rgb;
    let bg = spec.bg_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 1.5);
            if d > 0.5 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.6);
                    let a = 0.36 * (-d / 8.5).exp() * taper;
                    if a > 0.002 {
                        plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], (a * 255.0) as u8]));
                    }
                }
            } else {
                let mut r = bg[0].saturating_add(4) as f32;
                let mut g = bg[1].saturating_add(3) as f32;
                let mut b = bg[2].saturating_add(4) as f32;
                if d >= -1.8 {
                    r = lerp(r, acc[0] as f32, 0.90);
                    g = lerp(g, acc[1] as f32, 0.90);
                    b = lerp(b, acc[2] as f32, 0.90);
                }
                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, 255]));
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }

    // Crimson surgical cross-stitches piercing the razor border at top-left & bottom-right
    let bx0 = margin as f32;
    let by0 = margin as f32;
    let bx1 = (pw - margin) as f32;
    let by1 = (ph - margin) as f32;
    for k in 0..3 {
        let off = 22.0 + k as f32 * 22.0;
        draw_stitch_x(&mut plate, bx0 + off, by0 + 1.0, 6.5, acc);
        draw_stitch_x(&mut plate, bx1 - off, by1 - 1.0, 6.5, acc);
    }
    draw_stitch_x(&mut plate, bx0 + 1.0, by0 + 36.0, 6.0, acc);
    draw_stitch_x(&mut plate, bx1 - 1.0, by1 - 36.0, 6.0, acc);

    plate
}

// =============================================================================
// 2. VerticalDrop — Illumi Falling (Plumb-Line Side Rails, Minimalist Abyss)
// =============================================================================
fn bake_vertical_drop(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let pad_x = 34u32;
    let pad_y = 24u32;
    let aw = pw - pad_x * 2;
    let ah = ph - pad_y * 2;
    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.035);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let acc = spec.accent_rgb;
    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = aw as f32 * 0.5;
    let hh = ah as f32 * 0.5;

    // Soft cold abyssal outer aura
    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 2.0);
            if d > 0.0 && d < pad_x as f32 {
                let taper = (1.0 - d / pad_x as f32).clamp(0.0, 1.0).powf(1.5);
                let a = 0.34 * (-d / 10.0).exp() * taper;
                if a > 0.002 {
                    plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], (a * 255.0) as u8]));
                }
            }
        }
    }

    // Softly feathered top/bottom abyss fade on the portrait itself
    for y in 0..ah {
        let top_f = (y as f32 / 14.0).clamp(0.0, 1.0);
        let bot_f = ((ah - 1 - y) as f32 / 14.0).clamp(0.0, 1.0);
        let a_edge = (top_f.min(bot_f) * 255.0).round() as u8;
        for x in 0..aw {
            let mut px = *art.get_pixel(x, y);
            px[3] = a_edge;
            plate.put_pixel(pad_x + x, pad_y + y, px);
        }
    }

    // Minimalist vertical plumb-line drop rails flanking left & right edges
    let lx = pad_x as f32 - 8.0;
    let rx = (pw - pad_x) as f32 + 8.0;
    draw_aa_segment(&mut plate, lx, 6.0, lx, ph as f32 - 6.0, 0.9, acc, 0.78);
    draw_aa_segment(&mut plate, rx, 6.0, rx, ph as f32 - 6.0, 0.9, acc, 0.78);
    draw_aa_segment(&mut plate, pad_x as f32, pad_y as f32, (pw - pad_x) as f32, pad_y as f32, 0.75, acc, 0.45);
    draw_aa_segment(&mut plate, pad_x as f32, (ph - pad_y) as f32, (pw - pad_x) as f32, (ph - pad_y) as f32, 0.75, acc, 0.45);

    plate
}

// =============================================================================
// 3. WatercolorBleed — Frameless Organic Paint / Smoke Dissolve (Plates 2, 12, 17)
// =============================================================================
fn bake_watercolor_bleed(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let art = prepare_art_surface(src, pw, ph, idx, spec, 0.025);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = pw as f32 * 0.5 - 38.0;
    let hh = ph as f32 * 0.5 - 38.0;
    let acc = spec.accent_rgb;
    let seed = 101u32.wrapping_add(idx as u32 * 37);

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let n = fbm2(px * 0.022, py * 0.022, seed) * 26.0 - 11.0;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 24.0) + n;

            // Smooth watercolor feather from opaque core (d <= -4) out to zero (d >= 26)
            let art_a = (1.0 - ((d + 4.0) / 30.0).clamp(0.0, 1.0)).powf(1.55);
            // Guarantee strict 0 alpha at extreme bitmap boundary
            let border_dist = (x.min(pw - 1 - x)).min(y.min(ph - 1 - y)) as f32;
            let edge_guard = (border_dist / 12.0).clamp(0.0, 1.0);
            let final_a = art_a * edge_guard;

            if final_a > 0.003 {
                let src_px = *art.get_pixel(x, y);
                // Subtle pigment halo tint right along the dissolving wash perimeter
                let halo_mix = ((1.0 - final_a) * 0.34).clamp(0.0, 0.34);
                let r = lerp(src_px[0] as f32, acc[0] as f32, halo_mix);
                let g = lerp(src_px[1] as f32, acc[1] as f32, halo_mix);
                let b = lerp(src_px[2] as f32, acc[2] as f32, halo_mix);
                plate.put_pixel(
                    x,
                    y,
                    Rgba([
                        r.clamp(0.0, 255.0).round() as u8,
                        g.clamp(0.0, 255.0).round() as u8,
                        b.clamp(0.0, 255.0).round() as u8,
                        (final_a * 255.0).round() as u8,
                    ]),
                );
            }
        }
    }
    plate
}

// =============================================================================
// 4. SwissMonograph — Illumi Turtleneck (1px Silver Hairline + Offset Plinth)
// =============================================================================
fn bake_swiss_monograph(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 26u32;
    let mat = 14u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;
    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.03);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let fx0 = margin as f32;
    let fy0 = margin as f32;
    let fx1 = (pw - margin) as f32;
    let fy1 = (ph - margin) as f32;
    let acc = spec.accent_rgb;
    let bg = spec.bg_rgb;

    // Offset architectural plinth outline shifted (+10, +10)
    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let ds = rounded_box_sdf(
                px,
                py,
                pw as f32 * 0.5 + 9.0,
                ph as f32 * 0.5 + 9.0,
                (fx1 - fx0) * 0.5,
                (fy1 - fy0) * 0.5,
                0.5,
            );
            if ds <= 0.5 && ds >= -1.2 {
                plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], 70]));
            } else if ds < -1.2 {
                plate.put_pixel(x, y, Rgba([4, 5, 8, 95]));
            }
        }
    }

    // Crisp monochrome satin mat & razor-thin 1px silver border
    for y in margin..(ph - margin) {
        for x in margin..(pw - margin) {
            let on_edge = x == margin || x == pw - margin - 1 || y == margin || y == ph - margin - 1;
            if on_edge {
                plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], 235]));
            } else {
                plate.put_pixel(
                    x,
                    y,
                    Rgba([
                        bg[0].saturating_add(5),
                        bg[1].saturating_add(6),
                        bg[2].saturating_add(8),
                        255,
                    ]),
                );
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }
    plate
}

// =============================================================================
// 5. MangaInkSplatter — Kaneki Hatching (G-Pen Panel Border + Ink Droplets)
// =============================================================================
fn bake_manga_ink_splatter(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 32u32;
    let mat = 8u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;
    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.035);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let white = spec.accent_rgb;
    let red = spec.accent2_rgb;

    // Subtle stark white halo + bold G-pen double manga panel border
    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 0.5);
            if d > 0.5 && d < margin as f32 {
                let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.8);
                let a = 0.24 * (-d / 7.5).exp() * taper;
                if a > 0.002 {
                    plate.put_pixel(x, y, Rgba([white[0], white[1], white[2], (a * 255.0) as u8]));
                }
            } else if d <= 0.5 {
                if d >= -3.0 {
                    plate.put_pixel(x, y, Rgba([white[0], white[1], white[2], 255]));
                } else {
                    plate.put_pixel(x, y, Rgba([8, 8, 10, 255]));
                }
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }

    // Deterministic organic G-pen ink-splatter droplets bursting outside panel corners
    let drops: [(f32, f32, f32, bool); 18] = [
        (22.0, 26.0, 4.2, false),
        (14.0, 38.0, 2.4, false),
        (30.0, 14.0, 2.8, true),
        (46.0, 18.0, 1.9, false),
        (16.0, 62.0, 2.2, false),
        (pw as f32 - 20.0, 24.0, 3.8, false),
        (pw as f32 - 12.0, 40.0, 2.1, false),
        (pw as f32 - 34.0, 15.0, 2.5, false),
        (pw as f32 - 18.0, 74.0, 1.8, false),
        (24.0, ph as f32 - 20.0, 3.6, false),
        (14.0, ph as f32 - 34.0, 2.0, false),
        (42.0, ph as f32 - 14.0, 2.3, false),
        (pw as f32 - 22.0, ph as f32 - 24.0, 4.5, true),
        (pw as f32 - 13.0, ph as f32 - 42.0, 2.6, false),
        (pw as f32 - 38.0, ph as f32 - 15.0, 2.2, false),
        (pw as f32 - 54.0, ph as f32 - 19.0, 1.6, false),
        (18.0, cy - 42.0, 2.0, false),
        (pw as f32 - 16.0, cy + 56.0, 2.4, false),
    ];
    for (dx, dy, rad, is_red) in drops {
        let col = if is_red { red } else { white };
        paint_disc(&mut plate, dx, dy, rad, col, 0.92);
    }

    plate
}

fn paint_disc(img: &mut RgbaImage, cx: f32, cy: f32, rad: f32, col: [u8; 3], op: f32) {
    let x0 = (cx - rad - 1.5).floor().max(0.0) as u32;
    let y0 = (cy - rad - 1.5).floor().max(0.0) as u32;
    let x1 = (cx + rad + 1.5).ceil().min((img.width() - 1) as f32) as u32;
    let y1 = (cy + rad + 1.5).ceil().min((img.height() - 1) as f32) as u32;
    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (rad + 0.6 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                alpha_over(img, x, y, col, cov * op);
            }
        }
    }
}

// =============================================================================
// 6. EgoistPolygon — Nagi Blue Lock (Chamfered Stadium Visor + Incandescent Bloom)
// =============================================================================
fn bake_egoist_polygon(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 30u32;
    let mat = 12u32;
    let aw = pw - (margin + mat) * 2;
    let ah = ph - (margin + mat) * 2;
    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.035);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let cham = 26.0f32;
    let acc = spec.accent_rgb;
    let ice = spec.accent2_rgb;
    let bg = spec.bg_rgb;

    let ap_hw = aw as f32 * 0.5;
    let ap_hh = ah as f32 * 0.5;
    let ap_cham = 18.0f32;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = chamfer_box_sdf(px, py, cx, cy, hw, hh, cham);
            if d > 0.7 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.4);
                    let a = 0.52 * (-d / 10.5).exp() * taper;
                    if a > 0.002 {
                        let mix = (-d / 6.0).exp() * 0.55;
                        let r = lerp(acc[0] as f32, ice[0] as f32, mix) as u8;
                        let g = lerp(acc[1] as f32, ice[1] as f32, mix) as u8;
                        let b = lerp(acc[2] as f32, ice[2] as f32, mix) as u8;
                        plate.put_pixel(x, y, Rgba([r, g, b, (a * 255.0) as u8]));
                    }
                }
            } else {
                let cov = (0.7 - d).clamp(0.0, 1.0);
                let ap_d = chamfer_box_sdf(px, py, cx, cy, ap_hw, ap_hh, ap_cham);
                let mut r = bg[0].saturating_add(5) as f32;
                let mut g = bg[1].saturating_add(7) as f32;
                let mut b = bg[2].saturating_add(12) as f32;

                if ap_d < 0.5 {
                    let ax = x.saturating_sub(margin + mat).min(aw - 1);
                    let ay = y.saturating_sub(margin + mat).min(ah - 1);
                    let sp = *art.get_pixel(ax, ay);
                    let acov = (0.5 - ap_d).clamp(0.0, 1.0);
                    r = lerp(r, sp[0] as f32, acov);
                    g = lerp(g, sp[1] as f32, acov);
                    b = lerp(b, sp[2] as f32, acov);
                } else if ap_d <= 1.8 {
                    r = lerp(r, ice[0] as f32, 0.72);
                    g = lerp(g, ice[1] as f32, 0.72);
                    b = lerp(b, ice[2] as f32, 0.72);
                }

                if d >= -2.2 {
                    r = lerp(r, ice[0] as f32, 0.92);
                    g = lerp(g, ice[1] as f32, 0.92);
                    b = lerp(b, ice[2] as f32, 0.92);
                }

                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, (cov * 255.0) as u8]));
            }
        }
    }
    plate
}

// =============================================================================
// 7. FilmStrip35mm — Feitan Corridor (Uncropped 35mm Darkroom Contact Sheet)
// =============================================================================
fn bake_film_strip_35mm(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 24u32;
    let rail_h = 26u32;
    let side_pad = 14u32;
    let ax = margin + side_pad;
    let ay = margin + rail_h;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;

    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.04);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let acc = spec.accent_rgb;
    let bg = spec.bg_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 4.0);
            if d > 0.6 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.6);
                    let a = 0.34 * (-d / 9.0).exp() * taper;
                    if a > 0.002 {
                        plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], (a * 255.0) as u8]));
                    }
                }
            } else {
                let mut r = bg[0].saturating_add(4) as f32;
                let mut g = bg[1].saturating_add(3) as f32;
                let mut b = bg[2].saturating_add(2) as f32;
                if d >= -1.6 {
                    r = lerp(r, acc[0] as f32, 0.72);
                    g = lerp(g, acc[1] as f32, 0.72);
                    b = lerp(b, acc[2] as f32, 0.72);
                }
                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, 255]));
            }
        }
    }

    // Authentic 35mm sprocket perforations along top & bottom film rails
    let sprockets = 12u32;
    let rail_w = pw - margin * 2;
    let step = rail_w as f32 / sprockets as f32;
    for s in 0..sprockets {
        let scx = margin as f32 + (s as f32 + 0.5) * step;
        for &scy in &[margin as f32 + rail_h as f32 * 0.5, (ph - margin) as f32 - rail_h as f32 * 0.5] {
            let sx0 = (scx - 9.0) as u32;
            let sx1 = (scx + 9.0) as u32;
            let sy0 = (scy - 5.5) as u32;
            let sy1 = (scy + 5.5) as u32;
            for y in sy0..=sy1 {
                for x in sx0..=sx1 {
                    let sd = rounded_box_sdf(x as f32 + 0.5, y as f32 + 0.5, scx, scy, 7.5, 4.5, 2.0);
                    if sd < 0.0 {
                        // Recessed sprocket slot (semi-transparent dark cutout)
                        plate.put_pixel(x, y, Rgba([bg[0], bg[1], bg[2], 70]));
                    } else if sd < 1.1 {
                        plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], 130]));
                    }
                }
            }
        }
    }

    // Crisp uncropped painting inset + subtle sepia hairline rule
    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }
    draw_aa_segment(&mut plate, ax as f32, ay as f32, (ax + aw) as f32, ay as f32, 0.8, acc, 0.65);
    draw_aa_segment(&mut plate, ax as f32, (ay + ah) as f32, (ax + aw) as f32, (ay + ah) as f32, 0.8, acc, 0.65);

    plate
}

// =============================================================================
// 8. ArcanaPlayingCard — Hisoka Tower (Ornate Playing-Card Frame + Suit Pips)
// =============================================================================
fn bake_arcana_playing_card(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 26u32;
    let mat = 18u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;

    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.035);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let acc = spec.accent_rgb;
    let mag = spec.accent2_rgb;
    let bg = spec.bg_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 14.0);
            if d > 0.7 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.5);
                    let a = 0.42 * (-d / 9.5).exp() * taper;
                    if a > 0.002 {
                        let mix = ((px / pw as f32) * 0.45).clamp(0.0, 0.45);
                        let r = lerp(acc[0] as f32, mag[0] as f32, mix) as u8;
                        let g = lerp(acc[1] as f32, mag[1] as f32, mix) as u8;
                        let b = lerp(acc[2] as f32, mag[2] as f32, mix) as u8;
                        plate.put_pixel(x, y, Rgba([r, g, b, (a * 255.0) as u8]));
                    }
                }
            } else {
                let cov = (0.7 - d).clamp(0.0, 1.0);
                let mut r = bg[0].saturating_add(5) as f32;
                let mut g = bg[1].saturating_add(7) as f32;
                let mut b = bg[2].saturating_add(12) as f32;
                if d >= -1.8 {
                    r = lerp(r, acc[0] as f32, 0.88);
                    g = lerp(g, acc[1] as f32, 0.88);
                    b = lerp(b, acc[2] as f32, 0.88);
                } else if (-7.2..=-5.6).contains(&d) {
                    // Inner Bungee-Gum magenta filigree hairline
                    r = lerp(r, mag[0] as f32, 0.58);
                    g = lerp(g, mag[1] as f32, 0.58);
                    b = lerp(b, mag[2] as f32, 0.58);
                }
                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, (cov * 255.0) as u8]));
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }

    // Crisp playing-card Ace of Diamonds pips seated at top-left & bottom-right corners
    draw_card_diamond(&mut plate, margin as f32 + 11.0, margin as f32 + 12.0, 9.0, 12.0, mag, bg);
    draw_card_diamond(
        &mut plate,
        (pw - margin) as f32 - 11.0,
        (ph - margin) as f32 - 12.0,
        9.0,
        12.0,
        acc,
        bg,
    );
    plate
}

fn draw_card_diamond(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    col: [u8; 3],
    bg: [u8; 3],
) {
    let x0 = (cx - rx - 4.0).floor().max(0.0) as u32;
    let y0 = (cy - ry - 4.0).floor().max(0.0) as u32;
    let x1 = (cx + rx + 4.0).ceil().min((img.width() - 1) as f32) as u32;
    let y1 = (cy + ry + 4.0).ceil().min((img.height() - 1) as f32) as u32;
    for y in y0..=y1 {
        let dy = (y as f32 + 0.5 - cy).abs();
        for x in x0..=x1 {
            let dx = (x as f32 + 0.5 - cx).abs();
            // Slightly concave playing-card diamond curve
            let m = (dx / rx).powf(0.84) + (dy / ry).powf(0.84);
            if m <= 1.32 {
                alpha_over(img, x, y, bg, 0.72 * (1.0 - (m / 1.32)).clamp(0.0, 1.0));
            }
            if m <= 1.05 {
                let cov = ((1.05 - m) / 0.14).clamp(0.0, 1.0);
                alpha_over(img, x, y, col, cov);
            }
        }
    }
}

// =============================================================================
// 9. NeedlePinned — Illumi Needles (Shaded Metallic Silver-Pearl Corner Pins)
// =============================================================================
fn bake_needle_pinned(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 28u32;
    let mat = 16u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;

    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.03);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let acc = spec.accent_rgb;
    let bg = spec.bg_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 3.0);
            if d > 0.6 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.5);
                    let a = 0.34 * (-d / 9.5).exp() * taper;
                    if a > 0.002 {
                        plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], (a * 255.0) as u8]));
                    }
                }
            } else {
                let mut r = bg[0].saturating_add(5) as f32;
                let mut g = bg[1].saturating_add(6) as f32;
                let mut b = bg[2].saturating_add(9) as f32;
                if d >= -1.5 {
                    r = lerp(r, acc[0] as f32, 0.78);
                    g = lerp(g, acc[1] as f32, 0.78);
                    b = lerp(b, acc[2] as f32, 0.78);
                }
                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, 255]));
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }

    // Four 3D-shaded metallic silver-pearl Zoldyck pins fastening the four corners
    let pins = [
        (margin as f32 + 8.0, margin as f32 + 8.0, -1.0, -1.0),
        ((pw - margin) as f32 - 8.0, margin as f32 + 8.0, 1.0, -1.0),
        (margin as f32 + 8.0, (ph - margin) as f32 - 8.0, -1.0, 1.0),
        ((pw - margin) as f32 - 8.0, (ph - margin) as f32 - 8.0, 1.0, 1.0),
    ];
    for (px, py, dx, dy) in pins {
        // Fine protruding metallic needle shaft
        draw_aa_segment(
            &mut plate,
            px,
            py,
            px + dx * 18.0,
            py + dy * 18.0,
            0.85,
            [210, 220, 238],
            0.85,
        );
        paint_metallic_pinhead(&mut plate, px, py, 7.2);
    }
    plate
}

fn paint_metallic_pinhead(img: &mut RgbaImage, cx: f32, cy: f32, r: f32) {
    // Drop shadow underneath pinhead
    paint_disc(img, cx + 1.5, cy + 2.0, r + 0.5, [4, 5, 10], 0.65);
    let x0 = (cx - r - 1.0).floor().max(0.0) as u32;
    let y0 = (cy - r - 1.0).floor().max(0.0) as u32;
    let x1 = (cx + r + 1.0).ceil().min((img.width() - 1) as f32) as u32;
    let y1 = (cy + r + 1.0).ceil().min((img.height() - 1) as f32) as u32;
    for y in y0..=y1 {
        let dy = (y as f32 + 0.5 - cy) / r;
        for x in x0..=x1 {
            let dx = (x as f32 + 0.5 - cx) / r;
            let r2 = dx * dx + dy * dy;
            if r2 <= 1.15 {
                let cov = ((1.08 - r2.sqrt()) * r).clamp(0.0, 1.0);
                let nz = (1.0 - r2.min(1.0)).sqrt();
                // Directional studio keylight from top-left (-0.45, -0.50, 0.74)
                let diff = (dx * -0.45 + dy * -0.50 + nz * 0.74).clamp(0.0, 1.0);
                let spec = diff.powf(10.0);
                let base = 68.0 + diff * 155.0 + spec * 90.0;
                let col = [
                    (base * 0.96).clamp(0.0, 255.0) as u8,
                    (base * 0.98).clamp(0.0, 255.0) as u8,
                    (base * 1.04).clamp(0.0, 255.0) as u8,
                ];
                alpha_over(img, x, y, col, cov);
            }
        }
    }
}

// =============================================================================
// 10. BaroqueGilded — Chrollo Throne (Stepped Antique-Gold Museum Oil Frame)
// =============================================================================
fn bake_baroque_gilded(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 26u32;
    let mat = 18u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;

    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.03);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let gold = spec.accent_rgb;
    let hi_gold = spec.accent2_rgb;
    let bronze = [76, 52, 18];

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 3.0);
            if d > 0.6 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.4);
                    let a = 0.44 * (-d / 10.5).exp() * taper;
                    if a > 0.002 {
                        plate.put_pixel(x, y, Rgba([gold[0], gold[1], gold[2], (a * 255.0) as u8]));
                    }
                }
            } else {
                // Stepped baroque molding profile across the 18px museum frame lip
                let depth = -d;
                let col = if depth < 2.2 {
                    gold
                } else if depth < 4.5 {
                    bronze
                } else if depth < 7.2 {
                    hi_gold
                } else if depth < 13.5 {
                    [26, 20, 13]
                } else if depth < 15.5 {
                    gold
                } else {
                    [10, 8, 6]
                };
                plate.put_pixel(x, y, Rgba([col[0], col[1], col[2], 255]));
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }

    // Mitered baroque corner gold finials
    let cpts = [
        (margin as f32 + 9.0, margin as f32 + 9.0),
        ((pw - margin) as f32 - 9.0, margin as f32 + 9.0),
        (margin as f32 + 9.0, (ph - margin) as f32 - 9.0),
        ((pw - margin) as f32 - 9.0, (ph - margin) as f32 - 9.0),
    ];
    for (fx, fy) in cpts {
        draw_card_diamond(&mut plate, fx, fy, 5.5, 5.5, hi_gold, [20, 14, 8]);
    }
    plate
}

// =============================================================================
// 11. GrimoireEmber — Feitan Crimson Grimoire (Smoldering Torn Flame-Edge Halo)
// =============================================================================
fn bake_grimoire_ember(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let art = prepare_art_surface(src, pw, ph, idx, spec, 0.035);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = pw as f32 * 0.5 - 34.0;
    let hh = ph as f32 * 0.5 - 34.0;
    let crim = spec.accent_rgb;
    let ember = spec.accent2_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let n = fbm2(px * 0.034, py * 0.034, 713) * 20.0 - 9.0;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 10.0) + n;
            let border_dist = (x.min(pw - 1 - x)).min(y.min(ph - 1 - y)) as f32;
            let edge_guard = (border_dist / 10.0).clamp(0.0, 1.0);

            if d <= 0.0 {
                let mut sp = *art.get_pixel(x, y);
                // Scorched crimson-charcoal inner rim burn
                let burn = (1.0 - (-d / 14.0).clamp(0.0, 1.0)).powi(2);
                sp[0] = blend_u8(sp[0], crim[0], burn * 0.45);
                sp[1] = blend_u8(sp[1], 14, burn * 0.60);
                sp[2] = blend_u8(sp[2], 14, burn * 0.60);
                sp[3] = (255.0 * edge_guard) as u8;
                plate.put_pixel(x, y, sp);
            } else if d < 26.0 {
                let t = (1.0 - d / 26.0).clamp(0.0, 1.0);
                let a = 0.56 * t.powf(1.8) * edge_guard;
                let hot = (1.0 - (d / 6.0).clamp(0.0, 1.0)).powi(2);
                let r = lerp(crim[0] as f32, ember[0] as f32, hot * 0.65) as u8;
                let g = lerp(crim[1] as f32, ember[1] as f32, hot * 0.65) as u8;
                let b = lerp(crim[2] as f32, ember[2] as f32, hot * 0.65) as u8;
                plate.put_pixel(x, y, Rgba([r, g, b, (a * 255.0) as u8]));
            }
        }
    }
    plate
}

// =============================================================================
// 12. NoirAlleyManga — Feitan Noir Sketch (Rough Charcoal Double-Offset Panel)
// =============================================================================
fn bake_noir_alley_manga(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 28u32;
    let mat = 10u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;
    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.045);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let acc = spec.accent_rgb;
    let chalk = spec.accent2_rgb;

    // Hatched offset shadow block shifted (+12, +12)
    let ox0 = margin + 12;
    let oy0 = margin + 12;
    let ox1 = (pw - margin + 12).min(pw - 2);
    let oy1 = (ph - margin + 12).min(ph - 2);
    for y in oy0..oy1 {
        for x in ox0..ox1 {
            let hatch = ((x + y) % 6 < 2) as u8;
            let v = if hatch == 1 { 56 } else { 20 };
            plate.put_pixel(x, y, Rgba([v, v + 2, v + 4, 155]));
        }
    }

    // Crisp monochrome charcoal mat + rough border
    for y in margin..(ph - margin) {
        for x in margin..(pw - margin) {
            let on_edge =
                x <= margin + 1 || x >= pw - margin - 2 || y <= margin + 1 || y >= ph - margin - 2;
            if on_edge {
                plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], 220]));
            } else {
                plate.put_pixel(x, y, Rgba([16, 17, 20, 255]));
            }
        }
    }

    for y in 0..ah {
        for x in 0..aw {
            plate.put_pixel(ax + x, ay + y, *art.get_pixel(x, y));
        }
    }

    // Stark broken corner registration slashes
    let x0 = margin as f32;
    let y0 = margin as f32;
    let x1 = (pw - margin) as f32;
    let y1 = (ph - margin) as f32;
    draw_aa_segment(&mut plate, x0 - 6.0, y0 + 22.0, x0 + 22.0, y0 - 6.0, 1.3, chalk, 0.85);
    draw_aa_segment(&mut plate, x1 - 22.0, y1 + 6.0, x1 + 6.0, y1 - 22.0, 1.3, chalk, 0.85);

    plate
}

// =============================================================================
// 13. VoidThreadDissolve — Kaneki Threads (Seamless Pitch-Void Edge Feather)
// =============================================================================
fn bake_void_thread_dissolve(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let art = prepare_art_surface(src, pw, ph, idx, spec, 0.025);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let fx_span = 48.0f32;
    let fy_span = 34.0f32;
    for y in 0..ph {
        let dy = (y as f32 / fy_span)
            .min(((ph - 1 - y) as f32) / fy_span)
            .clamp(0.0, 1.0);
        let sy = dy * dy * (3.0 - 2.0 * dy);
        for x in 0..pw {
            let dx = (x as f32 / fx_span)
                .min(((pw - 1 - x) as f32) / fx_span)
                .clamp(0.0, 1.0);
            let sx = dx * dx * (3.0 - 2.0 * dx);
            let a = sx * sy;
            if a > 0.002 {
                let sp = *art.get_pixel(x, y);
                plate.put_pixel(x, y, Rgba([sp[0], sp[1], sp[2], (a * 255.0).round() as u8]));
            }
        }
    }
    plate
}

// =============================================================================
// 14. GothicLancetArch — Misa Amane & Rem (True Pointed Gothic Cathedral Arch)
// =============================================================================
fn gothic_lancet_sdf(px: f32, py: f32, cx: f32, hw: f32, spring_y: f32, bottom_y: f32) -> f32 {
    let arch_r = hw * 1.56;
    let dx = (px - cx).abs();
    if py < spring_y {
        // Pointed lancet arch formed by intersection of two offset circles on the spring line
        let c_x = cx - (arch_r - hw);
        let d_left = ((px - c_x).powi(2) + (py - spring_y).powi(2)).sqrt() - arch_r;
        let c_x2 = cx + (arch_r - hw);
        let d_right = ((px - c_x2).powi(2) + (py - spring_y).powi(2)).sqrt() - arch_r;
        d_left.max(d_right)
    } else {
        // Vertical cathedral stone pillars down to flat stone plinth base
        let d_side = dx - hw;
        let d_bot = py - bottom_y;
        (d_side.max(0.0).powi(2) + d_bot.max(0.0).powi(2)).sqrt() + d_side.max(d_bot).min(0.0)
    }
}

fn bake_gothic_lancet_arch(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let pad_x = 32u32;
    let pad_top = 24u32;
    let pad_bot = 30u32;

    let art = prepare_art_surface(src, pw - pad_x * 2, ph - pad_top - pad_bot, idx, spec, 0.03);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let hw = (pw - pad_x * 2) as f32 * 0.5;
    let bottom_y = (ph - pad_bot) as f32;
    // Pointed apex reaches `spring_y - sqrt(R^2 - (R - hw)^2)` -> choose spring_y so apex hits pad_top
    let arch_r = hw * 1.56;
    let arch_h = (arch_r * arch_r - (arch_r - hw).powi(2)).sqrt();
    let spring_y = pad_top as f32 + arch_h;

    let bone = spec.accent_rgb;
    let candle = [245, 198, 122];
    let bg = spec.bg_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = gothic_lancet_sdf(px, py, cx, hw, spring_y, bottom_y);
            let border_dist = (x.min(pw - 1 - x)).min(y.min(ph - 1 - y)) as f32;
            let edge_guard = (border_dist / 10.0).clamp(0.0, 1.0);

            if d > 0.7 {
                if d < 28.0 {
                    let taper = (1.0 - d / 28.0).clamp(0.0, 1.0).powf(1.5) * edge_guard;
                    // Warmer candlelit glow toward bottom plinth, pale bone-ivory along upper arch
                    let bot_warm = ((py - spring_y) / (bottom_y - spring_y)).clamp(0.0, 1.0);
                    let a = (0.34 + 0.14 * bot_warm) * (-d / 10.0).exp() * taper;
                    if a > 0.002 {
                        let r = lerp(bone[0] as f32, candle[0] as f32, bot_warm * 0.6) as u8;
                        let g = lerp(bone[1] as f32, candle[1] as f32, bot_warm * 0.6) as u8;
                        let b = lerp(bone[2] as f32, candle[2] as f32, bot_warm * 0.6) as u8;
                        plate.put_pixel(x, y, Rgba([r, g, b, (a * 255.0) as u8]));
                    }
                }
            } else {
                let cov = (0.7 - d).clamp(0.0, 1.0);
                let inner_d = d + 11.0;
                let mut r = bg[0].saturating_add(7) as f32;
                let mut g = bg[1].saturating_add(6) as f32;
                let mut b = bg[2].saturating_add(8) as f32;

                if inner_d < 0.5 {
                    let ax = x.saturating_sub(pad_x).min(art.width() - 1);
                    let ay = y.saturating_sub(pad_top).min(art.height() - 1);
                    let sp = *art.get_pixel(ax, ay);
                    let acov = (0.5 - inner_d).clamp(0.0, 1.0);
                    r = lerp(r, sp[0] as f32, acov);
                    g = lerp(g, sp[1] as f32, acov);
                    b = lerp(b, sp[2] as f32, acov);
                } else if inner_d <= 2.0 {
                    // Inner stone rib hairline
                    r = lerp(r, bone[0] as f32, 0.72);
                    g = lerp(g, bone[1] as f32, 0.72);
                    b = lerp(b, bone[2] as f32, 0.72);
                }

                // Outer pointed gothic arch double molding
                if d >= -2.2 {
                    r = lerp(r, bone[0] as f32, 0.90);
                    g = lerp(g, bone[1] as f32, 0.90);
                    b = lerp(b, bone[2] as f32, 0.90);
                } else if (-6.0..=-4.6).contains(&d) {
                    r = lerp(r, bone[0] as f32, 0.42);
                    g = lerp(g, bone[1] as f32, 0.42);
                    b = lerp(b, bone[2] as f32, 0.42);
                }

                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, (cov * 255.0) as u8]));
            }
        }
    }
    plate
}

// =============================================================================
// 15. WatercolorDeckle — L Lawliet (Organic Torn Watercolor-Paper Deckle Edge)
// =============================================================================
fn bake_watercolor_deckle(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let art = prepare_art_surface(src, pw, ph, idx, spec, 0.02);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = pw as f32 * 0.5 - 28.0;
    let hh = ph as f32 * 0.5 - 28.0;
    let acc = spec.accent_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            // High-frequency torn cotton-paper fiber edge perturbation
            let coarse = fbm2(px * 0.032, py * 0.032, 419) * 14.0 - 7.0;
            let fiber = value_noise(px * 0.19, py * 0.19, 881) * 5.0 - 2.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 6.0) + coarse + fiber;
            let border_dist = (x.min(pw - 1 - x)).min(y.min(ph - 1 - y)) as f32;
            let edge_guard = (border_dist / 8.0).clamp(0.0, 1.0);

            if d < 3.0 {
                let cov = ((3.0 - d) / 4.2).clamp(0.0, 1.0) * edge_guard;
                let mut sp = *art.get_pixel(x, y);
                // Delicate cool-indigo deckle paper edge softening
                let deckle_rim = (1.0 - ((-d).max(0.0) / 10.0).clamp(0.0, 1.0)).powi(2);
                sp[0] = blend_u8(sp[0], acc[0], deckle_rim * 0.24);
                sp[1] = blend_u8(sp[1], acc[1], deckle_rim * 0.24);
                sp[2] = blend_u8(sp[2], acc[2], deckle_rim * 0.28);
                sp[3] = (cov * 255.0).round() as u8;
                plate.put_pixel(x, y, sp);
            } else if d < 22.0 {
                let a = 0.28 * (1.0 - (d - 3.0) / 19.0).powf(1.8) * edge_guard;
                if a > 0.002 {
                    plate.put_pixel(x, y, Rgba([acc[0], acc[1], acc[2], (a * 255.0) as u8]));
                }
            }
        }
    }
    plate
}

// =============================================================================
// 16. CurvedCrtTube — Lain Fisheye Wired Rig (1998 Barrel-Curved 4:3 CRT Glass)
// =============================================================================
fn bake_curved_crt_tube(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 28u32;
    let bezel = 12u32;
    let aw = pw - (margin + bezel) * 2;
    let ah = ph - (margin + bezel) * 2;

    let art = prepare_art_surface(src, aw, ah, idx, spec, 0.07);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let rx = (pw - margin * 2) as f32 * 0.5;
    let ry = (ph - margin * 2) as f32 * 0.5;
    let irx = aw as f32 * 0.5;
    let iry = ah as f32 * 0.5;
    let amber = spec.accent_rgb;
    let cream = spec.accent2_rgb;

    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            // Superellipse (squircle p=4.2) gives authentic 1998 convex CRT tube curvature
            let nx = ((px - cx) / rx).abs();
            let ny = ((py - cy) / ry).abs();
            let s_out = (nx.powf(4.2) + ny.powf(4.2)).powf(1.0 / 4.2);

            if s_out > 1.005 {
                let d_px = (s_out - 1.0) * rx.min(ry);
                if d_px < margin as f32 {
                    let taper = (1.0 - d_px / margin as f32).clamp(0.0, 1.0).powf(1.5);
                    let a = 0.42 * (-d_px / 9.5).exp() * taper;
                    if a > 0.002 {
                        plate.put_pixel(x, y, Rgba([amber[0], amber[1], amber[2], (a * 255.0) as u8]));
                    }
                }
            } else {
                let cov = ((1.005 - s_out) * 90.0).clamp(0.0, 1.0);
                let inx = ((px - cx) / irx).abs();
                let iny = ((py - cy) / iry).abs();
                let s_in = (inx.powf(4.0) + iny.powf(4.0)).powf(1.0 / 4.0);

                if s_in < 1.0 {
                    let ax = x.saturating_sub(margin + bezel).min(aw - 1);
                    let ay = y.saturating_sub(margin + bezel).min(ah - 1);
                    let sp = *art.get_pixel(ax, ay);
                    // Subtle glass tube corner darkening + delicate upper-left CRT specular curve
                    let tube_vig = 1.0 - 0.24 * s_in.powf(3.0);
                    let sheen = if (px - cx) < 0.0 && (py - cy) < 0.0 {
                        let gx = (px - cx) / irx + 0.55;
                        let gy = (py - cy) / iry + 0.55;
                        (1.0 - (gx * gx + gy * gy).sqrt() * 1.4).clamp(0.0, 1.0).powi(3) * 0.14
                    } else {
                        0.0
                    };
                    let r = (sp[0] as f32 * tube_vig + cream[0] as f32 * sheen).clamp(0.0, 255.0) as u8;
                    let g = (sp[1] as f32 * tube_vig + cream[1] as f32 * sheen).clamp(0.0, 255.0) as u8;
                    let b = (sp[2] as f32 * tube_vig + cream[2] as f32 * sheen).clamp(0.0, 255.0) as u8;
                    plate.put_pixel(x, y, Rgba([r, g, b, 255]));
                } else {
                    // Molded dark warm-charcoal 1998 CRT bezel with subtle amber rim hairline
                    let on_rim = s_out > 0.992 || s_in < 1.012;
                    let col = if on_rim {
                        [
                            blend_u8(28, amber[0], 0.62),
                            blend_u8(22, amber[1], 0.62),
                            blend_u8(16, amber[2], 0.62),
                        ]
                    } else {
                        [22, 17, 13]
                    };
                    plate.put_pixel(x, y, Rgba([col[0], col[1], col[2], (cov * 255.0) as u8]));
                }
            }
        }
    }

    // Tiny vintage CRT corner calibration crosshairs on the bezel
    let marks = [
        (margin as f32 + 24.0, margin as f32 + 24.0),
        ((pw - margin) as f32 - 24.0, margin as f32 + 24.0),
        (margin as f32 + 24.0, (ph - margin) as f32 - 24.0),
        ((pw - margin) as f32 - 24.0, (ph - margin) as f32 - 24.0),
    ];
    for (mx, my) in marks {
        draw_aa_segment(&mut plate, mx - 5.0, my, mx + 5.0, my, 0.7, amber, 0.55);
        draw_aa_segment(&mut plate, mx, my - 5.0, mx, my + 5.0, 0.7, amber, 0.55);
    }
    plate
}

// =============================================================================
// 17. ChromaticGlitchCrt — Lain Protocol 7 (RGB Edge Fringe + VHS Glitch CRT)
// =============================================================================
fn bake_chromatic_glitch_crt(idx: usize, src: &DynamicImage, spec: &PlateSpec) -> RgbaImage {
    let (pw, ph) = (spec.plate_w, spec.plate_h);
    let margin = 28u32;
    let mat = 10u32;
    let ax = margin + mat;
    let ay = margin + mat;
    let aw = pw - ax * 2;
    let ah = ph - ay * 2;

    let base_art = prepare_art_surface(src, aw, ah, idx, spec, 0.06);
    let mut plate = RgbaImage::from_pixel(pw, ph, Rgba([0, 0, 0, 0]));

    let cx = pw as f32 * 0.5;
    let cy = ph as f32 * 0.5;
    let hw = (pw - margin * 2) as f32 * 0.5;
    let hh = (ph - margin * 2) as f32 * 0.5;
    let cyan = spec.accent_rgb;
    let red = spec.accent2_rgb;
    let bg = spec.bg_rgb;

    // Dual-channel chromatic outer glow (subtle crimson shift left, electric cyan right)
    for y in 0..ph {
        let py = y as f32 + 0.5;
        for x in 0..pw {
            let px = x as f32 + 0.5;
            let d = rounded_box_sdf(px, py, cx, cy, hw, hh, 6.0);
            if d > 0.6 {
                if d < margin as f32 {
                    let taper = (1.0 - d / margin as f32).clamp(0.0, 1.0).powf(1.4);
                    let a = 0.44 * (-d / 10.0).exp() * taper;
                    if a > 0.002 {
                        let red_side = (1.0 - (px / pw as f32)).powi(2) * 0.35;
                        let r = lerp(cyan[0] as f32, red[0] as f32, red_side) as u8;
                        let g = lerp(cyan[1] as f32, red[1] as f32, red_side) as u8;
                        let b = lerp(cyan[2] as f32, red[2] as f32, red_side) as u8;
                        plate.put_pixel(x, y, Rgba([r, g, b, (a * 255.0) as u8]));
                    }
                }
            } else {
                let mut r = bg[0].saturating_add(4) as f32;
                let mut g = bg[1].saturating_add(6) as f32;
                let mut b = bg[2].saturating_add(12) as f32;
                if d >= -1.6 {
                    // Subtle split chromatic border
                    let side = (px / pw as f32).clamp(0.0, 1.0);
                    r = lerp(red[0] as f32, cyan[0] as f32, side);
                    g = lerp(red[1] as f32, cyan[1] as f32, side);
                    b = lerp(red[2] as f32, cyan[2] as f32, side);
                }
                plate.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, 255]));
            }
        }
    }

    // Radial RGB chromatic aberration fringe (center stays sharp, outer edges split ±3px)
    // plus 3 subtle 2px horizontal VHS tracking micro-slips near outer vertical zones
    for y in 0..ah {
        let ny = (y as f32 / ah as f32) * 2.0 - 1.0;
        let vhs_slip: i32 = if (42..45).contains(&y) {
            3
        } else if (ah - 68..ah - 65).contains(&y) {
            -4
        } else if (ah - 24..ah - 22).contains(&y) {
            2
        } else {
            0
        };
        for x in 0..aw {
            let nx = (x as f32 / aw as f32) * 2.0 - 1.0;
            let edge_k = ((nx * nx + ny * ny).sqrt() - 0.55).clamp(0.0, 1.0);
            let shift = (edge_k * 3.5).round() as i32;
            let xr = (x as i32 + vhs_slip - shift).clamp(0, aw as i32 - 1) as u32;
            let xg = (x as i32 + vhs_slip).clamp(0, aw as i32 - 1) as u32;
            let xb = (x as i32 + vhs_slip + shift).clamp(0, aw as i32 - 1) as u32;

            let r = base_art.get_pixel(xr, y)[0];
            let g = base_art.get_pixel(xg, y)[1];
            let b = base_art.get_pixel(xb, y)[2];
            plate.put_pixel(ax + x, ay + y, Rgba([r, g, b, 255]));
        }
    }
    plate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_next_loading_variant_cycles_all_nineteen_plates_and_resets_legacy_deck() {
        let tmp = std::env::temp_dir().join(format!(
            "phaenna-deck-test-v3-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);

        // Simulate upgrading from the previous 14-card deck_state.json
        std::fs::write(&tmp, r#"{"remaining":[2,5,13],"last_shown":4,"deck_size":14}"#)
            .expect("should write legacy 14-card deck fixture");

        let mut seen = Vec::new();
        for i in 0..LOADING_ART_COUNT {
            seen.push(draw_from_deck_file(&tmp, LOADING_ART_COUNT, 1000 + i as u64));
        }
        let last_of_first_bag = *seen.last().unwrap();
        seen.sort();
        assert_eq!(seen, (0..LOADING_ART_COUNT).collect::<Vec<_>>());

        let mut bag2 = Vec::new();
        for i in 0..LOADING_ART_COUNT {
            bag2.push(draw_from_deck_file(&tmp, LOADING_ART_COUNT, 9999 + i as u64));
        }
        assert_ne!(bag2[0], last_of_first_bag);
        bag2.sort();
        assert_eq!(bag2, (0..LOADING_ART_COUNT).collect::<Vec<_>>());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_ensure_loading_art_pack_creates_all_nineteen_premult_bgra_plates() {
        let dir = ensure_loading_art_pack().expect("should create 19-plate bespoke BGRA pack");

        for idx in 0..LOADING_ART_COUNT {
            let (pw, ph) = plate_dimensions(idx);
            let expected_len = (pw * ph * 4) as usize;
            let center_off = (((ph / 2) * pw + (pw / 2)) * 4) as usize;
            let path = dir.join(format!("plate_{idx}.bgra"));
            assert!(path.is_file(), "missing {}", path.display());
            let data = std::fs::read(&path).expect("should read BGRA plate");
            assert_eq!(data.len(), expected_len, "unexpected byte size on plate {idx}");
            // Outer extreme corner (0,0) is transparent on every bespoke plate.
            assert_eq!(data[3], 0, "outer corner alpha should be 0 on plate {idx}");
            // Center of every plate must be fully opaque.
            assert_eq!(
                data[center_off + 3],
                255,
                "plate center alpha should be 255 on plate {idx}"
            );
            // Every pixel must satisfy premultiplied alpha invariant: B,G,R <= A.
            for chunk in data.as_chunks::<4>().0 {
                let a = chunk[3];
                assert!(
                    chunk[0] <= a && chunk[1] <= a && chunk[2] <= a,
                    "premultiplied alpha violation on plate {idx}: {:?}",
                    chunk
                );
            }
        }
    }
}
