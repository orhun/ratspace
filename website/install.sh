#!/bin/sh
set -eu

if [ "$(uname -s)-$(uname -m)" != Linux-x86_64 ]; then
    echo "The Ratspace binary requires x86-64 Linux." >&2
    exit 1
fi

# Which distribution family we are on, from os-release (ID, then ID_LIKE).
distro=
if [ -r /etc/os-release ]; then
    distro=$(. /etc/os-release && echo "${ID:-} ${ID_LIKE:-}")
fi

# NixOS has no /lib or /usr/lib, so a prebuilt binary cannot find its libraries unless
# nix-ld is set up (it then sets NIX_LD). Build it with Nix instead.
if { [ -e /etc/NIXOS ] || case " $distro " in *" nixos "*) true ;; *) false ;; esac; } &&
    [ -z "${NIX_LD:-}" ]; then
    echo "On NixOS, install Ratspace with Nix instead of this prebuilt binary:" >&2
    echo "  nix run github:orhun/ratspace            # try it" >&2
    echo "  nix profile add github:orhun/ratspace    # install it" >&2
    echo "Or enable programs.nix-ld and run this script again." >&2
    exit 1
fi

bin="$HOME/.local/bin"
mkdir -p "$bin"
tmp=$(mktemp -d "$bin/.ratspace.XXXXXXXX")
trap 'rm -r -- "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

archive=ratspace-linux-x86_64.tar.gz
url=https://github.com/orhun/ratspace/releases/latest/download
(
    cd "$tmp"
    for file in "$archive" "$archive.sha256"; do
        if ! curl -fsSL "$url/$file" -o "$file"; then
            echo "Could not download $file. Install with Cargo instead." >&2
            echo "cargo install ratspace --features tty" >&2
            exit 1
        fi
    done
    sha256sum -c "$archive.sha256"
    tar -xOzf "$archive" ratspace > ratspace
    chmod 755 ratspace
)
mv -fT "$tmp/ratspace" "$bin/ratspace"
echo "Installed Ratspace in $bin/ratspace"

# The binary is built on Ubuntu and links these shared libraries. Tell the user how to
# install any that are missing, instead of leaving them with a loader error on first run.
command -v ldd > /dev/null 2>&1 || exit 0
ldd "$bin/ratspace" > "$tmp/ldd" 2>&1 || true
if grep -q 'not a dynamic executable' "$tmp/ldd"; then
    echo "Warning: this system cannot load the Ratspace binary (it needs glibc)." >&2
    echo "Install with Cargo instead: cargo install ratspace --features tty" >&2
    exit 0
fi
missing=$(sed -n 's/^[[:space:]]*\([^[:space:]]*\) => not found.*/\1/p' "$tmp/ldd")
[ -n "$missing" ] || exit 0

# Package names per family: apt (Debian/Ubuntu), dnf (Fedora/RHEL), pacman (Arch), zypper (openSUSE).
package() {
    case "$1:$2" in
    apt:libfontconfig.so.1 | zypper:libfontconfig.so.1) echo libfontconfig1 ;;
    apt:libgbm.so.1 | zypper:libgbm.so.1) echo libgbm1 ;;
    apt:libseat.so.1 | zypper:libseat.so.1) echo libseat1 ;;
    apt:libudev.so.1 | zypper:libudev.so.1) echo libudev1 ;;
    apt:libinput.so.10 | zypper:libinput.so.10) echo libinput10 ;;
    apt:libxkbcommon.so.0 | zypper:libxkbcommon.so.0) echo libxkbcommon0 ;;
    dnf:libfontconfig.so.1 | pacman:libfontconfig.so.1) echo fontconfig ;;
    dnf:libgbm.so.1) echo mesa-libgbm ;;
    pacman:libgbm.so.1) echo mesa ;;
    dnf:libseat.so.1) echo libseat ;;
    pacman:libseat.so.1) echo seatd ;;
    dnf:libudev.so.1 | pacman:libudev.so.1) echo systemd-libs ;;
    dnf:libinput.so.10 | pacman:libinput.so.10) echo libinput ;;
    dnf:libxkbcommon.so.0 | pacman:libxkbcommon.so.0) echo libxkbcommon ;;
    esac
}

manager=
for id in $distro; do
    case "$id" in
    debian | ubuntu) manager=apt ;;
    fedora | rhel | centos) manager=dnf ;;
    arch) manager=pacman ;;
    suse | opensuse*) manager=zypper ;;
    *) continue ;;
    esac
    break
done

echo >&2
echo "Ratspace needs these libraries, which are not installed:" >&2
for lib in $missing; do echo "  $lib" >&2; done

packages=
if [ -n "$manager" ]; then
    for lib in $missing; do
        packages="$packages $(package "$manager" "$lib")"
    done
fi
# shellcheck disable=SC2086,SC2116 # word splitting trims the list
packages=$(echo $packages)

case "$manager" in
apt) install="sudo apt install $packages" ;;
dnf) install="sudo dnf install $packages" ;;
pacman) install="sudo pacman -S --needed $packages" ;;
zypper) install="sudo zypper install $packages" ;;
*) install= ;;
esac

if [ -n "$install" ] && [ -n "$packages" ]; then
    echo "Install them with:" >&2
    echo "  $install" >&2
elif [ -n "${NIX_LD:-}" ]; then
    echo "Add the packages that provide them to programs.nix-ld.libraries," >&2
    echo "or use the Nix package instead: nix profile add github:orhun/ratspace" >&2
else
    echo "Install them with your package manager, or build Ratspace with Cargo:" >&2
    echo "  cargo install ratspace --features tty" >&2
fi
