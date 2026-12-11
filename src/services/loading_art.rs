//! Y2K-era anime portrait pack generator for `mpv` `overlay-add` OSD loading & buffering screens.
//! Generates 11 unique 460x460 premultiplied BGRA CRT-styled anime portraits once into cache so
//! initial launch and every mid-video buffer event cycle cleanly through all 11 unique cards.

use image::{imageops, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Side length in pixels for each square Y2K portrait overlay (`460x460` BGRA).
pub const Y2K_PORTRAIT_DIM: u32 = 460;

const Y2K_ASSETS: [(&[u8], [u8; 3], &str); 11] = [
    (
        include_bytes!("../../assets/loading/y2k_0.jpg"),
        [110, 231, 135],
        "CRT PHOSPHOR",
    ),
    (
        include_bytes!("../../assets/loading/y2k_1.jpg"),
        [96, 165, 250],
        "CYBER AUDIO",
    ),
    (
        include_bytes!("../../assets/loading/y2k_2.jpg"),
        [229, 231, 235],
        "INK SKETCH",
    ),
    (
        include_bytes!("../../assets/loading/y2k_3.jpg"),
        [165, 180, 252],
        "MIDNIGHT DECK",
    ),
    (
        include_bytes!("../../assets/loading/y2k_4.jpg"),
        [134, 239, 172],
        "MINT STAR",
    ),
    (
        include_bytes!("../../assets/loading/y2k_5.jpg"),
        [129, 140, 248],
        "NEON CAT",
    ),
    (
        include_bytes!("../../assets/loading/y2k_6.jpg"),
        [203, 213, 225],
        "HALFTONE STAR",
    ),
    (
        include_bytes!("../../assets/loading/y2k_7.jpg"),
        [192, 132, 252],
        "CYBER VIOLET",
    ),
    (
        include_bytes!("../../assets/loading/y2k_8.jpg"),
        [94, 234, 212],
        "CYAN HALO",
    ),
    (
        include_bytes!("../../assets/loading/y2k_9.jpg"),
        [147, 197, 253],
        "ICE MATRIX",
    ),
    (
        include_bytes!("../../assets/loading/y2k_10.jpg"),
        [45, 212, 191],
        "TEAL SIGNAL",
    ),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LoadingDeckState {
    remaining: Vec<usize>,
    last_shown: Option<usize>,
}

static DECK_LOCK: Mutex<Option<LoadingDeckState>> = Mutex::new(None);

/// Total number of bundled Y2K anime showcase portraits.
pub const Y2K_ART_COUNT: usize = Y2K_ASSETS.len();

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
    // We pop from the back of `remaining`, so ensure the very first card drawn
    // (`deck.last()`) is never identical to `last_shown`.
    if let Some(prev) = last_shown {
        if deck.last().copied() == Some(prev) {
            let swap_idx = (splitmix64_next(&mut rng) as usize) % (deck.len() - 1);
            let last_idx = deck.len() - 1;
            deck.swap(swap_idx, last_idx);
        }
    }
    deck
}

#[allow(dead_code)]
fn draw_from_deck_file(path: &Path, count: usize, seed: u64) -> usize {
    if count == 0 {
        return 0;
    }
    let mut st: LoadingDeckState = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    // Sanitize against stale/out-of-range or duplicate entries.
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

/// Returns the next Y2K loading card variant index (`0..11`) from a persisted Fisher-Yates
/// no-repeat shuffle bag so every single card is shown once before any card can repeat—
/// even across application restarts.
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

    let mut seen = [false; Y2K_ART_COUNT];
    st.remaining.retain(|&idx| {
        if idx < Y2K_ART_COUNT && !seen[idx] {
            seen[idx] = true;
            true
        } else {
            false
        }
    });

    if st.remaining.is_empty() {
        st.remaining = build_shuffled_deck(Y2K_ART_COUNT, st.last_shown, seed);
    }
    let next = st.remaining.pop().unwrap_or(0);
    st.last_shown = Some(next);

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

/// Ensures all 11 unique `460x460` premultiplied BGRA Y2K anime portraits exist in cache
/// (`y2k_0.bgra` .. `y2k_10.bgra`) and returns their parent directory for `mpv` `overlay-add`.
pub fn ensure_y2k_portrait_pack() -> Option<PathBuf> {
    let dir = crate::config::Config::cache_dir()
        .map(|d| d.join("loading").join("portraits_v1"))
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("phaenna-loading")
                .join("portraits_v1")
        });
    std::fs::create_dir_all(&dir).ok()?;

    let expected_bytes = (Y2K_PORTRAIT_DIM * Y2K_PORTRAIT_DIM * 4) as u64;
    for (idx, (bytes, accent_rgb, _tag)) in Y2K_ASSETS.iter().enumerate() {
        let out_path = dir.join(format!("y2k_{idx}.bgra"));
        let already_valid = std::fs::metadata(&out_path)
            .map(|m| m.is_file() && m.len() == expected_bytes)
            .unwrap_or(false);
        if already_valid {
            continue;
        }

        let src = image::load_from_memory(bytes).ok()?;
        let mut portrait = src
            .resize_to_fill(
                Y2K_PORTRAIT_DIM,
                Y2K_PORTRAIT_DIM,
                imageops::FilterType::CatmullRom,
            )
            .to_rgba8();

        // Subtle every-3-pixel Y2K CRT scanline pass
        for y in (0..Y2K_PORTRAIT_DIM).step_by(3) {
            for x in 0..Y2K_PORTRAIT_DIM {
                let px = portrait.get_pixel_mut(x, y);
                px[0] = ((px[0] as u16 * 84) / 100) as u8;
                px[1] = ((px[1] as u16 * 84) / 100) as u8;
                px[2] = ((px[2] as u16 * 84) / 100) as u8;
                px[3] = 255;
            }
        }

        let accent = Rgba([accent_rgb[0], accent_rgb[1], accent_rgb[2], 255]);
        let inner_dark = Rgba([12, 14, 22, 255]);
        let white = Rgba([244, 246, 252, 255]);

        draw_rect_outline(
            &mut portrait,
            0,
            0,
            Y2K_PORTRAIT_DIM,
            Y2K_PORTRAIT_DIM,
            4,
            accent,
        );
        draw_rect_outline(
            &mut portrait,
            4,
            4,
            Y2K_PORTRAIT_DIM - 8,
            Y2K_PORTRAIT_DIM - 8,
            2,
            inner_dark,
        );
        draw_y2k_star(&mut portrait, Y2K_PORTRAIT_DIM - 24, 24, 12, accent);
        draw_y2k_star(&mut portrait, 24, Y2K_PORTRAIT_DIM - 24, 9, white);

        let mut bgra = Vec::with_capacity(expected_bytes as usize);
        for px in portrait.pixels() {
            bgra.push(px[2]);
            bgra.push(px[1]);
            bgra.push(px[0]);
            bgra.push(255);
        }

        let tmp_path = dir.join(format!("y2k_{idx}.bgra.tmp"));
        std::fs::write(&tmp_path, &bgra).ok()?;
        let _ = std::fs::rename(&tmp_path, &out_path);
    }

    Some(dir)
}

