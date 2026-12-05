# Maintainer: omarchy-particles contributors
pkgname=omarchy-particles
pkgver=0.1.0
pkgrel=1
pkgdesc="GPU-rendered animated particle network for Wayland (live wallpaper & screensaver) with Omarchy plugin"
arch=('x86_64' 'aarch64')
url="https://github.com/michicodes/omarchy-particles"
license=('MIT')
depends=('wayland' 'libxkbcommon' 'vulkan-icd-loader')
optdepends=(
  'mesa: OpenGL / AMD / Intel Vulkan drivers'
  'nvidia-utils: NVIDIA Vulkan drivers'
)
makedepends=('cargo')
source=()
sha256sums=()

prepare() {
  export RUSTUP_TOOLCHAIN=stable
  cd "$startdir"
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cd "$startdir"
  cargo build --frozen --release
}

check() {
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cd "$startdir"
  cargo test --frozen
}

package() {
  cd "$startdir"
  install -Dm755 "$srcdir/target/release/$pkgname" "$pkgdir/usr/bin/$pkgname"
  install -Dm644 config.example.toml "$pkgdir/usr/share/doc/$pkgname/config.example.toml"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm644 plugin/manifest.json "$pkgdir/usr/share/$pkgname/plugin/manifest.json"
  install -Dm644 plugin/Service.qml "$pkgdir/usr/share/$pkgname/plugin/Service.qml"
}
