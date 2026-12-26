//! Unicode BiDi (UAX #9) visual reordering, Arabic/Persian/Urdu contextual shaping,
//! and terminal display-width helpers for clean multilingual TUI rendering.

use std::sync::atomic::{AtomicBool, Ordering};
use unicode_bidi::BidiInfo;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

static NATIVE_TERMINAL_SHAPING: AtomicBool = AtomicBool::new(false);

/// Configure whether `shape_tui_line` passes logical RTL text directly to a BiDi-capable terminal.
pub fn set_native_terminal_shaping(enabled: bool) {
    NATIVE_TERMINAL_SHAPING.store(enabled, Ordering::Relaxed);
}

#[inline]
pub fn is_native_terminal_shaping() -> bool {
    NATIVE_TERMINAL_SHAPING.load(Ordering::Relaxed)
}

/// Returns `true` if `ch` belongs to a right-to-left script (Hebrew, Arabic, Syriac, Thaana, etc.).
#[inline]
pub fn is_rtl_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0590..=0x05FF // Hebrew
        | 0x0600..=0x06FF // Arabic
        | 0x0700..=0x074F // Syriac
        | 0x0750..=0x077F // Arabic Supplement
        | 0x0780..=0x07BF // Thaana
        | 0x07C0..=0x07FF // NKo
        | 0x0800..=0x085F // Samaritan / Mandaic
        | 0x08A0..=0x08FF // Arabic Extended-A
        | 0xFB1D..=0xFDFF // Hebrew & Arabic Presentation Forms-A
        | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
    )
}

#[inline]
pub fn contains_rtl(s: &str) -> bool {
    !s.is_ascii() && s.chars().any(is_rtl_char)
}

#[inline]
fn contains_arabic(s: &str) -> bool {
    !s.is_ascii()
        && s.chars().any(|c| {
            matches!(
                c as u32,
                0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF
            )
        })
}

#[inline]
fn is_arabic_transparent(c: char) -> bool {
    matches!(
        c as u32,
        0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED | 0x0610..=0x061A
    )
}

#[inline]
fn is_combining_mark(c: char) -> bool {
    c.width() == Some(0) && !c.is_control()
}

