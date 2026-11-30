//! Everything that talks IPP: CUPS queue listing, printer capabilities, Print-Job.

use ipp::attribute::{IppAttribute, IppAttributes};
use ipp::model::DelimiterTag;
use ipp::operation::IppOperation;
use ipp::payload::IppPayload;
use ipp::prelude::*;
use ipp::value::IppValue;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::time::Duration;

pub const CUPS_URI: &str = "http://localhost:631";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Printer {
    pub name: String,
    /// IPP endpoint (a CUPS queue or a printer's own address).
    pub uri: String,
    pub make_model: String,
    pub uuid: Option<String>,
    pub cups_queue: bool,
}

/// One media size (hundredths of a millimetre, device-native portrait).
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub name: String,
    pub w: i32,
    pub h: i32,
    pub borderless: bool,
    /// Unprintable margins l, r, t, b in 1/100 mm for the bordered variant.
    pub margins: [i32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct Caps {
    pub media: Vec<Media>,
    pub dpi_supported: Vec<i32>,
    pub dpi_default: Option<i32>,
    pub formats: Vec<String>,
    pub quality_high: bool,
    pub color_mode_color: bool,
    pub scaling_none: bool,
    pub media_col: bool,
    pub uuid: Option<String>,
}

fn all(v: &IppValue) -> Vec<&IppValue> {
    match v {
        IppValue::Array(a) => a.iter().collect(),
        o => vec![o],
    }
}

fn ints(v: &IppValue) -> Vec<i32> {
    all(v).into_iter().filter_map(|v| v.as_integer().or(v.as_enum()).copied()).collect()
}

fn strs(v: &IppValue) -> Vec<String> {
    all(v)
        .into_iter()
        .filter_map(|v| match v {
            IppValue::Keyword(k) => Some(k.to_string()),
            IppValue::MimeMediaType(m) => Some(m.to_string()),
            IppValue::NameWithoutLanguage(n) => Some(n.to_string()),
            IppValue::TextWithoutLanguage(t) => Some(t.to_string()),
            IppValue::Uri(u) => Some(u.to_string()),
            _ => None,
        })
        .collect()
}

fn get<'a>(a: &'a IppAttributes, name: &str) -> Option<&'a IppValue> {
    a.groups_of(DelimiterTag::PrinterAttributes).find_map(|g| g.get(name)).map(|x| x.value())
}

fn member<'a>(m: &'a BTreeMap<ipp::value::IppName, IppValue>, name: &str) -> Option<&'a IppValue> {
    m.iter().find(|(k, _)| k.as_str() == name).map(|(_, v)| v)
}

/// Parse "na_index-4x6_4x6in" / "jpn_hagaki_100x148mm" style names.
fn size_from_name(name: &str) -> Option<(i32, i32)> {
    let last = name.split('_').next_back()?;
    let (nums, unit) = if let Some(n) = last.strip_suffix("mm") { (n, 100.0) } else { (last.strip_suffix("in")?, 2540.0) };
    let (a, b) = nums.split_once('x')?;
    Some(((a.parse::<f64>().ok()? * unit).round() as i32, (b.parse::<f64>().ok()? * unit).round() as i32))
}

