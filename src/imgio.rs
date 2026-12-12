//! Image decoding (PNG, TIFF, JPEG, HEIC/HEIF/AVIF) to 16-bit RGB plus the embedded ICC profile.

use std::io::Cursor;
use std::path::Path;

pub struct Image {
    pub w: usize,
    pub h: usize,
    /// Interleaved RGB, 16 bit.
    pub rgb: Vec<u16>,
    /// Embedded ICC profile bytes; `None` means untagged (treated as sRGB).
    pub icc: Option<Vec<u8>>,
    /// What the Photo line in the sidebar says instead of the profile name (inferred or damaged color, converted gray/CMYK).
    pub note: Option<String>,
}

impl Image {
    pub fn rotate_cw(&self) -> Image {
        use rayon::prelude::*;
        let (w, h) = (self.w, self.h);
        let mut rgb = vec![0u16; self.rgb.len()];
        rgb.par_chunks_mut(h * 3).enumerate().for_each(|(y, row)| {
            for (x, d) in row.chunks_exact_mut(3).enumerate() {
                let s = ((h - 1 - x) * w + y) * 3;
                d.copy_from_slice(&self.rgb[s..s + 3]);
            }
        });
        Image { w: h, h: w, rgb, icc: self.icc.clone(), note: self.note.clone() }
    }
}

impl Image {
    fn flip_h(&self) -> Image {
        let mut rgb = Vec::with_capacity(self.rgb.len());
        for row in self.rgb.chunks_exact(self.w * 3) {
            for px in row.chunks_exact(3).rev() {
                rgb.extend_from_slice(px);
            }
        }
        Image { w: self.w, h: self.h, rgb, icc: self.icc.clone(), note: self.note.clone() }
    }

    fn rotate_180(&self) -> Image {
        let mut rgb = Vec::with_capacity(self.rgb.len());
        for px in self.rgb.chunks_exact(3).rev() {
            rgb.extend_from_slice(px);
        }
        Image { w: self.w, h: self.h, rgb, icc: self.icc.clone(), note: self.note.clone() }
    }

    fn transpose(&self) -> Image {
        let (w, h) = (self.w, self.h);
        let mut rgb = vec![0u16; self.rgb.len()];
        for y in 0..h {
            for x in 0..w {
                let (s, d) = ((y * w + x) * 3, (x * h + y) * 3);
                rgb[d..d + 3].copy_from_slice(&self.rgb[s..s + 3]);
            }
        }
        Image { w: h, h: w, rgb, icc: self.icc.clone(), note: self.note.clone() }
    }

    /// Apply an EXIF Orientation value (1-8) so the result is upright.
    pub fn oriented(self, o: u16) -> Image {
        match o {
            2 => self.flip_h(),
            3 => self.rotate_180(),
            4 => self.rotate_180().flip_h(),
            5 => self.transpose(),
            6 => self.rotate_cw(),
            7 => self.transpose().rotate_180(),
            8 => self.rotate_cw().rotate_180(),
            _ => self,
        }
    }
}

/// EXIF Orientation (1-8, default 1) from a JPEG APP1, a PNG eXIf chunk, or a TIFF's own IFD0.
pub fn exif_orientation(data: &[u8]) -> u16 {
    let tiff = if data.starts_with(&[0xFF, 0xD8]) {
        jpeg_exif(data)
    } else if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        png_exif(data)
    } else {
        Some(data)
    };
    tiff.and_then(tiff_orientation).filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

fn jpeg_exif(d: &[u8]) -> Option<&[u8]> {
    let mut i = 2;
    while i + 4 <= d.len() && d[i] == 0xFF {
        let m = d[i + 1];
        if m == 0xDA || m == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        let body = d.get(i + 4..i + 2 + len)?;
        if m == 0xE1 && body.starts_with(b"Exif\0\0") {
            return Some(&body[6..]);
        }
        i += 2 + len;
    }
    None
}

fn png_exif(d: &[u8]) -> Option<&[u8]> {
    let mut i = 8;
    while i + 8 <= d.len() {
        let len = u32::from_be_bytes(d[i..i + 4].try_into().ok()?) as usize;
        let kind = &d[i + 4..i + 8];
        if kind == b"eXIf" {
            return d.get(i + 8..i + 8 + len);
        }
        if kind == b"IDAT" {
            break;
        }
        i += 12 + len;
    }
    None
}

/// Minimal TIFF/EXIF structure reader.
struct Tf<'a> {
    t: &'a [u8],
    le: bool,
}

