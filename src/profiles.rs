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
    if !color::usable_destination(data) {
        return Err("That profile cannot be used for printing: PrintCraft cannot convert photo colors into it. Pick the profile made for your printer and paper.".into());
    }
    let display = Profile::new_srgb();
    for intent in [lcms2::Intent::RelativeColorimetric, lcms2::Intent::AbsoluteColorimetric] {
        lcms2::Transform::<[u8; 3], [u8; 3]>::new(&p, lcms2::PixelFormat::RGB_8, &display, lcms2::PixelFormat::RGB_8, intent)
            .map_err(|_| "This printer profile cannot be used for soft proofing. Choose a profile with measured printer colors.".to_string())?;
    }
    Ok(())
}

/// Never interpret a lost profile as the user's explicit choice of standard sRGB.
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|_| format!("Cannot read {}. Choose a profile or standard sRGB.", path.file_name().unwrap_or_default().to_string_lossy()))
}

pub fn remembered(list: &[(String, PathBuf)], file: &str) -> Result<usize, String> {
    list.iter().position(|(_, p)| p.file_name().is_some_and(|n| n.to_string_lossy() == file))
        .ok_or_else(|| format!("Missing profile {file}. Choose a profile or standard sRGB."))
}

/// Name shown to the user: the profile's own description, else its file name.
pub fn description(data: &[u8], file: &Path) -> String {
    color::profile_description(data).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| file.file_stem().unwrap_or_default().to_string_lossy().to_string())
}

/// Model numbers in a name: a short letter prefix, 3 to 5 digits, at most one letter (CP1500, S1100, 8000). Lowercase.
fn model_tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| {
            let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
            let pre = t.chars().take_while(|c| c.is_ascii_alphabetic()).count();
            let post = t.len() - pre - digits;
            (3..=5).contains(&digits) && pre <= 3 && post <= 1 && t[pre..pre + digits].chars().all(|c| c.is_ascii_digit())
        })
        .map(String::from)
        .collect()
}

/// Same model, tolerating the slipped zero some profile authors add or drop (CP15000 for CP1500).
fn same_model(a: &str, b: &str) -> bool {
    a.trim_end_matches('0') == b.trim_end_matches('0')
}

/// One plain line when the profile's name names a printer model and the printer's does not: PrintCraft cannot tell
/// whether the colors still fit, so it warns and leaves the choice to the user.
pub fn mismatch_note(profile_name: &str, printer_name: &str) -> Option<String> {
    let (p, q) = (model_tokens(profile_name), model_tokens(printer_name));
    if p.is_empty() || q.is_empty() || p.iter().any(|t| q.iter().any(|u| same_model(t, u))) {
        return None;
    }
    Some(format!("Made for a {}: colors may be off.", p[0].to_uppercase()))
}

/// The source color space a profile in a family was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Srgb,
    AdobeRgb,
    DisplayP3,
}

impl Space {
    pub fn label(self) -> &'static str {
        match self {
            Space::Srgb => "sRGB",
            Space::AdobeRgb => "Adobe RGB",
            Space::DisplayP3 => "Display P3",
        }
    }
    fn from_token(t: &str) -> Option<Space> {
        let t: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        match t.as_str() {
            "srgb" => Some(Space::Srgb),
            "adobergb" => Some(Space::AdobeRgb),
            "displayp3" | "p3" => Some(Space::DisplayP3),
            _ => None,
        }
    }
}

/// Common name and source space of a profile that looks like one member of a family: its description ends in
/// "@<space>", else its file name ends in _srgb, _adobergb or _p3.
pub fn family_part(desc: &str, stem: &str) -> Option<(String, Space)> {
    if let Some((name, tok)) = desc.rsplit_once('@')
        && let Some(sp) = Space::from_token(tok)
    {
        return Some((name.trim().to_string(), sp));
    }
    let (name, tok) = stem.rsplit_once(['_', '-', ' '])?;
    Some((name.to_string(), Space::from_token(tok)?))
}

