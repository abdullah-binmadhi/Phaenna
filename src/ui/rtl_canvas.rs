//! HarfBuzz-shaped (`cosmic-text`) connected Arabic / RTL lyric canvas renderer.
//!
//! Terminals render text in fixed-width monospace cells, which causes subtle gaps between
//! pre-shaped Arabic Presentation Forms-B glyphs in terminals without native BiDi/HarfBuzz
//! (such as Kitty). When pixel graphics are active (Kitty / Konsole HD / Sixel / iTerm2),
//! this module shapes Arabic & RTL lyric rows through `cosmic-text` (rustybuzz + swash +
//! system fonts) onto a crisp transparent RGBA image so cursive connections, Lam-Alef
//! ligatures, and diacritics render seamlessly with zero gaps.

use crate::ui::components::cover::build_stateful_protocol;
use base64::Engine as _;
use cosmic_text::{Align, Attrs, Buffer, Color as CtColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use ratatui::layout::Rect;
use ratatui::Frame;
use ratatui_image::{picker::ProtocolType, Resize, StatefulImage};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Cursor, Write};
use std::sync::{Mutex, OnceLock};

const KITTY_RTL_LYRICS_IMAGE_ID: u32 = 999_002;

#[derive(Default)]
struct KittyRtlCanvasState {
    pending_this_frame: Option<(Rect, u64)>,
    cached_png: Option<(u64, Vec<u8>)>,
    last_emitted_hash: Option<u64>,
    last_emitted_rect: Option<Rect>,
}

static KITTY_RTL_STATE: OnceLock<Mutex<KittyRtlCanvasState>> = OnceLock::new();

/// Clear per-frame pending marker at the start of every `ui::render_app` pass so the
/// Kitty image placement (`999_002`) auto-hides whenever a modal, menu, or other screen takes over.
pub fn begin_render_frame() {
    if let Some(lock) = KITTY_RTL_STATE.get() {
        if let Ok(mut guard) = lock.lock() {
            guard.pending_this_frame = None;
        }
    }
}

/// Atomically transmit or clear the dedicated Kitty Arabic/RTL lyrics image (`i=999002,p=1`)
/// inside `BeginSynchronizedUpdate..EndSynchronizedUpdate` (zero ghosting, zero flicker,
/// full alpha transparency over Kitty's background, without flushing album covers).
pub fn flush_kitty_rtl_lyrics<W: Write>(out: &mut W, flushed_all_kitty: bool) {
    let Some(lock) = KITTY_RTL_STATE.get() else {
        return;
    };
    let Ok(mut guard) = lock.lock() else {
        return;
    };
    let Some((rect, hash)) = guard.pending_this_frame else {
        if guard.last_emitted_rect.is_some() {
            let _ = write!(out, "\x1b_Ga=d,d=i,i={KITTY_RTL_LYRICS_IMAGE_ID},q=2\x1b\\");
            guard.last_emitted_rect = None;
            guard.last_emitted_hash = None;
        }
        return;
    };
    let unchanged = !flushed_all_kitty
        && guard.last_emitted_hash == Some(hash)
        && guard.last_emitted_rect == Some(rect);
    if unchanged {
        return;
    }
    let Some((cached_hash, ref png_bytes)) = guard.cached_png else {
        return;
    };
    if cached_hash != hash || png_bytes.is_empty() {
        return;
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    let raw = b64.as_bytes();
    // Save cursor, move to exact top-left of lyrics pane, atomically replace i=999002 p=1
    let _ = write!(out, "\x1b7\x1b[{};{}H", rect.y + 1, rect.x + 1);
    const CHUNK: usize = 4096;
    let mut offset = 0usize;
    let mut first = true;
    while offset < raw.len() {
        let end = (offset + CHUNK).min(raw.len());
        let more = if end < raw.len() { 1 } else { 0 };
        let chunk = std::str::from_utf8(&raw[offset..end]).unwrap_or("");
        if first {
            let _ = write!(
                out,
                "\x1b_Ga=T,f=100,i={KITTY_RTL_LYRICS_IMAGE_ID},p=1,c={},r={},C=1,q=2,m={more};{chunk}\x1b\\",
                rect.width, rect.height
            );
            first = false;
        } else {
            let _ = write!(out, "\x1b_Gm={more},q=2;{chunk}\x1b\\");
        }
        offset = end;
    }
    let _ = write!(out, "\x1b8");
    guard.last_emitted_hash = Some(hash);
    guard.last_emitted_rect = Some(rect);
}

struct RtlTextEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
    preferred_family: Option<String>,
}