impl<'a> Tf<'a> {
    fn new(t: &'a [u8]) -> Option<Self> {
        let le = match t.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Tf { t, le })
    }
    fn u16_at(&self, o: usize) -> Option<u16> {
        self.t.get(o..o + 2).map(|b| if self.le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    }
    fn u32_at(&self, o: usize) -> Option<u32> {
        self.t.get(o..o + 4).map(|b| if self.le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) })
    }
    /// Offset of the entry for `tag` in the IFD at `ifd`; its value (or inline data) starts 8 bytes in.
    fn find(&self, ifd: usize, tag: u16) -> Option<usize> {
        (0..self.u16_at(ifd)? as usize).map(|n| ifd + 2 + n * 12).find(|&e| self.u16_at(e) == Some(tag))
    }
    fn sub_ifd(&self, ifd: usize, tag: u16) -> Option<usize> {
        self.u32_at(self.find(ifd, tag)? + 8).map(|v| v as usize)
    }
}

fn tiff_orientation(t: &[u8]) -> Option<u16> {
    let f = Tf::new(t)?;
    f.u16_at(f.find(f.u32_at(4)? as usize, 0x0112)? + 8)
}

/// What EXIF says about the color of a JPEG that carries no ICC profile.
#[derive(Debug, PartialEq)]
pub enum ExifColor {
    Srgb,
    AdobeRgb,
    Unknown,
}

/// EXIF ColorSpace (1 = sRGB; 0xFFFF = uncalibrated) with the Interoperability index (R03 = Adobe RGB, R98 = sRGB).
/// Adobe RGB needs both: ColorSpace 0xFFFF and R03. Reads a JPEG APP1, a PNG eXIf chunk, or a TIFF's own Exif IFD.
pub fn exif_color(data: &[u8]) -> ExifColor {
    let r = (|| {
        let tiff = if data.starts_with(&[0xFF, 0xD8]) {
            jpeg_exif(data)?
        } else if data.starts_with(&[0x89, b'P', b'N', b'G']) {
            png_exif(data)?
        } else {
            data
        };
        let f = Tf::new(tiff)?;
        let exif = f.sub_ifd(f.u32_at(4)? as usize, 0x8769)?;
        let space = f.find(exif, 0xA001).and_then(|e| f.u16_at(e + 8));
        let interop = f.sub_ifd(exif, 0xA005).and_then(|i| f.find(i, 0x0001)).and_then(|e| f.t.get(e + 8..e + 11));
        Some(match (space, interop) {
            (Some(1), _) => ExifColor::Srgb,
            (Some(0xFFFF), Some(b"R03")) => ExifColor::AdobeRgb,
            _ => ExifColor::Unknown,
        })
    })();
    r.unwrap_or(ExifColor::Unknown)
}

pub fn load(path: &Path) -> Result<Image, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    decode(&data)
}

pub fn decode(data: &[u8]) -> Result<Image, String> {
    if crate::heic::sniff(data) {
        // libheif already applied irot/imir; the EXIF Orientation in a HEIC must not turn it a second time.
        return crate::heic::decode(data);
    }
    let img = decode_raw(data)?;
    Ok(img.oriented(exif_orientation(data)))
}

fn decode_raw(data: &[u8]) -> Result<Image, String> {
    let (img, gray, alpha) = if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        decode_png(data)?
    } else if data.starts_with(&[0xFF, 0xD8]) {
        let (img, gray) = decode_jpeg(data)?;
        (img, gray, None)
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        decode_tiff(data)?
    } else {
        return Err("unsupported file type (need PNG, TIFF, JPEG, HEIC or AVIF)".into());
    };
    crate::source::settle_alpha(img, gray, alpha)
}

/// Expand samples of any channel layout to RGB16, with the alpha channel (if any) apart, also 16 bit.
fn to_rgb16(samples: &[u16], channels: usize, max: u32) -> (Vec<u16>, Option<Vec<u16>>) {
    let scale = |v: u16| (v as u32 * 65535 / max) as u16;
    let mut out = Vec::with_capacity(samples.len() / channels * 3);
    let has_alpha = channels == 2 || channels >= 4;
    let mut alpha = Vec::with_capacity(if has_alpha { samples.len() / channels } else { 0 });
    for px in samples.chunks_exact(channels) {
        let (rgb, a) = match channels {
            1 => ([px[0]; 3], None),
            2 => ([px[0]; 3], Some(px[1])),
            3 => ([px[0], px[1], px[2]], None),
            _ => ([px[0], px[1], px[2]], Some(px[3])),
        };
        out.extend(rgb.map(scale));
        alpha.extend(a.map(scale));
    }
    (out, has_alpha.then_some(alpha))
}

