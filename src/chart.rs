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
    /// Line from (ax, ay) to (bx, by), `t` px thick, anti-aliased.
    fn seg(&mut self, ax: f64, ay: f64, bx: f64, by: f64, t: f64) {
        let pad = t / 2.0 + 1.0;
        let (xa, xb, ya, yb) = ((ax.min(bx) - pad).floor() as isize, (ax.max(bx) + pad).ceil() as isize, (ay.min(by) - pad).floor() as isize, (ay.max(by) + pad).ceil() as isize);
        let (dx, dy) = (bx - ax, by - ay);
        let l2 = (dx * dx + dy * dy).max(1e-9);
        for y in ya..=yb {
            for x in xa..=xb {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let k = (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0);
                let d = ((px - ax - k * dx).powi(2) + (py - ay - k * dy).powi(2)).sqrt();
                let cov = (t / 2.0 + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.dark(x, y, cov as f32);
                }
            }
        }
    }
    fn text_w(&self, s: &str, size: f32) -> f32 {
        let Ok(font) = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR) else { return 0.0 };
        let sc = font.as_scaled(PxScale::from(size));
        s.chars().map(|c| sc.h_advance(font.glyph_id(c))).sum()
    }
    /// Solid box with corners (xa, ya) and (xb, yb); `ink` 1.0 is black, less is grey.
    fn bar(&mut self, xa: f64, ya: f64, xb: f64, yb: f64, ink: f32) {
        for y in ya.round() as isize..yb.round() as isize {
            for x in xa.round() as isize..xb.round() as isize {
                self.dark(x, y, ink);
            }
        }
    }
    /// Bold text turned a quarter circle counter-clockwise (it reads upward); `(cx, cy)` is its centre.
    fn text_up(&mut self, s: &str, cx: f64, cy: f64, size: f32) {
        let Ok(font) = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR) else { return };
        let sc = font.as_scaled(PxScale::from(size));
        let width: f32 = s.chars().map(|c| sc.h_advance(font.glyph_id(c))).sum();
        let (mut x, base) = (0.0f32, size * 0.365);
        let bold = (size / 22.0).max(0.6).ceil() as isize;
        for ch in s.chars() {
            let g = font.glyph_id(ch).with_scale_and_position(PxScale::from(size), point(x, base));
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let (lx, ly) = (b.min.x as isize + gx as isize, b.min.y as isize + gy as isize);
                    for k in [0, bold] {
                        // local x runs up the page, local y (down the letter) runs to the right
                        let (px, py) = (cx as isize + ly, cy as isize - (lx + k) + (width / 2.0) as isize);
                        self.dark(px, py, cov);
                    }
                });
            }
            x += sc.h_advance(font.glyph_id(ch));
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

/// Where the rulers start: the page edge for a driverless printer's sheet, the card edge for a canvas queue.
#[derive(Clone, Copy)]
struct Card {
    x0: usize,
    y0: usize,
    /// Last pixel column / row of the card.
    x1: usize,
    y1: usize,
    /// Whole millimetres of ruler drawn outward (past the card edge) and inward.
    out_mm: usize,
    in_mm: usize,
}

/// RGB8 chart `w` x `h` px at `dpi`; `name` is the format label shown in the middle.
pub fn chart(w: usize, h: usize, dpi: f64, name: &str) -> Vec<u8> {
    chart_on(w, h, dpi, name, Card { x0: 0, y0: 0, x1: w - 1, y1: h - 1, out_mm: 0, in_mm: 12 })
}

