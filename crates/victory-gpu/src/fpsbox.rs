//! The frame rate and the machine's load, drawn into the top left corner of
//! every frame shown.
//!
//! The window's caption has the frame rate, but a capture of the window's
//! picture (a stream) does not carry the caption. Here the numbers are part
//! of the picture: a small box of text copied onto the swap chain's back
//! buffer right after the title's frame, before it is presented. The
//! title's own frame is not touched, so saved frames and everything read
//! back from it are as before.
//!
//! The box has six lines, new once a second:
//!
//! ```text
//! 5.8 FPS  172 MS            the frames shown a second and a frame's time
//! CPU 31%  GAME 5.2 CORES    all processors, all programs; this process
//! TOP THREAD 97%             this process's busiest thread, of one processor
//! GPU 41%  GAME 38%          the card's busiest engine: all programs; this one
//! VRAM 9.0/10.0 GB           the card's memory this process uses / its budget
//! RAM 15.4 GB  FREE 3.1 GB   this process's committed memory; the PC's free
//! ```
//!
//! A thread near 100 % beside a card far from it is a frame held by that
//! thread; a card near 100 % holds it itself; neither busy is waiting (for
//! memory to cross between the two, mostly). The load comes from
//! `crate::stats`, the card's memory from the host.
//!
//! The text is drawn on the CPU with a font of its own (5 by 7 dots a
//! glyph) into one of four buffers the card copies from, taken in turn: a
//! buffer is written again only three texts (three seconds) after it was
//! last recorded, so a present still in the air reads what it was recorded
//! with. On by default; `VICTORY_FPS_COUNTER=fps` shows the frame rate
//! alone, `VICTORY_FPS_COUNTER=0` leaves the frame as the title drew it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The frame rate in tenths of a frame a second, as last measured (once a
/// second, by the presenter's meter); `u32::MAX` before the first.
static TENTHS: AtomicU32 = AtomicU32::new(u32::MAX);

/// What is drawn: nothing, the frame rate alone, or the whole box.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Off,
    Rate,
    All,
}

fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_FPS_COUNTER").as_deref() {
        Ok("0") => Mode::Off,
        Ok("fps") => Mode::Rate,
        _ => Mode::All,
    })
}

/// The frame rate just measured.
pub(crate) fn set(fps: f64) {
    if fps.is_finite() && fps >= 0.0 {
        TENTHS.store((fps * 10.0).round().min(99_999.0) as u32, Ordering::Relaxed);
    }
}

/// A glyph's seven rows, five dots each (bit 4 is the left one).
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '/' => [0b00001, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b10000],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        _ => [0; 7],
    }
}

/// The text for a frame rate in tenths.
fn text(tenths: u32) -> String {
    format!("{}.{} FPS", tenths / 10, tenths % 10)
}

/// The glyphs a line of the whole box has room for.
const COLUMNS: usize = 14;

/// The glyphs of the frame rate alone ("FPS 9999.9").
const RATE_COLUMNS: usize = 10;

/// The four lines of the NVIctory HUD (`FPS`, `CPU`, `GPU`, `RAM`), each
/// padded to [`COLUMNS`] glyphs.
fn lines(tenths: u32, stats: Option<crate::stats::Stats>) -> Vec<String> {
    let gb = |mb: f64| mb / 1024.0;
    let mut out = Vec::with_capacity(4);
    out.push(format!("FPS {}.{}", tenths / 10, tenths % 10));
    match stats {
        Some(s) => {
            out.push(format!("CPU {:.0}%", s.cpu_all));
            out.push(match s.gpu_all {
                Some(all) => format!("GPU {all:.0}%"),
                None => "GPU N/A".to_owned(),
            });
            out.push(format!("RAM {:.1} GB", gb(f64::from(s.ram_ours_mb))));
        }
        None => out.extend([String::new(), String::new(), String::new()]),
    }
    out.into_iter().map(|line| fit(&line, COLUMNS)).collect()
}

/// Extends [`lines`] with a live `PSO WARM <N>` indicator while background
/// pipeline compilation is active (`pending > 0`), hiding automatically at `0`.
fn lines_with_pending(tenths: u32, stats: Option<crate::stats::Stats>, pending: u64) -> Vec<String> {
    let mut out = lines(tenths, stats);
    if pending > 0 {
        out.push(fit(&format!("PSO WARM {pending}"), COLUMNS));
    }
    out
}

