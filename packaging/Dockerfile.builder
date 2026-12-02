# PrintCraft release builder: old glibc base (Debian 12, glibc 2.36) for
# wide compatibility. Debian 12 ships libheif 1.14 but libheif-rs 3 with
# the v1_21 feature needs libheif >= 1.21, so libheif is built from source
# here (1.23.7, matching libheif-sys 5.3.2+1.23.7 in Cargo.lock) and later
# bundled into the packages by scripts/package.sh.
FROM debian:12

ARG LIBHEIF_VERSION=1.23.7
ARG RUST_TOOLCHAIN=1.100.1

ENV DEBIAN_FRONTEND=noninteractive CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH

RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential pkg-config cmake ninja-build curl git ca-certificates \
      patchelf file desktop-file-utils \
      libde265-dev libx265-dev libaom-dev libdav1d-dev libwebp-dev \
      libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev \
      libx11-xcb-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
      libgl1-mesa-dev libegl1-mesa-dev \
    && rm -rf /var/lib/apt/lists/*

# libheif from source (shared), installed to /usr/local.
RUN curl -fsSL "https://github.com/strukturag/libheif/releases/download/v${LIBHEIF_VERSION}/libheif-${LIBHEIF_VERSION}.tar.gz" -o /tmp/libheif.tar.gz \
    && tar -xzf /tmp/libheif.tar.gz -C /tmp \
    && cmake -S "/tmp/libheif-${LIBHEIF_VERSION}" -B /tmp/libheif-build -G Ninja \
         -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr/local \
         -DWITH_LIBDE265=ON -DWITH_X265=ON -DWITH_AOM_DECODER=ON -DWITH_AOM_ENCODER=ON \
         -DWITH_DAV1D=ON -DWITH_RAV1E=OFF -DWITH_SvtEnc=OFF -DWITH_EXAMPLES=OFF \
         -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=ON \
    && cmake --build /tmp/libheif-build -j "$(nproc)" \
    && cmake --install /tmp/libheif-build \
    && ldconfig \
    && rm -rf /tmp/libheif.tar.gz "/tmp/libheif-${LIBHEIF_VERSION}" /tmp/libheif-build \
    && pkg-config --modversion libheif

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --default-toolchain "${RUST_TOOLCHAIN}" --profile minimal \
    && cargo --version && rustc --version

# nfpm (pinned) for deb/rpm/archlinux packages.
ARG NFPM_VERSION=2.46.1
RUN curl -fsSL "https://github.com/goreleaser/nfpm/releases/download/v${NFPM_VERSION}/nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz" -o /tmp/nfpm.tar.gz \
    && tar -xzf /tmp/nfpm.tar.gz -C /usr/local/bin nfpm && rm /tmp/nfpm.tar.gz && nfpm --version

# appimagetool for the AppImage (AppImageKit continuous build).
RUN curl -fsSL "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-x86_64.AppImage" -o /usr/local/bin/appimagetool \
    && chmod +x /usr/local/bin/appimagetool

WORKDIR /work