static RTL_ENGINE: OnceLock<Mutex<RtlTextEngine>> = OnceLock::new();

fn with_rtl_engine<R>(f: impl FnOnce(&mut RtlTextEngine) -> R) -> Option<R> {
    let lock = RTL_ENGINE.get_or_init(|| {
        let font_system = FontSystem::new();
        let preferred_family = pick_best_arabic_family(&font_system);
        Mutex::new(RtlTextEngine {
            font_system,
            swash_cache: SwashCache::new(),
            preferred_family,
        })
    });
    lock.lock().ok().map(|mut guard| f(&mut guard))
}

fn pick_best_arabic_family(fs: &FontSystem) -> Option<String> {
    const CANDIDATES: [&str; 10] = [
        "Noto Sans Arabic",
        "Noto Naskh Arabic",
        "Vazirmatn",
        "IBM Plex Sans Arabic",
        "Cairo",
        "Geeza Pro",
        "SF Arabic",
        "Segoe UI",
        "DejaVu Sans",
        "Arial",
    ];
    for wanted in CANDIDATES {
        if fs.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(wanted))
        }) {
            return Some(wanted.to_string());
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RtlLyricRole {
    Active,
    Next,
    Future,
    Past,
    Accent,
    Dim,
}

#[derive(Debug, Clone)]
pub struct RtlCanvasRow {
    pub text: String,
    pub role: RtlLyricRole,
    /// Optional 0..=100 quantized karaoke sweep progress for `Active` rows.
    pub sweep_pct: Option<u8>,
}

/// Returns `true` when the terminal supports crisp inline pixel graphics for the Arabic canvas.
pub fn supports_pixel_lyrics_canvas(state: &crate::state::AppState) -> bool {
    if state.config.arabic_text_shaping != crate::config::ArabicTextShaping::Connected {
        return false;
    }
    if state.config.thumbnail_style == crate::config::ThumbnailStyle::ClassicHalfblock {
        return false;
    }
    state.picker.is_some()
}

fn role_rgba(role: RtlLyricRole) -> [u8; 3] {
    match role {
        RtlLyricRole::Active => [30, 215, 96],   // Spotify green
        RtlLyricRole::Next => [222, 228, 240],   // Crisp soft white
        RtlLyricRole::Future => [165, 174, 188], // Clean silver
        RtlLyricRole::Past => [118, 126, 140],   // Soft dim grey
        RtlLyricRole::Accent => [56, 189, 248],  // Cyan accent
        RtlLyricRole::Dim => [110, 118, 132],    // Muted marker
    }
}

fn hash_canvas_rows(rows: &[RtlCanvasRow], centered: bool, px_w: u32, px_h: u32) -> u64 {
    let mut h = DefaultHasher::new();
    centered.hash(&mut h);
    px_w.hash(&mut h);
    px_h.hash(&mut h);
    rows.len().hash(&mut h);
    for r in rows {
        r.text.hash(&mut h);
        r.role.hash(&mut h);
        r.sweep_pct.hash(&mut h);
    }
    h.finish()
}

/// Rasterize visible lyric rows onto a transparent RGBA canvas with true HarfBuzz Arabic joining.
pub fn rasterize_rtl_lyrics(
    rows: &[RtlCanvasRow],
    px_w: u32,
    px_h: u32,
    cell_h: u32,
    centered: bool,
) -> Option<DynamicImage> {
    if px_w < 32 || px_h < 16 || rows.is_empty() {
        return None;
    }
    with_rtl_engine(|engine| {
        let mut img = RgbaImage::from_pixel(px_w, px_h, Rgba([0, 0, 0, 0]));
        let row_h = cell_h.max(14) as f32;
        let base_font_size = (row_h * 0.72).clamp(11.0, 28.0);
        let pad_x = (px_w as f32 * 0.03).clamp(6.0, 20.0);
        let avail_w = (px_w as f32 - pad_x * 2.0).max(24.0);

        let family = engine
            .preferred_family
            .as_deref()
            .map(Family::Name)
            .unwrap_or(Family::SansSerif);

        for (idx, row) in rows.iter().enumerate() {
            let y_top = (idx as f32 * row_h) as i32;
            if y_top >= px_h as i32 {
                break;
            }
            let trimmed = row.text.trim();
            if trimmed.is_empty() {
                continue;
            }

            let is_active = row.role == RtlLyricRole::Active;
            let mut font_size = if is_active {
                (base_font_size * 1.06).min(row_h * 0.86)
            } else {
                base_font_size
            };
            let is_rtl_line = crate::ui::bidi::contains_rtl(trimmed);
            let align = if centered {
                Align::Center
            } else if is_rtl_line {
                Align::Right
            } else {
                Align::Left
            };
            let weight = if is_active {
                Weight::BOLD
            } else {
                Weight::NORMAL
            };
            let [r_c, g_c, b_c] = role_rgba(row.role);
            let attrs = Attrs::new()
                .family(family)
                .weight(weight)
                .color(CtColor::rgb(r_c, g_c, b_c));

            // Keep every lyric row strictly single-line within its cell slot: if proportional
            // Arabic/mixed shaping would wrap onto a second line, gently shrink font_size to fit.
            let mut buffer = {
                let line_h = row_h.max(font_size * 1.15);
                let mut b = Buffer::new(&mut engine.font_system, Metrics::new(font_size, line_h));
                b.set_size(Some(avail_w), Some(line_h * 2.0));
                b.set_text(trimmed, &attrs, Shaping::Advanced, Some(align));
                b.shape_until_scroll(&mut engine.font_system, false);
                b
            };
            let mut shrink_steps = 0u8;
            while buffer.layout_runs().count() > 1 && font_size > 10.5 && shrink_steps < 5 {
                font_size = (font_size * 0.86).max(10.0);
                let line_h = row_h.max(font_size * 1.15);
                buffer = Buffer::new(&mut engine.font_system, Metrics::new(font_size, line_h));
                buffer.set_size(Some(avail_w), Some(line_h * 2.0));
                buffer.set_text(trimmed, &attrs, Shaping::Advanced, Some(align));
                buffer.shape_until_scroll(&mut engine.font_system, false);
                shrink_steps += 1;
            }

            // Compute horizontal bounding span of rendered glyphs for smooth active-line karaoke sweep
            let mut min_x = f32::MAX;
            let mut max_x = f32::MIN;
            if is_active && row.sweep_pct.is_some() {
                for run in buffer.layout_runs() {
                    for glyph in run.glyphs.iter() {
                        min_x = min_x.min(glyph.x);
                        max_x = max_x.max(glyph.x + glyph.w);
                    }
                }
            }
            let sweep_split_x = if is_active {
                row.sweep_pct.and_then(|pct| {
                    if max_x > min_x + 4.0 {
                        let frac = (pct.min(100) as f32) / 100.0;
                        // RTL sweeps right-to-left; LTR sweeps left-to-right
                        if is_rtl_line {
                            Some((max_x - (max_x - min_x) * frac, true))
                        } else {
                            Some((min_x + (max_x - min_x) * frac, false))
                        }
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            // Subtle active marker pill on the leading edge of the active line
            if is_active {
                let bar_w = 3i32;
                let bar_x = if is_rtl_line && !centered {
                    (px_w as i32 - (pad_x as i32 / 2) - bar_w).max(0)
                } else {
                    (pad_x as i32 / 2).max(1)
                };
                let bar_y0 = (y_top + (row_h * 0.22) as i32).max(0);
                let bar_y1 = (y_top + (row_h * 0.78) as i32).min(px_h as i32);
                for by in bar_y0..bar_y1 {
                    for bx in bar_x..(bar_x + bar_w).min(px_w as i32) {
                        img.put_pixel(bx as u32, by as u32, Rgba([30, 215, 96, 235]));
                    }
                }
            }

            let offset_x = pad_x as i32;
            let row_y_end = (y_top + row_h as i32).min(px_h as i32);
            buffer.draw(
                &mut engine.font_system,
                &mut engine.swash_cache,
                CtColor::rgb(r_c, g_c, b_c),
                |gx, gy, _gw, _gh, color| {
                    let a = color.a();
                    if a == 0 {
                        return;
                    }
                    let px = gx + offset_x;
                    let py = gy + y_top;
                    if px < 0 || py < y_top || px >= px_w as i32 || py >= row_y_end {
                        return;
                    }
                    let (pr, pg, pb) = if let Some((split_x, rtl_dir)) = sweep_split_x {
                        let sung = if rtl_dir {
                            (gx as f32) >= split_x
                        } else {
                            (gx as f32) <= split_x
                        };
                        if sung {
                            (30u8, 215u8, 96u8)
                        } else {
                            (218u8, 226u8, 238u8)
                        }
                    } else {
                        (color.r(), color.g(), color.b())
                    };
                    let dst = img.get_pixel_mut(px as u32, py as u32);
                    // Alpha-over onto transparent canvas
                    let src_a = a as f32 / 255.0;
                    let dst_a = dst[3] as f32 / 255.0;
                    let out_a = src_a + dst_a * (1.0 - src_a);
                    if out_a > 0.001 {
                        let blend = |sc: u8, dc: u8| -> u8 {
                            (((sc as f32 * src_a) + (dc as f32 * dst_a * (1.0 - src_a))) / out_a)
                                .round()
                                .clamp(0.0, 255.0) as u8
                        };
                        dst[0] = blend(pr, dst[0]);
                        dst[1] = blend(pg, dst[1]);
                        dst[2] = blend(pb, dst[2]);
                        dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                },
            );
        }

        DynamicImage::ImageRgba8(img)
    })
}

/// Render HarfBuzz-shaped Arabic/RTL lyric rows into `area` using the active inline image protocol.
/// Returns `true` if rendered cleanly as pixel graphics; `false` if the caller should fall back to TUI text.
pub fn render_rtl_lyrics_canvas(
    frame: &mut Frame,
    area: Rect,
    rows: &[RtlCanvasRow],
    centered: bool,
    state: &mut crate::state::AppState,
) -> bool {
    if area.width < 8 || area.height < 2 || rows.is_empty() || !supports_pixel_lyrics_canvas(state) {
        return false;
    }
    let Some(ref picker) = state.picker else {
        return false;
    };
    let (fw, fh) = picker.font_size;
    let cell_w = fw.max(6) as u32;
    let cell_h = fh.max(14) as u32;
    let px_w = (area.width as u32 * cell_w).min(1920);
    let px_h = (area.height as u32 * cell_h).min(1440);
    let hash = hash_canvas_rows(rows, centered, px_w, px_h);

    // On Kitty, render via dedicated image ID `999_002` (`p=1`) flushed atomically after
    // `terminal.draw` inside `BeginSynchronizedUpdate` so transparent scrolling/active lines
    // replace cleanly in-place with zero ghosting and zero album-art flicker.
    if picker.protocol_type == ProtocolType::Kitty {
        let lock = KITTY_RTL_STATE.get_or_init(|| Mutex::new(KittyRtlCanvasState::default()));
        if let Ok(mut guard) = lock.lock() {
            let already_cached = guard
                .cached_png
                .as_ref()
                .is_some_and(|(h, bytes)| *h == hash && !bytes.is_empty());
            if !already_cached {
                let Some(img) = rasterize_rtl_lyrics(rows, px_w, px_h, cell_h, centered) else {
                    return false;
                };
                let mut png_buf = Vec::new();
                if img
                    .write_to(&mut Cursor::new(&mut png_buf), ImageFormat::Png)
                    .is_err()
                {
                    return false;
                }
                guard.cached_png = Some((hash, png_buf));
            }
            guard.pending_this_frame = Some((area, hash));
            return true;
        }
        return false;
    }

    let cache_id = format!("__rtl_lyr_{hash:016x}__");
    let key = (cache_id, area.width, area.height);

    if !state.image_cache.contains_key(&key) {
        let Some(img) = rasterize_rtl_lyrics(rows, px_w, px_h, cell_h, centered) else {
            return false;
        };
        let use_konsole_hd = state.use_konsole_cell_iterm2;
        if let Some(ref mut picker_mut) = state.picker {
            let proto = build_stateful_protocol(picker_mut, img, use_konsole_hd);
            state.image_cache.insert(key.clone(), proto);
            state.image_cache_order.push_back(key.clone());
            // Keep transient lyric canvas frames bounded so memory stays tiny
            while state.image_cache_order.len() > 160 {
                if let Some(old_k) = state.image_cache_order.pop_front() {
                    if old_k != key {
                        state.image_cache.remove(&old_k);
                    }
                }
            }
        }
    }

    if let Some(proto) = state.image_cache.get_mut(&key) {
        frame.render_stateful_widget(
            StatefulImage::new(None).resize(Resize::Fit(None)),
            area,
            proto,
        );
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rasterize_connected_arabic_lyrics_produces_visible_pixels() {
        let rows = vec![
            RtlCanvasRow {
                text: "عينيك في عيني جات".to_string(),
                role: RtlLyricRole::Active,
                sweep_pct: Some(50),
            },
            RtlCanvasRow {
                text: "ضحكة صغيرة".to_string(),
                role: RtlLyricRole::Next,
                sweep_pct: None,
            },
            RtlCanvasRow {
                text: "داب قلبي داب قلبي".to_string(),
                role: RtlLyricRole::Future,
                sweep_pct: None,
            },
        ];
        let img = rasterize_rtl_lyrics(&rows, 420, 96, 24, false)
            .expect("cosmic-text should rasterize Arabic lyrics");
        let rgba = img.to_rgba8();
        let non_transparent = rgba.pixels().filter(|p| p[3] > 20).count();
        assert!(
            non_transparent > 80,
            "expected crisp rendered Arabic glyph pixels, got {non_transparent}"
        );
    }

    #[test]
    fn test_long_mixed_arabic_row_never_bleeds_into_adjacent_row() {
        let rows = vec![
            RtlCanvasRow {
                text: "خليك في بالي بايت.. بايت شوفة من عينيك قلبي on fire نغرقو we rise".to_string(),
                role: RtlLyricRole::Next,
                sweep_pct: None,
            },
            RtlCanvasRow {
                text: String::new(),
                role: RtlLyricRole::Dim,
                sweep_pct: None,
            },
        ];
        let img = rasterize_rtl_lyrics(&rows, 260, 48, 24, false)
            .expect("should rasterize narrow mixed line");
        let rgba = img.to_rgba8();
        let mut row1_pixels = 0usize;
        for y in 24..48 {
            for x in 0..260 {
                if rgba.get_pixel(x, y)[3] > 0 {
                    row1_pixels += 1;
                }
            }
        }
        assert_eq!(
            row1_pixels, 0,
            "row 0 must stay strictly clamped inside its 24px slot and never bleed into row 1"
        );
    }
}
