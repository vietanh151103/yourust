#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

BINARY="${REPO_ROOT}/target/release/yourust"
OUT_DIR="${REPO_ROOT}/dist"
ARCH=""
VERSION=""

usage() {
    cat <<'EOF'
Usage: build-deb.sh [OPTIONS]

Build a Debian (.deb) package for YouRust and generate a SHA-256 checksum file.

Options:
  --binary <path>     Path to compiled yourust binary (default: target/release/yourust)
  --out-dir <dir>     Output directory for .deb and .sha256.txt (default: dist)
  --arch <arch>       Target architecture: amd64 or arm64 (default: auto-detect)
  --version <ver>     Package version (default: read from Cargo.toml [workspace.package])
  -h, --help          Show this help message and exit
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --binary)
            [ "$#" -ge 2 ] || { echo "ERROR: --binary requires a value" >&2; exit 1; }
            BINARY="$2"
            shift 2
            ;;
        --out-dir)
            [ "$#" -ge 2 ] || { echo "ERROR: --out-dir requires a value" >&2; exit 1; }
            OUT_DIR="$2"
            shift 2
            ;;
        --arch)
            [ "$#" -ge 2 ] || { echo "ERROR: --arch requires a value" >&2; exit 1; }
            ARCH="$2"
            shift 2
            ;;
        --version)
            [ "$#" -ge 2 ] || { echo "ERROR: --version requires a value" >&2; exit 1; }
            VERSION="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "ERROR: Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [ -z "${ARCH}" ]; then
    if command -v dpkg >/dev/null 2>&1; then
        ARCH="$(dpkg --print-architecture)"
    else
        case "$(uname -m)" in
            x86_64) ARCH="amd64" ;;
            aarch64|arm64) ARCH="arm64" ;;
            *)
                echo "ERROR: Unsupported architecture '$(uname -m)'; pass --arch amd64|arm64" >&2
                exit 1
                ;;
        esac
    fi
fi

case "${ARCH}" in
    amd64|arm64) ;;
    *)
        echo "ERROR: Invalid --arch '${ARCH}' (expected amd64 or arm64)" >&2
        exit 1
        ;;
esac

if [ -z "${VERSION}" ]; then
    VERSION="$(awk '/^\[workspace\.package\]/{f=1;next}/^\[/{f=0}f && /^version *=/{gsub(/"|\r/,"",$3);print $3;exit}' "${REPO_ROOT}/Cargo.toml")"
fi

if [ -z "${VERSION}" ]; then
    echo "ERROR: Unable to determine package version from Cargo.toml" >&2
    exit 1
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "ERROR: dpkg-deb not found in PATH" >&2
    exit 1
fi

DESKTOP_FILE="${SCRIPT_DIR}/yourust.desktop"
POSTINST_FILE="${SCRIPT_DIR}/debian/postinst"
POSTRM_FILE="${SCRIPT_DIR}/debian/postrm"
ICON_FILE="${REPO_ROOT}/crates/yourust/assets/icon/icon.png"

for required in "${BINARY}" "${DESKTOP_FILE}" "${POSTINST_FILE}" "${POSTRM_FILE}" "${ICON_FILE}"; do
    if [ ! -f "${required}" ]; then
        echo "ERROR: Required file not found: ${required}" >&2
        exit 1
    fi
done

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

STAGE_DIR="${WORK_DIR}/yourust_${VERSION}_${ARCH}"
install -d -m 0755 \
    "${STAGE_DIR}/DEBIAN" \
    "${STAGE_DIR}/usr/bin" \
    "${STAGE_DIR}/usr/share/applications" \
    "${STAGE_DIR}/usr/share/icons/hicolor/512x512/apps" \
    "${STAGE_DIR}/usr/share/doc/yourust"

install -m 0755 "${BINARY}" "${STAGE_DIR}/usr/bin/yourust"
install -m 0644 "${DESKTOP_FILE}" "${STAGE_DIR}/usr/share/applications/yourust.desktop"
install -m 0644 "${ICON_FILE}" "${STAGE_DIR}/usr/share/icons/hicolor/512x512/apps/yourust.png"

cat > "${STAGE_DIR}/usr/share/doc/yourust/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: YouRust
Source: https://github.com/vietanh151103/yourust

Files: *
Copyright: 2026 YouRust Contributors
License: GPL-3.0-only
 Personal project, not affiliated with YouTube or Google.
 On Debian systems, the complete text of the GNU General Public License
 version 3 can be found in '/usr/share/common-licenses/GPL-3'.
EOF
chmod 0644 "${STAGE_DIR}/usr/share/doc/yourust/copyright"

install -m 0755 "${POSTINST_FILE}" "${STAGE_DIR}/DEBIAN/postinst"
install -m 0755 "${POSTRM_FILE}" "${STAGE_DIR}/DEBIAN/postrm"

INSTALLED_SIZE="$(du -sk "${STAGE_DIR}/usr" | awk '{print $1}')"

cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: yourust
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Depends: libasound2t64 | libasound2, libdbus-1-3, libgtk-3-0t64 | libgtk-3-0, libfontconfig1, libxkbcommon0, libwayland-client0, libwayland-egl1, libwayland-cursor0, libx11-6, libxcb1, libxcb-render0, libxcb-shape0, libxcb-xfixes0, libgl1, libegl1, libstdc++6, libgcc-s1, libc6
Recommends: libvulkan1, libxkbcommon-x11-0, xdg-utils
Homepage: https://github.com/vietanh151103/yourust
Maintainer: YouRust <https://github.com/vietanh151103/yourust>
Description: Lightweight native music player for Linux
 Cross-platform desktop music player built with Rust and egui.
 Not affiliated with YouTube or Google.
EOF
chmod 0644 "${STAGE_DIR}/DEBIAN/control"

mkdir -p "${OUT_DIR}"
DEB_NAME="yourust_${VERSION}_${ARCH}.deb"
OUT_DEB="${OUT_DIR}/${DEB_NAME}"
dpkg-deb --build --root-owner-group "${STAGE_DIR}" "${OUT_DEB}"

(cd "${OUT_DIR}" && sha256sum "${DEB_NAME}" > "${DEB_NAME}.sha256.txt")
HASH="$(awk '{print $1}' "${OUT_DEB}.sha256.txt")"
echo "Built ${OUT_DEB} (sha256: ${HASH})"
