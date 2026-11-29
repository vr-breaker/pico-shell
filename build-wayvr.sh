#!/usr/bin/env bash
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture arm64
# Ubuntu serves arm64 from ports.ubuntu.com, amd64 from archive.ubuntu.com.
sed -i 's/^Types: deb$/Types: deb\nArchitectures: amd64/' /etc/apt/sources.list.d/ubuntu.sources
cat >/etc/apt/sources.list.d/ubuntu-ports.list <<'EOF'
deb [arch=arm64] http://ports.ubuntu.com/ubuntu-ports noble main restricted universe multiverse
deb [arch=arm64] http://ports.ubuntu.com/ubuntu-ports noble-updates main restricted universe multiverse
deb [arch=arm64] http://ports.ubuntu.com/ubuntu-ports noble-security main restricted universe multiverse
EOF
apt-get update -o Acquire::Retries=3
apt-get install -y --no-install-recommends \
  ca-certificates curl git crossbuild-essential-arm64 pkg-config cmake ninja-build python3 \
  clang libclang-dev libshaderc-dev glslang-tools spirv-tools \
  libwayland-dev:arm64 libxkbcommon-dev:arm64 libinput-dev:arm64 libudev-dev:arm64 \
  libdbus-1-dev:arm64 libpipewire-0.3-dev:arm64 libpulse-dev:arm64 libssl-dev:arm64 \
  libsystemd-dev:arm64 libusb-1.0-0-dev:arm64 libhidapi-dev:arm64 libjpeg-dev:arm64 \
  libcjson-dev:arm64 libegl-dev:arm64 libgl-dev:arm64 libvulkan-dev:arm64 libopenxr-dev:arm64 \
  libx11-dev:arm64 libxcb-randr0-dev:arm64 libx11-xcb-dev:arm64 libbluetooth-dev:arm64 \
  libsdl2-dev:arm64 libfontconfig-dev:arm64 libharfbuzz-dev:arm64 libfreetype-dev:arm64 \
  libasound2-dev:arm64 libopengl-dev:arm64 libdav1d-dev:arm64 libcurl4-openssl-dev:arm64 \
  libpng-dev:arm64
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.0
export PATH=/root/.cargo/bin:$PATH
rustup target add aarch64-unknown-linux-gnu
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
export CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig
ln -sf /usr/lib/x86_64-linux-gnu/libshaderc_shared.so.1 /usr/lib/x86_64-linux-gnu/libshaderc_shared.so
export SHADERC_LIB_DIR=/usr/lib/x86_64-linux-gnu
export CARGO_TARGET_DIR=/work/out/headset/cargo-target
mkdir -p "$CARGO_TARGET_DIR"
cd /work/wayvr
cargo build --locked --target aarch64-unknown-linux-gnu -p wayvr --lib --release \
  --no-default-features --features openxr,wayland,feat-monado-metrics
ls -l "$CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/libwayvr.so"
