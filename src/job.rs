//! Turn a rendered page into the document bytes sent to the printer.

use crate::cups::Media;
use crate::layout::rotate_cw;
use crate::raster;

/// `page` is RGB8 as laid out (landscape pages are rotated to the sheet's native portrait orientation).
pub fn make_document(page: &[u8], w: usize, h: usize, landscape: bool, dpi: u32, media: &Media, format: &str) -> Result<Vec<u8>, String> {
    let (buf, w, h) = device_page(page, w, h, landscape);
    match format {
        "image/pwg-raster" => {
            Ok(raster::pwg_raster(&buf, w, h, dpi, media.page_pts(), &media.name, media.media_type.as_deref().unwrap_or("photographic")))
        }
        "image/urf" => Ok(raster::urf(&buf, w, h, dpi)),
        "image/jpeg" => raster::jpeg(&buf, w, h, dpi),
        f => Err(format!("unsupported document format {f}")),
    }
}

/// Everything the Print button does after the page is rendered: encode the document and send the Print-Job
/// (`PRINTCRAFT_TIMING=1` logs every attribute sent). Also used by `--print-chart`.
#[allow(clippy::too_many_arguments)]
pub fn submit(page: &[u8], w: usize, h: usize, landscape: bool, dpi: u32, printer_uri: &str, caps: &crate::cups::Caps, media: &Media, borderless: bool, copies: i32, format: &str, name: &str) -> Result<i32, String> {
    let data = make_document(page, w, h, landscape, dpi, media, format)?;
    crate::cups::print(crate::cups::Job { printer_uri, caps, media, borderless, copies, dpi, format, data, name })
}

/// Follow a submitted job to its end, reporting each new wording: a quiet printer is left alone and asked once
/// afterwards; any other printer is polled for the job's state.
pub fn follow(printer_uri: &str, id: i32, mut report: impl FnMut(String)) {
    if crate::quiet::applies(printer_uri) {
        crate::cups::confirm_quiet(printer_uri, report);
    } else {
        crate::cups::watch_job(|| crate::cups::job_info(printer_uri, id), &mut report, std::time::Duration::from_secs(2), 600);
    }
}

/// What the owner chose in the sidebar that shapes the sheet (everything except printer, paper and color).
#[derive(Clone, Copy, Debug)]
pub struct Choices {
    pub size: crate::sheet::Size,
    pub border: crate::sheet::Border,
    pub per_sheet: Option<usize>,
    pub marks: Option<bool>,
    /// Show the whole photo (white space) instead of cropping to fill, when the shapes differ.
    pub whole: bool,
    pub crop: crate::layout::Crop,
}

/// The paper laid out each way: first turned to suit a landscape photo when `land`, then the other way.
/// A canvas queue's card is the calibrated one when `cal` is given.
pub fn papers(m: &Media, cal: Option<&crate::settings::Calibration>, land: bool) -> Vec<crate::sheet::Paper> {
    use crate::layout::{page_margins, Margins};
    let mm = |v: i32| v as f64 / 100.0;
    let one = |land: bool| -> crate::sheet::Paper {
        if m.canvas_pt.is_some() {
            return crate::canvas::paper(m, land, cal);
        }
        let sheet = if land { (mm(m.h), mm(m.w)) } else { (mm(m.w), mm(m.h)) };
        let mg = if m.borderless { Margins::default() } else { page_margins(Margins { l: mm(m.margins[0]), r: mm(m.margins[1]), t: mm(m.margins[2]), b: mm(m.margins[3]) }, land) };
        (sheet, [mg.l, mg.r, mg.t, mg.b])
    };
    vec![one(land), one(!land)]
}

/// The sheet the Print button lays out for a photo of `img` pixels (as shown, after rotation).
pub fn sheet_input(m: &Media, cal: Option<&crate::settings::Calibration>, img: (usize, usize), c: &Choices) -> crate::sheet::Input {
    let papers = papers(m, cal, img.0 > img.1);
    let p = papers[crate::sheet::pick_paper(&papers, c.size, img)];
    let bleed = if m.canvas_pt.is_some() { crate::canvas::bleed_mm(cal) } else { 0.0 };
    crate::sheet::Input { sheet: p.0, margins: p.1, border: c.border, size: c.size, img, count: c.per_sheet, marks: c.marks, bleed }
}

/// Whole photo is in effect: chosen, and the photo's shape differs from the print's.
pub fn show_whole(s: &crate::sheet::Sheet, img: (usize, usize), whole: bool) -> bool {
    whole && s.cells.first().and_then(|c| crate::sheet::mismatch(img, (c.w, c.h))).is_some()
}

