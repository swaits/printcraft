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
    /// The queue's description (CUPS `printer-info`), when one is set.
    pub info: String,
    pub uuid: Option<String>,
    pub cups_queue: bool,
}

impl Printer {
    /// What the Printer dropdown shows: the description when set, else the make and model, else the queue name with
    /// its underscores read as spaces. (Settings keys use the uuid or `name`, never this.)
    pub fn label(&self) -> String {
        let t = |s: &str| s.trim().to_string();
        [t(&self.info), t(&self.make_model)].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| self.name.replace('_', " "))
    }
}

/// One media size (hundredths of a millimetre, device-native portrait).
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub name: String,
    /// Plain-words name, never a raw code.
    pub label: String,
    pub w: i32,
    pub h: i32,
    pub borderless: bool,
    /// Unprintable margins l, r, t, b in 1/100 mm for the bordered variant.
    pub margins: [i32; 4],
    /// media-source and media-type the printer lists for this size (sent back inside media-col).
    pub source: Option<String>,
    pub media_type: Option<String>,
    /// Driver queue only: the PPD page size in points, larger than the paper (see `canvas`). `w`, `h` are then the card.
    pub canvas_pt: Option<(f64, f64)>,
    /// Driver queue only: the PPD offers the StpBorderless switch.
    pub borderless_option: bool,
    /// Driver queue only: the PPD offers StpColorCorrection=Raw, StpLegacyDyesubGamma=False and ColorModel=RGB, so PrintCraft can switch the driver's own color handling off.
    pub raw_color_option: bool,
}

