# PrintCraft 0.1.0 — initial release

PrintCraft is a small Linux desktop app for printing photos with careful color management: open a photo, pick a size, press Print. It talks IPP directly, so it works with CUPS queues and driverless printers with no extra driver packages.

## Features

- **Photo formats:** JPEG, PNG, TIFF, HEIC and AVIF, each read with its own color profile (embedded ICC, cICP/nclx, EXIF).
- **Printers found automatically:** CUPS queues and driverless IPP Everywhere printers, network or USB (`ipp-usb`); paper sizes, borderless support and resolutions come from the printer itself.
- **The preview is the exact sheet that comes out:** paper, borders, cut marks, unprintable edges.
- **Real print sizes:** 4 × 6, 5 × 7, 8 × 10 and the rest, repeated on the sheet when they fit, cropped to fill or shown whole.
- **Careful color:** LittleCMS pipeline through a linear working space, optional per-printer ICC profiles, plain-words gamut reporting, soft proofing, dithering only at the last step.
- **Exact pixels:** lossless PWG raster (or URF) at the printer's own resolution with `print-scaling=none`; JPEG only if the printer offers nothing lossless.
- **Follows every job** and shows the printer's real status: Printing, Printed, Waiting, Canceled, Failed.
- **Canon SELPHY support** through a Gutenprint CUPS queue: canvas layout, one-time calibration, raw-color passthrough to the driver.

## Downloads

From https://github.com/swaits/printcraft/releases/tag/v0.1.0 :

- `PrintCraft-0.1.0-x86_64.AppImage`
- `printcraft_0.1.0_amd64.deb`
- `printcraft-0.1.0-1.x86_64.rpm`
- `printcraft-0.1.0-1-x86_64.pkg.tar.zst`

## Known limits

- x86_64 Linux only.
- Best-tested printer: Canon SELPHY CP1500 (Gutenprint queue); driverless printing is tested against CUPS's `ippeveprinter`.
- 16-bit gray JPEG is decoded but untested; CMYK TIFF is not supported; HDR (PQ/HLG) photos are refused.