/// Adobe RGB profile and note for a photo whose only color information is the camera's EXIF tags.
fn exif_adobe(data: &[u8]) -> Option<(Vec<u8>, String)> {
    use crate::color::{rgb_profile_bytes, Curve, ADOBE_RGB};
    (exif_color(data) == ExifColor::AdobeRgb).then(|| rgb_profile_bytes(ADOBE_RGB, Curve::Gamma(563.0 / 256.0))).flatten().map(|p| (p, "Photo: Adobe RGB (from the camera's color tag)".to_string()))
}

fn decode_png(data: &[u8]) -> Result<(Image, bool, Option<crate::source::Alpha>), String> {
    let mut dec = png::Decoder::new(Cursor::new(data));
    dec.set_transformations(png::Transformations::EXPAND);
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or("image too large")?];
    let fr = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let info = reader.info();
    // PNG 3rd edition: cICP takes precedence over iCCP; code points we cannot read leave the rest to decide.
    use crate::source::Cicp;
    let cicp = match &info.coding_independent_code_points {
        Some(c) => crate::source::cicp(c.color_primaries, c.transfer_function)?,
        None => Cicp::Unknown,
    };
    let known_cicp = cicp != Cicp::Unknown;
    let icc = match cicp {
        Cicp::Srgb => None,
        Cicp::Profile(p, _) => Some(p),
        Cicp::Unknown => match info.icc_profile.as_ref() {
            Some(c) => Some(c.to_vec()),
            None => png_implicit_profile(info),
        },
    };
    let ch = fr.color_type.samples();
    let gray = ch <= 2;
    let bare = icc.is_none() && info.srgb.is_none() && !known_cicp && info.icc_profile.is_none() && info.gamma().is_none() && info.chromaticities().is_none();
    let (icc, note) = match bare.then(|| exif_adobe(data)).flatten().filter(|_| !gray) {
        Some((p, n)) => (Some(p), Some(n)),
        None => (icc, None),
    };
    if ch == 3 {
        // Opaque RGB (the common export): widen straight to 16 bit in parallel, same values as `to_rgb16`.
        use rayon::prelude::*;
        let raw = &buf[..fr.buffer_size()];
        let rgb: Vec<u16> = match fr.bit_depth {
            png::BitDepth::Sixteen => raw.par_chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect(),
            _ => raw.par_iter().map(|&v| v as u16 * 257).collect(),
        };
        return Ok((Image { w: fr.width as usize, h: fr.height as usize, rgb, icc, note }, false, None));
    }
    let (samples, max): (Vec<u16>, u32) = match fr.bit_depth {
        png::BitDepth::Sixteen => (buf[..fr.buffer_size()].chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect(), 65535),
        _ => (buf[..fr.buffer_size()].iter().map(|&v| v as u16).collect(), 255),
    };
    let (rgb, a) = to_rgb16(&samples, ch, max);
    let alpha = a.map(|a| crate::source::Alpha { a, premultiplied: false });
    Ok((Image { w: fr.width as usize, h: fr.height as usize, rgb, icc, note }, gray, alpha))
}

/// Profiles implied by sRGB or (only when nothing else is present) gAMA/cHRM.
fn png_implicit_profile(info: &png::Info) -> Option<Vec<u8>> {
    use crate::color::{rgb_profile_bytes, Curve, REC709};
    if info.srgb.is_some() {
        return None;
    }
    let gamma = info.gamma().map(|g| g.into_value() as f64);
    let prim = info.chromaticities().map(|c| {
        let f = |p: (png::ScaledFloat, png::ScaledFloat)| (p.0.into_value() as f64, p.1.into_value() as f64);
        ([f(c.red), f(c.green), f(c.blue)], f(c.white))
    });
    if gamma.is_none() && prim.is_none() {
        return None;
    }
    let ((r, g, b), w) = match prim {
        Some(([r, g, b], w)) => ((r, g, b), w),
        None => (REC709.0, REC709.1),
    };
    let curve = match gamma {
        Some(g) if g > 0.0 => Curve::Gamma(1.0 / g),
        _ => Curve::Srgb,
    };
    rgb_profile_bytes(((r, g, b), w), curve)
}

/// Adobe APP14 present? (Adobe CMYK/YCCK files store ink inverted.)
fn jpeg_has_adobe(d: &[u8]) -> bool {
    jpeg_segments(d).any(|(m, b)| m == 0xEE && b.starts_with(b"Adobe"))
}

/// Sample precision from the SOF header (8 for baseline; up to 16 for lossless).
fn jpeg_precision(d: &[u8]) -> u32 {
    jpeg_segments(d).find(|(m, _)| matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)).and_then(|(_, b)| b.first().copied()).unwrap_or(8) as u32
}

