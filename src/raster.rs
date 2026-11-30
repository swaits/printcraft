//! Lossless document encoders for IPP printers: PWG raster and Apple URF (both sRGB, 8 bit), plus JPEG as a last resort.

const SYNC_PWG: &[u8; 4] = b"RaS2";

/// Pixel-run compression shared by PWG raster and URF (chunked RGB, one byte per component).
fn compress_rows(rgb: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
    let row = |y: usize| &rgb[y * w * 3..(y + 1) * w * 3];
    let mut y = 0;
    while y < h {
        let mut rep = 1;
        while y + rep < h && rep < 256 && row(y + rep) == row(y) {
            rep += 1;
        }
        out.push((rep - 1) as u8);
        let px: Vec<&[u8]> = row(y).chunks_exact(3).collect();
        let mut i = 0;
        while i < w {
            let mut r = 1;
            while i + r < w && r < 128 && px[i + r] == px[i] {
                r += 1;
            }
            if r >= 2 {
                out.push((r - 1) as u8);
                out.extend_from_slice(px[i]);
                i += r;
                continue;
            }
            let start = i;
            while i < w && i - start < 128 && !(i + 1 < w && px[i + 1] == px[i]) {
                i += 1;
            }
            let n = i - start;
            if n == 1 {
                out.push(0);
            } else {
                out.push((257 - n) as u8);
            }
            for p in &px[start..i] {
                out.extend_from_slice(p);
            }
        }
        y += rep;
    }
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_be_bytes());
}

fn put_str(buf: &mut [u8], off: usize, s: &str) {
    buf[off..off + s.len()].copy_from_slice(s.as_bytes());
}

/// One-page PWG raster (image/pwg-raster, PWG 5102.4), sRGB 8 bit. `page_pts` is the sheet size in points,
/// `media_type` the media-type keyword. The image box is the whole page (a borderless page has no margins).
pub fn pwg_raster(rgb: &[u8], w: usize, h: usize, dpi: u32, page_pts: (u32, u32), media: &str, media_type: &str) -> Vec<u8> {
    let mut hd = vec![0u8; 1796];
    put_str(&mut hd, 0, "PwgRaster");
    put_str(&mut hd, 128, media_type);
    put_u32(&mut hd, 276, dpi);
    put_u32(&mut hd, 280, dpi);
    put_u32(&mut hd, 340, 1);
    put_u32(&mut hd, 352, page_pts.0);
    put_u32(&mut hd, 356, page_pts.1);
    put_u32(&mut hd, 372, w as u32);
    put_u32(&mut hd, 376, h as u32);
    put_u32(&mut hd, 384, 8);
    put_u32(&mut hd, 388, 24);
    put_u32(&mut hd, 392, (w * 3) as u32);
    put_u32(&mut hd, 396, 0);
    put_u32(&mut hd, 400, 19); // sRGB
    put_u32(&mut hd, 420, 3);
    put_u32(&mut hd, 452, 1); // TotalPageCount
    put_u32(&mut hd, 456, 1); // CrossFeedTransform
    put_u32(&mut hd, 460, 1); // FeedTransform
    put_u32(&mut hd, 464, 0); // ImageBoxLeft
    put_u32(&mut hd, 468, 0); // ImageBoxTop
    put_u32(&mut hd, 472, w as u32); // ImageBoxRight
    put_u32(&mut hd, 476, h as u32); // ImageBoxBottom
    put_str(&mut hd, 1732, media);
    let mut out = SYNC_PWG.to_vec();
    out.extend_from_slice(&hd);
    compress_rows(rgb, w, h, &mut out);
    out
}

/// One-page Apple URF (image/urf), sRGB 8 bit.
pub fn urf(rgb: &[u8], w: usize, h: usize, dpi: u32) -> Vec<u8> {
    let mut out = b"UNIRAST\0".to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    let mut hd = [0u8; 32];
    hd[0] = 24;
    hd[1] = 1; // sRGB
    hd[2] = 1; // one sided
    hd[3] = 4; // normal quality
    put_u32(&mut hd, 12, w as u32);
    put_u32(&mut hd, 16, h as u32);
    put_u32(&mut hd, 20, dpi);
    out.extend_from_slice(&hd);
    compress_rows(rgb, w, h, &mut out);
    out
}

