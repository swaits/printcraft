//! What PrintCraft remembers per printer: ~/.config/printcraft/printers.toml.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct PrinterPrefs {
    /// Paper, as "<w>x<h>" in 1/100 mm.
    pub paper: Option<String>,
    pub size: Option<String>,
    pub per_sheet: Option<usize>,
    pub border: Option<String>,
    pub marks: Option<bool>,
    /// Profile file name per paper ("<w>x<h>" or "<w>x<h>|<media-type>"); empty means none.
    #[serde(default)]
    pub profiles: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Store {
    pub last_printer: Option<String>,
    #[serde(default)]
    pub printers: BTreeMap<String, PrinterPrefs>,
}

pub fn default_path() -> PathBuf {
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
        let mut s = Store { last_printer: Some("743d2710-2b6c-4fbe-8a04-5003cff637ba".into()), ..Default::default() };
        let mut p = PrinterPrefs { paper: Some("10000x14800".into()), size: Some("2.5x3.5".into()), per_sheet: Some(2), border: Some("thin".into()), marks: Some(false), ..Default::default() };
        p.profiles.insert("10000x14800|glossy".into(), "selphy.icc".into());
        p.profiles.insert("21000x29700".into(), String::new());
        s.printers.insert(printer_key(Some("urn:uuid:743D2710-2B6C-4FBE-8A04-5003CFF637BA"), "Selphy"), p);
        s.printers.insert(printer_key(None, "Kitchen: HP"), PrinterPrefs::default());
        let path = std::env::temp_dir().join(format!("pc-settings-{}/printers.toml", std::process::id()));
        s.save(&path).unwrap();
        assert_eq!(Store::load(&path), s);
        assert!(s.printers.contains_key("743d2710-2b6c-4fbe-8a04-5003cff637ba"), "uuid key normalised");
        assert_eq!(Store::load(&path.with_extension("nope")), Store::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
