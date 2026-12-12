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
3. **Choose how to print.** With a printer profile, **Relative** uses relative
   colorimetric rendering with black point compensation. This is the default.
   **Perceptual** lets the profile redistribute tones and colors across the
   photo. The choice is saved per printer. Cropping away a bright background
   cannot switch the intent. The gamut estimate applies to the crop and
   uses relative rendering with black point compensation. It counts sampled
   colors with a CIEDE2000 difference above 6 after a round trip through
   the profile. It is advisory only.
4. **Final conversion.** PrintCraft converts to printer RGB, or to standard
   sRGB if no printer profile is selected. It quantizes to 8 bits with
   error diffusion. PWG and URF carry an sRGB declaration. Only queues with
   the required bypass controls can receive preconverted printer RGB.
5. **Soft proof.** **Off** shows the photo. **On** simulates printer black
   and maps paper white to screen white. **Paper** uses absolute colorimetry
   to simulate the profile's paper white too. Both previews use the print
   crop, the same output profile, intent and quantizer, then convert device
   bytes to the display without a second black point correction. The preview
   works on a smaller image, so individual pixels and fine detail can differ.
   Changing proof mode never changes the print.
6. **Driver settings.** The SELPHY Gutenprint queue must offer
   `ColorModel=RGB`, `StpColorCorrection=Raw` and
   `StpLegacyDyesubGamma=False`. PrintCraft requests all three even when
   sending standard sRGB to that queue. If the bypass cannot be established,
   choose **None (standard sRGB)** to let the device handle sRGB. A missing
   or invalid saved profile blocks printing until you choose a replacement
   or explicitly select standard sRGB.
7. A profile whose name carries a different printer model than the queue's
   gets a one-line warning ("Made for a CP1200: colors may be off.") under the
   Profile control. It is not blocked.

The page is sent as the exact pixels for the paper at the printer's own
resolution (for example 1200 × 1800 for 4 × 6 in at 300 dpi) as a lossless PWG
raster (or Apple URF); a JPEG (quality 100, 4:4:4) only if the printer offers
nothing lossless. The job asks for `print-scaling=none` so nothing re-scales
it. HDR (PQ/HLG) photos are refused with a plain message.

## Printer profiles

Printer profiles must be RGB output profiles usable in both directions
describing the RGB you send to the printer. Choose one in the Profile control
by its own name (its ICC description), or "None (standard sRGB)".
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

## Display and measurement

The sidebar identifies the display conversion. A usable RGB monitor profile
at `~/.config/printcraft/display.icc` overrides automatic selection. A broken
override falls back to sRGB with a notice. Under Hyprland, PrintCraft sends
sRGB to the compositor. Elsewhere it tries colord and the X11 monitor
profile before falling back to sRGB.

A proof predicts what the profile describes. The printer, paper, ribbon
and driver settings must match the conditions used to make that profile.
Checking physical accuracy requires measuring a reference print with a
spectrophotometer. The ruler calibration adjusts position and bleed only.

## Limits

- 16-bit gray JPEG (lossless/12-bit) is decoded but untested.
- CMYK TIFF is not supported; HDR (PQ/HLG) photos are refused.
- The SELPHY spool tests verify the local filter output before the physical printer.