fn jpeg_segments(d: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut i = 2;
    std::iter::from_fn(move || {
        if i + 4 > d.len() || d[i] != 0xFF {
            return None;
        }
        let m = d[i + 1];
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        let body = d.get(i + 4..i + 2 + len)?;
        i += 2 + len;
        // stop after the frame header: later segments are scan data
        if m == 0xDA || m == 0xD9 {
            return None;
        }
        Some((m, body))
    })
}

fn decode_jpeg(data: &[u8]) -> Result<(Image, bool), String> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(data));
    let px = dec.decode().map_err(|e| e.to_string())?;
    let info = dec.info().ok_or("no jpeg info")?;
    let (w, h) = (info.width as usize, info.height as usize);
    let mut icc = dec.icc_profile();
    let mut note = None;
    let (rgb, gray) = match info.pixel_format {
        jpeg_decoder::PixelFormat::CMYK32 => {
            // jpeg-decoder returns 255 - stored; Adobe files store inverted ink, so only non-Adobe files need flipping back.
            let adobe = jpeg_has_adobe(data);
            let ink: Vec<u16> = px.iter().map(|&v| (if adobe { v } else { 255 - v }) as u16 * 257).collect();
            match icc.take().and_then(|p| crate::source::cmyk_to_rgb(&p, &ink)) {
                Some((rgb, wide)) => {
                    icc = Some(wide);
                    note = Some("Photo: CMYK, converted with its own profile".to_string());
                    (rgb, false)
                }
                None => {
                    note = Some("Photo: CMYK without a usable color profile; colors are approximate".to_string());
                    (crate::source::cmyk_naive(&ink), false)
                }
            }
        }
        jpeg_decoder::PixelFormat::L16 => {
            let max = (1u32 << jpeg_precision(data).clamp(9, 16)) - 1;
            let g: Vec<u16> = px.chunks_exact(2).map(|b| (u16::from_ne_bytes([b[0], b[1]]) as u32 * 65535 / max).min(65535) as u16).collect();
            (to_rgb16(&g, 1, 65535).0, true)
        }
        f => {
            let (ch, gray) = if f == jpeg_decoder::PixelFormat::L8 { (1, true) } else { (3, false) };
            let samples: Vec<u16> = px.iter().map(|&v| v as u16).collect();
            (to_rgb16(&samples, ch, 255).0, gray)
        }
    };
    // No embedded profile: the camera's EXIF color tags decide between sRGB and Adobe RGB.
    if icc.is_none() && note.is_none() && !gray && let Some((p, n)) = exif_adobe(data) {
        icc = Some(p);
        note = Some(n);
    }
    Ok((Image { w, h, rgb, icc, note }, gray))
}

fn decode_tiff(data: &[u8]) -> Result<(Image, bool, Option<crate::source::Alpha>), String> {
    use tiff::decoder::{Decoder, DecodingResult};
    use tiff::tags::Tag;
    use tiff::ColorType;
    let mut dec = Decoder::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    let (w, h) = dec.dimensions().map_err(|e| e.to_string())?;
    let icc = dec.get_tag_u8_vec(Tag::Unknown(34675)).ok().filter(|v| !v.is_empty());
    // ExtraSamples 1 = associated (premultiplied) alpha; 2 or absent = straight
    let premultiplied = dec.get_tag_u16_vec(Tag::ExtraSamples).ok().and_then(|v| v.first().copied()) == Some(1);
    let ct = dec.colortype().map_err(|e| e.to_string())?;
    let ch = match ct {
        ColorType::Gray(_) => 1,
        ColorType::GrayA(_) => 2,
        ColorType::RGB(_) => 3,
        ColorType::RGBA(_) => 4,
        other => return Err(format!("unsupported TIFF layout {other:?}")),
    };
    let (samples, max): (Vec<u16>, u32) = match dec.read_image().map_err(|e| e.to_string())? {
        DecodingResult::U8(v) => (v.into_iter().map(u16::from).collect(), 255),
        DecodingResult::U16(v) => (v, 65535),
        _ => return Err("unsupported TIFF sample format".into()),
    };
    let gray = ch <= 2;
    let (icc, note) = match icc.is_none().then(|| exif_adobe(data)).flatten().filter(|_| !gray) {
        Some((p, n)) => (Some(p), Some(n)),
        None => (icc, None),
    };
    let (rgb, a) = to_rgb16(&samples, ch, max);
    let alpha = a.map(|a| crate::source::Alpha { a, premultiplied });
    Ok((Image { w: w as usize, h: h as usize, rgb, icc, note }, gray, alpha))
}
