//! What PrintCraft remembers per printer: ~/.config/printcraft/printers.toml.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct PrinterPrefs {
    /// Paper, as "<w>x<h>" in 1/100 mm.
    pub paper: Option<String>,
    pub size: Option<String>,
    /// "whole" shows the whole photo with white space; anything else (or none) crops to fill.
    pub fit: Option<String>,
    pub per_sheet: Option<usize>,
    pub border: Option<String>,
    pub marks: Option<bool>,
    /// Profile file name per paper ("<w>x<h>" or "<w>x<h>|<media-type>"); empty means none.
    #[serde(default)]
    pub profiles: BTreeMap<String, String>,
    /// Measured card position per paper ("<w>x<h>"): see `Calibration`.
    #[serde(default)]
    pub calibration: BTreeMap<String, Calibration>,
}

/// What the owner read off a torn calibration sheet, in mm: how far the real card edge lies inside (positive) or
/// outside (negative) the assumed one, at the top (A), right (B), bottom (C) and left (D) edge, as the card comes out.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Calibration {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    /// How far a borderless photo extends past the card edge, mm.
    pub bleed: f64,
    /// Day it was measured, "YYYY-MM-DD".
    pub date: String,
}

impl Calibration {
    /// Edge bleed when calibrated (the card edge is known, so a little is enough).
    pub const BLEED_MM: f64 = 0.5;
    /// Largest reading on each edge, mm: A, B, C, D.
    pub const RANGE_MM: [f64; 4] = [4.0, 3.0, 4.0, 3.0];
    pub fn new(r: [f64; 4], bleed: f64, date: String) -> Calibration {
        let f = |v: f64, m: f64| (v.clamp(-m, m) * 2.0).round() / 2.0;
        let g = Self::RANGE_MM;
        Calibration { a: f(r[0], g[0]), b: f(r[1], g[1]), c: f(r[2], g[2]), d: f(r[3], g[3]), bleed: bleed.clamp(0.0, 3.0), date }
    }
    pub fn readings(&self) -> [f64; 4] {
        [self.a, self.b, self.c, self.d]
    }
}

/// Today as "YYYY-MM-DD" (UTC).
pub fn today() -> String {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0) as i64;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let (y, doy) = (yoe + era * 400, doe - (365 * yoe + yoe / 4 - yoe / 100));
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Store {
    pub last_printer: Option<String>,
    /// Its name, for when the key differs between the first and the later printer list.
    pub last_printer_name: Option<String>,
    /// Folder the last photo was opened from.
    pub last_folder: Option<String>,
    #[serde(default)]
    pub printers: BTreeMap<String, PrinterPrefs>,
}

pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("PRINTCRAFT_SETTINGS") {
        return PathBuf::from(p); // developer aid: screenshots and tests never touch the real file
    }
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".config/printcraft/printers.toml")
}

/// Stable key for a printer: its uuid, else its name.
pub fn printer_key(uuid: Option<&str>, name: &str) -> String {
    match uuid.map(|u| u.trim().trim_start_matches("urn:uuid:").to_lowercase()).filter(|u| !u.is_empty()) {
        Some(u) => u,
        None => format!("name:{name}"),
    }
}

impl Store {
    pub fn load(path: &Path) -> Store {
        std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let mut s = Store { last_printer: Some("743d2710-2b6c-4fbe-8a04-5003cff637ba".into()), last_printer_name: Some("Canon_SELPHY_CP1500".into()), last_folder: Some("/home/x/Pictures/Trip 1".into()), ..Default::default() };
        let mut p = PrinterPrefs { paper: Some("10000x14800".into()), size: Some("2.5x3.5".into()), fit: Some("whole".into()), per_sheet: Some(2), border: Some("thin".into()), marks: Some(false), ..Default::default() };
        p.profiles.insert("10000x14800|glossy".into(), "selphy.icc".into());
        p.profiles.insert("21000x29700".into(), String::new());
        p.calibration.insert("10000x14800".into(), Calibration::new([1.0, -0.5, 0.5, 9.0], 0.5, "2026-11-30".into()));
        s.printers.insert(printer_key(Some("urn:uuid:743D2710-2B6C-4FBE-8A04-5003CFF637BA"), "Selphy"), p);
        s.printers.insert(printer_key(None, "Kitchen: HP"), PrinterPrefs::default());
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = std::env::temp_dir().join(format!("pc-settings-{}-{uniq}/printers.toml", std::process::id()));
        s.save(&path).unwrap();
        assert_eq!(Store::load(&path), s);
        assert!(s.printers.contains_key("743d2710-2b6c-4fbe-8a04-5003cff637ba"), "uuid key normalised");
        assert_eq!(Store::load(&path.with_extension("nope")), Store::default());
        let back = Store::load(&path);
        assert_eq!((back.last_printer_name.as_deref(), back.last_folder.as_deref()), (Some("Canon_SELPHY_CP1500"), Some("/home/x/Pictures/Trip 1")));
        assert_eq!(back.printers["743d2710-2b6c-4fbe-8a04-5003cff637ba"].calibration["10000x14800"].readings(), [1.0, -0.5, 0.5, 3.0], "clamped to the edge's range");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn old_files_without_the_new_fields_still_load() {
        let s: Store = toml::from_str("last_printer = \"x\"\n[printers.x]\npaper = \"10000x14800\"\n").unwrap();
        assert_eq!((s.last_folder, s.last_printer_name, s.printers["x"].calibration.len()), (None, None, 0));
    }

    #[test]
    fn dates_are_calendar_days() {
        let t = today();
        assert!(t.len() == 10 && t.starts_with("20"), "{t}");
    }
}
