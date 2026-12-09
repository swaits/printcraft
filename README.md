<div align="center">

<img src="assets/printcraft.svg" width="96" alt="PrintCraft icon">

# PrintCraft

Simple, color-managed photo printing for Linux.

</div>

![PrintCraft with a sunflower photo ready to print on a 4 × 6 sheet](docs/screenshot.png)

## Features

- Opens JPEG, PNG, TIFF, HEIC and AVIF photos.
- Finds printers by itself: CUPS queues and driverless IPP printers, over the network or USB.
- The preview is the exact sheet that comes out — paper, borders, cut marks.
- Real print sizes (4 × 6, 5 × 7, 8 × 10 …), repeated on the sheet when they fit.
- Careful color: each photo's own profile, optional printer profiles, soft proofing.
- Sends the printer exactly the pixels for its paper and resolution, losslessly when it can.
- Follows every job and shows the printer's real status: Printing, Printed, Waiting, Failed.

More detail: [printing](docs/printing.md) · [color](docs/color.md)

## Install

Download from the [releases page](https://github.com/swaits/printcraft/releases) (x86_64 Linux):

| Format | Command |
| --- | --- |
| AppImage | `chmod +x PrintCraft-0.1.0-x86_64.AppImage && ./PrintCraft-0.1.0-x86_64.AppImage` |
| Debian / Ubuntu | `sudo apt install ./printcraft_0.1.0_amd64.deb` |
| Fedora | `sudo dnf install ./printcraft-0.1.0-1.x86_64.rpm` |
| Arch | `sudo pacman -U printcraft-0.1.0-1-x86_64.pkg.tar.zst` |

## Quick start

1. Install a package from [releases](https://github.com/swaits/printcraft/releases).
2. Open a photo: drag one in, or **Open photo…**.
3. Pick a printer and paper, and press **Print**.

## Printer notes

- Driverless IPP printers need no driver; on USB they need `ipp-usb` (see [the printing guide](docs/printing.md#finding-printers)).
- A Canon SELPHY dye-sub works through a Gutenprint CUPS queue, with paper sizes read from the queue and one-time calibration: [Canon SELPHY](docs/printing.md#canon-selphy-gutenprint).
- Well-tested with a Canon SELPHY CP1500; driverless queues are tested against CUPS's `ippeveprinter`.
- If CUPS pauses a queue after a paper or ink fault (default `ErrorPolicy stop-printer`), clear any stuck job with `cancel <queue>-<id>` and resume it with `sudo cupsenable <queue> && sudo cupsaccept <queue>`.

## Build from source

`cargo build --release` — needs Rust, a C compiler, and libheif with its dev files.
Tests, benchmarks, packaging and screenshots: [docs/development.md](docs/development.md).

## License

[MIT](LICENSE) · screenshot photo: CC0, [credits](docs/screenshot-credits.md)