/// Exif block that only says ColorSpace = sRGB.
fn exif_srgb() -> Vec<u8> {
    let mut t = b"Exif\0\0MM\0*\0\0\0\x08".to_vec();
    t.extend_from_slice(&[0, 1, 0x87, 0x69, 0, 4, 0, 0, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0]); // IFD0: ExifIFDPointer -> 26
    t.extend_from_slice(&[0, 1, 0xA0, 0x01, 0, 3, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]); // Exif IFD: ColorSpace = 1 (sRGB)
    t
}

/// Baseline JPEG for a printer: quality 100, 4:4:4 (no chroma subsampling), an sRGB ICC profile and Exif ColorSpace
/// = sRGB, JFIF density = `dpi` pixels per inch, exactly `w` x `h` pixels.
pub fn jpeg(rgb: &[u8], w: usize, h: usize, dpi: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, 100);
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    enc.set_density(jpeg_encoder::PixelDensity::dpi(dpi.min(u16::MAX as u32) as u16));
    if let Ok(icc) = lcms2::Profile::new_srgb().icc() {
        enc.add_icc_profile(&icc).map_err(|e| e.to_string())?;
    }
    enc.add_app_segment(1, exif_srgb()).map_err(|e| e.to_string())?;
    enc.encode(rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    Ok(out)
}

/// What a JPEG says about itself (read from its markers).
#[derive(Debug, Default, PartialEq)]
pub struct JpegInfo {
    pub w: usize,
    pub h: usize,
    pub baseline: bool,
    /// Sampling factors (horizontal, vertical) of each component.
    pub sampling: Vec<(u8, u8)>,
    /// JFIF (x density, y density, unit: 0 none, 1 per inch, 2 per cm).
    pub density: Option<(u16, u16, u8)>,
    pub icc: bool,
    pub exif_srgb: bool,
    /// Largest quantisation value (1 means quality 100).
    pub max_quant: u8,
}

pub fn jpeg_info(d: &[u8]) -> Result<JpegInfo, String> {
    if !d.starts_with(&[0xFF, 0xD8]) {
        return Err("not a JPEG".into());
    }
    let mut i = JpegInfo::default();
    let mut p = 2;
    while p + 4 <= d.len() && d[p] == 0xFF {
        let m = d[p + 1];
        let len = u16::from_be_bytes([d[p + 2], d[p + 3]]) as usize;
        let body = d.get(p + 4..p + 2 + len).ok_or("truncated")?;
        match m {
            0xE0 if body.starts_with(b"JFIF\0") && body.len() >= 12 => i.density = Some((u16::from_be_bytes([body[8], body[9]]), u16::from_be_bytes([body[10], body[11]]), body[7])),
            0xE1 if body.starts_with(b"Exif\0\0") => i.exif_srgb = body.windows(10).any(|w| w == [0xA0, 0x01, 0, 3, 0, 0, 0, 1, 0, 1]),
            0xE2 if body.starts_with(b"ICC_PROFILE\0") => i.icc = true,
            0xDB => i.max_quant = i.max_quant.max(body[1..].iter().copied().max().unwrap_or(0)),
            0xC0..=0xC2 => {
                i.baseline = m == 0xC0;
                i.h = u16::from_be_bytes([body[1], body[2]]) as usize;
                i.w = u16::from_be_bytes([body[3], body[4]]) as usize;
                i.sampling = body[6..].chunks(3).take(body[5] as usize).map(|c| (c[1] >> 4, c[1] & 15)).collect();
            }
            0xDA => break,
            _ => {}
        }
        p += 2 + len;
    }
    Ok(i)
}