/// Per profile (given as description and file stem): `Some((common name, space))` when at least two profiles share
/// the common name with different spaces, else `None` (a single profile is never a family).
pub fn group(items: &[(String, String)]) -> Vec<Option<(String, Space)>> {
    let parts: Vec<_> = items.iter().map(|(d, s)| family_part(d, s)).collect();
    parts
        .iter()
        .map(|p| {
            let (n, sp) = p.as_ref()?;
            parts.iter().flatten().any(|(n2, sp2)| n2.eq_ignore_ascii_case(n) && sp2 != sp).then(|| (n.clone(), *sp))
        })
        .collect()
}

/// The profile to use for index `i`: itself when it is not in a family, else the member made for the photo's space
/// (`photo_icc`, none = sRGB), see `source::best_space`.
pub fn pick(fams: &[Option<(String, Space)>], i: usize, photo_icc: Option<&[u8]>) -> usize {
    let Some(Some((name, _))) = fams.get(i) else { return i };
    let members: Vec<(usize, Space)> = fams.iter().enumerate().filter_map(|(j, f)| f.as_ref().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, s)| (j, *s))).collect();
    let want = crate::source::best_space(photo_icc, &members.iter().map(|m| m.1).collect::<Vec<_>>());
    members.iter().find(|m| m.1 == want).map(|m| m.0).unwrap_or(i)
}

/// For each scanned profile: the name to show (a family's common name, else its own description) and its family part.
pub fn describe_all(list: &[(String, PathBuf)]) -> (Vec<String>, Vec<Option<(String, Space)>>) {
    let descs: Vec<String> = list.iter().map(|(_, p)| std::fs::read(p).map(|d| description(&d, p)).unwrap_or_default()).collect();
    let items: Vec<_> = descs.iter().zip(list).map(|(d, (s, _))| (d.clone(), s.clone())).collect();
    let fams = group(&items);
    let shown = descs.iter().zip(&fams).map(|(d, f)| f.as_ref().map(|(n, _)| n.clone()).unwrap_or_else(|| d.clone())).collect();
    (shown, fams)
}

