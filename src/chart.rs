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

/// Chart for a canvas queue: `w` x `h` px canvas, the card at `card_mm` (w, h) offset `off_mm` from the canvas edges.
/// Rulers are measured from the card edge: inward 1..10 mm, outward -1..-5 mm (into the bleed and the tab).
pub fn canvas_chart(w: usize, h: usize, dpi: f64, name: &str, card_mm: (f64, f64), off_mm: (f64, f64)) -> Vec<u8> {
    let (x0, y0) = (mm_px(off_mm.0, dpi), mm_px(off_mm.1, dpi));
    let card = Card { x0, y0, x1: x0 + mm_px(card_mm.0, dpi) - 1, y1: y0 + mm_px(card_mm.1, dpi) - 1, out_mm: 5, in_mm: 10 };
    chart_on(w, h, dpi, name, card)
}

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

/// The chart for a canvas queue's paper at `dpi`: (pixels, w, h). The page is the canvas; rulers start at the card edge.
pub fn canvas_page(dpi: u32, name: &str, p: &crate::canvas::CanvasPaper) -> (Vec<u8>, usize, usize) {
    let px = |pt: f64| (pt / 72.0 * dpi as f64).round() as usize;
    let (w, h) = (px(p.canvas_pt.0), px(p.canvas_pt.1));
    (canvas_chart(w, h, dpi as f64, name, p.card_mm, p.offset_mm()), w, h)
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
pub fn plan_chart(caps: crate::cups::Caps, short: &str) -> Result<ChartJob, String> {
    let format = crate::cups::format_of(short).filter(|f| caps.formats.iter().any(|x| x == f)).ok_or_else(|| format!("the printer does not list a {short} format"))?;
    let dpi = crate::cups::pick_dpi(&caps);
    let (media, rgb, w, h) = match caps.media.iter().find(|m| m.w == 10000 && m.h == 14800 && m.canvas_pt.is_some()) {
        Some(m) => {
            let (rgb, w, h) = canvas_page(dpi, short, &crate::canvas::CanvasPaper::from_media(m).ok_or("canvas paper")?);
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
    let j = plan_chart(crate::cups::get_caps(uri)?, short)?;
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
    fn canvas_rulers_start_at_the_card_edge_and_go_both_ways() {
        let ppd = String::from_utf8_lossy(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/canon_selphy_cp1500_gutenprint.ppd")).unwrap()).into_owned();
        let paper = crate::canvas::canvas_papers(&ppd).remove(0);
        let (rgb, w, h) = canvas_page(300, "pwg", &paper);
        assert_eq!((w, h), (1248, 1872));
        let (x0, y0) = (33usize, 62usize); // the card: 1181 x 1748 px
        let (x1, y1) = (x0 + 1181 - 1, y0 + 1748 - 1);
        let tx = x0 + ruler_start(1181, 0.25) + 3; // a column inside the top and bottom rulers
        let ty = y0 + ruler_start(1748, 0.25) + 3; // a row inside the left and right rulers
        // card outline
        assert_eq!((px(&rgb, w, x0, 900), px(&rgb, w, x1, 900), px(&rgb, w, 600, y0), px(&rgb, w, 600, y1)), (0, 0, 0, 0));
        assert_eq!((px(&rgb, w, x0 - 1, 900), px(&rgb, w, x1 + 1, 900), px(&rgb, w, 600, y0 - 1), px(&rgb, w, 600, y1 + 1)), (255, 255, 255, 255), "nothing right beside the outline");
        // ticks inward (1..10 mm) and outward (-1..-5 mm, those that lie on the canvas) from the card edge, on all four edges
        for mm in 1..=10 {
            let o = mm_px(mm as f64, 300.0);
            assert_eq!(px(&rgb, w, tx, y0 + o), 0, "top +{mm}");
            assert_eq!(px(&rgb, w, tx, y1 - o), 0, "bottom +{mm}");
            assert_eq!(px(&rgb, w, x0 + o, ty), 0, "left +{mm}");
            assert_eq!(px(&rgb, w, x1 - o, ty), 0, "right +{mm}");
        }
        for mm in 1..=5 {
            let o = mm_px(mm as f64, 300.0);
            assert_eq!(px(&rgb, w, tx, y0 - o), 0, "top -{mm}");
            assert_eq!(px(&rgb, w, tx, y1 + o), 0, "bottom -{mm}");
        }
        for mm in 1..=2 {
            let o = mm_px(mm as f64, 300.0);
            assert_eq!(px(&rgb, w, x0 - o, ty), 0, "left -{mm}");
            assert_eq!(px(&rgb, w, x1 + o, ty), 0, "right -{mm}");
        }
        // between ticks it is white, and a half millimetre tick is shorter than a whole one
        assert_eq!(px(&rgb, w, tx, y0 + 9), 255);
        assert_eq!(px(&rgb, w, tx + 40, y0 + mm_px(1.0, 300.0)), 0);
        assert_eq!(px(&rgb, w, tx + 40, y0 + 6), 255);
        // the rulers sit at 25 / 50 / 75 % of each edge
        for f in ALONG {
            assert_eq!(px(&rgb, w, x0 + ruler_start(1181, f) + 3, y0 + 12), 0, "top ruler at {f}");
            assert_eq!(px(&rgb, w, x0 + 12, y0 + ruler_start(1748, f) + 3), 0, "left ruler at {f}");
        }
        // labels (TOP, BOTTOM, LEFT, RIGHT, the name) left ink inside the card
        let ink = |x0: usize, x1: usize, y0: usize, y1: usize| (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| px(&rgb, w, x, y) < 128).count();
        assert!(ink(450, 800, 62 + 16 * 12 + 10, 62 + 16 * 12 + 70) > 150, "TOP drawn");
        assert!(ink(450, 800, 62 + 1748 - 16 * 12 - 90, 62 + 1748 - 16 * 12 - 10) > 150, "BOTTOM drawn");
        assert!(ink(400, 900, 62 + 874 - 230, 62 + 874 - 130) > 500, "name drawn");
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
        let j = plan_chart(crate::canvas::caps_from_ppd(&ppd).unwrap(), "pwg").unwrap();
        assert_eq!((j.w, j.h, j.format), (1248, 1872, "image/pwg-raster"));
        let d = describe_job(&normalize_uri("Canon_SELPHY_CP1500"), &j).unwrap();
        for want in ["media = Postcard", "StpBorderless = True", "print-scaling = none", "document-format = image/pwg-raster", "raster: 1248 x 1872 px at 300 dpi (canvas chart)"] {
            assert!(d.contains(want), "{want} in\n{d}");
        }
    }
}
