//! Driver queues whose page (the canvas) is larger than the card they print on: a Canon SELPHY CP1500 through
//! Gutenprint prints on a 105.7 x 158.5 mm canvas while the card is 100 x 148 mm. Everything is read from the queue's
//! PPD; the card is the paper's nominal size, centred in the canvas, and the photo bleeds past the card edge by `BLEED_MM`.

use crate::cups::{Caps, Media};
pub use crate::settings::Calibration;

/// How far a borderless photo extends past the card edge into the canvas (the part that is torn off).
pub const BLEED_MM: f64 = 1.5;
/// A canvas must be at least this much larger than the nominal size (mm) to count as "larger than the paper".
const MIN_EXTRA_MM: f64 = 0.5;
pub const PT_MM: f64 = 25.4 / 72.0;

/// One `*PaperDimension` line: PPD size name and its page size in points.
#[derive(Clone, Debug, PartialEq)]
pub struct PpdSize {
    pub name: String,
    pub w_pt: f64,
    pub h_pt: f64,
}

pub fn parse_sizes(ppd: &str) -> Vec<PpdSize> {
    ppd.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("*PaperDimension ")?;
            let (head, val) = rest.split_once(':')?;
            let name = head.split('/').next()?.trim().to_string();
            let mut it = val.trim().trim_matches('"').split_whitespace().map(|v| v.parse::<f64>());
            let (w, h) = (it.next()?.ok()?, it.next()?.ok()?);
            Some(PpdSize { name, w_pt: w, h_pt: h })
        })
        .collect()
}

/// `*DefaultPageSize: Postcard`
pub fn default_size(ppd: &str) -> Option<String> {
    ppd.lines().find_map(|l| l.strip_prefix("*DefaultPageSize:")).map(|v| v.trim().to_string())
}

/// Whether the PPD offers the Gutenprint borderless switch.
pub fn has_borderless_option(ppd: &str) -> bool {
    ppd.lines().any(|l| l.starts_with("*OpenUI *StpBorderless"))
}

/// Whether the PPD offers every value PrintCraft sends to turn the driver's color handling off: StpColorCorrection Raw,
/// StpLegacyDyesubGamma False and ColorModel RGB (an option merely named is not enough).
pub fn has_raw_color_options(ppd: &str) -> bool {
    ["StpColorCorrection Raw", "StpLegacyDyesubGamma False", "ColorModel RGB"].iter().all(|o| {
        let (opt, val) = o.split_once(' ').unwrap();
        let open = format!("*OpenUI *{opt}");
        ppd.lines().any(|l| l.starts_with(&open))
            && ppd.lines().any(|l| l.strip_prefix('*').and_then(|l| l.strip_prefix(opt)).and_then(|l| l.strip_prefix(' ')).is_some_and(|l| l.split(['/', ':']).next().map(str::trim) == Some(val)))
    })
}

/// Print resolution of the PPD's default `*Resolution`, in dpi (300 when it says nothing).
pub fn dpi(ppd: &str) -> i32 {
    let def = ppd.lines().find_map(|l| l.strip_prefix("*DefaultResolution:")).map(|v| v.trim().to_string());
    def.and_then(|d| d.trim_end_matches("dpi").split('x').next().and_then(|n| n.parse().ok())).filter(|d| *d > 0).unwrap_or(300)
}

/// The card's size in mm (portrait) from a size name: the Gutenprint postcard and L names, then PWG names.
pub fn nominal_mm(name: &str) -> Option<(f64, f64)> {
    match name {
        "Postcard" => Some((100.0, 148.0)),
        "w253h337" => Some((89.0, 119.0)),
        "w155h244" => Some((54.0, 86.0)),
        n => crate::paper::parse(n).map(|p| (p.w.min(p.h) as f64 / 100.0, p.w.max(p.h) as f64 / 100.0)),
    }
}

/// A paper whose PPD page is larger than the paper itself.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasPaper {
    pub name: String,
    /// Canvas size in points (portrait) and the card's nominal size in mm (portrait).
    pub canvas_pt: (f64, f64),
    pub card_mm: (f64, f64),
}

pub fn canvas_papers(ppd: &str) -> Vec<CanvasPaper> {
    parse_sizes(ppd)
        .into_iter()
        .filter_map(|s| {
            let card = nominal_mm(&s.name)?;
            let (cw, ch) = (s.w_pt.min(s.h_pt), s.w_pt.max(s.h_pt));
            ((cw * PT_MM - card.0) > MIN_EXTRA_MM || (ch * PT_MM - card.1) > MIN_EXTRA_MM).then_some(CanvasPaper { name: s.name, canvas_pt: (cw, ch), card_mm: card })
        })
        .collect()
}