/// `line` in exactly `columns` glyphs: cut, or filled with spaces.
fn fit(line: &str, columns: usize) -> String {
    let mut out: String = line.chars().take(columns).collect();
    out.extend(std::iter::repeat_n(' ', columns - out.chars().count()));
    out
}

/// Bytes a pixel of a swap chain format this layer presents in, or none.
fn pixel_bytes(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

/// One pixel of `format`: of the text (`lit`) or of the solid opaque box behind it.
fn pixel(format: DXGI_FORMAT, lit: bool, out: &mut [u8]) {
    // NVIDIA green text (#76B900) on solid opaque black background.
    let (r, g, b): (f32, f32, f32) = if lit { (118.0 / 255.0, 185.0 / 255.0, 0.0) } else { (0.0, 0.0, 0.0) };
    let byte = |v: f32| (v * 255.0).round() as u8;
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM => out.copy_from_slice(&[byte(r), byte(g), byte(b), 255]),
        DXGI_FORMAT_B8G8R8A8_UNORM => out.copy_from_slice(&[byte(b), byte(g), byte(r), 255]),
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            let ten = |v: f32| (v * 1023.0).round() as u32;
            out.copy_from_slice(&(ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30).to_le_bytes());
        }
        _ => {
            for (i, v) in [r, g, b, 1.0].into_iter().enumerate() {
                out[i * 2..i * 2 + 2].copy_from_slice(&half(v).to_le_bytes());
            }
        }
    }
}

/// A value from 0 to 1 as a 16-bit float.
fn half(v: f32) -> u16 {
    let bits = v.clamp(0.0, 1.0).to_bits();
    if v <= 0.0 {
        return 0;
    }
    // Sign 0; the exponent moves from a bias of 127 to one of 15; the top
    // ten bits of the fraction stay. Values under 2^-14 (none of ours) are 0.
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exponent <= 0 {
        return 0;
    }
    ((exponent as u32) << 10 | (bits >> 13) & 0x3FF) as u16
}

/// Returns the width, height, and pixel-space rectangles `(x0, y0, x1, y1)`
/// of every lit horizontal glyph span in `text` (lines parted by `\n`) at
/// `scale` dots a pixel, so only the green text pixels are copied onto the
/// back buffer with a completely transparent background.
fn lit_rects(text: &str, scale: u32) -> (u32, u32, Vec<(u32, u32, u32, u32)>) {
    let lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
    let longest = lines.iter().map(Vec::len).max().unwrap_or(0).max(1) as u32;
    let pad = 2 * scale;
    let width = 2 * pad + longest * 6 * scale - scale;
    let height = 2 * pad + lines.len() as u32 * 9 * scale - 2 * scale;
    let mut rects = Vec::new();
    for (line, chars) in lines.iter().enumerate() {
        for (i, &c) in chars.iter().enumerate() {
            let rows = glyph(c);
            for (row, bits) in rows.into_iter().enumerate() {
                let mut col = 0u32;
                while col < 5 {
                    if bits >> (4 - col) & 1 == 0 {
                        col += 1;
                        continue;
                    }
                    let start = col;
                    while col < 5 && (bits >> (4 - col) & 1) != 0 {
                        col += 1;
                    }
                    let x0 = pad + (i as u32 * 6 + start) * scale;
                    let x1 = pad + (i as u32 * 6 + col) * scale;
                    let y0 = pad + (line as u32 * 9 + row as u32) * scale;
                    rects.push((x0, y0, x1, y0 + scale));
                }
            }
        }
    }
    (width, height, rects)
}

/// A buffer the card copies a box from, with its footprint and where its
/// bytes are mapped.
struct Made {
    buffer: ID3D12Resource,
    width: u32,
    height: u32,
    pitch: u32,
}

// SAFETY: a free-threaded D3D12 object and plain numbers.
unsafe impl Send for Made {}

/// The solid-green source buffer and cached lit glyph rectangles.
#[derive(Default)]
struct Panel {
    made_for: Option<(i32, u32, usize, usize)>,
    shown: Option<(u32, u64, u64)>,
    source: Option<Made>,
    rects: Vec<(u32, u32, u32, u32)>,
}

