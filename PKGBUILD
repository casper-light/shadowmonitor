# Maintainer: Casper Light <casper-light@users.noreply.github.com>
pkgname=shadowmonitor
pkgver=1.1.0
pkgrel=1
pkgdesc='System monitor for Arch Linux: processes, performance, connections, services, and history'
arch=('x86_64' 'aarch64')
url='https://github.com/casper-light/shadowmonitor'
license=('AGPL-3.0-or-later')
depends=(
  'gtk4'
  'libadwaita'
  'gcc-libs'
  'glib2'
  'cairo'
  'pango'
  'gdk-pixbuf2'
  'hicolor-icon-theme'
  'systemd'
)
optdepends=(
  'iproute2: per-process network throughput via ss'
  'iw: Wi-Fi network name (SSID) display'
)
makedepends=('cargo' 'pkgconf')
options=('!lto' '!debug')

build() {
  cd "$startdir"
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo build --release --locked
}

package() {
  cd "$startdir"
  install -Dm755 "$srcdir/target/release/shadowmonitor" "$pkgdir/usr/bin/shadowmonitor"
  install -Dm644 data/shadowmonitor.desktop "$pkgdir/usr/share/applications/shadowmonitor.desktop"
  install -Dm644 data/icons/hicolor/scalable/apps/shadowmonitor.svg \
    "$pkgdir/usr/share/icons/hicolor/scalable/apps/shadowmonitor.svg"
  install -Dm644 data/shadowmonitor.1 "$pkgdir/usr/share/man/man1/shadowmonitor.1"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