/// The sheet in pixels at `dpi`, exactly as the Print button renders it.
pub fn px_sheet(m: &Media, cal: Option<&crate::settings::Calibration>, img: (usize, usize), c: &Choices, dpi: f64) -> crate::sheet::PxSheet {
    let s = crate::sheet::plan(&sheet_input(m, cal, img, c));
    crate::sheet::to_px(&s, dpi, img, c.crop, show_whole(&s, img, c.whole))
}

/// Whether the laid-out page is landscape (it is turned to the device's portrait before it is sent).
pub fn landscape(px: &crate::sheet::PxSheet) -> bool {
    px.layout.page_px.0 > px.layout.page_px.1
}

/// Render the page the Print button sends: the photo turned `rot` quarter turns, color converted, resampled and
/// composed into every cell (RGB8 at `px.layout.page_px`, still in the layout's orientation).
pub fn render(img: &crate::imgio::Image, rot: u8, px: &crate::sheet::PxSheet, icc: Option<&[u8]>, intent: lcms2::Intent) -> Result<Vec<u8>, String> {
    let mut turned;
    let mut img = img;
    for _ in 0..rot {
        turned = img.rotate_cw();
        img = &turned;
    }
    let mut page = crate::color::render_page(img, &px.layout, icc, intent)?;
    crate::sheet::compose(&mut page, px);
    Ok(page)
}

/// The raster as the device receives it: a landscape page turned to the canvas's portrait. (RGB8, w, h)
pub fn device_page(page: &[u8], w: usize, h: usize, landscape: bool) -> (Vec<u8>, usize, usize) {
    if landscape { (rotate_cw(page, w, h), h, w) } else { (page.to_vec(), w, h) }
}

/// What a dry run of the Print button produces: the raster the device would receive and the request described.
pub struct DryRun {
    pub raster: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub px: crate::sheet::PxSheet,
    pub landscape: bool,
    pub report: String,
}

/// The Print button's choices restored from `prefs` the way the app restores them when the printer's paper list
/// arrives (the loaded paper wins), with `size` overriding the remembered print size. Returns the paper index too.
pub fn restore(caps: &crate::cups::Caps, prefs: &crate::settings::PrinterPrefs, img: (usize, usize), size: Option<&str>) -> Result<(usize, Choices), String> {
    use crate::sheet::{default_size, Border, Size};
    let by_size = |s: Option<(i32, i32)>| s.and_then(|s| caps.media.iter().position(|m| (m.w, m.h) == s));
    let remembered = by_size(prefs.paper.as_deref().and_then(|p| p.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))));
    let idx = by_size(caps.ready).or(by_size(caps.default_size)).or(remembered).unwrap_or(0);
    let m = caps.media.get(idx).ok_or("the printer lists no paper")?;
    let cal = prefs.calibration.get(&format!("{}x{}", m.w, m.h));
    let papers = papers(m, cal, img.0 > img.1);
    let want = match size {
        Some(k) => Some(Size::from_key(k).ok_or(format!("unknown size {k}"))?),
        None => prefs.size.as_deref().and_then(Size::from_key),
    };
    let mut per_sheet = if remembered == Some(idx) { prefs.per_sheet } else { None };
    let size = match want.and_then(|w| crate::sheet::resolve_size(w, &papers, img)) {
        Some(s) => s,
        None => {
            per_sheet = None;
            default_size(&papers, img)
        }
    };
    let c = Choices { size, border: prefs.border.as_deref().map(Border::from_key).unwrap_or_default(), per_sheet, marks: prefs.marks, whole: prefs.fit.as_deref() == Some("whole"), crop: crate::layout::Crop::default() };
    Ok((idx, c))
}