impl CanvasPaper {
    pub fn from_media(m: &Media) -> Option<CanvasPaper> {
        Some(CanvasPaper { name: m.name.clone(), canvas_pt: m.canvas_pt?, card_mm: (m.w as f64 / 100.0, m.h as f64 / 100.0) })
    }
    pub fn canvas_mm(&self) -> (f64, f64) {
        (self.canvas_pt.0 * PT_MM, self.canvas_pt.1 * PT_MM)
    }
    /// Margin between the canvas edge and the centred card, left/right and top/bottom, in mm.
    pub fn offset_mm(&self) -> (f64, f64) {
        let c = self.canvas_mm();
        ((c.0 - self.card_mm.0) / 2.0, (c.1 - self.card_mm.1) / 2.0)
    }
}

/// Printer capabilities for a canvas queue; `None` when the PPD has no paper with a canvas larger than the paper.
pub fn caps_from_ppd(ppd: &str) -> Option<Caps> {
    let papers = canvas_papers(ppd);
    if papers.is_empty() {
        return None;
    }
    let hund = |v: f64| (v * 100.0).round() as i32;
    let media: Vec<Media> = papers
        .iter()
        .map(|p| Media {
            name: p.name.clone(),
            label: crate::paper::label_for_size(hund(p.card_mm.0), hund(p.card_mm.1)).map(String::from).unwrap_or_else(|| crate::paper::label("", hund(p.card_mm.0), hund(p.card_mm.1))),
            w: hund(p.card_mm.0),
            h: hund(p.card_mm.1),
            borderless: true,
            margins: [0; 4],
            source: None,
            media_type: None,
            canvas_pt: Some(p.canvas_pt),
            borderless_option: has_borderless_option(ppd),
            raw_color_option: has_raw_color_options(ppd),
        })
        .collect();
    let d = dpi(ppd);
    let default = default_size(ppd).and_then(|n| papers.iter().find(|p| p.name == n)).map(|p| (hund(p.card_mm.0), hund(p.card_mm.1)));
    Some(Caps { media, dpi_supported: vec![d], dpi_default: Some(d), formats: vec!["image/pwg-raster".into()], scaling_none: true, default_size: default, ..Caps::default() })
}

/// The canvas of `m` laid out as a sheet (turned for a landscape photo): the page is the canvas, and the margins leave
/// exactly the centred card as the printable area.
/// With a calibration the card is the measured one: each reading moves that edge inward (negative: outward).
pub fn paper(m: &Media, land: bool, cal: Option<&Calibration>) -> crate::sheet::Paper {
    let p = CanvasPaper::from_media(m).expect("a canvas paper");
    let ((cw, ch), (ox, oy)) = (p.canvas_mm(), p.offset_mm());
    let [a, b, c, d] = cal.map(Calibration::readings).unwrap_or_default();
    // an edge never lies outside the canvas
    let mg = |v: f64| v.max(0.0);
    let g = crate::layout::page_margins(crate::layout::Margins { l: mg(ox + d), r: mg(ox + b), t: mg(oy + a), b: mg(oy + c) }, land);
    (if land { (ch, cw) } else { (cw, ch) }, [g.l, g.r, g.t, g.b])
}

/// The card inside the portrait canvas as (x, y, w, h) in mm, from the left and top canvas edge.
pub fn card_mm(m: &Media, cal: Option<&Calibration>) -> (f64, f64, f64, f64) {
    let p = CanvasPaper::from_media(m).expect("a canvas paper");
    let ((cw, ch), (ox, oy)) = (p.canvas_mm(), p.offset_mm());
    let [a, b, c, d] = cal.map(Calibration::readings).unwrap_or_default();
    let (x, y) = ((ox + d).max(0.0), (oy + a).max(0.0));
    (x, y, cw - x - (ox + b).max(0.0), ch - y - (oy + c).max(0.0))
}

/// Bleed past the card edge: 1.5 mm for the assumed card, the calibration's own when the card is measured.
pub fn bleed_mm(cal: Option<&Calibration>) -> f64 {
    cal.map(|c| c.bleed).unwrap_or(BLEED_MM)
}

/// Queue name when `uri` is a CUPS queue on this computer.
pub fn queue_name(uri: &str) -> Option<&str> {
    uri.strip_prefix(crate::cups::CUPS_URI)?.strip_prefix("/printers/").filter(|n| !n.is_empty() && !n.contains('/'))
}