impl Media {
    /// Size in points of the page the document is made for: the canvas of a driver queue, else the paper.
    pub fn page_pts(&self) -> (u32, u32) {
        match self.canvas_pt {
            Some((w, h)) => (w.round() as u32, h.round() as u32),
            None => ((self.w as f64 / 2540.0 * 72.0).round() as u32, (self.h as f64 / 2540.0 * 72.0).round() as u32),
        }
    }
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
    pub orientation: bool,
    pub uuid: Option<String>,
    /// Size (w, h in 1/100 mm, portrait) of the paper that is loaded now, and its media-type if reported.
    pub ready: Option<(i32, i32)>,
    pub default_size: Option<(i32, i32)>,
    pub ready_type: Option<String>,
    /// media-source of the same loaded-paper record as `ready_type`.
    pub ready_source: Option<String>,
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
            IppValue::NameWithLanguage { name, .. } => Some(name.to_string()),
            IppValue::TextWithoutLanguage(t) => Some(t.to_string()),
            IppValue::TextWithLanguage { text, .. } => Some(text.to_string()),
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

pub fn parse_caps(a: &IppAttributes) -> Caps {
    let mut c = Caps::default();
    let list = |n: &str| get(a, n).map(strs).unwrap_or_default();
    let top_margin = |n: &str| get(a, n).map(ints).unwrap_or_default();
    let tm = [top_margin("media-left-margin-supported"), top_margin("media-right-margin-supported"), top_margin("media-top-margin-supported"), top_margin("media-bottom-margin-supported")];
    let all_zero_ok = tm.iter().all(|v| v.contains(&0));
    let default_margin: [i32; 4] = std::array::from_fn(|i| tm[i].iter().copied().filter(|&v| v > 0).min().unwrap_or(0));
    // Names the printer lists for sizes (a CUPS queue's media-col-database often has sizes without names).
    let named: Vec<(String, i32, i32)> = list("media-supported").into_iter().filter_map(|n| crate::paper::parse(&n).map(|p| (n, p.w.min(p.h), p.w.max(p.h)))).collect();
    let size_of = |n: &str| crate::paper::parse(n).map(|p| (p.w.min(p.h), p.w.max(p.h)));
    // The loaded paper: size, type and source all from one media-col-ready record, never mixed across records.
    let ready_col = get(a, "media-col-ready").and_then(|v| {
        all(v).into_iter().find_map(|col| {
            let IppValue::Collection(m) = col else { return None };
            let dim = member(m, "media-size").and_then(|v| if let IppValue::Collection(sz) = v { Some(sz) } else { None }).and_then(|sz| {
                let d = |n: &str| member(sz, n).and_then(|v| ints(v).first().copied());
                d("x-dimension").zip(d("y-dimension")).map(|(x, y)| (x.min(y), x.max(y)))
            });
            let size = member(m, "media-size-name").and_then(|v| strs(v).first().and_then(|n| size_of(n))).or(dim)?;
            let s = |n: &str| member(m, n).and_then(|v| strs(v).into_iter().next());
            Some((size, s("media-type"), s("media-source")))
        })
    });
    match ready_col {
        Some((size, t, src)) => (c.ready, c.ready_type, c.ready_source) = (Some(size), t, src),
        None => c.ready = list("media-ready").iter().find_map(|n| size_of(n)),
    }
    // Never combine a tray and paper type with another record's borderless capability.
    let mut by_size: Vec<Media> = Vec::new();
    let add = |by_size: &mut Vec<Media>, name: String, w: i32, h: i32, borderless: bool, margins: Option<[i32; 4]>, st: (Option<String>, Option<String>)| {
        if crate::paper::hidden(&name) {
            return;
        }
        let (w, h) = if w > h { (h, w) } else { (w, h) };
        let candidate = Media { label: crate::paper::label(&name, w, h), name, w, h, borderless, margins: margins.unwrap_or(default_margin), source: st.0, media_type: st.1, canvas_pt: None, borderless_option: false, raw_color_option: false };
        let Some(m) = by_size.iter_mut().find(|m| m.w == w && m.h == h) else {
            by_size.push(candidate);
            return;
        };
        if m.source == candidate.source && m.media_type == candidate.media_type {
            m.borderless |= borderless;
            if let Some(mg) = margins.filter(|mg| mg.iter().any(|&v| v > 0)) { m.margins = mg; }
        } else if c.ready == Some((w, h)) {
            let score = |r: &Media| {
                let same_type = c.ready_type.is_none() || r.media_type == c.ready_type;
                (same_type, same_type && c.ready_source.is_some() && r.source == c.ready_source)
            };
            if score(&candidate) > score(m) { *m = candidate; }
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
            let name = member(m, "media-size-name").and_then(|v| strs(v).into_iter().next()).or_else(|| named.iter().find(|(n, a, b)| *a == x.min(y) && *b == x.max(y) && !n.contains("borderless")).map(|n| n.0.clone()))
                .unwrap_or_else(|| format!("custom_{x}x{y}"));
            let st = (member(m, "media-source").and_then(|v| strs(v).into_iter().next()), member(m, "media-type").and_then(|v| strs(v).into_iter().next()));
            add(&mut by_size, name, x, y, mg == Some([0; 4]), mg, st);
        }
    }
    if by_size.is_empty() {
        for n in list("media-supported") {
            if let Some(p) = crate::paper::parse(&n) {
                add(&mut by_size, n, p.w, p.h, all_zero_ok, None, (None, None));
            }
        }
    }
    c.media = by_size;
    c.default_size = list("media-default").iter().find_map(|n| size_of(n));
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
    c.orientation = creation.is_empty() || creation.iter().any(|s| s == "orientation-requested");
    c.uuid = get(a, "printer-uuid").and_then(|v| strs(v).into_iter().next());
    c
}

/// Lossless formats first; JPEG only as a last resort. `PRINTCRAFT_FORMAT=pwg|jpeg|urf` forces one (testing only;
/// ignored when the printer does not list it).
pub fn pick_format(c: &Caps) -> Option<&'static str> {
    pick_format_with(c, std::env::var("PRINTCRAFT_FORMAT").ok().as_deref())
}

pub fn format_of(short: &str) -> Option<&'static str> {
    match short {
        "pwg" => Some("image/pwg-raster"),
        "jpeg" | "jpg" => Some("image/jpeg"),
        "urf" => Some("image/urf"),
        _ => None,
    }
}

