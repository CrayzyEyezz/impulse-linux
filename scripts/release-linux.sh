#!/usr/bin/env bash
# Release binary, AppImage, deb, and rpm. Run on Ubuntu 22.04 so the binary needs glibc 2.35.
# podman run --rm --network=host -v "$PWD":/src:ro -v "$TARGET":/target -v "$OUT":/out \
#   -e CARGO_TARGET_DIR=/target ubuntu:22.04 bash /src/scripts/release-linux.sh
set -euo pipefail
umask 022

cd /src
export DEBIAN_FRONTEND=noninteractive
export RUST_FONTCONFIG_DLOPEN=1
export CARGO_TERM_COLOR=never
export CARGO_HOME="${CARGO_HOME:-/usr/local/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-/usr/local/rustup}"
export PATH="$CARGO_HOME/bin:$PATH"
out="${OUT:-/out}"
mkdir -p "$out" "$CARGO_HOME"

apt-get update
apt-get install -y --no-install-recommends \
    build-essential ca-certificates curl pkg-config file rpm \
    libgtk-3-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-dev libxcb1-dev libxcursor-dev libxi-dev libxrandr-dev \
    libssl-dev libfontconfig1-dev libvulkan-dev librsvg2-bin desktop-file-utils \
    libfuse2 gcc-mingw-w64 unzip

if ! command -v rustc >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --default-toolchain stable --profile minimal
fi
rustc --version
rustup target add x86_64-pc-windows-gnu

version=$(sed -n '/\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)
test -n "$version"

cargo build -p impulse --release
bin="$CARGO_TARGET_DIR/release/Impulse"
test -x "$bin"
strip --strip-unneeded "$bin"
cp "$bin" "$out/impulse"
file "$out/impulse"

cargo build -p agent-helper --release --target x86_64-pc-windows-gnu
helper="$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/agent-helper.exe"
test -f "$helper"

stage=$(mktemp -d)
install -Dm755 "$out/impulse" "$stage/usr/bin/impulse"
install -Dm755 "$helper" "$stage/usr/bin/agent-helper.exe"
# A zip, so the packager does not rewrite the shell's own libraries.
chrome_url=https://storage.googleapis.com/chrome-for-testing-public/160.0.8195.19/linux64/chrome-headless-shell-linux64.zip
chrome_sha=0809928b7d89fff5fbb0f135afd93b950be8d4260631eda83f9ab7bda23e5e2b
install -d "$stage/usr/lib/impulse"
curl -fsSL -o "$stage/usr/lib/impulse/chrome-headless-shell.zip" "$chrome_url"
echo "$chrome_sha  $stage/usr/lib/impulse/chrome-headless-shell.zip" | sha256sum -c -
unzip -t "$stage/usr/lib/impulse/chrome-headless-shell.zip" >/dev/null
rsvg-convert -w 256 -h 256 crates/app/assets/logo.svg -o "$stage/impulse.png"
install -Dm644 "$stage/impulse.png" "$stage/usr/share/icons/hicolor/256x256/apps/impulse.png"
mkdir -p "$stage/usr/share/applications"
cat >"$stage/usr/share/applications/impulse.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Impulse
Comment=Trainers and maps for the games you have installed
Exec=impulse
Icon=impulse
Categories=Game;
Terminal=false
StartupWMClass=Impulse
EOF

# Sonames a desktop with these packages provides. Anything else stops the package build.
allowed='libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 libutil.so.1 libresolv.so.2 ld-linux-x86-64.so.2 linux-vdso.so.1 libgcc_s.so.1 libstdc++.so.6 libgtk-3.so.0 libgdk-3.so.0 libgio-2.0.so.0 libgobject-2.0.so.0 libglib-2.0.so.0 libpango-1.0.so.0 libpangocairo-1.0.so.0 libpangoft2-1.0.so.0 libcairo.so.2 libcairo-gobject.so.2 libgdk_pixbuf-2.0.so.0 libatk-1.0.so.0 libatk-bridge-2.0.so.0 libepoxy.so.0 libfribidi.so.0 libxkbcommon.so.0 libxkbcommon-x11.so.0 libX11.so.6 libX11-xcb.so.1 libxcb.so.1 libxcb-xkb.so.1 libbsd.so.0 libmd.so.0 libXext.so.6 libXcursor.so.1 libXi.so.6 libXfixes.so.3 libXrender.so.1 libXrandr.so.2 libXinerama.so.1 libwayland-client.so.0 libwayland-cursor.so.0 libwayland-egl.so.1 libfontconfig.so.1 libfreetype.so.6 libharfbuzz.so.0 libpng16.so.16 libz.so.1 libssl.so.3 libcrypto.so.3 libvulkan.so.1 libdbus-1.so.3 libzstd.so.1 libbz2.so.1.0 libbrotlidec.so.1 libgraphite2.so.3 libpcre2-8.so.0 libffi.so.8 libffi.so.7 libthai.so.0 libdatrie.so.1 libpixman-1.so.0 libxcb-render.so.0 libxcb-shm.so.0 libXau.so.6 libXdmcp.so.6 libmount.so.1 libblkid.so.1 libselinux.so.1 libudev.so.1 libexpat.so.1 libuuid.so.1'
unknown=$(ldd "$out/impulse" | awk '{print $1}' | while read -r soname; do
    soname=$(basename "$soname")
    case " $allowed " in
        *" $soname "*) ;;
        *) printf '%s\n' "$soname" ;;
    esac