/// Calibration sheet for a canvas queue: `w` x `h` px canvas, the assumed card at `card_mm` (w, h) offset `off_mm`
/// from the canvas edges. One ruler of stepped bars per edge, at its middle, each with a big letter: A top, B right,
/// C bottom, D left, as the card comes out of the printer. A bar is one half millimetre step: its outer end lies exactly
/// that far from the assumed card edge (negative: beyond it, positive: inside it) and every bar runs inward to the same
/// line, with its number under it. After tearing, the last bar that still touches the edge is the reading. A and C have
/// bars -4..+4 mm, B and D -3..+3 mm.
pub fn canvas_chart(w: usize, h: usize, dpi: f64, printer: &str, paper: &str, card_mm: (f64, f64), off_mm: (f64, f64)) -> Vec<u8> {
    let mut c = Canvas { w, h, rgb: vec![255; w * h * 3] };
    let s = dpi / 300.0;
    let mm = dpi / 25.4;
    let (x0, y0) = (mm_px(off_mm.0, dpi) as f64, mm_px(off_mm.1, dpi) as f64);
    let (cw, ch) = (mm_px(card_mm.0, dpi) as f64, mm_px(card_mm.1, dpi) as f64);
    let (x1, y1) = (x0 + cw - 1.0, y0 + ch - 1.0);
    let (xc, yc) = (x0 + cw / 2.0, y0 + ch / 2.0);
    let (fs, big) = (LABEL_PX * s as f32, BIG_PX * s as f32);
    let (bw, pitch, inner, gap) = (BAR_W * s, BAR_PITCH * s, 14.0 * mm, 10.0 * s);
    let name = |n: i32| -> String {
        let (sign, v) = (if n > 0 { "+" } else if n < 0 { "-" } else { "" }, n.abs());
        format!("{sign}{}{}", v / 2, if v % 2 == 1 { ".5" } else { "" })
    };
    let shade = |n: i32| if n == 0 { 0.65 } else { 1.0 };
    for edge in [Edge::Top, Edge::Bottom, Edge::Right, Edge::Left] {
        let lim: i32 = if matches!(edge, Edge::Top | Edge::Bottom) { 8 } else { 6 };
        for n in -lim..=lim {
            let d = (n as f64 / 2.0 * mm).round(); // inward distance of the bar's outer end
            let along = (n + lim) as f64 * pitch - lim as f64 * pitch; // offset from the middle of the edge
            let t = name(n);
            let tw = c.text_w(&t, fs) as f64;
            match edge {
                Edge::Top | Edge::Bottom => {
                    let cx = xc + along;
                    let (outer, far, lab) = if matches!(edge, Edge::Top) { (y0 + d, y0 + inner, y0 + inner + gap + tw / 2.0) } else { (y1 - d, y1 - inner, y1 - inner - gap - tw / 2.0) };
                    // the outer end is the pixel at the offset itself, so a bar on the far side of the card includes it
                    let (ya, yb) = if matches!(edge, Edge::Top) { (outer, far) } else { (far, outer + 1.0) };
                    c.bar(cx - bw / 2.0, ya, cx + bw / 2.0, yb, shade(n));
                    c.text_up(&t, cx, lab.round(), fs);
                }
                Edge::Left | Edge::Right => {
                    let cy = yc + along;
                    let (outer, far, lab) = if matches!(edge, Edge::Left) { (x0 + d, x0 + inner, x0 + inner + gap + tw / 2.0) } else { (x1 - d, x1 - inner, x1 - inner - gap - tw / 2.0) };
                    let (xa, xb) = if matches!(edge, Edge::Left) { (outer, far) } else { (far, outer + 1.0) };
                    c.bar(xa, cy - bw / 2.0, xb, cy + bw / 2.0, shade(n));
                    c.text(&t, lab.round(), cy, fs, false);
                }
            }
        }
    }
    // the big letters, inward of the labels
    let labels = inner + gap + 4.0 * fs as f64 * 0.6;
    c.text("A", xc, y0 + labels + 70.0 * s, big, false);
    c.text("C", xc, y1 - labels - 70.0 * s, big, false);
    let ly = yc - (6.0 * pitch + bw / 2.0) - 90.0 * s;
    c.text("D", x0 + 100.0 * s, ly, big, false);
    c.text("B", x1 - 100.0 * s, ly, big, false);
    // title and how to read it, in capitals so every letter is as tall as a digit
    let col = 590.0 * s;
    let line = 46.0 * s;
    let mut y = y0 + labels + 70.0 * s + 120.0 * s;
    let paras = [
        format!("PrintCraft calibration \u{2014} {printer}, {paper}"),
        "Read the number at each torn edge: A, B, C, D".to_string(),
        "At each edge, find the last bar that still touches the edge. Type its number.".to_string(),
        "This way up: tabs at top and bottom".to_string(),
    ];
    for p in &paras {
        for l in wrap(&p.to_uppercase(), |t| c.text_w(t, fs) as f64, col) {
            c.text(&l, xc, y, fs, false);
            y += line;
        }
        y += 24.0 * s;
    }
    // "this way up" arrow
    c.seg(xc, y + 60.0 * s, xc, y, 4.0 * s);
    c.seg(xc, y - 8.0 * s, xc - 22.0 * s, y + 26.0 * s, 4.0 * s);
    c.seg(xc, y - 8.0 * s, xc + 22.0 * s, y + 26.0 * s, 4.0 * s);
    c.rgb
}

