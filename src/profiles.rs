//! Printer color profiles the user adds: checked, then copied into the profile folder.

use crate::color;
use lcms2::{ColorSpaceSignature, Profile, ProfileClassSignature};
use std::path::{Path, PathBuf};

/// Plain-words reason a file cannot be used, or Ok.
pub fn validate(data: &[u8]) -> Result<(), String> {
    let p = Profile::new_icc(data).map_err(|_| "That file is not a color profile (ICC) that PrintCraft can read.".to_string())?;
    if p.color_space() != ColorSpaceSignature::RgbData {
        return Err("That profile is not an RGB profile. PrintCraft needs the RGB profile made for your printer and paper.".into());
    }
    if p.device_class() != ProfileClassSignature::OutputClass {
        return Err("That is not a printer profile (it describes a screen or a camera). Pick the profile made for your printer and paper.".into());
    }
    Ok(())
}

/// Name shown to the user: the profile's own description, else its file name.
pub fn description(data: &[u8], file: &Path) -> String {
    color::profile_description(data).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| file.file_stem().unwrap_or_default().to_string_lossy().to_string())
}

/// Validate `src` and copy it into `dir`; returns the new path.
pub fn add(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    let data = std::fs::read(src).map_err(|e| format!("Could not read that file: {e}"))?;
    validate(&data)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = src.extension().and_then(|e| e.to_str()).filter(|e| matches!(e.to_lowercase().as_str(), "icc" | "icm")).unwrap_or("icc").to_string();
    let mut dest = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while dest.exists() && std::fs::read(&dest).ok().as_deref() != Some(&data) {
        dest = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    std::fs::write(&dest, &data).map_err(|e| e.to_string())?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_screen_profiles_and_junk_with_plain_messages() {
        let srgb = color::rgb_profile_bytes(color::REC709, color::Curve::Srgb).unwrap();
        let e = validate(&srgb).unwrap_err();
        assert!(e.contains("not a printer profile"), "{e}");
        assert!(validate(b"not a profile").unwrap_err().contains("not a color profile"));
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pc-prof-{}-{uniq}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("screen.icc");
        std::fs::write(&f, &srgb).unwrap();
        assert!(add(&f, &dir.join("out")).is_err());
        assert!(!dir.join("out").exists() || std::fs::read_dir(dir.join("out")).unwrap().count() == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
