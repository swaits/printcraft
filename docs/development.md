# Development

## Build

`cargo build --release` — needs Rust, a C compiler for the bundled LittleCMS,
and libheif with its development files and pkg-config (`libheif` on Arch,
`libheif-dev` on Debian). HEIC/HEIF/AVIF photos are read through the system
libheif at run time; AVIF and HEVC need libheif's decoder plugins (on Arch
`libheif` pulls them in).

## Tests

`cargo test` — includes an end-to-end test against CUPS's `ippeveprinter`
when it is installed, and (for the Gutenprint path) a proof with `cupsfilter`
that a canvas page reaches the driver's spool pixel for pixel.
`benches/hot.rs` holds instruction-count limits on open, proxy, rotate and
crop-frame; `scripts/check-latency.sh` runs them (needs valgrind and
`gungraun-runner`) and exits non-zero when a limit is exceeded.

## Contributing

After cloning, run `git config core.hooksPath scripts/hooks`: the pre-push
hook runs `cargo test` and `scripts/check-latency.sh` and blocks the push if
either fails.

## Screenshots

Screenshots are always rendered offscreen:
`PRINTCRAFT_SCREENSHOT=out.png printcraft [photo]` runs the real UI without a
window, display server or GPU (egui driven by hand, triangles rasterized on
the CPU in `src/offscreen.rs`), so taking one can never open a window on
anyone's screen and works with `WAYLAND_DISPLAY` and `DISPLAY` unset.
`PRINTCRAFT_WINDOW=WxH` sets the logical size (default 1280 × 860),
`PRINTCRAFT_SCALE` the pixels per point, `PRINTCRAFT_SHOT_EMPTY=1` shoots the
no-photo state. It is a close approximation, not pixel-identical to the GPU
renderer (hairline edges can show tiny gaps, and very thin glyphs such as a
hyphen can drop out).

The photo used for the README screenshot is CC0 — see
[screenshot-credits.md](screenshot-credits.md).

## Releases

For x86_64 Linux, pushing a tag `v*` that matches the version in `Cargo.toml`
builds four artifacts on GitHub and attaches them to a GitHub Release: an
AppImage, a `.deb`, an `.rpm` and an Arch `.pkg.tar.zst` (workflow:
[release.yml](../.github/workflows/release.yml)). Locally the same build runs
with `./scripts/package.sh` (needs Docker): it builds on Debian 12 for
old-glibc compatibility, compiles libheif 1.23.7 from source (the `v1_21`
bindings need libheif >= 1.21, which Debian 12 and Ubuntu 22.04 do not ship)
and bundles that libheif under `/usr/lib/printcraft/`, so the packages have
no libheif dependency; LittleCMS is statically linked. Recommended at run
time: CUPS and Gutenprint (`cups` / `printer-driver-gutenprint` on
Debian/Ubuntu, `gutenprint` on Arch).

An AUR `printcraft-bin` package is prepared in
[packaging/aur/PKGBUILD](../packaging/aur/PKGBUILD) but not published.