fn copy_in(data: &[u8], src: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = src.extension().and_then(|e| e.to_str()).filter(|e| matches!(e.to_lowercase().as_str(), "icc" | "icm")).unwrap_or("icc").to_string();
    let mut dest = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while dest.exists() && std::fs::read(&dest).ok().as_deref() != Some(data) {
        dest = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    std::fs::write(&dest, data).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Validate `src` and copy it into `dir`, together with its siblings (the same printer and paper made for other source
/// color spaces) found beside it; returns the new path of `src`.
pub fn add(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    let data = std::fs::read(src).map_err(|e| format!("Could not read that file: {e}"))?;
    validate(&data)?;
    let dest = copy_in(&data, src, dir)?;
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    if let Some((name, sp)) = family_part(&description(&data, src), &stem)
        && let Some(folder) = src.parent()
    {
        for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let p = e.path();
            let is_icc = p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x.to_lowercase().as_str(), "icc" | "icm"));
            if !is_icc || p == src {
                continue;
            }
            let Some(d) = std::fs::read(&p).ok().filter(|d| validate(d).is_ok()) else { continue };
            let st = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            if family_part(&description(&d, &p), &st).is_some_and(|(n, s)| n.eq_ignore_ascii_case(&name) && s != sp) {
                copy_in(&d, &p, dir)?;
            }
        }
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_for_another_model_is_flagged() {
        let n = mismatch_note("Canon_Selphy_CP1200_srgb", "Canon SELPHY CP1500 - CUPS+Gutenprint v5.3.5").unwrap();
        assert_eq!(n, "Made for a CP1200: colors may be off.");
        assert!(mismatch_note("Canon Selphy CP1500 sRGB", "Canon SELPHY CP1500 - CUPS+Gutenprint v5.3.5").is_none());
        assert!(mismatch_note("ICC-Profile165-CP15000.icc", "Canon SELPHY CP1500").is_none(), "typo of one zero is the same model");
        assert!(mismatch_note("ICC-Profile165-CP1500", "Canon SELPHY CP1500").is_none());
        assert!(mismatch_note("My paper profile", "Canon SELPHY CP1500").is_none());
        assert!(mismatch_note("Canon_Selphy_CP1200_srgb", "Some Printer").is_none());
    }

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

    fn fixture(n: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(n)
    }
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-fam-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn wide(p: color::Primaries) -> Vec<u8> {
        color::rgb_profile_bytes(p, color::Curve::Srgb).unwrap()
    }

    #[test]
    fn three_zygomatic_profiles_form_one_family_and_add_imports_siblings() {
        let (src, dir) = (scratch("src"), scratch("dir"));
        for n in ["srgb", "adobergb", "p3"] {
            std::fs::copy(fixture(&format!("Canon_Selphy_CP1200_{n}.icc")), src.join(format!("Canon_Selphy_CP1200_{n}.icc"))).unwrap();
        }
        std::fs::write(src.join("junk.icc"), b"not a profile").unwrap();
        let dest = add(&src.join("Canon_Selphy_CP1200_adobergb.icc"), &dir).unwrap();
        assert_eq!(dest.file_name().unwrap(), "Canon_Selphy_CP1200_adobergb.icc");
        let list = crate::app::scan_profiles(&dir);
        assert_eq!(list.len(), 3, "siblings imported, junk file not: {list:?}");
        let (shown, fams) = describe_all(&list);
        assert!(shown.iter().all(|s| s == "Canon_Selphy_CP1200"), "{shown:?}");
        let spaces: Vec<_> = fams.iter().map(|f| f.as_ref().unwrap().1).collect();
        assert_eq!(spaces, [Space::AdobeRgb, Space::DisplayP3, Space::Srgb]);
        // the stem fallback agrees with the description
        assert_eq!(family_part("x", "Canon_Selphy_CP1200_p3"), Some(("Canon_Selphy_CP1200".into(), Space::DisplayP3)));
        let _ = (std::fs::remove_dir_all(src), std::fs::remove_dir_all(dir));
    }

    #[test]
    fn each_photo_space_picks_its_member_and_old_settings_still_resolve() {
        let dir = scratch("pick");
        let src = scratch("pick-src");
        for n in ["srgb", "adobergb", "p3"] {
            std::fs::copy(fixture(&format!("Canon_Selphy_CP1200_{n}.icc")), src.join(format!("Canon_Selphy_CP1200_{n}.icc"))).unwrap();
        }
        add(&src.join("Canon_Selphy_CP1200_srgb.icc"), &dir).unwrap();
        let list = crate::app::scan_profiles(&dir);
        let (_, fams) = describe_all(&list);
        let stem_of = |i: usize| list[i].0.clone();
        let old = list.iter().position(|(s, _)| s == "Canon_Selphy_CP1200_srgb").unwrap(); // what an old printers.toml names
        let chosen = |icc: Option<Vec<u8>>| stem_of(pick(&fams, old, icc.as_deref()));
        assert_eq!(chosen(None), "Canon_Selphy_CP1200_srgb", "untagged = sRGB");
        assert_eq!(chosen(Some(wide(color::REC709))), "Canon_Selphy_CP1200_srgb");
        assert_eq!(chosen(color::rgb_profile_bytes(color::ADOBE_RGB, color::Curve::Gamma(563.0 / 256.0))), "Canon_Selphy_CP1200_adobergb", "EXIF R03 photo");
        assert_eq!(chosen(Some(wide(color::ADOBE_RGB))), "Canon_Selphy_CP1200_adobergb");
        assert_eq!(chosen(Some(wide(color::P3))), "Canon_Selphy_CP1200_p3");
        let bt = chosen(Some(wide(color::BT2020)));
        let pro = chosen(color::rgb_profile_bytes(color::PROPHOTO, color::Curve::Gamma(1.8)));
        eprintln!("BT.2020 -> {bt}, ProPhoto -> {pro}");
        assert_eq!(bt, "Canon_Selphy_CP1200_adobergb", "BT.2020 overlaps Adobe RGB more than P3");
        assert_eq!(pro, "Canon_Selphy_CP1200_adobergb");
        // any member selects the family
        assert_eq!(stem_of(pick(&fams, list.iter().position(|(s, _)| s.ends_with("_p3")).unwrap(), None)), "Canon_Selphy_CP1200_srgb");
        // a lone profile is not a family and is never swapped
        let lone = vec![("Canon_Selphy_CP1200_srgb".to_string(), "Canon_Selphy_CP1200_srgb".to_string())];
        assert_eq!(group(&lone), vec![None]);
        assert_eq!(pick(&[None], 0, Some(&wide(color::P3))), 0);
        let _ = (std::fs::remove_dir_all(src), std::fs::remove_dir_all(dir));
    }
}