pub fn pick_format_with(c: &Caps, want: Option<&str>) -> Option<&'static str> {
    let has = |f: &str| c.formats.iter().any(|x| x == f);
    if let Some(f) = want.and_then(format_of).filter(|f| has(f)) {
        return Some(f);
    }
    ["image/pwg-raster", "image/urf", "image/jpeg"].into_iter().find(|f| has(f))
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

/// Every request to a printer goes through here: nothing is sent while the printer is in its quiet period.
fn send(u: &str, timeout: Duration, req: impl Into<IppRequestResponse>) -> Result<IppRequestResponse, String> {
    crate::quiet::guard(u)?;
    client_with(u, timeout)?.send(req).map_err(|e| e.to_string())
}

fn client_with(u: &str, timeout: Duration) -> Result<IppClient, String> {
    Ok(IppClient::builder(uri(u)?).request_timeout(timeout).build())
}

/// Get-Printer-Attributes for everything the app reads (media-col-database must be asked for by name).
pub fn fetch_attributes(printer_uri: &str) -> Result<IppRequestResponse, String> {
    let want = [
        "media-col-database", "media-supported", "media-bottom-margin-supported", "media-left-margin-supported", "media-right-margin-supported",
        "media-top-margin-supported", "printer-resolution-supported", "printer-resolution-default", "document-format-supported",
        "print-quality-supported", "print-color-mode-supported", "print-scaling-supported", "job-creation-attributes-supported", "printer-uuid",
        "pwg-raster-document-resolution-supported", "media-ready", "media-col-ready", "media-default",
    ];
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri)?).attributes(want).build().map_err(|e| e.to_string())?;
    let resp = send(printer_uri, Duration::from_secs(120), op)?;
    if !resp.header().status_code().is_success() {
        return Err(format!("printer said {:?}", resp.header().status_code()));
    }
    Ok(resp)
}

/// Ask one IPP endpoint who it is (name, make and model, uuid); `None` when nothing IPP answers.
pub fn probe(printer_uri: &str) -> Option<Printer> {
    probe_with(printer_uri, Duration::from_secs(120))
}

/// `probe` with a whole-request timeout.
pub fn probe_with(printer_uri: &str, timeout: Duration) -> Option<Printer> {
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri).ok()?).attributes(["printer-name", "printer-info", "printer-make-and-model", "printer-uuid"]).build().ok()?;
    let resp = send(printer_uri, timeout, op).ok()?;
    if !resp.header().status_code().is_success() {
        return None;
    }
    let g = resp.attributes().groups_of(DelimiterTag::PrinterAttributes).next()?;
    let s = |n: &str| g.get(n).and_then(|a| strs(a.value()).into_iter().next());
    let make_model = s("printer-make-and-model").unwrap_or_default();
    let name = s("printer-name").filter(|n| !n.is_empty()).unwrap_or_else(|| make_model.clone());
    Some(Printer { name, uri: printer_uri.to_string(), make_model, info: s("printer-info").unwrap_or_default(), uuid: s("printer-uuid"), cups_queue: false })
}

pub fn get_caps(printer_uri: &str) -> Result<Caps, String> {
    if let Some(c) = crate::canvas::caps_for_uri(printer_uri) {
        return Ok(c); // a driver queue with a canvas larger than the paper: its PPD says what it prints on
    }
    Ok(parse_caps(fetch_attributes(printer_uri)?.attributes()))
}