/// Run the Print button's pipeline for `img` on the printer at `uri` with `caps`, settings `prefs` and the printer
/// profile `icc`, without sending anything.
pub fn dry_run(img: &crate::imgio::Image, uri: &str, caps: &crate::cups::Caps, prefs: &crate::settings::PrinterPrefs, icc: Option<&[u8]>, size: Option<&str>, name: &str) -> Result<DryRun, String> {
    let dims = (img.w, img.h);
    let (idx, c) = restore(caps, prefs, dims, size)?;
    let media = &caps.media[idx];
    let cal = media.canvas_pt.and_then(|_| prefs.calibration.get(&format!("{}x{}", media.w, media.h)));
    let format = crate::cups::pick_format(caps).ok_or("the printer accepts none of PWG raster, URF or JPEG")?;
    let dpi = crate::cups::pick_dpi(caps);
    let intent = crate::color::plan(&crate::color::Proxy::new(img)?, icc).intent;
    let px = px_sheet(media, cal, dims, &c, dpi as f64);
    let land = landscape(&px);
    let page = render(img, 0, &px, icc, intent)?;
    let (pw, ph) = px.layout.page_px;
    let data = make_document(&page, pw, ph, land, dpi, media, format)?;
    let (raster, w, h) = device_page(&page, pw, ph, land);
    let job = crate::cups::Job { printer_uri: uri, caps, media, borderless: media.borderless, copies: 1, dpi, format, data, name };
    let attrs = crate::cups::job_attributes(&job)?;
    let intent_s = if icc.is_some_and(crate::color::is_rgb) { format!("{intent:?}") } else { "none (no printer profile: sRGB sent unchanged)".into() };
    let cal_s = cal.map(|k| format!("a {} b {} c {} d {} bleed {} mm", k.a, k.b, k.c, k.d, k.bleed)).unwrap_or_else(|| "none".into());
    let report = format!(
        "{}raster: {w} x {h} px at {dpi} dpi (laid out {pw} x {ph}{}), size {}, paper {}, calibration {cal_s}, intent {intent_s}\nphoto cell on the laid-out page: {:?}, card frame {:?}\n{}",
        crate::cups::describe_request(&job, &attrs),
        if land { ", turned clockwise to the device's portrait" } else { "" },
        c.size.key(),
        media.label,
        px.cells[0],
        px.frames[0],
        crate::raster::describe_document(format, &job.data)
    );
    Ok(DryRun { raster, w, h, px, landscape: land, report })
}

/// `printcraft --dry-run-print PHOTO --printer QUEUE|URI --out OUT.png [--size KEY]`: settings from
/// `PRINTCRAFT_SETTINGS` (or the usual file), the printer's capabilities read from CUPS, nothing sent.
pub fn dry_run_cli(photo: &str, printer: &str, out: &str, size: Option<&str>) -> Result<(), String> {
    let img = crate::imgio::load(std::path::Path::new(photo))?;
    let uri = crate::chart::normalize_uri(printer);
    let caps = crate::cups::get_caps(&uri)?;
    let store = crate::settings::Store::load(&crate::settings::default_path());
    let queue = crate::canvas::queue_name(&uri).unwrap_or(printer).to_string();
    let found = crate::cups::list_cups_queues().ok().and_then(|l| l.into_iter().find(|p| p.name == queue || p.uri == uri));
    let keys = [found.as_ref().map(|p| crate::settings::printer_key(p.uuid.as_deref(), &p.name)), Some(crate::settings::printer_key(None, &queue))];
    let prefs = keys.iter().flatten().find_map(|k| store.printers.get(k)).cloned().unwrap_or_default();
    // the profile the app picks: remembered for this paper (and type), else the one named after the printer
    let (idx, _) = restore(&caps, &prefs, (img.w, img.h), size)?;
    let m = &caps.media[idx];
    let pk = format!("{}x{}", m.w, m.h);
    let typed = caps.ready_type.as_ref().filter(|_| caps.ready == Some((m.w, m.h))).map(|t| format!("{pk}|{t}"));
    let profiles = crate::app::scan_profiles(&crate::app::profile_dir());
    let (_, fams) = crate::profiles::describe_all(&profiles);
    let chosen = match [typed, Some(pk)].into_iter().flatten().find_map(|k| prefs.profiles.get(&k).cloned()) {
        Some(f) if f.is_empty() => None,
        Some(f) => profiles.iter().position(|(_, p)| p.file_name().is_some_and(|n| n.to_string_lossy() == f)),
        None => found.as_ref().and_then(|p| crate::app::match_profile(&profiles, p)),
    };
    // a family: the member made for this photo's color space
    let file = chosen.map(|i| profiles[crate::profiles::pick(&fams, i, img.icc.as_deref())].1.clone());
    let icc = file.as_ref().and_then(|f| std::fs::read(f).ok()).filter(|d| crate::color::is_rgb(d));
    let name = std::path::Path::new(photo).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "photo".into());
    let d = dry_run(&img, &uri, &caps, &prefs, icc.as_deref(), size, &name)?;
    crate::chart::write_png(std::path::Path::new(out), &d.raster, d.w, d.h, crate::cups::pick_dpi(&caps))?;
    println!("DRY RUN, nothing sent to {uri}\nprofile: {}\n{}\nwrote {out}", file.map(|f| f.display().to_string()).unwrap_or_else(|| "none".into()), d.report);
    Ok(())
}
