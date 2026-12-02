# PrintCraft

A small desktop app for printing photos on Linux (egui, Rust). Open a PNG, TIFF, JPEG, HEIC or AVIF photo, choose a print size,
and print it with careful color management. No printer driver packages are needed: PrintCraft talks IPP.

## What it does

- Finds printers with no admin setup: CUPS queues (IPP to `localhost:631`) and any IPP Everywhere printer
  announced over mDNS/DNS-SD (`_ipp._tcp`), including USB printers served by `ipp-usb`.
- Reads paper sizes, borderless support, resolutions and accepted formats from the printer's own IPP attributes
  (nothing about paper is hard-coded).
- Sidebar, top to bottom: Printer, Paper (the paper loaded in the printer, plain names such as "4 × 6 in", Letter, A4),
  Print size, Border, Cut marks, Profile, Copies, Print. The preview is the exact sheet that comes out.
- Borderless is used whenever the printer offers it. Printers that cannot print to the edge show their unprintable edge in grey.
  A thin strip (`BORDERLESS_TRIM_MM`, 2 mm) just inside each borderless edge is dimmed: printers enlarge a borderless page a
  little, so that part is printed past the paper and trimmed off. Cut marks stay out of it.
- Print size: every entry is a real size in inches. "4 × 6 in · whole sheet" when the paper is itself a standard photo size,
  "<W × H> in · photo's own shape" (the largest uncropped print at the photo's shape), "<W × H> in · square", then the standard sizes that
  fit (2.5 × 3.5 wallet, 3.5 × 5, 4 × 6, 5 × 7, 8 × 10, 8 × 12, 11 × 14). Nothing is remembered yet for a printer: the largest standard size
  that fits the paper (the whole sheet when the paper is a standard size; 8 × 10 on Letter and A4). When a size fits more than once the same photo is repeated on the sheet ("2 per sheet"; the
  count can be lowered). Sizes print at exactly their nominal size and are never shrunk; N per sheet is how many whole prints fit (3 × 2 in twice on a 100 × 148 mm sheet).
  A fixed size takes the photo's orientation (landscape photo: 3 × 2 in cells; portrait: 2 × 3 in; square: as listed), the sheet is turned
  whichever way holds more prints, and a size with no whole print that way is not offered. Rotating the photo turns the cells with it.
  When the photo's shape differs from the print's by more than 2%, a line says so ("Your photo is wider than this print.") with two choices:
  Crop to fill (the default: drag to pan, scroll or the slider to zoom; every print on the sheet is framed the same) and Show the whole
  photo (the photo fits inside the print with white space). The choice is remembered per printer with the size.
  Copies is the number of sheets.
- Border (None, Thin 3 mm, Wide 8 mm) applies to the whole sheet, the photo's own shape and square; a fixed size leaves its own white space.
- Cut marks: short corner lines (3 mm, 0.25 mm wide) in the gaps outside each print's corners. On by default when there is more
  than one print and room for them (a gap of at least 3 mm); never on the outer 2 mm of the sheet; one toggle.
- Remembers per printer (by its uuid) in `~/.config/printcraft/printers.toml`: paper, print size, per-sheet count, border, cut
  marks, the color profile per paper (and per paper type when the printer reports one), and the last printer. Not remembered:
  crop, zoom, rotation, copies. A different loaded paper wins; the size falls back to Full page if it no longer fits.
  Warns under 200 ppi.
- After Print the job is followed (Get-Job-Attributes every 2 s) and the status line shows its real state: Printing…, Printed,
  Waiting: another job is ahead of this one, The printer isn't responding…, Canceled, Failed: <reason>. Jobs are filed under the login name.
- Sends the exact page-size pixels (for example 1200x1800 for 4x6 in at 300 dpi) as a lossless PWG raster
  (or Apple URF); JPEG (quality 100, 4:4:4) only if the printer offers nothing lossless. The job asks for
  `print-scaling=none` so nothing re-scales it.

## Calibrate (Gutenprint canvas queues, such as the Canon SELPHY)

Calibrate… next to the printer prints a calibration sheet (rulers A top, B right, C bottom, D left, digits at least 2.5 mm
tall). Tear it and type the number at each torn edge (+ is cut into the card, - is paper beyond it); Save keeps it per printer
and paper in `printers.toml`. Layout, preview trim line and bleed (0.5 mm calibrated, 1.5 mm not) then use the measured card.
Driverless printers are not calibrated. The readings are canvas edges as the sheet comes out (A is canvas row 0); a landscape photo is laid out on
the canvas turned a quarter turn counter-clockwise and sent turned clockwise, so A is the layout's left edge, B its top, C its right, D its bottom
(`layout::page_margins`). `printcraft --dry-run-print PHOTO --printer QUEUE --out OUT.png [--size KEY]` runs the Print button's pipeline
(remembered choices and calibration from `PRINTCRAFT_SETTINGS` or `printers.toml`, capabilities from CUPS), writes the raster the device
would receive and prints the job attributes; nothing is sent. The last printer and the folder photos were opened from are restored at start.

## Color pipeline

1. Decide the source color in one place (`src/source.rs`), then keep the pixels at 16 bit (8- and 16-bit input; HEIC/AVIF 10/12-bit
   are widened). Order: an embedded ICC profile (PNG iCCP, TIFF tag 34675, JPEG APP2 multi-segment, HEIC/AVIF ICC) wins, except that
   a PNG cICP chunk takes precedence over iCCP (PNG 3rd edition); then code points (PNG cICP, HEIF/AVIF nclx: BT.709/601/2020 curves, gamma 2.2/2.8, sRGB, Display
   P3, BT.2020 SDR); then PNG sRGB, then gAMA/cHRM only when nothing else is present; then, for a JPEG without a profile, EXIF
   (ColorSpace 0xFFFF with Interoperability index R03 is Adobe RGB 1998, built in code; ColorSpace 1 is sRGB). Anything else is
   untagged = sRGB. Gray photos with a gray ICC profile are converted through it (untagged gray is sRGB gray). CMYK JPEGs (Adobe
   APP14 inverted ink handled) are converted through their embedded CMYK profile; without one a plain conversion is used and the
   Photo line says the colors are approximate. HEIC/HEIF/AVIF are decoded by the system libheif, which applies the image's own
   rotation/mirroring (EXIF orientation is applied to PNG, JPEG and TIFF only). PQ and HLG (HDR) photos are refused with a plain
   message. A profile that is damaged or the wrong kind (gray or CMYK on an RGB photo) never aborts the load: the photo is treated as
   sRGB and the status says "This photo's color information is damaged; treating it as standard sRGB."
2. LittleCMS (statically linked) converts to a linear wide-gamut working space in floating point; the image is
   resampled there (Lanczos3) to the print pixel size (paper size x printer resolution).
3. With a printer profile: relative colorimetric with black point compensation, unless more than 5% of pixels hold
   colors the printer cannot show, then perceptual. A pixel counts when the printer profile reproduces it more than
   6 CIEDE2000 away from the original, after the original has had the same black point compensation (so shadows that
   are merely darker than the printer's black do not count). The sidebar says so in plain words (for example "All colors fit this printer."); hovering that line shows the exact intent and percentage, and `--dry-run-print` prints the intent.
   Without a profile: converted to sRGB and sent unchanged (the driver passes it through), labelled "No profile for this printer: sending standard sRGB colors."
   When a vendor ships one profile per source color space for the same printer and paper (descriptions ending "@sRGB", "@Adobe RGB", "@Display P3"), they are added together, shown as one profile, and the member made for the photo's space is used (otherwise the smallest space containing the photo's gamut, else the one overlapping it most).
4. Quantized to 8 bit only at the very end, with error-diffusion dithering, and sent as sRGB (what IPP Everywhere
   printers expect; a printer profile characterizes "RGB sent, what prints").
5. Soft proof previews source -> printer profile (the intent the print will use, with black point compensation) ->
   display, the last step relative colorimetric without black point compensation, so paper white shows as screen
   white and the printer's black shows as its real lightness (display profile from `~/.config/printcraft/display.icc`
   if present, otherwise sRGB).