pub fn list_cups_queues() -> Result<Vec<Printer>, String> {
    let mut req = ipp::operation::cups::CupsGetPrinters::new().into_ipp_request();
    let attr = IppAttribute::with_name(
        "requested-attributes",
        IppValue::Array(["printer-name", "printer-info", "printer-make-and-model", "printer-uuid", "printer-uri-supported"].iter().filter_map(|s| IppValue::new_keyword(*s).ok()).collect()),
    )
    .map_err(|e| e.to_string())?;
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr);
    let resp = send(CUPS_URI, Duration::from_secs(120), req)?;
    let mut out = Vec::new();
    for g in resp.attributes().groups_of(DelimiterTag::PrinterAttributes) {
        let s = |n: &str| g.get(n).and_then(|a| strs(a.value()).into_iter().next());
        let Some(name) = s("printer-name") else { continue };
        let uuid = s("printer-uuid");
        out.push(Printer { uri: format!("{CUPS_URI}/printers/{name}"), name, make_model: s("printer-make-and-model").unwrap_or_default(), info: s("printer-info").unwrap_or_default(), uuid, cups_queue: true });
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
    if j.media.canvas_pt.is_some() {
        return canvas_job_attributes(j, v);
    }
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
        for (n, val) in [("media-source", &j.media.source), ("media-type", &j.media.media_type)] {
            if let Some(val) = val {
                col.insert(n.parse().map_err(|_| "name")?, kw(val)?);
            }
        }
        v.push(attr("media-col", IppValue::Collection(col))?);
    } else {
        v.push(attr("media", kw(&j.media.name)?)?);
    }
    if j.caps.orientation {
        v.push(attr("orientation-requested", IppValue::new_enum(3).map_err(|e| e.to_string())?)?); // portrait: pages are already turned to the sheet's native orientation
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

/// A driver queue (Gutenprint): the PPD size name as `media`, the borderless switch as a PPD option, and nothing the
/// driver would scale, rotate or recolor.
fn canvas_job_attributes(j: &Job, mut v: Vec<IppAttribute>) -> Result<Vec<IppAttribute>, String> {
    let kw = |s: &str| IppValue::new_keyword(s).map_err(|e| e.to_string());
    v.push(attr("media", IppValue::new_name_without_language(j.media.name.as_str()).map_err(|e| e.to_string())?)?); // a PPD size name
    if j.media.borderless_option {
        v.push(attr("StpBorderless", IppValue::new_name_without_language("True").map_err(|e| e.to_string())?)?);
    }
    if j.media.raw_color_option {
        // PrintCraft does the color management; the driver must pass the pixels through (measured: planes = 255 - RGB), whatever the queue's default is.
        v.push(attr("StpColorCorrection", IppValue::new_name_without_language("Raw").map_err(|e| e.to_string())?)?);
        v.push(attr("StpLegacyDyesubGamma", IppValue::new_name_without_language("False").map_err(|e| e.to_string())?)?);
        // all three channels, even when the queue's default color model is grayscale
        v.push(attr("ColorModel", IppValue::new_name_without_language("RGB").map_err(|e| e.to_string())?)?);
    }
    v.push(attr("print-scaling", kw("none")?)?);
    Ok(v)
}

fn show(v: &IppValue) -> String {
    match v {
        IppValue::Collection(m) => format!("{{{}}}", m.iter().map(|(k, v)| format!("{}={}", k.as_str(), show(v))).collect::<Vec<_>>().join(", ")),
        IppValue::Array(a) => a.iter().map(show).collect::<Vec<_>>().join(","),
        o => o.to_string(),
    }
}

/// Every attribute a Print-Job carries, one per line: the operation attributes, then the job template attributes.
pub fn describe_request(j: &Job, attrs: &[IppAttribute]) -> String {
    let mut out = String::from("operation attributes:\n");
    for (n, v) in [
        ("attributes-charset", "utf-8".to_string()),
        ("attributes-natural-language", "en".to_string()),
        ("printer-uri", j.printer_uri.to_string()),
        ("requesting-user-name", login_name()),
        ("job-name", j.name.to_string()),
        ("document-format", j.format.to_string()),
    ] {
        out += &format!("  {n} = {v}\n");
    }
    if j.media.raw_color_option { out += "  ipp-attribute-fidelity = true\n"; }
    out += "job template attributes:\n";
    for a in attrs {
        out += &format!("  {} = {}\n", a.name(), show(a.value()));
    }
    out + &format!("document: {} bytes\n", j.data.len())
}

/// Submit with Print-Job; returns the job id. A printer reached on a loopback ipp-usb endpoint (or any with
/// `PRINTCRAFT_QUIET=1`) is then left alone for `quiet::per_sheet()` per copy: see `confirm_quiet`.
pub fn print(j: Job) -> Result<i32, String> {
    let quiet = crate::quiet::applies(j.printer_uri).then(|| crate::quiet::per_sheet() * j.copies.max(1) as u32);
    print_with(j, quiet)
}

/// `print` with the quiet period chosen by the caller (`None`: the printer is not left alone afterwards).
pub fn print_with(j: Job, quiet: Option<Duration>) -> Result<i32, String> {
    let attrs = job_attributes(&j)?;
    if std::env::var_os("PRINTCRAFT_TIMING").is_some() {
        eprintln!("[print job]\n{}{}", describe_request(&j, &attrs), crate::raster::describe_document(j.format, &j.data));
    }
    let uri_s = j.printer_uri;
    let payload = IppPayload::new(Cursor::new(j.data));
    let op = IppOperationBuilder::print_job(uri(uri_s)?, payload)
        .document_format(j.format)
        .job_title(j.name)
        .user_name(login_name())
        .attributes(attrs.clone())
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = op.into_ipp_request();
    if j.media.raw_color_option {
        req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("ipp-attribute-fidelity", IppValue::new_boolean(true))?);
    }
    let resp = send(uri_s, Duration::from_secs(120), req)?;
    let st = resp.header().status_code();
    if !st.is_success() {
        return Err(format!("printer refused the job: {st:?}"));
    }
    let id = resp.attributes().groups_of(DelimiterTag::JobAttributes).find_map(|g| g.get("job-id")).and_then(|a| a.value().as_integer().copied());
    if let Some(q) = quiet {
        crate::quiet::start(uri_s, q);
    }
    if st == ipp::model::StatusCode::SuccessfulOkIgnoredOrSubstitutedAttributes {
        let changed = substituted(&resp, &attrs);
        let what = if changed.is_empty() { "settings".into() } else { changed.join(", ") };
        return Err(format!("Printer accepted the job but changed {what}. Check it before retrying."));
    }
    id.ok_or_else(|| "no job id returned".into())
}