/// Words wrapped into lines no wider than `max` (a single longer word stays whole).
fn wrap(text: &str, width: impl Fn(&str) -> f64, max: f64) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if width(&format!("{l} {word}")) <= max => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// Bar width and the distance from one bar to the next, px at 300 dpi: about 5 mm wide with 1 mm between.
pub const BAR_W: f64 = 58.0;
pub const BAR_PITCH: f64 = 69.0;

/// Digits and capitals: 50 px type has 31 px high digits, over the 30 px (2.5 mm at 300 dpi) cap height.
pub const LABEL_PX: f32 = 50.0;
/// The ruler letters: cap height about 8.5 mm.
pub const BIG_PX: f32 = 155.0;

fn chart_on(w: usize, h: usize, dpi: f64, name: &str, card: Card) -> Vec<u8> {
    let mut c = Canvas { w, h, rgb: vec![255; w * h * 3] };
    let s = (dpi / 300.0) as f32;
    let (long, short) = (mm_px(4.0, dpi), mm_px(2.0, dpi));
    let (cw, ch) = (card.x1 - card.x0 + 1, card.y1 - card.y0 + 1);
    let (fs, gap) = (9.0 * s, 3.0 * s as f64);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        for f in ALONG {
            let along = match edge {
                Edge::Top | Edge::Bottom => card.x0 + ruler_start(cw, f),
                Edge::Left | Edge::Right => card.y0 + ruler_start(ch, f),
            };
            // half millimetres from -out to +in; negative is outward (past the card edge)
            for half in -2 * card.out_mm as isize..=2 * card.in_mm as isize {
                let off = mm_px(half.unsigned_abs() as f64 / 2.0, dpi) as isize;
                let d = if half < 0 { -off } else { off }; // inward distance in px
                let len = if half % 2 == 0 { long } else { short };
                // tick position: inward is toward the page centre
                let (px, py) = match edge {
                    Edge::Top => (0, card.y0 as isize + d),
                    Edge::Bottom => (0, card.y1 as isize - d),
                    Edge::Left => (card.x0 as isize + d, 0),
                    Edge::Right => (card.x1 as isize - d, 0),
                };
                if px < 0 || py < 0 || px as usize >= w || py as usize >= h {
                    continue;
                }
                let (px, py) = (px as usize, py as usize);
                match edge {
                    Edge::Top | Edge::Bottom => c.hline(py, along, along + len),
                    Edge::Left | Edge::Right => c.vline(px, along, along + len),
                }
                if half % 2 == 0 && half != 0 {
                    let n = (half / 2).to_string();
                    match edge {
                        Edge::Top | Edge::Bottom => c.text(&n, (along + len) as f64 + gap + if half < 0 { fs as f64 * 0.4 } else { 0.0 }, py as f64, fs, true),
                        Edge::Left | Edge::Right => c.text(&n, px as f64, (along + len) as f64 + gap + 4.0 * s as f64, fs, false),
                    }
                }
            }
        }
    }
    // frame exactly on the card (page) edge
    c.hline(card.y0, card.x0, card.x1 + 1);
    c.hline(card.y1, card.x0, card.x1 + 1);
    c.vline(card.x0, card.y0, card.y1 + 1);
    c.vline(card.x1, card.y0, card.y1 + 1);
    // centre crosshair
    let (cx, cy, arm) = (card.x0 + cw / 2, card.y0 + ch / 2, mm_px(10.0, dpi));
    c.hline(cy, cx - arm, cx + arm + 1);
    c.vline(cx, cy - arm, cy + arm + 1);
    let big = 56.0 * s;
    let m = mm_px(16.0, dpi) as f64;
    let (fw, fh, fx, fy) = (cw as f64, ch as f64, card.x0 as f64, card.y0 as f64);
    c.text("TOP", fx + fw / 2.0, fy + m + 40.0 * s as f64, big, false);
    c.text("BOTTOM", fx + fw / 2.0, fy + fh - m - 40.0 * s as f64, big, false);
    c.text("LEFT", fx + m + 8.0 * s as f64, fy + fh / 2.0 + 90.0 * s as f64, big * 0.8, true);
    let rw = 5.0 * 0.6 * (big * 0.8) as f64;
    c.text("RIGHT", fx + fw - m - 8.0 * s as f64 - rw, fy + fh / 2.0 + 90.0 * s as f64, big * 0.8, true);
    c.text(&name.to_uppercase(), fx + fw / 2.0, fy + fh / 2.0 - 180.0 * s as f64, big * 1.3, false);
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

