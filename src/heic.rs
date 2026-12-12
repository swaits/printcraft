//! HEIC / HEIF / AVIF through the system libheif (dynamically linked). libheif applies the image's own rotation and
//! mirroring (irot/imir) while decoding, so nothing else may rotate these again.

use crate::imgio::Image;
use crate::source;
use libheif_rs::{color_profile_types, ColorProfile, ColorSpace, HeifContext, LibHeif, RgbChroma};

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
        let (p, t) = (n.color_primaries() as u8, n.transfer_characteristics() as u8);
        match source::cicp(p, t)? {
            source::Cicp::Srgb => {}
            source::Cicp::Profile(prof, name) => {
                icc = Some(prof);
                note = Some(format!("Photo: {name} (from the file's color code)"));
            }
            // 2 = unspecified: no color information at all, so sRGB as for an untagged photo
            source::Cicp::Unknown if (p, t) == (2, 2) => {}
            source::Cicp::Unknown => note = Some("Photo: its color code is not supported; treating it as standard sRGB".into()),
        }
    }

    let lib = LibHeif::new();
    let hdr = bits > 8;
    let alpha = handle.has_alpha_channel();
    let chroma = match (hdr, alpha) {
        (false, false) => RgbChroma::Rgb,
        (false, true) => RgbChroma::Rgba,
        (true, false) => RgbChroma::HdrRgbLe,
        (true, true) => RgbChroma::HdrRgbaLe,
    };
    let img = lib.decode(&handle, ColorSpace::Rgb(chroma), None).map_err(|e| format!("could not decode this HEIF/AVIF photo: {e}"))?;
    let plane = img.planes().interleaved.ok_or("no pixel data in this HEIF/AVIF photo")?;
    let (w, h) = (plane.width as usize, plane.height as usize);
    let max = (1u32 << bits.min(16)) - 1;
    let ch = if alpha { 4 } else { 3 };
    let mut rgb = Vec::with_capacity(w * h * 3);
    let mut a = Vec::with_capacity(if alpha { w * h } else { 0 });
    for y in 0..h {
        let row = &plane.data[y * plane.stride..];
        // samples scaled to 16 bit
        let px: Vec<u16> = if hdr {
            row[..w * ch * 2].chunks_exact(2).map(|b| ((u16::from_le_bytes([b[0], b[1]]) as u32).min(max) * 65535 / max) as u16).collect()
        } else {
            row[..w * ch].iter().map(|&v| v as u16 * 257).collect()
        };
        for p in px.chunks_exact(ch) {
            rgb.extend_from_slice(&p[..3]);
            if alpha {
                a.push(p[3]);
            }
        }
    }
    // transparent areas go on white paper in linear light, as for PNG and TIFF
    let alpha = alpha.then(|| source::Alpha { a, premultiplied: img.is_premultiplied_alpha() });
    source::settle_alpha(Image { w, h, rgb, icc, note }, false, alpha)
}