/// Names of the job attributes sent that the printer reports as ignored or substituted (status 0x0001 and its
/// unsupported-attributes group).
pub fn substituted(resp: &IppRequestResponse, sent: &[IppAttribute]) -> Vec<String> {
    if resp.header().status_code() != ipp::model::StatusCode::SuccessfulOkIgnoredOrSubstitutedAttributes {
        return vec![];
    }
    let mut out: Vec<String> = resp.attributes().groups_of(DelimiterTag::UnsupportedAttributes).flat_map(|g| g.attributes().iter().map(|a| a.name().to_string())).filter(|n| sent.iter().any(|a| a.name().as_str() == n.as_str())).collect();
    out.sort();
    out.dedup();
    out
}

/// The one request that ends a quiet period: printer-state (3 idle, 4 processing, 5 stopped).
pub fn printer_state(printer_uri: &str) -> Result<i32, String> {
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri)?).attributes(["printer-state", "printer-state-reasons"]).build().map_err(|e| e.to_string())?;
    let resp = send(printer_uri, Duration::from_secs(15), op)?;
    if !resp.header().status_code().is_success() {
        return Err(format!("printer said {:?}", resp.header().status_code()));
    }
    get(resp.attributes(), "printer-state").and_then(|v| ints(v).first().copied()).ok_or_else(|| "no printer-state".into())
}

pub const QUIET_DONE: &str = "Printer idle. Check the print.";
pub const QUIET_WORDS: &str = "Printing\u{2026} (the printer is left alone while it prints)";