/// The calibration sheet for a canvas queue's paper at `dpi`: (pixels, w, h). The page is the canvas; rulers start at
/// the assumed card edge (always the uncalibrated card, so readings stay comparable between sheets).
pub fn canvas_page(dpi: u32, printer: &str, paper_label: &str, p: &crate::canvas::CanvasPaper) -> (Vec<u8>, usize, usize) {
    let px = |pt: f64| (pt / 72.0 * dpi as f64).round() as usize;
    let (w, h) = (px(p.canvas_pt.0), px(p.canvas_pt.1));
    (canvas_chart(w, h, dpi as f64, printer, paper_label, p.card_mm, p.offset_mm()), w, h)
}

/// A bare CUPS queue name or an ipp/http URI of a queue on this computer, as the URI the app uses for it.
pub fn normalize_uri(arg: &str) -> String {
    if !arg.contains("://") {
        return format!("{}/printers/{arg}", crate::cups::CUPS_URI);
    }
    for pre in ["ipp://localhost:631/printers/", "ipp://127.0.0.1:631/printers/", "http://127.0.0.1:631/printers/", "ipps://localhost:631/printers/"] {
        if let Some(n) = arg.strip_prefix(pre) {
            return format!("{}/printers/{n}", crate::cups::CUPS_URI);
        }
    }
    arg.to_string()
}

/// Everything a chart print sends.
pub struct ChartJob {
    pub caps: crate::cups::Caps,
    pub media: crate::cups::Media,
    pub rgb: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub dpi: u32,
    pub format: &'static str,
}

/// Chart for a printer's capabilities: a canvas queue (Gutenprint) gets the canvas chart on its 100 x 148 mm paper, any
/// other printer the chart on a 100 x 148 mm borderless sheet.
pub fn plan_chart(caps: crate::cups::Caps, short: &str, queue: &str) -> Result<ChartJob, String> {
    let format = crate::cups::format_of(short).filter(|f| caps.formats.iter().any(|x| x == f)).ok_or_else(|| format!("the printer does not list a {short} format"))?;
    let dpi = crate::cups::pick_dpi(&caps);
    let (media, rgb, w, h) = match caps.media.iter().find(|m| m.w == 10000 && m.h == 14800 && m.canvas_pt.is_some()) {
        Some(m) => {
            let (rgb, w, h) = canvas_page(dpi, queue, &m.label, &crate::canvas::CanvasPaper::from_media(m).ok_or("canvas paper")?);
            (m.clone(), rgb, w, h)
        }
        None => {
            let media = caps.media.iter().find(|m| m.w == 10000 && m.h == 14800 && m.borderless).ok_or("the printer lists no borderless 100 x 148 mm paper")?.clone();
            let (rgb, w, h) = page(dpi, short);
            (media, rgb, w, h)
        }
    };
    Ok(ChartJob { caps, media, rgb, w, h, dpi, format })
}