/// Contextual presentation forms `(isolated, final, initial, medial)`.
/// `None` in `initial`/`medial` means right-joining only (does not connect to the following letter).
fn arabic_forms(c: char) -> Option<(char, char, Option<char>, Option<char>)> {
    match c {
        // Non-joining
        '\u{0621}' => Some(('\u{FE80}', '\u{FE80}', None, None)), // ء HAMZA
        // Right-joining only
        '\u{0622}' => Some(('\u{FE81}', '\u{FE82}', None, None)), // آ ALEF MADDA
        '\u{0623}' => Some(('\u{FE83}', '\u{FE84}', None, None)), // أ ALEF HAMZA ABOVE
        '\u{0624}' => Some(('\u{FE85}', '\u{FE86}', None, None)), // ؤ WAW HAMZA
        '\u{0625}' => Some(('\u{FE87}', '\u{FE88}', None, None)), // إ ALEF HAMZA BELOW
        '\u{0627}' => Some(('\u{FE8D}', '\u{FE8E}', None, None)), // ا ALEF
        '\u{0629}' => Some(('\u{FE93}', '\u{FE94}', None, None)), // ة TEH MARBUTA
        '\u{062F}' => Some(('\u{FEA9}', '\u{FEAA}', None, None)), // د DAL
        '\u{0630}' => Some(('\u{FEAB}', '\u{FEAC}', None, None)), // ذ THAL
        '\u{0631}' => Some(('\u{FEAD}', '\u{FEAE}', None, None)), // ر REH
        '\u{0632}' => Some(('\u{FEAF}', '\u{FEB0}', None, None)), // ز ZAIN
        '\u{0648}' => Some(('\u{FEED}', '\u{FEEE}', None, None)), // و WAW
        '\u{0649}' => Some(('\u{FEEF}', '\u{FEF0}', None, None)), // ى ALEF MAKSURA
        '\u{0698}' => Some(('\u{FB8A}', '\u{FB8B}', None, None)), // ژ JEH (Persian/Urdu)
        '\u{0688}' => Some(('\u{FB88}', '\u{FB89}', None, None)), // ڈ DDAL (Urdu)
        '\u{0691}' => Some(('\u{FB8C}', '\u{FB8D}', None, None)), // ڑ RREH (Urdu)
        '\u{06D2}' => Some(('\u{FBAE}', '\u{FBAF}', None, None)), // ے YEH BARREE (Urdu)
        '\u{06C0}' => Some(('\u{FBA4}', '\u{FBA5}', None, None)), // ۀ HEH WITH YEH ABOVE
        // Dual-joining standard Arabic
        '\u{0626}' => Some(('\u{FE89}', '\u{FE8A}', Some('\u{FE8B}'), Some('\u{FE8C}'))), // ئ YEH HAMZA
        '\u{0628}' => Some(('\u{FE8F}', '\u{FE90}', Some('\u{FE91}'), Some('\u{FE92}'))), // ب BEH
        '\u{062A}' => Some(('\u{FE95}', '\u{FE96}', Some('\u{FE97}'), Some('\u{FE98}'))), // ت TEH
        '\u{062B}' => Some(('\u{FE99}', '\u{FE9A}', Some('\u{FE9B}'), Some('\u{FE9C}'))), // ث THEH
        '\u{062C}' => Some(('\u{FE9D}', '\u{FE9E}', Some('\u{FE9F}'), Some('\u{FEA0}'))), // ج JEEM
        '\u{062D}' => Some(('\u{FEA1}', '\u{FEA2}', Some('\u{FEA3}'), Some('\u{FEA4}'))), // ح HAH
        '\u{062E}' => Some(('\u{FEA5}', '\u{FEA6}', Some('\u{FEA7}'), Some('\u{FEA8}'))), // خ KHAH
        '\u{0633}' => Some(('\u{FEB1}', '\u{FEB2}', Some('\u{FEB3}'), Some('\u{FEB4}'))), // س SEEN
        '\u{0634}' => Some(('\u{FEB5}', '\u{FEB6}', Some('\u{FEB7}'), Some('\u{FEB8}'))), // ش SHEEN
        '\u{0635}' => Some(('\u{FEB9}', '\u{FEBA}', Some('\u{FEBB}'), Some('\u{FEBC}'))), // ص SAD
        '\u{0636}' => Some(('\u{FEBD}', '\u{FEBE}', Some('\u{FEBF}'), Some('\u{FEC0}'))), // ض DAD
        '\u{0637}' => Some(('\u{FEC1}', '\u{FEC2}', Some('\u{FEC3}'), Some('\u{FEC4}'))), // ط TAH
        '\u{0638}' => Some(('\u{FEC5}', '\u{FEC6}', Some('\u{FEC7}'), Some('\u{FEC8}'))), // ظ ZAH
        '\u{0639}' => Some(('\u{FEC9}', '\u{FECA}', Some('\u{FECB}'), Some('\u{FECC}'))), // ع AIN
        '\u{063A}' => Some(('\u{FECD}', '\u{FECE}', Some('\u{FECF}'), Some('\u{FED0}'))), // غ GHAIN
        '\u{0640}' => Some(('\u{0640}', '\u{0640}', Some('\u{0640}'), Some('\u{0640}'))), // ـ TATWEEL
        '\u{0641}' => Some(('\u{FED1}', '\u{FED2}', Some('\u{FED3}'), Some('\u{FED4}'))), // ف FEH
        '\u{0642}' => Some(('\u{FED5}', '\u{FED6}', Some('\u{FED7}'), Some('\u{FED8}'))), // ق QAF
        '\u{0643}' => Some(('\u{FED9}', '\u{FEDA}', Some('\u{FEDB}'), Some('\u{FEDC}'))), // ك KAF
        '\u{0644}' => Some(('\u{FEDD}', '\u{FEDE}', Some('\u{FEDF}'), Some('\u{FEE0}'))), // ل LAM
        '\u{0645}' => Some(('\u{FEE1}', '\u{FEE2}', Some('\u{FEE3}'), Some('\u{FEE4}'))), // م MEEM
        '\u{0646}' => Some(('\u{FEE5}', '\u{FEE6}', Some('\u{FEE7}'), Some('\u{FEE8}'))), // ن NOON
        '\u{0647}' => Some(('\u{FEE9}', '\u{FEEA}', Some('\u{FEEB}'), Some('\u{FEEC}'))), // ه HEH
        '\u{064A}' => Some(('\u{FEF1}', '\u{FEF2}', Some('\u{FEF3}'), Some('\u{FEF4}'))), // ي YEH
        // Dual-joining Persian / Urdu extensions
        '\u{067E}' => Some(('\u{FB56}', '\u{FB57}', Some('\u{FB58}'), Some('\u{FB59}'))), // پ PEH
        '\u{0686}' => Some(('\u{FB7A}', '\u{FB7B}', Some('\u{FB7C}'), Some('\u{FB7D}'))), // چ TCHEH
        '\u{06A9}' => Some(('\u{FB8E}', '\u{FB8F}', Some('\u{FB90}'), Some('\u{FB91}'))), // ک KEHEH
        '\u{06AF}' => Some(('\u{FB92}', '\u{FB93}', Some('\u{FB94}'), Some('\u{FB95}'))), // گ GAF
        '\u{06CC}' => Some(('\u{FBFC}', '\u{FBFD}', Some('\u{FBFE}'), Some('\u{FBFF}'))), // ی FARSI YEH
        '\u{0679}' => Some(('\u{FB66}', '\u{FB67}', Some('\u{FB68}'), Some('\u{FB69}'))), // ٹ TTEH
        '\u{06BA}' => Some(('\u{FB9E}', '\u{FB9F}', None, None)),                          // ں NOON GHUNNA
        '\u{06BE}' => Some(('\u{FBAA}', '\u{FBAB}', Some('\u{FBAC}'), Some('\u{FBAD}'))), // ھ HEH DOACHASHMEE
        '\u{06C1}' => Some(('\u{FBA6}', '\u{FBA7}', Some('\u{FBA8}'), Some('\u{FBA9}'))), // ہ HEH GOAL
        _ => None,
    }
}

