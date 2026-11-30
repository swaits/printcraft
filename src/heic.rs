//! HEIC / HEIF / AVIF through the system libheif (dynamically linked). libheif applies the image's own rotation and
//! mirroring (irot/imir) while decoding, so nothing else may rotate these again.

use crate::imgio::Image;
use crate::source;
use libheif_rs::{color_profile_types, ColorProfile, ColorPrimaries, ColorSpace, HeifContext, LibHeif, RgbChroma};

/// ISO base media file with a HEIF/AVIF brand: `....ftyp<brand>`.
pub fn sniff(d: &[u8]) -> bool {
    d.len() > 12 && &d[4..8] == b"ftyp" && matches!(&d[8..12], b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1" | b"avif" | b"avis")
}

pub fn decode(data: &[u8]) -> Result<Image, String> {
    let ctx = HeifContext::read_from_bytes(data).map_err(|e| format!("could not read this HEIF/AVIF photo: {e}"))?;
    let handle = ctx.primary_image_handle().map_err(|e| e.to_string())?;
    let bits = handle.luma_bits_per_pixel().max(handle.chroma_bits_per_pixel()).max(8) as u32;

    // Source profile: embedded ICC first, then the nclx code points.
    let mut icc = handle.color_profile_raw().filter(|p| p.profile_type() == color_profile_types::PROF || p.profile_type() == color_profile_types::R_ICC).map(|p| p.data);
    let mut note = None;
    if icc.is_none()
        && let Some(n) = handle.color_profile_nclx()
    {
        let (p, t) = (n.color_primaries(), n.transfer_characteristics());
        icc = source::cicp_profile(p as u8, t as u8)?;
        if icc.is_some() {
            note = Some(format!("Photo: {} (from the file's color code)", if p == ColorPrimaries::ITU_R_BT_2020_2_and_2100_0 { "BT.2020" } else { "Display P3" }));
        }
    }

    let lib = LibHeif::new();
    let hdr = bits > 8;
    let chroma = if hdr { RgbChroma::HdrRgbLe } else { RgbChroma::Rgb };
    let img = lib.decode(&handle, ColorSpace::Rgb(chroma), None).map_err(|e| format!("could not decode this HEIF/AVIF photo: {e}"))?;
    let plane = img.planes().interleaved.ok_or("no pixel data in this HEIF/AVIF photo")?;
    let (w, h) = (plane.width as usize, plane.height as usize);
    let max = (1u32 << bits.min(16)) - 1;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let row = &plane.data[y * plane.stride..];
        if hdr {
            rgb.extend(row[..w * 6].chunks_exact(2).map(|b| (u16::from_le_bytes([b[0], b[1]]) as u32).min(max) * 65535 / max).map(|v| v as u16));
        } else {
            rgb.extend(row[..w * 3].iter().map(|&v| v as u16 * 257));
        }
    }
    let mut out = Image { w, h, rgb, icc, note };
    out = source::settle(out, false);
    Ok(out)
}
