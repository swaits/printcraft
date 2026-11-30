//! Plain-words paper names from PWG self-describing media names ("class_name_WxHunit").

/// Size in 1/100 mm and the unit the name uses.
pub struct Parsed {
    pub w: i32,
    pub h: i32,
    pub inches: bool,
    /// "class_name" without the size and without a ".borderless" suffix.
    pub key: String,
}

pub fn parse(name: &str) -> Option<Parsed> {
    let (head, last) = name.rsplit_once('_')?;
    let (nums, unit, inches) = if let Some(n) = last.strip_suffix("mm") { (n, 100.0, false) } else { (last.strip_suffix("in")?, 2540.0, true) };
    let (a, b) = nums.split_once('x')?;
    let (a, b) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
    let key = match head.split_once('_') {
        Some((class, n)) => format!("{class}_{}", n.split(".borderless").next().unwrap_or(n)),
        None => head.to_string(),
    };
    Some(Parsed { w: (a * unit).round() as i32, h: (b * unit).round() as i32, inches, key })
}

/// Envelopes and the printer's custom range markers are not papers a person loads.
pub fn hidden(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("custom_min") || n.starts_with("custom_max") || n.contains("envelope") || n.starts_with("na_number-") || n.starts_with("iso_c") || n.starts_with("iso_dl") || n.starts_with("na_monarch")
}

fn num(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn friendly(key: &str) -> Option<&'static str> {
    Some(match key {
        "jpn_hagaki" | "om_postcard" => "4 × 6 in",
        "om_dsc-photo" => "3.5 × 4.7 in",
        "om_card" | "om_54x-86mm" => "Credit-card size",
        "oe_photo-l" | "oe_l" => "3.5 × 5 in",
        "na_letter" => "Letter",
        "na_legal" => "Legal",
        "na_executive" => "Executive",
        "iso_a4" => "A4",
        "iso_a5" => "A5",
        "iso_a6" => "A6",
        "iso_b5" => "B5",
        _ => return None,
    })
}

/// Names for sizes (1/100 mm, portrait) that people know; matched within 1 mm.
const KNOWN: [(i32, i32, &str); 8] = [
    (5400, 8600, "Credit-card size"),
    (8900, 11900, "3.5 × 4.7 in"),
    (10000, 14800, "4 × 6 in"),
    (10160, 15240, "4 × 6 in"),
    (21000, 29700, "A4"),
    (21590, 27940, "Letter"),
    (14800, 21000, "A5"),
    (21590, 35560, "Legal"),
];

/// Name for a size alone, when it is a well-known paper.
pub fn label_for_size(w: i32, h: i32) -> Option<&'static str> {
    let (a, b) = (w.min(h), w.max(h));
    KNOWN.iter().find(|k| (k.0 - a).abs() <= 100 && (k.1 - b).abs() <= 100).map(|k| k.2)
}

/// The one label for any source (media name, media-col with or without a name, bare size). Never a raw code.
pub fn label(name: &str, w: i32, h: i32) -> String {
    if let Some(k) = label_for_size(w, h) {
        return k.into();
    }
    if let Some(p) = parse(name) {
        if let Some(f) = friendly(&p.key) {
            return f.into();
        }
        let (a, b) = (p.w.min(p.h), p.w.max(p.h));
        return if p.inches { format!("{} × {} in", num(a as f64 / 2540.0), num(b as f64 / 2540.0)) } else { format!("{} × {} mm", num(a as f64 / 100.0), num(b as f64 / 100.0)) };
    }
    let (a, b) = (w.min(h), w.max(h));
    format!("{} × {} mm", (a as f64 / 100.0).round(), (b as f64 / 100.0).round())
}

/// Visible papers from a list of names: hidden ones dropped, ".borderless" variants merged into the same size.
pub fn visible(names: &[&str]) -> Vec<(String, i32, i32)> {
    let mut out: Vec<(String, i32, i32)> = Vec::new();
    for n in names.iter().filter(|n| !hidden(n)) {
        let Some(p) = parse(n) else { continue };
        let (w, h) = (p.w.min(p.h), p.w.max(p.h));
        if !out.iter().any(|(_, a, b)| (*a, *b) == (w, h)) {
            out.push((label(n, w, h), w, h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn labels(n: &[&str]) -> Vec<String> {
        visible(n).into_iter().map(|v| v.0).collect()
    }

    #[test]
    fn selphy_cups_queue_list() {
        let l = labels(&["om_card_54x86mm", "om_54x-86mm.borderless_54x86mm", "om_dsc-photo_89x119mm", "om_89x-119mm.borderless_89x119mm", "jpn_hagaki_100x148mm", "om_postcard.borderless_100x148mm", "custom_min_53x85mm", "custom_max_102x153mm"]);
        assert_eq!(l, ["Credit-card size", "3.5 × 4.7 in", "4 × 6 in"]);
    }

    #[test]
    fn selphy_direct_list() {
        let l = labels(&["jpn_hagaki_100x148mm", "om_dsc-photo_89x119mm", "om_card_54x86mm", "custom_min_53x85mm", "custom_max_102x153mm"]);
        assert_eq!(l, ["4 × 6 in", "3.5 × 4.7 in", "Credit-card size"]);
    }

    #[test]
    fn brother_list() {
        let l = labels(&[
            "custom_215x345mm_215x345mm", "na_index-3x5_3x5in", "iso_a4_210x297mm", "iso_a5_148x210mm", "iso_a6_105x148mm", "na_number-10_4.125x9.5in", "iso_c5_162x229mm", "iso_dl_110x220mm", "na_monarch_3.875x7.5in",
            "na_executive_7.25x10.5in", "na_foolscap_8.5x13in", "iso_b5_176x250mm", "na_legal_8.5x14in", "na_letter_8.5x11in", "na_oficio_8.5x13.4in", "custom_min_3x5in", "custom_max_8.5x14in",
        ]);
        for want in ["Letter", "A4", "Legal", "3 × 5 in", "215 × 345 mm"] {
            assert!(l.iter().any(|x| x == want), "{want} in {l:?}");
        }
        assert!(l.iter().all(|x| !x.contains('_') && !x.contains("number") && !x.contains("monarch")), "{l:?}");
        assert_eq!(l.len(), 11, "{l:?}"); // 17 minus 4 envelopes minus 2 custom range markers
    }
}