/// After `print` on a quiet printer: say so, send nothing until the quiet period is over, then one request to see
/// that the printer is idle. Each wording goes to `report`.
pub fn confirm_quiet(printer_uri: &str, report: impl FnMut(String)) {
    confirm_quiet_with(printer_uri, crate::quiet::QUIET_RECHECK.min(crate::quiet::per_sheet()), report)
}

/// `confirm_quiet` with the extra waiting time (when the printer is still busy) chosen by the caller.
pub fn confirm_quiet_with(printer_uri: &str, recheck: Duration, mut report: impl FnMut(String)) {
    report(QUIET_WORDS.into());
    for n in 0..=crate::quiet::RECHECKS {
        crate::quiet::wait(printer_uri);
        match printer_state(printer_uri) {
            // An idle printer says nothing about whether this job printed well: say only what is known.
            Ok(3) => return report(QUIET_DONE.into()),
            Ok(4) if n < crate::quiet::RECHECKS => {
                crate::quiet::start(printer_uri, recheck);
                report(QUIET_WORDS.into());
            }
            Ok(4) => return report("Still printing. Check the printer's screen.".into()),
            Ok(5) => return report("The printer stopped. Check its screen (paper, ink or a jam).".into()),
            Ok(_) => return report("Printer status unknown. Check the printer's screen.".into()),
            Err(_) => return report("The printer isn't responding. Check its screen, or turn it off and on.".into()),
        }
    }
}

/// The login name sent as requesting-user-name.
pub fn login_name() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "photographer".into())
}

// ---------------------------------------------------------------- job progress

/// An unfinished job with a lower id sitting ahead of the watched job on the same printer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AheadJob {
    pub id: i32,
    pub state: u32,
    pub reasons: Vec<String>,
}

/// What the printer or CUPS says about one job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JobInfo {
    /// IPP job-state: 3 pending, 4 held, 5 processing, 6 stopped, 7 canceled, 8 aborted, 9 completed.
    pub state: i32,
    pub reasons: Vec<String>,
    /// job-state-message / printer-state-message, whichever says why.
    pub message: String,
    /// Lowest-id unfinished job with a lower id queued on the same printer.
    pub ahead: Option<AheadJob>,
    /// The printer (or CUPS) did not answer the last few polls.
    pub silent: bool,
    /// Who the job is filed under (job-originating-user-name).
    pub user: String,
    /// IPP printer-state: 3 idle, 4 processing, 5 stopped (0 when not queried or unknown).
    pub printer_state: u32,
    pub printer_reasons: Vec<String>,
    pub printer_message: String,
}

fn is_paused_reason(r: &str) -> bool {
    r == "paused" || r == "moving-to-paused" || r.starts_with("paused-")
}

fn is_conn_reason(r: &str) -> bool {
    r.starts_with("connecting-to-")
        || r.starts_with("timed-out")
        || r.starts_with("unreachable")
        || r.starts_with("offline-report")
}

fn is_printer_blocker_reason(r: &str) -> bool {
    if r == "none" || r.is_empty() || is_conn_reason(r) {
        return false;
    }
    is_paused_reason(r)
        || r.starts_with("media-empty")
        || r.starts_with("media-needed")
        || r.starts_with("marker-supply-empty")
        || r.starts_with("media-jam")
        || r.starts_with("door-open")
        || r.starts_with("cover-open")
        || r.starts_with("offline")
        || r == "error"
        || r.ends_with("-error")
}

fn is_job_stuck(state: i32, reasons: &[String]) -> bool {
    state == 6 || reasons.iter().any(|r| r.starts_with("printer-stopped") || is_conn_reason(r))
}

