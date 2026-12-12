# Printing guide

How PrintCraft finds printers, lays out the sheet, and follows the job.

## Finding printers

Printers appear in the dropdown with no setup:

- CUPS queues on the local machine (`ipp://localhost:631`), including driver
  queues such as Gutenprint's.
- Driverless IPP Everywhere printers announced over the network (mDNS/DNS-SD,
  `_ipp._tcp`).
- USB printers served by `ipp-usb`, probed on the loopback interface. On
  distributions that do not ship it: Arch `sudo pacman -S ipp-usb`,
  Debian/Ubuntu `sudo apt install ipp-usb`, Fedora `sudo dnf install ipp-usb`,
  then unplug and replug the printer. PrintCraft shows a hint when it sees such
  a printer but no endpoint, and keeps looking while it stays missing.

Paper sizes, borderless support, resolutions and accepted document formats are
read from each printer's own IPP attributes — nothing about paper is
hard-coded.

## The sheet

The preview shows the planned sheet and crop. The sidebar, top to bottom:
Photo (Open, file name, size), Printer (plus Calibrate on canvas queues),
Layout (Paper, Print size, Zoom, Per sheet, Border, Cut marks), Color
(Profile, Intent, Soft proof), then Copies and **Print**.

- **Paper** is the paper loaded in the printer, in plain names ("4 × 6 in",
  Letter, A4).
- **Print size** is always a real size in inches: the whole sheet when the
  paper is itself a standard photo size, the photo's own shape (largest
  uncropped print), a square, then the standard sizes that fit the paper
  (3.5 × 5, 4 × 6, 5 × 7, 8 × 10, 8 × 12, 11 × 14 in). Fixed sizes print at
  exactly their nominal size and are never shrunk; when a size fits more than
  once the photo is repeated on the sheet ("2 per sheet" — the count can be
  lowered). A fixed size takes the photo's orientation, and the sheet is
  turned whichever way holds more prints.
- When the photo's shape differs from the print's by more than 2 %, a line
  says so ("Your photo is wider than this print.") with two choices: **Crop to
  fill** (default; drag to pan, scroll or the slider to zoom; every print on
  the sheet is framed the same) or **Show the whole photo** (white space
  around it).
- **Border**: None, Thin (3 mm) or Wide (8 mm) around the whole sheet; a fixed
  size leaves its own white space.
- **Cut marks**: short corner lines (3 mm) in the gaps outside each print's
  corners, on by default when there is more than one print and room for them;
  never on the outer 2 mm of the sheet.
- **Borderless** is used whenever the printer offers it. Printers that cannot
  print to the edge show their unprintable edge in grey. On a borderless sheet
  a thin strip (2 mm) just inside each edge is dimmed: printers enlarge a
  borderless page a little, so that part is printed past the paper and trimmed
  off. Cut marks stay out of it.
- A note under **Per sheet** shows the print resolution; under 200 ppi it
  warns that the print may look soft.

Everything about the sheet is remembered per printer (by its uuid) in
`~/.config/printcraft/printers.toml`: paper, print size, per-sheet count,
border, cut marks, rendering intent, the color profile per paper (and per paper type when the
printer reports one), calibration, the last printer and the folder photos were
opened from. Not remembered: crop, zoom, rotation, copies. A different loaded
paper wins; a size that no longer fits falls back to the whole sheet.

## Job status

After **Print** the job is followed (Get-Job-Attributes every 2 s) and the
status line shows its real state: Printing…, Printed, Waiting: another job is
ahead of this one, The printer isn't responding…, Canceled, or
Failed with a reason. Jobs are filed under your login name.
For quiet devices the app waits before checking printer state. An idle
device cannot confirm a particular job, so check the print itself.

## Canon SELPHY (Gutenprint)

A SELPHY mishandles driverless IPP-over-USB, so it is driven through a
Gutenprint CUPS queue instead. Install Gutenprint (Arch
`sudo pacman -S gutenprint`, Debian/Ubuntu
`sudo apt install printer-driver-gutenprint`, Fedora
`sudo dnf install gutenprint-cups`), add the queue, and add
`/etc/ipp-usb/quirks/selphy.conf` so `ipp-usb` leaves the printer alone.

PrintCraft reads the queue's PPD: when a paper's page (the canvas,
105.7 × 158.5 mm for Postcard) is larger than the paper (100 × 148 mm), the
layout is done on the card centred in the canvas, a borderless photo extends
`BLEED_MM` (1.5 mm) past the card edge, and the page is sent as PWG raster at
canvas pixels with `media`, `StpBorderless=True` and `print-scaling=none`.
`cargo test` proves with `cupsfilter` (no printing) that such a page reaches
the driver's spool pixel for pixel.

### Calibrate

**Calibrate…** (next to the printer) prints a calibration sheet (rulers A top,
B right, C bottom, D left, digits at least 2.5 mm tall). Tear it and type the
number at each torn edge (+ is cut into the card, − is paper beyond it); Save
keeps it per printer and paper in `printers.toml`. Layout, preview trim line
and bleed (0.5 mm calibrated, 1.5 mm not) then use the measured card. The
readings are canvas edges as the sheet comes out (A is canvas row 0); a
landscape photo is laid out on the canvas turned a quarter turn
counter-clockwise and sent turned clockwise, so A is the layout's left edge,
B its top, C its right, D its bottom. Driverless printers are not calibrated.

## Command-line tools

- `printcraft photo.jpg`, drag and drop, or the Open button — open a photo.
- `printcraft --version` — print the version and exit (no window).
- `printcraft --dry-run-print PHOTO --printer QUEUE --out OUT.png [--size KEY]`
  — run the Print button's pipeline (remembered choices and calibration from
  `PRINTCRAFT_SETTINGS` or `printers.toml`, capabilities from CUPS), write the
  raster before encoding and report the job attributes without printing.
  The PNG contains device values when a printer profile is selected. Use
  Soft proof to judge appearance.
- `printcraft --ruler-chart OUT.png [--canvas [QUEUE|FILE.ppd]]` — write the
  ruler chart matching the paper.
- `PRINTCRAFT_PROBE=1 printcraft` — read-only: Get-Printer-Attributes against
  every loopback IPP endpoint, then print what came back.