fn can_join_left(c: char) -> bool {
    arabic_forms(c)
        .map(|(_, _, init, _)| init.is_some())
        .unwrap_or(false)
}

fn can_join_right(c: char) -> bool {
    // Every letter in `arabic_forms` except standalone HAMZA (U+0621) joins on its right.
    c != '\u{0621}' && arabic_forms(c).is_some()
}

fn lam_alef_ligature(alef: char, join_prev: bool) -> Option<char> {
    match (alef, join_prev) {
        ('\u{0622}', false) => Some('\u{FEF5}'), // ﻵ
        ('\u{0622}', true) => Some('\u{FEF6}'),  // ﻶ
        ('\u{0623}', false) => Some('\u{FEF7}'), // ﻷ
        ('\u{0623}', true) => Some('\u{FEF8}'),  // ﻸ
        ('\u{0625}', false) => Some('\u{FEF9}'), // ﻹ
        ('\u{0625}', true) => Some('\u{FEFA}'),  // ﻺ
        ('\u{0627}', false) => Some('\u{FEFB}'), // ﻻ
        ('\u{0627}', true) => Some('\u{FEFC}'),  // ﻼ
        _ => None,
    }
}

/// Convert logical Arabic/Persian/Urdu characters into contextual Presentation Forms
/// (with Lam-Alef ligatures) so terminals without native shaping display connected letters.
pub fn shape_arabic(input: &str) -> String {
    if !contains_arabic(input) {
        return input.to_string();
    }
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());

    let mut i = 0usize;
    while i < len {
        let c = chars[i];
        if is_arabic_transparent(c) {
            out.push(c);
            i += 1;
            continue;
        }

        // Find previous non-transparent char
        let prev_char = (0..i)
            .rev()
            .map(|j| chars[j])
            .find(|&ch| !is_arabic_transparent(ch));
        let prev_joins = prev_char.map(can_join_left).unwrap_or(false);

        // Check Lam-Alef ligature (skipping any transparent tashkeel between Lam and Alef)
        if c == '\u{0644}' {
            let mut next_idx = i + 1;
            while next_idx < len && is_arabic_transparent(chars[next_idx]) {
                next_idx += 1;
            }
            if next_idx < len {
                if let Some(lig) = lam_alef_ligature(chars[next_idx], prev_joins) {
                    out.push(lig);
                    for &mark in &chars[i + 1..next_idx] {
                        out.push(mark);
                    }
                    i = next_idx + 1;
                    continue;
                }
            }
        }

        if let Some((iso, fin, init_opt, med_opt)) = arabic_forms(c) {
            let next_char = (i + 1..len)
                .map(|j| chars[j])
                .find(|&ch| !is_arabic_transparent(ch));
            let next_joins = next_char.map(can_join_right).unwrap_or(false) && init_opt.is_some();

            let shaped = match (prev_joins && can_join_right(c), next_joins) {
                (true, true) => med_opt.unwrap_or(fin),
                (true, false) => fin,
                (false, true) => init_opt.unwrap_or(iso),
                (false, false) => iso,
            };
            out.push(shaped);
        } else {
            out.push(c);
        }
        i += 1;
    }

    out
}

