//! PrintCraft: simple, color-managed photo printing over IPP.

use printcraft::{app, bench};

fn main() -> eframe::Result {
    if std::env::var_os("PRINTCRAFT_PROBE").is_some() {
        // Read-only: Get-Printer-Attributes against every loopback IPP endpoint (ipp-usb), then print what came back.
        for p in printcraft::discover::probe_loopback() {
            println!("{p:?}");
            if let Ok(r) = printcraft::cups::fetch_attributes(&p.uri) {
                for g in r.attributes().groups_of(ipp::model::DelimiterTag::PrinterAttributes) {
                    for a in g.attributes() {
                        let name = a.name();
                        if name.contains("media") || name.contains("document-format") || name.contains("margin") {
                            println!("{name} = {}", a.value());
                        }
                    }
                }
            }
        }
        return Ok(());
    }
    if let Some(d) = std::env::var_os("PRINTCRAFT_BENCH_GEN") {
        bench::generate(std::path::Path::new(&d));
        return Ok(());
    }
    if let Some(p) = std::env::var_os("PRINTCRAFT_BENCH") {
        bench::run(std::path::Path::new(&p));
        return Ok(());
    }
    let arg = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let (ww, wh) = std::env::var("PRINTCRAFT_WINDOW").ok().and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?)))).unwrap_or((1280.0, 820.0));
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("PrintCraft")
            .with_app_id("printcraft")
            .with_inner_size([ww, wh])
            .with_min_inner_size([ww.min(760.0), wh.min(560.0)])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("PrintCraft", opts, Box::new(move |cc| Ok(Box::new(app::App::new(cc, arg)))))
}