done || true)
if [ -n "$unknown" ]; then
    printf 'unmapped libraries:\n%s\n' "$unknown" >&2
    exit 1
fi

deb_depends="libxcb1, libxkbcommon0, libxkbcommon-x11-0, libegl1, libwayland-client0, libwayland-egl1"

deb="$stage/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr"
cp -a "$stage/usr/." "$deb/usr/"
inst_size=$(du -sk "$deb/usr" | awk '{print $1}')
cat >"$deb/DEBIAN/control" <<EOF
Package: impulse
Version: $version
Section: games
Priority: optional
Architecture: amd64
Installed-Size: $inst_size
Depends: $deb_depends
Maintainer: CrayzyEyezz <crayzyeyezz@users.noreply.github.com>
Description: Trainers and maps for the games you have installed
 Impulse on Linux. Hotkeys and the overlay use an X11 display, including XWayland.
EOF
deb_name="impulse_${version}_amd64.deb"
dpkg-deb --root-owner-group --build "$deb" "$out/$deb_name"

rpm_root=$(mktemp -d)
mkdir -p "$rpm_root"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
cat >"$rpm_root/SPECS/impulse.spec" <<EOF
Name: impulse
Version: $version
Release: 1
Summary: Trainers and maps for the games you have installed
License: GPL-3.0-only
BuildArch: x86_64
Requires: libxcb.so.1()(64bit)
Requires: libxkbcommon.so.0()(64bit)
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: libEGL.so.1()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libwayland-egl.so.1()(64bit)

%description
Impulse on Linux. Hotkeys and the overlay use an X11 display, including XWayland.

%install
mkdir -p %{buildroot}/usr
cp -a $stage/usr/. %{buildroot}/usr/

%files
/usr/bin/impulse
/usr/bin/agent-helper.exe
/usr/lib/impulse/chrome-headless-shell.zip
/usr/share/applications/impulse.desktop
/usr/share/icons/hicolor/256x256/apps/impulse.png
EOF
rpmbuild --define "_topdir $rpm_root" -bb "$rpm_root/SPECS/impulse.spec"
cp "$rpm_root"/RPMS/x86_64/impulse-*.rpm "$out/impulse-${version}-1.x86_64.rpm"

rm -f "$out"/*.AppImage
appdir=$(mktemp -d)
chmod 0755 "$appdir"
curl -fsSL -o /tmp/linuxdeploy.AppImage https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
chmod +x /tmp/linuxdeploy.AppImage
export APPIMAGE_EXTRACT_AND_RUN=1
(
    cd "$out"
    # linuxdeploy copies libxkbcommon and leaves libxcb to the host. Those two have to be the same build.
    xcb=$(dpkg -L libxcb1 | awk '/\/libxcb\.so\.1$/ { print; exit }')
    real=$(readlink -f "$xcb")
    test -n "$real"
    VERSION="$version" /tmp/linuxdeploy.AppImage --appdir "$appdir" \
        -e "$stage/usr/bin/impulse" \
        -d "$stage/usr/share/applications/impulse.desktop" \
        -i "$stage/impulse.png"
    cp -a "$real" "$appdir/usr/lib/$(basename "$real")"
    ln -sfn "$(basename "$real")" "$appdir/usr/lib/libxcb.so.1"
    install -Dm755 "$stage/usr/bin/agent-helper.exe" "$appdir/usr/bin/agent-helper.exe"
    install -Dm644 "$stage/usr/lib/impulse/chrome-headless-shell.zip" "$appdir/usr/lib/impulse/chrome-headless-shell.zip"
    # A second pass only packs the directory. It warns, and exits 1, when the result is already here.
    packed=0
    set +e
    VERSION="$version" /tmp/linuxdeploy.AppImage --appdir "$appdir" --output appimage
    packed=$?
    set -e
    if [ "$packed" -ne 0 ]; then
        find "$out" -maxdepth 1 -name '*.AppImage' -print -quit | grep -q .
    fi
)
appimage=$(find "$out" -maxdepth 1 -name '*.AppImage' -printf '%f\n' | head -n 1)
test -n "$appimage"
if [ "$appimage" != "Impulse-${version}-x86_64.AppImage" ]; then
    mv "$out/$appimage" "$out/Impulse-${version}-x86_64.AppImage"
fi
chmod +x "$out/Impulse-${version}-x86_64.AppImage"
extract=$(mktemp -d)
(
    cd "$extract"
    "$out/Impulse-${version}-x86_64.AppImage" --appimage-extract >/dev/null
)
test -e "$extract/squashfs-root/usr/lib/libxcb.so.1"
test -e "$extract/squashfs-root/usr/bin/agent-helper.exe"
test -e "$extract/squashfs-root/usr/lib/impulse/chrome-headless-shell.zip"
rm -rf "$extract"

(
    cd "$out"
    sha256sum "impulse" "impulse_${version}_amd64.deb" "impulse-${version}-1.x86_64.rpm" "Impulse-${version}-x86_64.AppImage" > SHA256SUMS
)
echo "packages in $out"