/// Trim "4.0" to "4", keep "3.5".
fn num(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Plain-words paper name from a PWG self-describing media name ("na_index-4x6_4x6in") and its size in 1/100 mm.
/// Never returns the raw PWG code.
pub fn paper_label(name: &str, w: i32, h: i32) -> String {
    let mut parts = name.split('_');
    let (class, mid) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let has_size = name.split('_').count() >= 3;
    match (class, mid) {
        ("na", "index-4x6") => return "4 × 6 in".into(),
        ("na", "5x7") => return "5 × 7 in".into(),
        ("na", "letter") => return "Letter".into(),
        ("iso", "a4") => return "A4".into(),
        ("iso", "a6") => return "A6".into(),
        ("oe", "photo-l") => return "3.5 × 5 in (L)".into(),
        ("jpn", "hagaki") => return "Hagaki 100 × 148 mm".into(),
        _ => {}
    }
    if has_size && let Some((sw, sh)) = size_from_name(name) {
        if (sw, sh) == (8900, 12700) {
            return "3.5 × 5 in (L)".into();
        }
        let (a, b) = (sw.min(sh), sw.max(sh));
        return if name.ends_with("in") { format!("{} × {} in", num(a as f64 / 2540.0), num(b as f64 / 2540.0)) } else { format!("{} × {} mm", num(a as f64 / 100.0), num(b as f64 / 100.0)) };
    }
    let (a, b) = (w.min(h), w.max(h));
    format!("{} × {} mm", (a as f64 / 100.0).round(), (b as f64 / 100.0).round())
}

pub fn parse_caps(a: &IppAttributes) -> Caps {
    let mut c = Caps::default();
    let list = |n: &str| get(a, n).map(strs).unwrap_or_default();
    let top_margin = |n: &str| get(a, n).map(ints).unwrap_or_default();
    let tm = [top_margin("media-left-margin-supported"), top_margin("media-right-margin-supported"), top_margin("media-top-margin-supported"), top_margin("media-bottom-margin-supported")];
    let all_zero_ok = tm.iter().all(|v| v.contains(&0));
    let default_margin: [i32; 4] = std::array::from_fn(|i| tm[i].iter().copied().filter(|&v| v > 0).min().unwrap_or(0));
    let mut by_size: Vec<Media> = Vec::new();
    let add = |by_size: &mut Vec<Media>, name: String, w: i32, h: i32, borderless: bool, margins: Option<[i32; 4]>| {
        let (w, h) = if w > h { (h, w) } else { (w, h) };
        match by_size.iter_mut().find(|m| m.w == w && m.h == h) {
            Some(m) => {
                m.borderless |= borderless;
                if let Some(mg) = margins.filter(|mg| mg.iter().any(|&v| v > 0)) {
                    m.margins = mg;
                }
            }
            None => by_size.push(Media { name, w, h, borderless, margins: margins.unwrap_or(default_margin) }),
        }
    };
    if let Some(db) = get(a, "media-col-database") {
        for col in all(db) {
            let IppValue::Collection(m) = col else { continue };
            let Some(IppValue::Collection(sz)) = member(m, "media-size") else { continue };
            let (Some(x), Some(y)) = (member(sz, "x-dimension").and_then(|v| ints(v).first().copied()), member(sz, "y-dimension").and_then(|v| ints(v).first().copied())) else { continue };
            let mg: Option<[i32; 4]> = {
                let g = |n: &str| member(m, n).and_then(|v| ints(v).first().copied());
                match (g("media-left-margin"), g("media-right-margin"), g("media-top-margin"), g("media-bottom-margin")) {
                    (Some(l), Some(r), t, b) => Some([l, r, t.unwrap_or(0), b.unwrap_or(0)]),
                    _ => None,
                }
            };
            let name = member(m, "media-size-name").and_then(|v| strs(v).into_iter().next()).unwrap_or_else(|| format!("custom_{x}x{y}"));
            add(&mut by_size, name, x, y, mg == Some([0; 4]), mg);
        }
    }
    if by_size.is_empty() {
        for n in list("media-supported") {
            if let Some((w, h)) = size_from_name(&n) {
                add(&mut by_size, n, w, h, all_zero_ok, None);
            }
        }
    }
    c.media = by_size;
    for v in get(a, "printer-resolution-supported").map(all).unwrap_or_default() {
        if let IppValue::Resolution { cross_feed, units: 3, .. } = v {
            c.dpi_supported.push(*cross_feed);
        }
    }
    if let Some(IppValue::Resolution { cross_feed, units: 3, .. }) = get(a, "printer-resolution-default") {
        c.dpi_default = Some(*cross_feed);
    }
    c.formats = list("document-format-supported");
    c.quality_high = get(a, "print-quality-supported").map(ints).is_some_and(|v| v.contains(&5));
    c.color_mode_color = list("print-color-mode-supported").iter().any(|s| s == "color");
    let scaling = list("print-scaling-supported");
    c.scaling_none = scaling.is_empty() || scaling.iter().any(|s| s == "none");
    let creation = list("job-creation-attributes-supported");
    c.media_col = creation.is_empty() || creation.iter().any(|s| s == "media-col");
    c.uuid = get(a, "printer-uuid").and_then(|v| strs(v).into_iter().next());
    c
}

/// Lossless formats first; JPEG only as a last resort.
pub fn pick_format(c: &Caps) -> Option<&'static str> {
    ["image/pwg-raster", "image/urf", "image/jpeg"].into_iter().find(|f| c.formats.iter().any(|x| x == f))
}