/// What `--dry-run` prints: the job attributes, the document format and the raster size. Nothing is sent.
pub fn describe_job(uri: &str, j: &ChartJob) -> Result<String, String> {
    let data = crate::job::make_document(&j.rgb, j.w, j.h, false, j.dpi, &j.media, j.format)?;
    let job = crate::cups::Job { printer_uri: uri, caps: &j.caps, media: &j.media, borderless: true, copies: 1, dpi: j.dpi, format: j.format, data, name: "printcraft ruler chart" };
    let attrs = crate::cups::job_attributes(&job)?;
    Ok(format!("{}raster: {} x {} px at {} dpi{}\n{}", crate::cups::describe_request(&job, &attrs), j.w, j.h, j.dpi, if j.media.canvas_pt.is_some() { " (canvas chart)" } else { "" }, crate::raster::describe_document(j.format, &job.data)))
}

/// `printcraft --print-chart QUEUE|URI [--format pwg|jpeg] [--dry-run]`: print the chart through the same job code as
/// the Print button (same attributes), logging what is sent; with `dry_run` only describe the job.
pub fn print_chart(arg: &str, short: &str, dry_run: bool) -> Result<(), String> {
    let uri = normalize_uri(arg);
    let uri = uri.as_str();
    let j = plan_chart(crate::cups::get_caps(uri)?, short, crate::canvas::queue_name(uri).unwrap_or("printer"))?;
    if dry_run {
        println!("{}", describe_job(uri, &j)?);
        return Ok(());
    }
    eprintln!("[chart] {}x{} px at {} dpi, format {}{}", j.w, j.h, j.dpi, j.format, if j.media.canvas_pt.is_some() { ", canvas chart" } else { "" });
    let id = crate::job::submit(&j.rgb, j.w, j.h, false, j.dpi, uri, &j.caps, &j.media, true, 1, j.format, "printcraft ruler chart")?;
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

    #[test]
    fn calibration_sheet_bars_end_at_their_exact_offsets_and_are_big_enough() {
        let ppd = String::from_utf8_lossy(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/canon_selphy_cp1500_gutenprint.ppd")).unwrap()).into_owned();
        let paper = crate::canvas::canvas_papers(&ppd).remove(0);
        let (rgb, w, h) = canvas_page(300, "Canon_SELPHY_CP1500", "4 × 6 in", &paper);
        assert_eq!((w, h), (1248, 1872));
        let (x0, y0) = (33i32, 62i32);
        let (x1, y1, xc, yc) = (x0 + 1180, y0 + 1747, 623i32, y0 + 874);
        let ink = |x: i32, y: i32| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && px(&rgb, w, x as usize, y as usize) < 128;
        let pitch = BAR_PITCH as i32;
        // every bar's outer end is at its offset (n/2 mm = n * 5.9055 px) from the card edge, with white just outside it
        for edge in 0..4 {
            let lim = if edge < 2 { 8i32 } else { 6 };
            for n in -lim..=lim {
                let d = (n as f64 / 2.0 * 300.0 / 25.4).round() as i32;
                let k = n * pitch;
                // (point in the bar's middle at the outer end, step outward)
                let (x, y, ox, oy) = match edge {
                    0 => (xc + k, y0 + d, 0, -1),
                    1 => (xc + k, y1 - d, 0, 1),
                    2 => (x1 - d, yc + k, 1, 0),
                    _ => (x0 + d, yc + k, -1, 0),
                };
                if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
                    continue; // off the canvas: clipped, as allowed
                }
                assert!(ink(x, y), "edge {edge} bar {n}: outer end");
                assert!(!ink(x + ox, y + oy) || (x + ox < 0 || y + oy < 0), "edge {edge} bar {n}: white beyond the outer end");
                // bars are at least 55 px wide: ink across the bar, 80 px in from the outer end
                let (ix, iy) = (x - ox * 80, y - oy * 80);
                let run = (-45..=45).filter(|t| if ox == 0 { ink(ix + t, iy) } else { ink(ix, iy + t) }).count();
                assert!(run >= 55, "edge {edge} bar {n}: {run} px wide");
            }
        }
        // the 0 bar is dark grey, the others black
        assert!(px(&rgb, w, xc as usize, (y0 + 100) as usize) > 40 && px(&rgb, w, xc as usize, (y0 + 100) as usize) < 128);
        assert_eq!(px(&rgb, w, (xc + pitch) as usize, (y0 + 100) as usize), 0);
        // the labels under the bars are at least 30 px tall (ruler A turns them, so that is their width; B reads across)
        let inner = (14.0f64 * 300.0 / 25.4) as i32;
        for n in [-8i32, -3, 0, 2, 8] {
            let cx = xc + n * pitch;
            let cols = (cx - 29..cx + 29).filter(|&x| (y0 + inner + 5..y0 + inner + 150).any(|y| ink(x, y))).count();
            assert!(cols >= 30, "A label {n}: {cols} px");
        }
        let rows = (yc - 29..yc + 29).filter(|&y| (x1 - inner - 150..x1 - inner - 5).any(|x| ink(x, y))).count();
        assert!(rows >= 30, "B label 0: {rows} px");
        // the big letters are at least 8 mm (95 px) tall
        let hh = |x: i32, y: i32| {
            let rows: Vec<i32> = (y - 80..y + 80).filter(|&yy| (x - 50..x + 50).any(|xx| ink(xx, yy))).collect();
            rows.last().zip(rows.first()).map(|(l, f)| l - f + 1).unwrap_or(0)
        };
        let ly = yc - (6 * pitch + 29) - 90;
        assert!(hh(x0 + 100, ly) >= 95 && hh(x1 - 100, ly) >= 95, "B and D letters");
    }

    #[test]
    fn driverless_chart_is_unchanged_by_the_canvas_code() {
        // 12 mm inward, nothing outward, frame on the page edge
        let (rgb, w, h) = page(300, "pwg");
        let tx = ruler_start(w, 0.25) + 3;
        assert_eq!(px(&rgb, w, tx, mm_px(12.0, 300.0)), 0);
        assert_eq!(px(&rgb, w, tx, h - 1), 0);
    }

    #[test]
    fn print_chart_arguments_and_dry_run_plan() {
        for a in ["Canon_SELPHY_CP1500", "ipp://localhost:631/printers/Canon_SELPHY_CP1500", "http://localhost:631/printers/Canon_SELPHY_CP1500", "ipp://127.0.0.1:631/printers/Canon_SELPHY_CP1500"] {
            assert_eq!(normalize_uri(a), "http://localhost:631/printers/Canon_SELPHY_CP1500", "{a}");
        }
        assert_eq!(normalize_uri("http://127.0.0.1:60000/ipp/print"), "http://127.0.0.1:60000/ipp/print");
        let ppd = String::from_utf8_lossy(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/canon_selphy_cp1500_gutenprint.ppd")).unwrap()).into_owned();
        let j = plan_chart(crate::canvas::caps_from_ppd(&ppd).unwrap(), "pwg", "Canon_SELPHY_CP1500").unwrap();
        assert_eq!((j.w, j.h, j.format), (1248, 1872, "image/pwg-raster"));
        let d = describe_job(&normalize_uri("Canon_SELPHY_CP1500"), &j).unwrap();
        for want in ["media = Postcard", "StpBorderless = True", "print-scaling = none", "document-format = image/pwg-raster", "raster: 1248 x 1872 px at 300 dpi (canvas chart)"] {
            assert!(d.contains(want), "{want} in\n{d}");
        }
    }
}
