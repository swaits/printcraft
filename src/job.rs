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
            Ok(raster::pwg_raster(&buf, w, h, dpi, (pts(media.w), pts(media.h)), &media.name))
        }
        "image/urf" => Ok(raster::urf(&buf, w, h, dpi)),
        "image/jpeg" => raster::jpeg(&buf, w, h),
        f => Err(format!("unsupported document format {f}")),
    }
}