/// Print resolution: the supported value nearest 300 dpi (never below it if avoidable).
pub fn pick_dpi(c: &Caps) -> u32 {
    let mut v = c.dpi_supported.clone();
    v.sort();
    v.iter().copied().find(|&d| d >= 300).or(v.last().copied()).or(c.dpi_default).unwrap_or(300) as u32
}

fn uri(s: &str) -> Result<Uri, String> {
    s.parse::<Uri>().map_err(|e| e.to_string())
}

fn client(u: &str) -> Result<IppClient, String> {
    Ok(IppClient::builder(uri(u)?).request_timeout(Duration::from_secs(120)).build())
}

/// Get-Printer-Attributes for everything the app reads (media-col-database must be asked for by name).
pub fn fetch_attributes(printer_uri: &str) -> Result<IppRequestResponse, String> {
    let want = [
        "media-col-database", "media-supported", "media-bottom-margin-supported", "media-left-margin-supported", "media-right-margin-supported",
        "media-top-margin-supported", "printer-resolution-supported", "printer-resolution-default", "document-format-supported",
        "print-quality-supported", "print-color-mode-supported", "print-scaling-supported", "job-creation-attributes-supported", "printer-uuid",
        "pwg-raster-document-resolution-supported",
    ];
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri)?).attributes(want).build().map_err(|e| e.to_string())?;
    let resp = client(printer_uri)?.send(op).map_err(|e| e.to_string())?;
    if !resp.header().status_code().is_success() {
        return Err(format!("printer said {:?}", resp.header().status_code()));
    }
    Ok(resp)
}

/// Ask one IPP endpoint who it is (name, make and model, uuid); `None` when nothing IPP answers.
pub fn probe(printer_uri: &str) -> Option<Printer> {
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri).ok()?).attributes(["printer-name", "printer-make-and-model", "printer-uuid"]).build().ok()?;
    let resp = client(printer_uri).ok()?.send(op).ok()?;
    if !resp.header().status_code().is_success() {
        return None;
    }
    let g = resp.attributes().groups_of(DelimiterTag::PrinterAttributes).next()?;
    let s = |n: &str| g.get(n).and_then(|a| strs(a.value()).into_iter().next());
    let make_model = s("printer-make-and-model").unwrap_or_default();
    let name = s("printer-name").filter(|n| !n.is_empty()).unwrap_or_else(|| make_model.clone());
    Some(Printer { name, uri: printer_uri.to_string(), make_model, uuid: s("printer-uuid"), cups_queue: false })
}

pub fn get_caps(printer_uri: &str) -> Result<Caps, String> {
    Ok(parse_caps(fetch_attributes(printer_uri)?.attributes()))
}

