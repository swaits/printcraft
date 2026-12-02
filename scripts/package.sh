#!/usr/bin/env bash
# PrintCraft release packaging: one mechanism for local use and CI.
#
#   ./scripts/package.sh
#
# Builds the release binary on an old glibc base (Debian 12) in Docker,
# then produces all four x86_64 Linux artifacts in dist/:
#   printcraft_<VERSION>_amd64.deb
#   printcraft-<VERSION>-1.x86_64.rpm
#   printcraft-<VERSION>-1-x86_64.pkg.tar.zst
#   PrintCraft-<VERSION>-x86_64.AppImage
#
# libheif: libheif-rs 3 (v1_21) needs libheif >= 1.21, which Debian 12
# (1.14) / Ubuntu 22.04 (1.12) do not ship, so the builder compiles
# libheif 1.23.7 from source and this script bundles it (with its codec
# libs) under /usr/lib/printcraft/ with an RPATH on the binary. The
# packages therefore carry no libheif dependency. lcms2 is static.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"

VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
VERSION="${VERSION#v}"
[ -n "$VERSION" ] || { echo "could not determine version" >&2; exit 1; }
echo "==> PrintCraft $VERSION (x86_64 Linux)"

BUILDER_IMAGE="${BUILDER_IMAGE:-printcraft-builder:local}"
OUT="$ROOT/dist"
mkdir -p "$OUT" "$ROOT/build/home" "$ROOT/build/cargo-home"

echo "==> Building builder image (Debian 12, libheif from source)"
docker build -f packaging/Dockerfile.builder -t "$BUILDER_IMAGE" .

# Runs a command in the builder with the worktree mounted at /work.
# CARGO_TARGET_DIR stays inside the worktree (target/).
in_builder() {
  # Run as the calling user so target/, build/ and dist/ stay owned by them.
  docker run --rm -v "$ROOT:/work" -w /work --user "$(id -u):$(id -g)" \
    -e HOME=/work/build/home -e CARGO_HOME=/work/build/cargo-home \
    -e CARGO_TARGET_DIR=/work/target -e VERSION="$VERSION" \
    "$BUILDER_IMAGE" "$@"
}

echo "==> Building release binary"
in_builder cargo build --release
in_builder ./target/release/printcraft --version

echo "==> Staging (bundling libheif + codec libs into /usr/lib/printcraft)"
# shellcheck disable=SC2016 # expansions happen inside the container
in_builder bash -eu -c '
  rm -rf build/stage build/AppDir
  mkdir -p build/stage/usr/bin build/stage/usr/lib/printcraft
  cp target/release/printcraft build/stage/usr/bin/printcraft
  chmod 755 build/stage/usr/bin/printcraft
  # Collect libheif and its codec closure (not glibc/GUI libs, which are
  # declared package dependencies with stable distro ABIs).
  queue=$(ldd target/release/printcraft | grep -E "libheif" | sed -E "s/.*=> ([^ ]+).*/\1/")
  seen=""
  while [ -n "$queue" ]; do
    next=""
    for lib in $queue; do
      base=$(basename "$lib")
      case " $seen " in *" $base "*) continue;; esac
      seen="$seen $base"
      cp -aL "$lib" "build/stage/usr/lib/printcraft/$base"
      for dep in $(ldd "build/stage/usr/lib/printcraft/$base" 2>/dev/null | sed -E -n "s/.*=> (\/[^ ]+).*/\1/p"); do
        case $(basename "$dep") in
          libheif*|libde265*|libaom*|libdav1d*|libsharpyuv*|libwebp*|libnuma*) next="$next $dep";;
        esac
      done
    done
    queue=$next
  done
  ls -l build/stage/usr/lib/printcraft/
  patchelf --force-rpath --set-rpath "\$ORIGIN/../lib/printcraft" build/stage/usr/bin/printcraft
  build/stage/usr/bin/printcraft --version
'

echo "==> nfpm: deb, rpm, archlinux"
# shellcheck disable=SC2016 # expansions happen inside the container
in_builder bash -eu -c '
  sed "s/\${VERSION}/$VERSION/g" packaging/nfpm.yaml > build/nfpm.yaml
  nfpm pkg --config build/nfpm.yaml --packager deb --target "dist/printcraft_${VERSION}_amd64.deb"
  nfpm pkg --config build/nfpm.yaml --packager rpm --target "dist/printcraft-${VERSION}-1.x86_64.rpm"
  nfpm pkg --config build/nfpm.yaml --packager archlinux --target "dist/printcraft-${VERSION}-1-x86_64.pkg.tar.zst"
'

echo "==> AppImage (AppDir + appimagetool, all non-glibc libs bundled)"
# shellcheck disable=SC2016 # expansions happen inside the container
in_builder bash -eu -c '
  mkdir -p build/AppDir/usr/bin build/AppDir/usr/lib/printcraft \
           build/AppDir/usr/share/applications \
           build/AppDir/usr/share/icons/hicolor/scalable/apps \
           build/AppDir/usr/share/licenses/printcraft
  cp build/stage/usr/bin/printcraft build/AppDir/usr/bin/printcraft
  cp -a build/stage/usr/lib/printcraft/. build/AppDir/usr/lib/printcraft/
  cp packaging/printcraft.desktop build/AppDir/printcraft.desktop
  cp packaging/printcraft.desktop build/AppDir/usr/share/applications/printcraft.desktop
  cp assets/printcraft.svg build/AppDir/printcraft.svg
  cp assets/printcraft.svg build/AppDir/usr/share/icons/hicolor/scalable/apps/printcraft.svg
  cp LICENSE build/AppDir/usr/share/licenses/printcraft/LICENSE
  # Bundle the full runtime closure except glibc core (must come from the
  # host) so the AppImage runs on a bare ubuntu:22.04 / fedora container.
  for lib in $(ldd target/release/printcraft | sed -E -n "s/.*=> (\/[^ ]+).*/\1/p"); do
    case $(basename "$lib") in
      libc.so.*|libm.so.*|libpthread.so.*|libdl.so.*|librt.so.*|ld-linux*|libstdc++.so.*|libgcc_s.so.*) continue;;
    esac
    cp -aL "$lib" build/AppDir/usr/lib/ 2>/dev/null || true
  done
  # Codec libs of the bundled libheif (already in usr/lib/printcraft) are
  # found via LD_LIBRARY_PATH in AppRun.
  printf "%s\n" "#!/bin/sh" \
    "HERE=\$(dirname \"\$(readlink -f \"\$0\")\")" \
    "export LD_LIBRARY_PATH=\"\$HERE/usr/lib:\$HERE/usr/lib/printcraft\${LD_LIBRARY_PATH:+:\$LD_LIBRARY_PATH}\"" \
    "exec \"\$HERE/usr/bin/printcraft\" \"\$@\"" > build/AppDir/AppRun
  chmod +x build/AppDir/AppRun
  ARCH=x86_64 /usr/local/bin/appimagetool --appimage-extract-and-run \
    build/AppDir "dist/PrintCraft-${VERSION}-x86_64.AppImage"
'

ls -lh "$OUT"
echo "==> Done: artifacts in dist/"
