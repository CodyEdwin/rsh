pkgname=rsh
pkgver=0.1.0
pkgrel=1
pkgdesc="Structured shell language and reichsh interactive shell"
arch=('any')
url="https://github.com/CodyEdwin/rsh"
license=('MIT')
depends=('python')
optdepends=('python-prompt_toolkit: interactive reichsh')
source=()
sha256sums=()

package() {
    install -d "$pkgdir/usr/lib" "$pkgdir/usr/bin"
    cp -R "$startdir/rsh" "$pkgdir/usr/lib/rsh"
    install -Dm755 "$startdir/bin/rsh" "$pkgdir/usr/bin/rsh"
    ln -s rsh "$pkgdir/usr/bin/reichsh"
    install -Dm644 "$startdir/LICENSE" \
        "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