#[inline]
fn mirror_rtl_bracket(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => c,
    }
}

/// Reverse an RTL run while keeping combining marks attached *after* their base character
/// and mirroring paired brackets.
fn reverse_rtl_run(run: &str) -> String {
    let mut clusters: Vec<String> = Vec::new();
    for ch in run.chars() {
        if is_combining_mark(ch) {
            if let Some(last) = clusters.last_mut() {
                last.push(ch);
                continue;
            }
        }
        let mut s = String::new();
        s.push(mirror_rtl_bracket(ch));
        clusters.push(s);
    }
    let mut out = String::with_capacity(run.len());
    for cluster in clusters.into_iter().rev() {
        out.push_str(&cluster);
    }
    out
}

/// Convert a single logical display line into visual order for `ratatui` cell rendering.
/// Fast-paths ASCII and pure-LTR text with zero overhead; shapes Arabic and applies
/// UAX #9 Unicode BiDi reordering for Hebrew, Arabic, Persian, Urdu, and mixed RTL+LTR lines.
pub fn shape_tui_line(line: &str) -> String {
    if !contains_rtl(line) || is_native_terminal_shaping() {
        return line.to_string();
    }
    let shaped = shape_arabic(line);
    let bidi_info = BidiInfo::new(&shaped, None);
    let mut out = String::with_capacity(shaped.len());

    for (p_idx, para) in bidi_info.paragraphs.iter().enumerate() {
        if p_idx > 0 {
            out.push('\n');
        }
        let line_range = para.range.clone();
        let (levels, runs) = bidi_info.visual_runs(para, line_range);
        for run in runs {
            let slice = &shaped[run.clone()];
            if levels[run.start].is_rtl() {
                out.push_str(&reverse_rtl_run(slice));
            } else {
                out.push_str(slice);
            }
        }
    }

    out
}

/// True terminal display width in columns (CJK/emoji = 2, combining marks = 0).
#[inline]
pub fn display_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Truncate `s` to fit within `max_cols` terminal columns without splitting wide characters,
/// then apply RTL/Arabic shaping for TUI rendering.
pub fn truncate_to_width(s: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if display_width(s) <= max_cols {
        return shape_tui_line(s);
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > max_cols {
            break;
        }
        out.push(ch);
        used += w;
    }
    shape_tui_line(&out)
}

/// Truncate `s` on a clean word boundary within `max_cols` terminal columns (adding `…` if cut),
/// then apply RTL/Arabic shaping for TUI rendering.
#[allow(dead_code)]
pub fn truncate_words_width(s: &str, max_cols: usize) -> String {
    let trimmed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_cols == 0 {
        return String::new();
    }
    if display_width(&trimmed) <= max_cols {
        return shape_tui_line(&trimmed);
    }
    if max_cols <= 2 {
        return truncate_to_width(&trimmed, max_cols);
    }
    let budget = max_cols - 1; // reserve 1 col for '…'
    let mut out = String::new();
    let mut used = 0usize;

    for word in trimmed.split_whitespace() {
        let ww = display_width(word);
        let sep = if out.is_empty() { 0 } else { 1 };
        if used + sep + ww <= budget {
            if sep > 0 {
                out.push(' ');
                used += 1;
            }
            out.push_str(word);
            used += ww;
        } else {
            if out.is_empty() {
                // Single long word (e.g. CJK without spaces or URL): slice cleanly by width
                for ch in word.chars() {
                    let cw = ch.width().unwrap_or(0);
                    if used + cw > budget {
                        break;
                    }
                    out.push(ch);
                    used += cw;
                }
            }
            break;
        }
    }
    out.push('…');
    shape_tui_line(&out)
}

