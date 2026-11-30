//! Edge-ruler test chart: millimetre rulers running inward from each edge of the page, so a photo of the print shows
//! how many millimetres were cut off at every edge.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};

/// Pixel offset of a distance in mm from an edge.
pub fn mm_px(mm: f64, dpi: f64) -> usize {
    (mm * dpi / 25.4).round() as usize
}

struct Canvas {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

impl Canvas {
    fn dark(&mut self, x: isize, y: isize, cov: f32) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 3;
        let v = (255.0 * (1.0 - cov.clamp(0.0, 1.0))) as u8;
        for c in 0..3 {
            self.rgb[i + c] = self.rgb[i + c].min(v);
        }
    }
    fn hline(&mut self, y: usize, x0: usize, x1: usize) {
        for x in x0..x1.min(self.w) {
            self.dark(x as isize, y as isize, 1.0);
        }
    }
    fn vline(&mut self, x: usize, y0: usize, y1: usize) {
        for y in y0..y1.min(self.h) {
            self.dark(x as isize, y as isize, 1.0);
        }
    }
    /// Bold text; `(cx, cy)` is the centre, or with `left` the left end of the middle of the line.
    fn text(&mut self, s: &str, cx: f64, cy: f64, size: f32, left: bool) {
        let Ok(font) = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR) else { return };
        let sc = font.as_scaled(PxScale::from(size));
        let width: f32 = s.chars().map(|c| sc.h_advance(font.glyph_id(c))).sum();
        let mut x = if left { cx as f32 } else { cx as f32 - width / 2.0 };
        let base = cy as f32 + size * 0.365;
        let bold = (size / 22.0).max(0.6);
        for c in s.chars() {
            let g = font.glyph_id(c).with_scale_and_position(PxScale::from(size), point(x, base));
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let (px, py) = (b.min.x as isize + gx as isize, b.min.y as isize + gy as isize);
                    self.dark(px, py, cov);
                    self.dark(px + bold.ceil() as isize, py, cov); // double strike: bold
                });
            }
            x += sc.h_advance(font.glyph_id(c));
        }
    }
}

/// Which edge a ruler belongs to.
#[derive(Clone, Copy)]
enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// Rulers per edge sit at these fractions along the edge.
const ALONG: [f64; 3] = [0.25, 0.5, 0.75];

/// Start (pixel along the edge) of the ruler at fraction `f` of an edge `len` px long.
pub fn ruler_start(len: usize, f: f64) -> usize {
    (len as f64 * f) as usize
}

/// RGB8 chart `w` x `h` px at `dpi`; `name` is the format label shown in the middle.
pub fn chart(w: usize, h: usize, dpi: f64, name: &str) -> Vec<u8> {
    let mut c = Canvas { w, h, rgb: vec![255; w * h * 3] };
    let s = (dpi / 300.0) as f32;
    let (long, short) = (mm_px(4.0, dpi), mm_px(2.0, dpi));
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        for f in ALONG {
            let (along, _) = match edge {
                Edge::Top | Edge::Bottom => (ruler_start(w, f), w),
                Edge::Left | Edge::Right => (ruler_start(h, f), h),
            };
            for half in 0..=24usize {
                let d = half as f64 / 2.0;
                let off = mm_px(d, dpi);
                let len = if half % 2 == 0 { long } else { short };
                match edge {
                    Edge::Top => c.hline(off, along, along + len),
                    Edge::Bottom => c.hline(h - 1 - off.min(h - 1), along, along + len),
                    Edge::Left => c.vline(off, along, along + len),
                    Edge::Right => c.vline(w - 1 - off.min(w - 1), along, along + len),
                }
                if half % 2 == 0 && half > 0 {
                    let n = (half / 2).to_string();
                    let (fs, gap) = (9.0 * s, 3.0 * s as f64);
                    match edge {
                        Edge::Top => c.text(&n, (along + len) as f64 + gap, off as f64, fs, true),
                        Edge::Bottom => c.text(&n, (along + len) as f64 + gap, (h - 1 - off) as f64, fs, true),
                        Edge::Left => c.text(&n, off as f64, (along + len) as f64 + gap + 4.0 * s as f64, fs, false),
                        Edge::Right => c.text(&n, (w - 1 - off) as f64, (along + len) as f64 + gap + 4.0 * s as f64, fs, false),
                    }
                }
            }
        }
    }
    // frame exactly on the page edge
    c.hline(0, 0, w);
    c.hline(h - 1, 0, w);
    c.vline(0, 0, h);
    c.vline(w - 1, 0, h);
    // centre crosshair
    let (cx, cy, arm) = (w / 2, h / 2, mm_px(10.0, dpi));
    c.hline(cy, cx - arm, cx + arm + 1);
    c.vline(cx, cy - arm, cy + arm + 1);
    let big = 56.0 * s;
    let m = mm_px(16.0, dpi) as f64;
    c.text("TOP", w as f64 / 2.0, m + 40.0 * s as f64, big, false);
    c.text("BOTTOM", w as f64 / 2.0, h as f64 - m - 40.0 * s as f64, big, false);
    c.text("LEFT", m + 8.0 * s as f64, h as f64 / 2.0 + 90.0 * s as f64, big * 0.8, true);
    let rw = 5.0 * 0.6 * (big * 0.8) as f64;
    c.text("RIGHT", w as f64 - m - 8.0 * s as f64 - rw, h as f64 / 2.0 + 90.0 * s as f64, big * 0.8, true);
    c.text(&name.to_uppercase(), w as f64 / 2.0, h as f64 / 2.0 - 180.0 * s as f64, big * 1.3, false);
    c.rgb
}