/// The page header of a PWG raster, field by field (offsets from PWG 5102.4), for the print log.
pub fn describe_pwg(d: &[u8]) -> Result<String, String> {
    if d.len() < 4 + 1796 || !d.starts_with(SYNC_PWG) {
        return Err("not a PWG raster".into());
    }
    let h = &d[4..];
    let u = |o: usize| u32::from_be_bytes(h[o..o + 4].try_into().unwrap());
    let s = |o: usize| String::from_utf8_lossy(h[o..o + 64].split(|&b| b == 0).next().unwrap_or(&[])).to_string();
    Ok(format!(
        "PWG raster header: PwgRaster={:?} MediaType={:?} PageSizeName={:?}\n  HWResolution={}x{} PageSize={}x{} pt cupsWidth={} cupsHeight={} ({:.2} x {:.2} mm at {} dpi)\n  ImagingBoundingBox={},{},{},{} ImageBox(L,T,R,B)={},{},{},{} NumCopies={} Orientation={} Duplex={}\n  cupsBitsPerColor={} cupsBitsPerPixel={} cupsBytesPerLine={} cupsColorOrder={} cupsColorSpace={} cupsNumColors={} cupsMediaType={} TotalPageCount={} CrossFeed/FeedTransform={}/{}\n",
        s(0), s(128), s(1732), u(276), u(280), u(352), u(356), u(372), u(376), u(372) as f64 / u(276) as f64 * 25.4, u(376) as f64 / u(280) as f64 * 25.4, u(276),
        u(284), u(288), u(292), u(296), u(464), u(468), u(472), u(476), u(340), u(344), u(272), u(384), u(388), u(392), u(396), u(400), u(420), u(380), u(452), u(456), u(460)
    ))
}

/// A readable description of the document bytes (header fields or JPEG markers) for the print log.
pub fn describe_document(format: &str, d: &[u8]) -> String {
    match format {
        "image/pwg-raster" => describe_pwg(d).unwrap_or_else(|e| e),
        "image/urf" if d.len() >= 44 => {
            let u = |o: usize| u32::from_be_bytes(d[o..o + 4].try_into().unwrap());
            format!("URF page header: bpp={} colorspace={} duplex={} quality={} width={} height={} dpi={}\n", d[12], d[13], d[14], d[15], u(24), u(28), u(32))
        }
        "image/jpeg" => match jpeg_info(d) {
            Ok(i) => format!(
                "JPEG: {}x{} px, {} sampling {:?}, density {:?} (x, y, unit 1 = per inch), ICC profile {}, Exif ColorSpace sRGB {}, largest quantiser {} (1 = quality 100)\n",
                i.w, i.h, if i.baseline { "baseline" } else { "non-baseline" }, i.sampling, i.density, i.icc, i.exif_srgb, i.max_quant
            ),
            Err(e) => e,
        },
        _ => String::new(),
    }
}

#[cfg(test)]
/// Decode a one-page PWG raster or URF stream (used by tests to verify what a printer received).
pub fn decode_raster(data: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let (w, h, body) = if data.starts_with(SYNC_PWG) {
        let rd = |o: usize| u32::from_be_bytes(data[4 + o..8 + o].try_into().unwrap()) as usize;
        (rd(372), rd(376), &data[4 + 1796..])
    } else if data.starts_with(b"UNIRAST\0") {
        let rd = |o: usize| u32::from_be_bytes(data[12 + o..16 + o].try_into().unwrap()) as usize;
        (rd(12), rd(16), &data[12 + 32..])
    } else {
        return Err("not a raster stream".into());
    };
    let mut out = Vec::with_capacity(w * h * 3);
    let mut p = 0;
    while out.len() < w * h * 3 {
        let rep = body[p] as usize + 1;
        p += 1;
        let mut line = Vec::with_capacity(w * 3);
        while line.len() < w * 3 {
            let n = body[p];
            p += 1;
            if n < 128 {
                let px = &body[p..p + 3];
                p += 3;
                for _ in 0..=n {
                    line.extend_from_slice(px);
                }
            } else if n == 128 {
                line.resize(w * 3, 255);
            } else {
                let c = 257 - n as usize;
                line.extend_from_slice(&body[p..p + c * 3]);
                p += c * 3;
            }
        }
        for _ in 0..rep {
            out.extend_from_slice(&line);
        }
    }
    Ok((w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: usize, h: usize) -> Vec<u8> {
        (0..w * h * 3).map(|i| if (i / 3) % 7 < 3 { 10 } else { (i * 31 % 251) as u8 }).collect()
    }

    #[test]
    fn pwg_roundtrip() {
        let (w, h) = (300, 40);
        let img = sample(w, h);
        let enc = pwg_raster(&img, w, h, 300, (432, 288), "na_index-4x6_4x6in", "photographic");
        assert_eq!(decode_raster(&enc).unwrap(), (w, h, img));
    }

    #[test]
    fn urf_roundtrip_with_repeated_rows() {
        let (w, h) = (130, 9);
        let mut img = sample(w, 1);
        img = img.repeat(h);
        let enc = urf(&img, w, h, 300);
        assert_eq!(decode_raster(&enc).unwrap(), (w, h, img));
    }
}
