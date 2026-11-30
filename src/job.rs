//! Turn a rendered page into the document bytes sent to the printer.

use crate::cups::Media;
use crate::layout::rotate_cw;
use crate::raster;

/// `page` is RGB8 as laid out (landscape pages are rotated to the sheet's native portrait orientation).
pub fn make_document(page: &[u8], w: usize, h: usize, landscape: bool, dpi: u32, media: &Media, format: &str) -> Result<Vec<u8>, String> {
    let (buf, w, h) = if landscape { (rotate_cw(page, w, h), h, w) } else { (page.to_vec(), w, h) };
    match format {
        "image/pwg-raster" => {
            let pts = |v: i32| (v as f64 / 2540.0 * 72.0).round() as u32;
            Ok(raster::pwg_raster(&buf, w, h, dpi, (pts(media.w), pts(media.h)), &media.name, media.media_type.as_deref().unwrap_or("photographic")))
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