pub fn write_png(path: &std::path::Path, rgb: &[u8], w: usize, h: usize, dpi: u32) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let ppm = (dpi as f64 / 0.0254).round() as u32;
    enc.set_pixel_dims(Some(png::PixelDimensions { xppu: ppm, yppu: ppm, unit: png::Unit::Meter }));
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(rgb).map_err(|e| e.to_string())
}

/// The chart for a 100 x 148 mm sheet at `dpi`: (pixels, w, h).
pub fn page(dpi: u32, name: &str) -> (Vec<u8>, usize, usize) {
    let (w, h) = (crate::layout::mm_to_px(100.0, dpi as f64), crate::layout::mm_to_px(148.0, dpi as f64));
    (chart(w, h, dpi as f64, name), w, h)
}

/// `printcraft --print-chart URI --format pwg|jpeg`: print the chart on a 100 x 148 mm borderless sheet through the
/// same job code as the Print button (same attributes, same quiet period), logging what is sent.
pub fn print_chart(uri: &str, short: &str) -> Result<(), String> {
    let caps = crate::cups::get_caps(uri)?;
    let format = crate::cups::format_of(short).filter(|f| caps.formats.iter().any(|x| x == f)).ok_or_else(|| format!("the printer does not list a {short} format"))?;
    let media = caps.media.iter().find(|m| m.w == 10000 && m.h == 14800 && m.borderless).ok_or("the printer lists no borderless 100 x 148 mm paper")?.clone();
    let dpi = crate::cups::pick_dpi(&caps);
    let (rgb, w, h) = page(dpi, short);
    eprintln!("[chart] {w}x{h} px at {dpi} dpi, format {format}");
    let id = crate::job::submit(&rgb, w, h, false, dpi, uri, &caps, &media, true, 1, format, "printcraft ruler chart")?;
    eprintln!("[chart] job {id} accepted");
    crate::job::follow(uri, id, |m| eprintln!("[chart] {m}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(rgb: &[u8], w: usize, x: usize, y: usize) -> u8 {
        rgb[(y * w + x) * 3]
    }

    #[test]
    fn ticks_sit_at_millimetres_from_each_edge() {
        let (rgb, w, h) = page(300, "pwg");
        assert_eq!((w, h), (1181, 1748));
        assert!((mm_px(1.0, 300.0) as f64 - 11.8).abs() < 0.5);
        let tx = ruler_start(w, 0.25) + 3; // a column inside the top and bottom rulers
        let ty = ruler_start(h, 0.25) + 3; // a row inside the left and right rulers
        for mm in 0..=12 {
            let o = mm_px(mm as f64, 300.0);
            assert_eq!(px(&rgb, w, tx, o), 0, "top {mm} mm");
            assert_eq!(px(&rgb, w, tx, h - 1 - o), 0, "bottom {mm} mm");
            assert_eq!(px(&rgb, w, o, ty), 0, "left {mm} mm");
            assert_eq!(px(&rgb, w, w - 1 - o, ty), 0, "right {mm} mm");
        }
        // 1 mm is at pixel 12 (11.8), the half millimetre at 6, and between ticks the page is white
        assert_eq!(mm_px(1.0, 300.0), 12);
        assert_eq!(px(&rgb, w, tx, 6), 0);
        assert_eq!(px(&rgb, w, tx, 9), 255);
        assert_eq!(px(&rgb, w, tx, 14), 255);
        // the frame is exactly on the edge pixels, nothing beyond
        assert_eq!((px(&rgb, w, 0, 700), px(&rgb, w, w - 1, 700), px(&rgb, w, 600, 0), px(&rgb, w, 600, h - 1)), (0, 0, 0, 0));
        assert_eq!(px(&rgb, w, 1, 700), 255);
        // the long tick (whole mm) is longer than the half-mm tick
        assert_eq!(px(&rgb, w, tx + 40, mm_px(1.0, 300.0)), 0);
        assert_eq!(px(&rgb, w, tx + 40, 6), 255);
        // centre crosshair
        assert_eq!(px(&rgb, w, w / 2, h / 2 + 40), 0);
        // the labels left some ink in the middle
        let ink = (h / 2 - 230..h / 2 - 130).flat_map(|y| (300..900).map(move |x| (x, y))).filter(|&(x, y)| px(&rgb, w, x, y) < 128).count();
        assert!(ink > 500, "format name drawn: {ink}");
    }
}
