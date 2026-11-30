# PrintCraft

A small desktop app for printing photos on Linux (egui, Rust). Open a PNG, TIFF or JPEG, crop it to the paper,
and print it with careful color management. No printer driver packages are needed: PrintCraft talks IPP.

## What it does

- Finds printers with no admin setup: CUPS queues (IPP to `localhost:631`) and any IPP Everywhere printer
  announced over mDNS/DNS-SD (`_ipp._tcp`), including USB printers served by `ipp-usb`.
- Reads paper sizes, borderless support, resolutions and accepted formats from the printer's own IPP attributes
  (nothing about paper is hard-coded).
- Fit / Fill / Border, rotate 90, copies, crop by dragging (pan) and scrolling or the slider (zoom); the crop frame is
  always locked to the paper aspect. Warns under 200 ppi.
- Sends the exact page-size pixels (for example 1200x1800 for 4x6 in at 300 dpi) as a lossless PWG raster
  (or Apple URF); JPEG (quality 98) only if the printer offers nothing lossless. The job asks for
  `print-scaling=none` so nothing re-scales it.

## Color pipeline

1. Read the embedded ICC profile (PNG iCCP, also cICP/sRGB, and gAMA/cHRM only when there is no profile; TIFF tag 34675;
   JPEG APP2, multi-segment). Untagged means sRGB. 8- and 16-bit input is kept at 16 bit.
2. LittleCMS (statically linked) converts to a linear wide-gamut working space in floating point; the image is
   resampled there (Lanczos3) to the print pixel size (paper size x printer resolution).
3. With a printer profile: relative colorimetric with black point compensation, unless more than 5% of pixels are
   outside the printer gamut (lcms gamut check), then perceptual. The UI shows which intent was used and why.
   Without one: converted to sRGB and labelled "Driver color (no printer profile)".
4. Quantized to 8 bit only at the very end, with error-diffusion dithering, and sent as sRGB (what IPP Everywhere
   printers expect; a printer profile characterizes "RGB sent, what prints").
5. Soft proof previews source -> printer profile -> display (display profile from `~/.config/printcraft/display.icc`
   if present, otherwise sRGB).

Printer profiles must be RGB output profiles (with PCS-to-device tables) describing the RGB you send to the printer.

## Printer profiles

Put `.icc`/`.icm` files in `~/.local/share/printcraft/profiles/`. A profile is picked automatically when its file name,
ignoring case and anything that is not a letter or digit, equals the CUPS queue name or the printer's
make-and-model (for example `Canon_SELPHY_CP1500.icc`), or is at least four characters long and is contained in
either (`selphy.icc`). You can also choose one by hand in the Color section.

## Run, theme and files

`printcraft photo.jpg`, drag and drop, or the Open button. If `~/.config/omarchy/current/theme/colors.toml`
exists, its background, foreground and accent colors are used.

## USB printers

USB printers that speak IPP-over-USB need `ipp-usb` on distributions that do not ship it
(Arch `sudo pacman -S ipp-usb`, Debian/Ubuntu `sudo apt install ipp-usb`, Fedora `sudo dnf install ipp-usb`),
then unplug and replug the printer. PrintCraft shows a hint when it sees such a printer but no endpoint.

## Build

`cargo build --release` (needs a C compiler for the bundled LittleCMS). `cargo test` includes an end-to-end test
against CUPS's `ippeveprinter` when it is installed.

## Limits

EXIF orientation is not applied. Gray ICC profiles and CMYK files are not supported. Printing to a CUPS queue
(rather than straight to the printer) is implemented but has only been tested against `ippeveprinter`.