6. On Gutenprint queues PrintCraft sends `StpColorCorrection=Raw` and `StpLegacyDyesubGamma=False` with every job,
   with or without a profile, so the driver passes the pixels through (checked: its planes are 255 - RGB, no
   difference) and PrintCraft alone manages color.
7. A profile whose name carries a different printer model than the queue's (for example a CP1200 profile on a CP1500)
   gets a one-line warning ("Made for a CP1200: colors may be off.") under the Profile control. It is not blocked.

Printer profiles must be RGB output profiles (with PCS-to-device tables) describing the RGB you send to the printer.

## Printer profiles

Choose a profile in the Profile control by its own name (its ICC description), or "None (printer's own color)". "Add profile…"
checks a `.icc`/`.icm` file (it must be an RGB printer profile; otherwise a plain message says why) and copies it to
`~/.local/share/printcraft/profiles/`. The choice is remembered per printer and paper. The first time, a profile whose file name
matches the printer's queue name or make-and-model (for example `Canon_SELPHY_CP1500.icc`) is used as the default.

## Run, look and files

`printcraft photo.jpg`, drag and drop, or the Open button.

The window uses its own neutral greys (a mid-grey surround, a dark grey sidebar, no accent color) and no longer
follows the desktop (Omarchy) theme: a tinted surround shifts how the colors of a photo are judged. All text is set
in Inter (Regular and SemiBold), bundled in `assets/fonts/` under the SIL Open Font License (`assets/fonts/OFL.txt`).