static PANEL: Mutex<Option<Panel>> = Mutex::new(None);

/// Copies the box onto `back`, a back buffer of `width` by `height` pixels
/// of `format` that `list` holds as a copy's destination. Nothing if the
/// box is off, no rate was measured yet, the format is not one of ours or
/// the frame is too small for the box.
pub(crate) fn draw(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, (width, height, format): (u32, u32, DXGI_FORMAT)) {
    let mode = mode();
    if mode == Mode::Off {
        return;
    }
    let tenths = TENTHS.load(Ordering::Relaxed);
    let Some(bytes) = pixel_bytes(format).filter(|_| tenths != u32::MAX) else {
        return;
    };
    // About a fortieth of the frame's height a glyph: 6 dots a pixel at
    // 2160 lines, 3 at 1080.
    let scale = (height / 360).clamp(2, 12);
    let stats = (mode == Mode::All).then(|| {
        crate::stats::start();
        crate::stats::now()
    });
    let look = stats.flatten();
    let pending = if mode == Mode::All { crate::pipeline::making() } else { 0 };
    let (columns, rows) = if mode == Mode::All {
        (COLUMNS, if pending > 0 { 5 } else { 4 })
    } else {
        (RATE_COLUMNS, 1)
    };
    #[cfg(feature = "diagnostics")]
    let _ours = crate::replay::record::unrecorded();
    let mut panel = PANEL.lock().unwrap_or_else(|e| e.into_inner());
    let panel = panel.get_or_insert_with(Panel::default);
    let made_for = Some((format.0, scale, columns, rows));
    if panel.made_for != made_for {
        // Another size of frame or another format: new source buffer. A present
        // still in the air may read the old one, so it is never let go.
        std::mem::forget(panel.source.take());
        *panel = Panel { made_for, ..Default::default() };
    }
    let key = (tenths, look.map_or(0, |(number, _)| number), pending);
    if panel.shown != Some(key) {
        let text = if mode == Mode::All {
            lines_with_pending(tenths, look.map(|(_, s)| s), pending).join("\n")
        } else {
            fit(&text(tenths), RATE_COLUMNS)
        };
        let (w, h, rects) = lit_rects(&text, scale);
        if panel.source.is_none() {
            // One immutable solid-green upload buffer; we copy only the lit
            // glyph rectangles onto the back buffer so the background stays
            // 100% transparent.
            let pitch = (w as usize * bytes).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize);
            let Some((buffer, data)) = host.shared_buffer((pitch * h as usize) as u64) else {
                return;
            };
            // SAFETY: fresh mapped upload buffer of `pitch * h` bytes, never
            // modified again after initialization.
            let out = unsafe { std::slice::from_raw_parts_mut(data, pitch * h as usize) };
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let to = y * pitch + x * bytes;
                    pixel(format, true, &mut out[to..to + bytes]);
                }
            }
            panel.source = Some(Made { buffer, width: w, height: h, pitch: pitch as u32 });
        }
        panel.rects = rects;
        panel.shown = Some(key);
    }
    let Some(m) = panel.source.as_ref() else {
        return;
    };
    let margin = 4 * scale;
    if m.width + 2 * margin > width || m.height + 2 * margin > height {
        return;
    }
    // SAFETY: an open list; the back buffer is a copy's destination in it
    // and every glyph rect lies within `m.width x m.height`.
    unsafe {
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&m.buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: m.width, Height: m.height, Depth: 1, RowPitch: m.pitch },
                },
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        for &(x0, y0, x1, y1) in &panel.rects {
            let src_box = D3D12_BOX { left: x0, top: y0, front: 0, right: x1, bottom: y1, back: 1 };
            list.CopyTextureRegion(&to, margin + x0, margin + y0, 0, &from, Some(&src_box));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_is_the_rate_to_a_tenth() {
        assert_eq!(text(103), "10.3 FPS");
        assert_eq!(text(7), "0.7 FPS");
        assert_eq!(text(300), "30.0 FPS");
    }

    #[test]
    fn the_box_holds_every_glyph_with_a_margin() {
        let (w, h, rects) = lit_rects("10.3 FPS", 3);
        assert_eq!((w, h), ((8 * 5 + 7 + 4) * 3, (7 + 4) * 3));
        assert!(!rects.is_empty());
        for &(x0, y0, x1, y1) in &rects {
            assert!(x0 >= 6 && x1 <= w - 6 && x0 < x1);
            assert!(y0 >= 6 && y1 <= h - 6 && y0 < y1);
        }
        for c in "0123456789.FPS".chars() {
            assert!(glyph(c).iter().any(|&r| r != 0), "{c}");
        }
    }

    #[test]
    fn the_whole_box_has_four_lines_of_one_length_and_a_glyph_for_every_letter() {
        let stats = crate::stats::Stats {
            cpu_all: 100.0,
            cores: 28.0,
            top_thread: 100.0,
            gpu_all: Some(100.0),
            gpu_ours: Some(100.0),
            ram_ours_mb: 31 * 1024 + 512,
            ram_free_mb: 12 * 1024 + 100,
        };
        let texts = [
            lines(99_999, Some(stats)),
            lines(58, Some(crate::stats::Stats { gpu_all: None, gpu_ours: None, ..stats })),
            lines(0, None),
        ];
        assert_eq!(texts[0][0].trim_end(), "FPS 9999.9");
        assert_eq!(texts[0][1].trim_end(), "CPU 100%");
        assert_eq!(texts[0][2].trim_end(), "GPU 100%");
        assert_eq!(texts[0][3].trim_end(), "RAM 31.5 GB");
        assert_eq!(texts[1][0].trim_end(), "FPS 5.8");
        assert_eq!(texts[1][2].trim_end(), "GPU N/A");
        assert_eq!(texts[2][0].trim_end(), "FPS 0.0");
        for lines in &texts {
            assert_eq!(lines.len(), 4);
            for line in lines {
                assert_eq!(line.chars().count(), COLUMNS, "{line:?}");
                for c in line.chars().filter(|c| *c != ' ') {
                    assert!(glyph(c).iter().any(|&r| r != 0), "no glyph for {c:?} in {line:?}");
                }
            }
        }
        let (w, h, rects) = lit_rects(&texts[0].join("\n"), 3);
        assert_eq!((w, h), ((COLUMNS as u32 * 6 - 1 + 4) * 3, (4 * 9 - 2 + 4) * 3));
        assert!(!rects.is_empty());
        assert_eq!(fit(&text(7), RATE_COLUMNS).len(), fit(&text(99_999), RATE_COLUMNS).len());

        let idle = lines_with_pending(123, Some(stats), 0);
        assert_eq!(idle.len(), 4);
        let warming = lines_with_pending(123, Some(stats), 42);
        assert_eq!(warming.len(), 5);
        assert_eq!(warming[4].trim_end(), "PSO WARM 42");
        for c in warming[4].chars().filter(|c| *c != ' ') {
            assert!(glyph(c).iter().any(|&r| r != 0), "no glyph for {c:?}");
        }
    }

    #[test]
    fn pixels_are_in_the_formats_the_layer_presents_in() {
        let mut four = [0u8; 4];
        pixel(DXGI_FORMAT_R8G8B8A8_UNORM, true, &mut four);
        assert_eq!(four, [118, 185, 0, 255]);
        pixel(DXGI_FORMAT_B8G8R8A8_UNORM, true, &mut four);
        assert_eq!(four, [0, 185, 118, 255]);
        pixel(DXGI_FORMAT_R8G8B8A8_UNORM, false, &mut four);
        assert_eq!(four, [0, 0, 0, 255]);
        pixel(DXGI_FORMAT_R10G10B10A2_UNORM, true, &mut four);
        let v = u32::from_le_bytes(four);
        assert_eq!((v & 1023, v >> 10 & 1023, v >> 20 & 1023, v >> 30), (473, 742, 0, 3));
        let mut eight = [0u8; 8];
        pixel(DXGI_FORMAT_R16G16B16A16_FLOAT, true, &mut eight);
        assert_eq!(u16::from_le_bytes([eight[6], eight[7]]), 0x3C00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(0.0), 0);
        assert_eq!(pixel_bytes(DXGI_FORMAT_R16G16B16A16_FLOAT), Some(8));
        assert_eq!(pixel_bytes(DXGI_FORMAT_D32_FLOAT), None);
    }
}