/// Plain words for a job's state and whether the job has reached its end (polling stops).
pub fn job_message(i: &JobInfo) -> (String, bool) {
    let why = i.message.trim();
    match i.state {
        9 => return ("Printed".into(), true),
        7 => return ("Canceled".into(), true),
        8 => return (if why.is_empty() { "Failed".into() } else { format!("Failed: {why}") }, true),
        _ => {}
    }

    if i.silent {
        return ("The printer isn't responding. Check its screen, or turn it off and on.".into(), false);
    }

    let has_job_stopped = i.state == 6 || i.reasons.iter().any(|r| r.starts_with("printer-stopped"));
    let has_paused = i.printer_reasons.iter().chain(&i.reasons).any(|r| is_paused_reason(r));
    let has_non_pause_blocker = i.printer_reasons.iter().chain(&i.reasons).any(|r| is_printer_blocker_reason(r) && !is_paused_reason(r));
    let has_conn_reason = i.reasons.iter().any(|r| is_conn_reason(r)) || i.printer_reasons.iter().any(|r| is_conn_reason(r));
    let printer_blocked = i.printer_state == 5 || has_paused || has_non_pause_blocker || has_job_stopped;
    let pmsg = i.printer_message.trim();

    if has_conn_reason && !has_paused && !has_non_pause_blocker && !has_job_stopped {
        if i.printer_state == 5 && !pmsg.is_empty() {
            return (format!("Printer stopped: {pmsg}"), false);
        }
        return (
            if pmsg.is_empty() {
                "The printer isn't responding. Check its screen, or turn it off and on.".into()
            } else {
                format!("The printer isn't responding: {pmsg}")
            },
            false,
        );
    }

    if printer_blocked {
        if !pmsg.is_empty() {
            return (format!("Printer stopped: {pmsg}"), false);
        }
        if has_paused && !has_non_pause_blocker && !has_job_stopped {
            return ("Printer queue is paused".into(), false);
        }
        return ("The printer stopped — check its screen (paper, ink, or a jam)".into(), false);
    }

    match i.state {
        5 => ("Printing…".into(), false),
        4 => ("Waiting: this job is on hold".into(), false),
        3 => match &i.ahead {
            Some(a) if a.state == 4 || a.state == 6 || a.reasons.iter().any(|r| r.starts_with("printer-stopped")) => {
                (format!("Waiting: job {} is paused/stuck ahead of this one", a.id), false)
            }
            Some(a) => (format!("Waiting: job {} is ahead of this one", a.id), false),
            None => ("Waiting for the printer…".into(), false),
        },
        _ => ("Waiting for the printer…".into(), false),
    }
}

fn job_request(printer_uri: &str, id: i32, timeout: Duration) -> Result<IppRequestResponse, String> {
    let mut req = IppOperationBuilder::get_job_attributes(uri(printer_uri)?, id).user_name(login_name()).build().map_err(|e| e.to_string())?.into_ipp_request();
    let want = IppValue::Array(["job-id", "job-state", "job-state-reasons", "job-state-message", "job-printer-state-message", "job-printer-state-reasons", "job-originating-user-name"].iter().filter_map(|s| IppValue::new_keyword(*s).ok()).collect());
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("requested-attributes", want)?);
    send(printer_uri, timeout, req)
}

fn printer_status(printer_uri: &str, timeout: Duration) -> Option<(u32, Vec<String>, String)> {
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri).ok()?)
        .attributes(["printer-state", "printer-state-reasons", "printer-state-message"])
        .build()
        .ok()?;
    let resp = send(printer_uri, timeout, op).ok()?;
    if !resp.header().status_code().is_success() {
        return None;
    }
    let state = get(resp.attributes(), "printer-state")
        .and_then(|v| ints(v).first().copied())
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let reasons = get(resp.attributes(), "printer-state-reasons").map(strs).unwrap_or_default();
    let message = get(resp.attributes(), "printer-state-message")
        .map(strs)
        .unwrap_or_default()
        .into_iter()
        .find(|m| !m.trim().is_empty())
        .unwrap_or_default();
    Some((state, reasons, message))
}