/// Wrap text cleanly on word boundaries using true terminal column widths,
/// then apply RTL/Arabic visual shaping to each resulting line.
pub fn wrap_words_width(text: &str, max_cols: usize) -> Vec<String> {
    let width = max_cols.max(4);
    let mut lines = Vec::new();

    for raw_para in text.lines() {
        let trimmed = raw_para.trim();
        if trimmed.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut cur_w = 0usize;

        for word in trimmed.split_whitespace() {
            let ww = display_width(word);
            if cur_w == 0 {
                if ww <= width {
                    current.push_str(word);
                    cur_w = ww;
                } else {
                    // Long word (e.g. CJK sentence without spaces or URL)
                    for ch in word.chars() {
                        let cw = ch.width().unwrap_or(0);
                        if cur_w > 0 && cur_w + cw > width {
                            lines.push(shape_tui_line(&current));
                            current.clear();
                            cur_w = 0;
                        }
                        current.push(ch);
                        cur_w += cw;
                    }
                }
            } else if cur_w + 1 + ww <= width {
                current.push(' ');
                current.push_str(word);
                cur_w += 1 + ww;
            } else {
                lines.push(shape_tui_line(&current));
                current.clear();
                cur_w = 0;
                if ww <= width {
                    current.push_str(word);
                    cur_w = ww;
                } else {
                    for ch in word.chars() {
                        let cw = ch.width().unwrap_or(0);
                        if cur_w > 0 && cur_w + cw > width {
                            lines.push(shape_tui_line(&current));
                            current.clear();
                            cur_w = 0;
                        }
                        current.push(ch);
                        cur_w += cw;
                    }
                }
            }
        }
        if !current.is_empty() {
            lines.push(shape_tui_line(&current));
        }
    }

    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hebrew_bidi_visual_order_and_mixed_numbers() {
        // Logical "שלום" (shin, lamed, vav, mem-sofit) -> visual LTR cells must be "םולש"
        // so reading right-to-left reads "שלום".
        assert_eq!(shape_tui_line("שלום"), "םולש");

        // Mixed Hebrew + LTR number: numbers stay LTR ("2026") while Hebrew words reverse.
        let mixed = shape_tui_line("שלום 2026 עולם");
        assert!(mixed.contains("2026"));
        assert!(mixed.contains("םולש"));
        assert!(mixed.contains("םלוע"));
        // In RTL paragraph, first logical word "שלום" appears on the RIGHT (end of string).
        assert!(mixed.ends_with("םולש"));
        assert!(mixed.starts_with("םלוע"));
    }

    #[test]
    fn test_arabic_shaping_lam_alef_and_bidi() {
        // "سلام" (seen, lam, alef, meem) -> lam+alef ligature + joined forms + visual RTL
        let shaped = shape_arabic("سلام");
        assert!(shaped.contains('\u{FEFC}')); // final Lam-Alef ligature ﻼ
        let visual = shape_tui_line("سلام");
        assert_eq!(visual.chars().count(), 3); // meem + lam-alef + seen
        // First logical letter (seen initial \u{FEB3}) must end up on the right!
        assert_eq!(visual.chars().last(), Some('\u{FEB3}'));
    }

    #[test]
    fn test_cjk_display_width_wrap_and_truncate() {
        let cjk = "日本語タイトルのテスト動画再生";
        let trunc = truncate_words_width(cjk, 10);
        assert!(display_width(&trunc) <= 10);
        assert!(trunc.ends_with('…'));

        let wrapped = wrap_words_width(cjk, 10);
        assert!(wrapped.len() >= 3);
        for line in &wrapped {
            assert!(display_width(line) <= 10);
        }
    }

    #[test]
    fn test_ascii_fast_path_unchanged() {
        let s = "Hello, Phaenna v1.8 (4K HDR)!";
        assert_eq!(shape_tui_line(s), s);
    }
}
