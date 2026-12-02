# Color guide

How PrintCraft turns a photo's colors into what comes out of the printer.

## The pipeline

1. **The photo's own color is decided in one place** (`src/source.rs`): an
   embedded ICC profile wins (PNG iCCP, TIFF tag 34675, JPEG APP2, HEIC/AVIF
   ICC), except that a PNG cICP chunk takes precedence over iCCP; then code
   points (PNG cICP, HEIF/AVIF nclx: BT.709/601/2020 curves, gamma 2.2/2.8,
   sRGB, Display P3, BT.2020 SDR); then PNG sRGB, then gAMA/cHRM; for a JPEG
   without a profile, EXIF (ColorSpace 0xFFFF with Interoperability index R03
   is Adobe RGB 1998; ColorSpace 1 is sRGB). Anything else is untagged = sRGB.
   Pixels are kept at 16 bit (8- and 16-bit input; HEIC/AVIF 10/12-bit are
   widened). Gray photos with a gray ICC profile are converted through it;
   CMYK JPEGs (Adobe APP14 inverted ink handled) through their embedded CMYK
   profile. A damaged or wrong-kind profile never aborts the load: the photo
   is treated as sRGB with a status note.
2. **LittleCMS** (statically linked) converts to a linear wide-gamut working
   space in floating point; the image is resampled there (Lanczos3) to the
   print pixel size (paper size × printer resolution).
3. **Printer profile or sRGB.** With a profile: relative colorimetric with
   black point compensation, unless more than 5 % of pixels hold colors the
   printer cannot show (each measured with CIEDE2000 after the same black
   point compensation), then perceptual. The sidebar says so in plain words
   ("All colors fit this printer."); hovering shows the exact intent and
   percentage. Without a profile: converted to sRGB and sent unchanged (the
   driver passes it through).
4. **Quantized to 8 bit only at the very end**, with error-diffusion dithering,
   and sent as sRGB — what IPP Everywhere printers expect.
5. **Soft proof** previews source → printer profile (the intent the print will
   use) → display, the last step relative colorimetric without black point
   compensation, so paper white shows as screen white (display profile from
   `~/.config/printcraft/display.icc` if present, otherwise sRGB).
6. **Gutenprint queues** (such as the Canon SELPHY) get
   `StpColorCorrection=Raw` and `StpLegacyDyesubGamma=False` with every job,
   with or without a profile, so the driver passes the pixels through and
   PrintCraft alone manages color.
7. A profile whose name carries a different printer model than the queue's
   gets a one-line warning ("Made for a CP1200: colors may be off.") under the
   Profile control. It is not blocked.

The page is sent as the exact pixels for the paper at the printer's own
resolution (for example 1200 × 1800 for 4 × 6 in at 300 dpi) as a lossless PWG
raster (or Apple URF); a JPEG (quality 100, 4:4:4) only if the printer offers
nothing lossless. The job asks for `print-scaling=none` so nothing re-scales
it. HDR (PQ/HLG) photos are refused with a plain message.

## Printer profiles

Printer profiles must be RGB output profiles (with PCS-to-device tables)
describing the RGB you send to the printer. Choose one in the Profile control
by its own name (its ICC description), or "None (printer's own color)".
**Add profile…** checks a `.icc`/`.icm` file (it must be an RGB printer
profile; otherwise a plain message says why) and copies it to
`~/.local/share/printcraft/profiles/`. The choice is remembered per printer
and paper. The first time, a profile whose file name matches the printer's
queue name or make-and-model (for example `Canon_SELPHY_CP1500.icc`) is used
as the default.

When a vendor ships one profile per source color space for the same printer
and paper (descriptions ending in `@sRGB`, `@Adobe RGB`, `@Display P3`), they
are added together, shown as one profile, and the member made for the photo's
color space is used (otherwise the smallest space containing the photo's
gamut, else the one overlapping it most).

## Limits

- 16-bit gray JPEG (lossless/12-bit) is decoded but untested.
- CMYK TIFF is not supported; HDR (PQ/HLG) photos are refused.
- Printing to a CUPS queue (rather than straight to the printer) is
  implemented but has only been tested against CUPS's `ippeveprinter`.