/// Get-Job-Attributes (plus printer state and queue ahead when pending or stuck), with short timeouts.
pub fn job_info(printer_uri: &str, id: i32) -> Result<JobInfo, String> {
    let t = Duration::from_secs(4);
    let resp = job_request(printer_uri, id, t)?;
    if !resp.header().status_code().is_success() {
        // A finished job eventually leaves the history (e.g. CUPS PreserveJobHistory No): "not found" means it is over; anything else is an error.
        if format!("{:?}", resp.header().status_code()).contains("NotFound") {
            return Ok(JobInfo { state: 9, ..JobInfo::default() });
        }
        return Err(format!("{:?}", resp.header().status_code()));
    }
    let g = resp.attributes().groups_of(DelimiterTag::JobAttributes).next().ok_or("no job attributes")?;
    let state = g.get("job-state").and_then(|a| ints(a.value()).first().copied()).unwrap_or(0);
    let s = |n: &str| g.get(n).map(|a| strs(a.value())).unwrap_or_default();
    let mut reasons = s("job-state-reasons");
    reasons.extend(s("job-printer-state-reasons"));
    let message = s("job-printer-state-message").into_iter().chain(s("job-state-message")).find(|m| !m.trim().is_empty()).unwrap_or_default();
    let user = s("job-originating-user-name").into_iter().next().unwrap_or_default();
    let mut info = JobInfo { state, reasons, message, ahead: None, silent: false, user, printer_state: 0, printer_reasons: Vec::new(), printer_message: String::new() };
    if (state == 3 || is_job_stuck(state, &info.reasons))
        && let Some((ps, pr, pm)) = printer_status(printer_uri, t)
    {
        info.printer_state = ps;
        info.printer_reasons = pr;
        info.printer_message = pm;
    }
    if state == 3 {
        info.ahead = jobs_ahead(printer_uri, id, t).ok().flatten();
    }
    Ok(info)
}

fn jobs_ahead(printer_uri: &str, id: i32, timeout: Duration) -> Result<Option<AheadJob>, String> {
    let mut req = IppOperationBuilder::get_jobs(uri(printer_uri)?).build().map_err(|e| e.to_string())?.into_ipp_request();
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("which-jobs", IppValue::new_keyword("not-completed").map_err(|e| e.to_string())?)?);
    let want = IppValue::Array(["job-id", "job-state", "job-state-reasons"].iter().filter_map(|s| IppValue::new_keyword(*s).ok()).collect());
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("requested-attributes", want)?);
    let resp = send(printer_uri, timeout, req)?;
    if !resp.header().status_code().is_success() {
        return Err(format!("{:?}", resp.header().status_code()));
    }
    Ok(resp
        .attributes()
        .groups_of(DelimiterTag::JobAttributes)
        .filter_map(|g| {
            let jid = g.get("job-id").and_then(|a| ints(a.value()).first().copied())?;
            let state = g.get("job-state").and_then(|a| ints(a.value()).first().copied()).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            (jid < id && !matches!(state, 7..=9)).then(|| AheadJob {
                id: jid,
                state,
                reasons: g.get("job-state-reasons").map(|a| strs(a.value())).unwrap_or_default(),
            })
        })
        .min_by_key(|a| a.id))
}

/// Poll `fetch` every `every` until the job is over (printed, canceled, failed) or `give_up_after` polls; each
/// new wording goes to `report`. A poll that errors twice in a row counts as the printer not answering.
/// Returns true when the job reached its end.
pub fn watch_job(mut fetch: impl FnMut() -> Result<JobInfo, String>, mut report: impl FnMut(String), every: Duration, give_up_after: usize) -> bool {
    let (mut last, mut errors) = (String::new(), 0);
    for n in 0..give_up_after {
        if n > 0 {
            std::thread::sleep(every);
        }
        let info = match fetch() {
            Ok(i) => {
                errors = 0;
                i
            }
            Err(_) => {
                errors += 1;
                if errors < 2 {
                    continue;
                }
                JobInfo { silent: true, ..JobInfo::default() }
            }
        };
        let (msg, done) = job_message(&info);
        if msg != last {
            report(msg.clone());
            last = msg;
        }
        if done {
            return true;
        }
    }
    false
}
