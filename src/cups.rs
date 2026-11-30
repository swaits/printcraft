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
    /// Plain-words name, never a raw code.
    pub label: String,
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
    /// Size (w, h in 1/100 mm, portrait) of the paper that is loaded now, and its media-type if reported.
    pub ready: Option<(i32, i32)>,
    pub default_size: Option<(i32, i32)>,
    pub ready_type: Option<String>,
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

pub fn parse_caps(a: &IppAttributes) -> Caps {
    let mut c = Caps::default();
    let list = |n: &str| get(a, n).map(strs).unwrap_or_default();
    let top_margin = |n: &str| get(a, n).map(ints).unwrap_or_default();
    let tm = [top_margin("media-left-margin-supported"), top_margin("media-right-margin-supported"), top_margin("media-top-margin-supported"), top_margin("media-bottom-margin-supported")];
    let all_zero_ok = tm.iter().all(|v| v.contains(&0));
    let default_margin: [i32; 4] = std::array::from_fn(|i| tm[i].iter().copied().filter(|&v| v > 0).min().unwrap_or(0));
    // Names the printer lists for sizes (a CUPS queue's media-col-database often has sizes without names).
    let named: Vec<(String, i32, i32)> = list("media-supported").into_iter().filter_map(|n| crate::paper::parse(&n).map(|p| (n, p.w.min(p.h), p.w.max(p.h)))).collect();
    let mut by_size: Vec<Media> = Vec::new();
    let add = |by_size: &mut Vec<Media>, name: String, w: i32, h: i32, borderless: bool, margins: Option<[i32; 4]>| {
        if crate::paper::hidden(&name) {
            return;
        }
        let (w, h) = if w > h { (h, w) } else { (w, h) };
        match by_size.iter_mut().find(|m| m.w == w && m.h == h) {
            Some(m) => {
                m.borderless |= borderless;
                if let Some(mg) = margins.filter(|mg| mg.iter().any(|&v| v > 0)) {
                    m.margins = mg;
                }
            }
            None => by_size.push(Media { label: crate::paper::label(&name, w, h), name, w, h, borderless, margins: margins.unwrap_or(default_margin) }),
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
            add(&mut by_size, name, x, y, mg == Some([0; 4]), mg);
        }
    }
    if by_size.is_empty() {
        for n in list("media-supported") {
            if let Some(p) = crate::paper::parse(&n) {
                add(&mut by_size, n, p.w, p.h, all_zero_ok, None);
            }
        }
    }
    c.media = by_size;
    let size_of = |n: &str| crate::paper::parse(n).map(|p| (p.w.min(p.h), p.w.max(p.h)));
    c.ready = list("media-ready").iter().find_map(|n| size_of(n)).or_else(|| {
        get(a, "media-col-ready").and_then(|v| all(v).into_iter().find_map(|col| if let IppValue::Collection(m) = col { member(m, "media-size-name").and_then(|v| strs(v).first().and_then(|n| size_of(n))) } else { None }))
    });
    c.ready_type = get(a, "media-col-ready").and_then(|v| all(v).into_iter().find_map(|col| if let IppValue::Collection(m) = col { member(m, "media-type").and_then(|v| strs(v).into_iter().next()) } else { None }));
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
    client_with(u, Duration::from_secs(120))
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
    let resp = client(printer_uri)?.send(op).map_err(|e| e.to_string())?;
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
    let op = IppOperationBuilder::get_printer_attributes(uri(printer_uri).ok()?).attributes(["printer-name", "printer-make-and-model", "printer-uuid"]).build().ok()?;
    let resp = client_with(printer_uri, timeout).ok()?.send(op).ok()?;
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
        .user_name(login_name())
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

/// The login name sent as requesting-user-name.
pub fn login_name() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "photographer".into())
}

// ---------------------------------------------------------------- job progress

/// What the printer or CUPS says about one job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JobInfo {
    /// IPP job-state: 3 pending, 4 held, 5 processing, 6 stopped, 7 canceled, 8 aborted, 9 completed.
    pub state: i32,
    pub reasons: Vec<String>,
    /// job-state-message / printer-state-message, whichever says why.
    pub message: String,
    /// Another unfinished job with a lower id is queued on the same printer.
    pub ahead: bool,
    /// The printer (or CUPS) did not answer the last few polls.
    pub silent: bool,
    /// Who the job is filed under (job-originating-user-name).
    pub user: String,
}

/// Plain words for a job's state and whether the job has reached its end (polling stops).
pub fn job_message(i: &JobInfo) -> (String, bool) {
    let has = |r: &str| i.reasons.iter().any(|x| x.starts_with(r));
    let stuck = i.silent || i.state == 6 || has("printer-stopped") || has("offline-report") || has("connecting-to-printer");
    let why = i.message.trim();
    match i.state {
        9 => ("Printed".into(), true),
        7 => ("Canceled".into(), true),
        8 => (if why.is_empty() { "Failed".into() } else { format!("Failed: {why}") }, true),
        _ if stuck => ("The printer isn't responding. Check its screen, or turn it off and on.".into(), false),
        5 => ("Printing…".into(), false),
        4 => ("Waiting: this job is on hold".into(), false),
        3 if i.ahead => ("Waiting: another job is ahead of this one".into(), false),
        _ => ("Waiting for the printer…".into(), false),
    }
}

fn job_request(printer_uri: &str, id: i32, timeout: Duration) -> Result<IppRequestResponse, String> {
    let mut req = IppOperationBuilder::get_job_attributes(uri(printer_uri)?, id).user_name(login_name()).build().map_err(|e| e.to_string())?.into_ipp_request();
    let want = IppValue::Array(["job-id", "job-state", "job-state-reasons", "job-state-message", "job-printer-state-message", "job-printer-state-reasons", "job-originating-user-name"].iter().filter_map(|s| IppValue::new_keyword(*s).ok()).collect());
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("requested-attributes", want)?);
    client_with(printer_uri, timeout)?.send(req).map_err(|e| e.to_string())
}

/// Get-Job-Attributes (plus a look at the queue for jobs ahead), with short timeouts.
pub fn job_info(printer_uri: &str, id: i32) -> Result<JobInfo, String> {
    let t = Duration::from_secs(4);
    let resp = job_request(printer_uri, id, t)?;
    if !resp.header().status_code().is_success() {
        // A finished job eventually leaves the history: "not found" means it is over; anything else is an error.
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
    let mut info = JobInfo { state, reasons, message, ahead: false, silent: false, user };
    if state == 3 {
        info.ahead = jobs_ahead(printer_uri, id, t).unwrap_or(false);
    }
    Ok(info)
}

fn jobs_ahead(printer_uri: &str, id: i32, timeout: Duration) -> Result<bool, String> {
    let mut req = IppOperationBuilder::get_jobs(uri(printer_uri)?).build().map_err(|e| e.to_string())?.into_ipp_request();
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("which-jobs", IppValue::new_keyword("not-completed").map_err(|e| e.to_string())?)?);
    req.attributes_mut().add(DelimiterTag::OperationAttributes, attr("requested-attributes", IppValue::new_keyword("job-id").map_err(|e| e.to_string())?)?);
    let resp = client_with(printer_uri, timeout)?.send(req).map_err(|e| e.to_string())?;
    Ok(resp.attributes().groups_of(DelimiterTag::JobAttributes).any(|g| g.get("job-id").and_then(|a| a.value().as_integer().copied()).is_some_and(|j| j < id)))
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