## USB printers

USB printers that speak IPP-over-USB need `ipp-usb` on distributions that do not ship it
(Arch `sudo pacman -S ipp-usb`, Debian/Ubuntu `sudo apt install ipp-usb`, Fedora `sudo dnf install ipp-usb`),
then unplug and replug the printer. PrintCraft shows a hint when it sees such a printer but no endpoint.

### Canon SELPHY (Gutenprint)

A SELPHY mishandles driverless IPP-over-USB, so it is driven through a Gutenprint CUPS queue instead (install Gutenprint:
Arch `sudo pacman -S gutenprint`, Debian/Ubuntu `sudo apt install printer-driver-gutenprint`, Fedora `sudo dnf install gutenprint-cups`;
add `/etc/ipp-usb/quirks/selphy.conf` so ipp-usb leaves the printer alone). PrintCraft reads the queue's PPD from CUPS:
when a paper's page (the canvas, 105.7 x 158.5 mm for Postcard) is larger than the paper (100 x 148 mm), the layout is done
on the card centred in the canvas, a borderless photo extends `BLEED_MM` (1.5 mm) past the card edge, and the page is sent
as PWG raster at canvas pixels (1248 x 1872) with `media`, `StpBorderless=True` and `print-scaling=none`. `cargo test` proves
with `cupsfilter` (no printing) that such a page reaches the driver's spool pixel for pixel. `printcraft --ruler-chart OUT.png
--canvas` writes the matching ruler chart (rulers from the card edge, inward 1..10 mm and outward -1..-5 mm).

## Releases

For x86_64 Linux, pushing a tag `v*` that matches the version in `Cargo.toml` builds four artifacts on GitHub and attaches them to a GitHub Release: an AppImage, a `.deb`, an `.rpm`, and an Arch `.pkg.tar.zst`. Locally the same build runs with `./scripts/package.sh` (needs Docker): it builds on Debian 12 for old-glibc compatibility, compiles libheif 1.23.7 from source (the `v1_21` bindings need libheif >= 1.21, which Debian 12 and Ubuntu 22.04 do not ship) and bundles that libheif under `/usr/lib/printcraft/`, so the packages have no libheif dependency; LittleCMS is statically linked. Recommended at run time: CUPS and Gutenprint (`cups` / `printer-driver-gutenprint` on Debian/Ubuntu, `gutenprint` on Arch). An AUR `printcraft-bin` package is prepared in [packaging/aur/PKGBUILD](packaging/aur/PKGBUILD) (not published). `printcraft --version` prints the version and exits without opening a window.

## Build

`cargo build --release` (needs a C compiler for the bundled LittleCMS, and libheif with its development files and pkg-config, e.g. `libheif` on Arch,
`libheif-dev` on Debian). HEIC/HEIF/AVIF photos are read through the system libheif at run time (dynamic link); AVIF and HEVC need the
libheif AV1/HEVC decoder plugins (on Arch `libheif` pulls them in). The tests encode HEIC/AVIF fixtures, so they need libheif's x265 and AV1 encoders. `cargo test` includes an end-to-end test
against CUPS's `ippeveprinter` when it is installed.

## Limits

16-bit gray JPEG (lossless/12-bit) is decoded but untested; CMYK TIFF is not supported; HDR (PQ/HLG) photos are refused. Printing to a CUPS queue
(rather than straight to the printer) is implemented but has only been tested against `ippeveprinter`.

Preview speed: the preview proxy is built by averaging the photo down to about the canvas size first and color-converting only
those pixels; printing still converts every pixel exactly (linear-light Lanczos, error-diffusion dither).

## Contributing

After cloning run `git config core.hooksPath scripts/hooks`: the pre-push hook runs `cargo test` and `scripts/check-latency.sh` (instruction-count limits on open, proxy, rotate and crop-frame in `benches/hot.rs`) and blocks the push if either fails.

Screenshots are always rendered offscreen: `PRINTCRAFT_SCREENSHOT=out.png printcraft [photo]` runs the real UI without a window, display server or GPU (egui driven by hand, triangles rasterized on the CPU in `src/offscreen.rs`), so taking one can never open a window on anyone's screen and works with `WAYLAND_DISPLAY` and `DISPLAY` unset. `PRINTCRAFT_WINDOW=WxH` sets the logical size (default 1280x860), `PRINTCRAFT_SCALE` the pixels per point (default 1), `PRINTCRAFT_SHOT_EMPTY=1` shoots the no-photo state. It is a close approximation, not pixel-identical to the GPU renderer (hairline edges can show tiny gaps, and very thin glyphs such as a hyphen can drop out).