/// The queue's PPD as CUPS serves it; `None` when CUPS does not answer quickly or has no PPD for the queue.
pub fn fetch_ppd(queue: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;
    let addr: SocketAddr = "127.0.0.1:631".parse().ok()?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    write!(s, "GET /printers/{queue}.ppd HTTP/1.0\r\nHost: localhost:631\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    head.lines().next()?.contains(" 200").then(|| body.to_string())
}

/// Capabilities of a CUPS queue that prints on a canvas, if it is one.
pub fn caps_for_uri(uri: &str) -> Option<Caps> {
    caps_from_ppd(&fetch_ppd(queue_name(uri)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real PPD of the Gutenprint queue (it has a truncated UTF-8 sequence in a translation, as CUPS serves it).
    pub fn ppd() -> String {
        String::from_utf8_lossy(include_bytes!("../tests/fixtures/canon_selphy_cp1500_gutenprint.ppd")).into_owned()
    }

    #[test]
    fn real_selphy_ppd_sizes() {
        let s = parse_sizes(&ppd());
        assert_eq!(s.iter().map(|s| (s.name.as_str(), s.w_pt, s.h_pt)).collect::<Vec<_>>(), [("Postcard", 299.52, 449.28), ("w253h337", 276.48, 353.28), ("w155h244", 160.32, 261.12)]);
        assert_eq!(default_size(&ppd()).as_deref(), Some("Postcard"));
        assert!(has_borderless_option(&ppd()));
        assert_eq!(dpi(&ppd()), 300);
    }

    #[test]
    fn selphy_papers_are_canvases_larger_than_the_card() {
        let p = canvas_papers(&ppd());
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].card_mm, (100.0, 148.0));
        let (w, h) = p[0].canvas_mm();
        assert!((w - 105.66).abs() < 0.01 && (h - 158.50).abs() < 0.01, "{w} x {h}");
        let (ox, oy) = p[0].offset_mm();
        assert!((ox - 2.83).abs() < 0.01 && (oy - 5.25).abs() < 0.01, "{ox} {oy}");
        assert_eq!(p[1].card_mm, (89.0, 119.0));
        assert_eq!(p[2].card_mm, (54.0, 86.0));
    }

    fn selphy_card(cal: Option<&Calibration>) -> (f64, f64, f64, f64) {
        card_mm(&caps_from_ppd(&ppd()).unwrap().media[0], cal)
    }
    fn cal(r: [f64; 4]) -> Calibration {
        Calibration::new(r, 0.5, "2026-11-30".into())
    }

    #[test]
    fn a_reading_at_a_moves_only_the_top_edge_by_that_many_mm() {
        use crate::layout::Crop;
        use crate::sheet::{plan, to_px, Size};
        let m = caps_from_ppd(&ppd()).unwrap().media[0].clone();
        let (x0, y0, w0, h0) = selphy_card(None);
        let (x1, y1, w1, h1) = selphy_card(Some(&cal([1.0, 0.0, 0.0, 0.0])));
        assert!((y1 - y0 - 1.0).abs() < 1e-12 && (h0 - h1 - 1.0).abs() < 1e-12 && x1 == x0 && w1 == w0, "{y0} {y1} {h0} {h1}");
        // in pixels: the card's top is 1 mm = 11.81 px lower, left, right and bottom stay
        let px = |c: Option<&Calibration>, land: bool| {
            let (sheet, margins) = paper(&m, land, c);
            let i = crate::sheet::Input { sheet, margins, border: crate::sheet::Border::None, size: Size::Full, img: (2000, 3000), count: None, marks: None, bleed: 0.0 };
            to_px(&plan(&i), 300.0, (2000, 3000), Crop::default(), false).frames[0]
        };
        let (b, a) = (px(None, false), px(Some(&cal([1.0, 0.0, 0.0, 0.0])), false));
        assert_eq!(b, (33, 62, 1181, 1748));
        assert_eq!((a.0, a.1 + a.3, a.0 + a.2), (b.0, b.1 + b.3, b.0 + b.2), "left, bottom and right stay");
        assert!(((a.1 as f64 - b.1 as f64) - 11.81).abs() <= 1.0, "top moved {} px", a.1 - b.1);
    }

    #[test]
    fn readings_at_a_and_c_set_the_card_height_and_offset() {
        let (_, y, _, h) = selphy_card(Some(&cal([-0.5, 0.0, 0.9, 0.0])));
        // 0.9 is not a half millimetre: readings are taken in half millimetres, so 1.0
        let (_, y0, _, h0) = selphy_card(None);
        assert!((y - (y0 - 0.5)).abs() < 1e-12 && (h - (h0 + 0.5 - 1.0)).abs() < 1e-12, "{y} {h}");
        let c = Calibration { a: -0.5, c: 0.9, ..cal([0.0; 4]) };
        let (_, y, _, h) = selphy_card(Some(&c));
        assert!((y - (y0 - 0.5)).abs() < 1e-12 && (h - (h0 + 0.5 - 0.9)).abs() < 1e-12, "exact when set directly: {y} {h}");
    }

    #[test]
    fn zero_readings_give_todays_layout_bit_for_bit() {
        let m = caps_from_ppd(&ppd()).unwrap().media[0].clone();
        for land in [false, true] {
            assert_eq!(paper(&m, land, Some(&cal([0.0; 4]))), paper(&m, land, None));
        }
        assert_eq!(bleed_mm(None), 1.5);
        assert_eq!(bleed_mm(Some(&cal([0.0; 4]))), 0.5);
    }

    #[test]
    fn caps_use_plain_names_and_the_pwg_raster_format() {
        let c = caps_from_ppd(&ppd()).unwrap();
        assert_eq!(c.media.iter().map(|m| (m.name.as_str(), m.label.as_str(), m.w, m.h)).collect::<Vec<_>>(), [("Postcard", "4 × 6 in", 10000, 14800), ("w253h337", "3.5 × 4.7 in", 8900, 11900), ("w155h244", "Credit-card size", 5400, 8600)]);
        assert!(c.media.iter().all(|m| m.borderless && m.canvas_pt.is_some()));
        assert_eq!(c.formats, ["image/pwg-raster"]);
        assert_eq!(crate::cups::pick_format_with(&c, None), Some("image/pwg-raster"));
        assert_eq!(crate::cups::pick_dpi(&c), 300);
        assert_eq!(c.default_size, Some((10000, 14800)));
    }

    #[test]
    fn a_paper_the_size_of_its_page_is_not_a_canvas() {
        let ppd = "*PaperDimension Postcard/Postcard: \"283.46 419.53\"\n*PaperDimension A4/A4: \"595.28 841.89\"\n*PaperDimension iso_a6_105x148mm/A6: \"297.64 419.53\"\n";
        assert!(canvas_papers(ppd).is_empty());
        assert!(caps_from_ppd(ppd).is_none());
        assert!(canvas_papers("").is_empty());
    }

    fn selphy_input(size: crate::sheet::Size, img: (usize, usize), bleed: f64) -> crate::sheet::Input {
        let c = caps_from_ppd(&ppd()).unwrap();
        let land = img.0 > img.1;
        let (sheet, margins) = paper(&c.media[0], land, None);
        crate::sheet::Input { sheet, margins, border: crate::sheet::Border::None, size, img, count: None, marks: None, bleed }
    }

    #[test]
    fn canvas_layout_is_1248_by_1872_with_the_card_centred_and_a_bleed() {
        use crate::layout::Crop;
        use crate::sheet::{plan, to_px, Size};
        let s = plan(&selphy_input(Size::Full, (2000, 3000), BLEED_MM));
        let px = to_px(&s, 300.0, (2000, 3000), Crop::default(), false);
        assert_eq!(px.layout.page_px, (1248, 1872), "render at canvas pixels");
        // the card: 100 x 148 mm = 1181 x 1748 px, centred (33 px left, 34 right; 62 top, 62 bottom)
        assert_eq!(px.frames[0], (33, 62, 1181, 1748));
        assert_eq!(px.layout.printable, (33, 62, 1181, 1748), "the card is the printable area");
        // the photo is the card plus 1.5 mm (18 px) at every borderless edge, still inside the canvas
        assert_eq!(px.cells[0], (16, 44, 1217, 1783));
        assert_eq!(px.layout.dest, px.cells[0]);
        let bleed_px = crate::chart::mm_px(BLEED_MM, 300.0);
        assert_eq!(bleed_px, 18);
        // four strips of bleed outside the card, nothing else is dimmed
        assert_eq!(px.trim.len(), 4);
        assert!(px.bleed);
        // the same card, without bleed, is exactly the print
        let s0 = plan(&selphy_input(Size::Full, (2000, 3000), 0.0));
        let p0 = to_px(&s0, 300.0, (2000, 3000), Crop::default(), false);
        assert_eq!((p0.cells[0], p0.trim.len(), p0.bleed), (p0.frames[0], 0, false));
        // the exact cell is the card, in mm
        let c = s.cells[0];
        let (ox, oy) = (s.printable.x, s.printable.y);
        assert!((c.w - 100.0).abs() < 1e-9 && (c.h - 148.0).abs() < 1e-9 && (ox - 2.832).abs() < 0.01 && (oy - 5.248).abs() < 0.01, "{c:?} {ox} {oy}");
        let e = s.ext[0];
        assert!((c.x - e.x - BLEED_MM).abs() < 1e-9 && (e.w - c.w - 2.0 * BLEED_MM).abs() < 1e-9 && (e.h - c.h - 2.0 * BLEED_MM).abs() < 1e-9);
    }

    #[test]
    fn landscape_photo_gets_a_landscape_canvas_and_prints_portrait() {
        use crate::layout::Crop;
        use crate::sheet::{plan, to_px, Size};
        let s = plan(&selphy_input(Size::Full, (3000, 2000), BLEED_MM));
        let px = to_px(&s, 300.0, (3000, 2000), Crop::default(), false);
        assert_eq!(px.layout.page_px, (1872, 1248));
        assert_eq!(px.frames[0], (62, 33, 1748, 1181));
    }

    #[test]
    fn prints_that_do_not_reach_the_card_edge_get_no_bleed_and_n_up_stays_on_the_card() {
        use crate::sheet::{plan, Size};
        // 2 per sheet: laid out on the card, nothing extends
        let mut i = selphy_input(Size::from_key("2x3").unwrap(), (3000, 2000), BLEED_MM);
        i.sheet = (i.sheet.1, i.sheet.0); // the portrait sheet, as the app picks it for this size
        i.margins = [i.margins[2], i.margins[3], i.margins[0], i.margins[1]];
        let s = plan(&i);
        assert_eq!(s.cells.len(), 2);
        assert_eq!(s.ext, s.cells);
        assert!(s.trim.is_empty());
        let card = s.printable;
        assert!((card.w - 100.0).abs() < 1e-9 && (card.h - 148.0).abs() < 1e-9);
        for c in &s.cells {
            assert!(c.x >= card.x && c.y >= card.y && c.x + c.w <= card.x + card.w + 1e-9 && c.y + c.h <= card.y + card.h + 1e-9);
        }
        // Original shape keeps its aspect: it grows evenly
        let o = plan(&selphy_input(Size::Original, (3000, 2000), BLEED_MM));
        let (c, e) = (o.cells[0], o.ext[0]);
        assert!((c.w / c.h - e.w / e.h).abs() < 1e-9 && e.w > c.w);
    }

    #[test]
    fn a_borderless_edge_of_a_queue_without_bleed_is_unchanged() {
        // a driverless printer keeps the old dimmed strip inside the page
        use crate::sheet::{plan, Size};
        let i = crate::sheet::Input { sheet: (100.0, 148.0), margins: [0.0; 4], border: crate::sheet::Border::None, size: Size::Full, img: (2000, 3000), count: None, marks: None, bleed: 0.0 };
        let s = plan(&i);
        assert_eq!(s.trim.len(), 4);
        assert_eq!(s.ext, s.cells);
    }

    #[test]
    fn the_job_carries_the_ppd_size_borderless_and_no_scaling() {
        let c = caps_from_ppd(&ppd()).unwrap();
        let m = &c.media[0];
        let j = crate::cups::Job { printer_uri: "http://localhost:631/printers/Canon_SELPHY_CP1500", caps: &c, media: m, borderless: true, copies: 1, dpi: 300, format: "image/pwg-raster", data: vec![], name: "t" };
        let a: Vec<String> = crate::cups::job_attributes(&j).unwrap().iter().map(|a| format!("{}={}", a.name(), a.value())).collect();
        assert!(a.contains(&"media=Postcard".to_string()) && a.contains(&"StpBorderless=True".to_string()) && a.contains(&"print-scaling=none".to_string()), "{a:?}");
        assert!(a.iter().all(|x| !x.starts_with("media-col") && !x.starts_with("print-quality") && !x.starts_with("orientation")), "{a:?}");
        // the document header carries the canvas page size, not the card
        assert_eq!(m.page_pts(), (300, 449));
    }

    #[test]
    fn queue_names() {
        assert_eq!(queue_name("http://localhost:631/printers/Canon_SELPHY_CP1500"), Some("Canon_SELPHY_CP1500"));
        assert_eq!(queue_name("http://127.0.0.1:60000/ipp/print"), None);
    }
}