fn fill_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
    let (mw, mh) = img.dimensions();
    for py in y..y.saturating_add(h).min(mh) {
        for px in x..x.saturating_add(w).min(mw) {
            img.put_pixel(px, py, color);
        }
    }
}

fn draw_rect_outline(
    img: &mut RgbaImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    thickness: u32,
    color: Rgba<u8>,
) {
    fill_rect(img, x, y, w, thickness, color);
    fill_rect(img, x, y + h.saturating_sub(thickness), w, thickness, color);
    fill_rect(img, x, y, thickness, h, color);
    fill_rect(img, x + w.saturating_sub(thickness), y, thickness, h, color);
}

fn draw_y2k_star(img: &mut RgbaImage, cx: u32, cy: u32, radius: i32, color: Rgba<u8>) {
    let (mw, mh) = img.dimensions();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let ax = dx.abs();
            let ay = dy.abs();
            if (ax * ay <= (radius / 2).max(1)) && (ax + ay <= radius) {
                let px = cx as i32 + dx;
                let py = cy as i32 + dy;
                if px >= 0 && py >= 0 && (px as u32) < mw && (py as u32) < mh {
                    img.put_pixel(px as u32, py as u32, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_next_loading_variant_cycles_all_eleven_themes() {
        let tmp = std::env::temp_dir().join(format!(
            "phaenna-deck-test-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);
        let mut seen = Vec::new();
        for i in 0..Y2K_ASSETS.len() {
            seen.push(draw_from_deck_file(&tmp, Y2K_ASSETS.len(), 1000 + i as u64));
        }
        let last_of_first_bag = *seen.last().unwrap();
        seen.sort();
        assert_eq!(seen, (0..Y2K_ASSETS.len()).collect::<Vec<_>>());

        // Second bag after reshuffle must never repeat the last card of the previous bag
        // and must again exhaust all 11 unique cards.
        let mut bag2 = Vec::new();
        for i in 0..Y2K_ASSETS.len() {
            bag2.push(draw_from_deck_file(&tmp, Y2K_ASSETS.len(), 9999 + i as u64));
        }
        assert_ne!(bag2[0], last_of_first_bag);
        bag2.sort();
        assert_eq!(bag2, (0..Y2K_ASSETS.len()).collect::<Vec<_>>());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_ensure_y2k_portrait_pack_creates_all_eleven_bgra_portraits() {
        let dir = ensure_y2k_portrait_pack().expect("should create BGRA Y2K portrait pack");
        let expected_len = (Y2K_PORTRAIT_DIM * Y2K_PORTRAIT_DIM * 4) as usize;
        for idx in 0..Y2K_ART_COUNT {
            let path = dir.join(format!("y2k_{idx}.bgra"));
            assert!(path.is_file(), "missing {}", path.display());
            let data = std::fs::read(&path).expect("should read BGRA portrait");
            assert_eq!(data.len(), expected_len);
            assert_eq!(data[3], 255);
            assert_eq!(data[expected_len - 1], 255);
        }
    }
}
