# Maintainer: Cody Edwin <reicharch@localhost>
pkgname=rsh
pkgver=1.6.0
pkgrel=1
pkgdesc="Fast structured shell with ble.sh-class line editing and a powerlevel10k-style prompt"
arch=('x86_64' 'aarch64')
url="https://github.com/CodyEdwin/rsh"
license=('MIT')
depends=('glibc' 'gcc-libs')
makedepends=('cargo' 'rust')
checkdepends=('git')
provides=('reichsh')
conflicts=()
source=("git+https://github.com/CodyEdwin/rsh.git#tag=v$pkgver")
sha256sums=('SKIP')

prepare() {
    cd "$pkgname"
    cargo fetch --locked
}

build() {
    cd "$pkgname"
    cargo build --release --locked --offline
}

check() {
    cd "$pkgname"
    cargo test --locked --offline
}

package() {
    cd "$pkgname"
    install -Dm755 target/release/rsh "$pkgdir/usr/bin/rsh"
    ln -s rsh "$pkgdir/usr/bin/reichsh"
    install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
    install -Dm644 README.md "$pkgdir/usr/share/doc/$pkgname/README.md"
}
