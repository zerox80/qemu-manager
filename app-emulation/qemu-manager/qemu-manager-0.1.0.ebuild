# Copyright 2026 zerox80
# Distributed under the terms of the GNU General Public License v2

EAPI=8

RUST_MIN_VER="1.95.0"

inherit cargo desktop optfeature xdg

DESCRIPTION="QEMU-VMs verwalten – Oberfläche im Stil des VirtualBox-Managers"
HOMEPAGE="https://github.com/zerox80/qemu-manager"
SRC_URI="
	https://github.com/zerox80/${PN}/archive/refs/tags/v${PV}.tar.gz -> ${P}.tar.gz
	https://github.com/zerox80/${PN}/releases/download/v${PV}/${P}-crates.tar.xz
"

LICENSE="MIT"
# Dependent crate licenses
LICENSE+=" Apache-2.0 Boost-1.0 ISC MIT MPL-2.0 OFL-1.1 UbuntuFontLicense-1.0 Unicode-3.0 ZLIB"
SLOT="0"
KEYWORDS="~amd64"
# Nicht auf den Gentoo-Mirrors: direkt von GitHub laden
RESTRICT="mirror"

# winit/glutin laden OpenGL/EGL, Wayland und X11 erst zur Laufzeit (dlopen).
RDEPEND="
	app-emulation/qemu
	dev-libs/wayland
	media-libs/fontconfig
	media-libs/libglvnd
	x11-libs/libX11
	x11-libs/libXcursor
	x11-libs/libXi
	x11-libs/libXrandr
	x11-libs/libxkbcommon[X]
"

QA_FLAGS_IGNORED="usr/bin/${PN}"

src_prepare() {
	default
	# Das Entfernen von Symbolen übernimmt Portage (FEATURES=splitdebug, nostrip).
	sed -i -e '/^strip = true$/d' Cargo.toml || die
}

src_install() {
	dobin "$(cargo_target_dir)/${PN}"
	domenu packaging/${PN}.desktop
	doicon -s scalable packaging/${PN}.svg
	einstalldocs
}

pkg_postinst() {
	xdg_pkg_postinst
	optfeature "RDP-Verbindungen zu Windows-VMs" net-misc/freerdp
}