pub fn list_cups_queues() -> Result<Vec<Printer>, String> {
    let mut req = ipp::operation::cups::CupsGetPrinters::new().into_ipp_request();
    let attr = IppAttribute::with_name(
        "requested-attributes",
        IppValue::Array(["printer-name", "printer-make-and-model", "printer-uuid", "printer-uri-supported"].iter().filter_map(|s| IppValue::new_keyword(*s).ok()).collect()),
    )
    .map_err(|e| e.to_string())?;
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr);
    let resp = client(CUPS_URI)?.send(req).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for g in resp.attributes().groups_of(DelimiterTag::PrinterAttributes) {
        let s = |n: &str| g.get(n).and_then(|a| strs(a.value()).into_iter().next());
        let Some(name) = s("printer-name") else { continue };
        let uuid = s("printer-uuid");
        out.push(Printer { uri: format!("{CUPS_URI}/printers/{name}"), name, make_model: s("printer-make-and-model").unwrap_or_default(), uuid, cups_queue: true });
    }
    Ok(out)
}

pub struct Job<'a> {
    pub printer_uri: &'a str,
    pub caps: &'a Caps,
    pub media: &'a Media,
    pub borderless: bool,
    pub copies: i32,
    pub dpi: u32,
    pub format: &'a str,
    pub data: Vec<u8>,
    pub name: &'a str,
}

fn attr(n: &str, v: IppValue) -> Result<IppAttribute, String> {
    IppAttribute::with_name(n, v).map_err(|e| e.to_string())
}

/// Build the job-template attributes sent with the document.
pub fn job_attributes(j: &Job) -> Result<Vec<IppAttribute>, String> {
    let kw = |s: &str| IppValue::new_keyword(s).map_err(|e| e.to_string());
    let mut v = vec![attr("copies", IppValue::new_integer(j.copies.max(1)))?];
    let m = if j.borderless { [0; 4] } else { j.media.margins };
    if j.caps.media_col {
        let mut size = BTreeMap::new();
        size.insert("x-dimension".parse().map_err(|_| "name")?, IppValue::new_integer(j.media.w));
        size.insert("y-dimension".parse().map_err(|_| "name")?, IppValue::new_integer(j.media.h));
        let mut col = BTreeMap::new();
        col.insert("media-size".parse().map_err(|_| "name")?, IppValue::Collection(size));
        for (n, val) in [("media-left-margin", m[0]), ("media-right-margin", m[1]), ("media-top-margin", m[2]), ("media-bottom-margin", m[3])] {
            col.insert(n.parse().map_err(|_| "name")?, IppValue::new_integer(val));
        }
        v.push(attr("media-col", IppValue::Collection(col))?);
    } else {
        v.push(attr("media", kw(&j.media.name)?)?);
    }
    if j.caps.scaling_none {
        v.push(attr("print-scaling", kw("none")?)?);
    }
    if j.caps.quality_high {
        v.push(attr("print-quality", IppValue::new_enum(5).map_err(|e| e.to_string())?)?);
    }
    if j.caps.color_mode_color {
        v.push(attr("print-color-mode", kw("color")?)?);
    }
    if j.caps.dpi_supported.contains(&(j.dpi as i32)) {
        v.push(attr("printer-resolution", IppValue::new_resolution(j.dpi as i32, j.dpi as i32, 3))?);
    }
    Ok(v)
}

/// Submit with Print-Job; returns the job id.
pub fn print(j: Job) -> Result<i32, String> {
    let attrs = job_attributes(&j)?;
    let payload = IppPayload::new(Cursor::new(j.data));
    let op = IppOperationBuilder::print_job(uri(j.printer_uri)?, payload)
        .document_format(j.format)
        .job_title(j.name)
        .attributes(attrs)
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client(j.printer_uri)?.send(op).map_err(|e| e.to_string())?;
    let st = resp.header().status_code();
    if !st.is_success() {
        return Err(format!("printer refused the job: {st:?}"));
    }
    resp.attributes()
        .groups_of(DelimiterTag::JobAttributes)
        .find_map(|g| g.get("job-id"))
        .and_then(|a| a.value().as_integer().copied())
        .ok_or_else(|| "no job id returned".into())
}
