#!/usr/bin/env bash
set -euo pipefail

# Builds syllabary-<ver>-<rel>-x86_64.pkg.tar.zst and its .sha256 checksum.
# Usage: ./build-arch-pkg.sh [OUT_DIR] [LOCAL_LINUX_BINARY] [LOCAL_SOURCE_TARBALL]
# Optional env: PKGVER_OVERRIDE=<version> (syncs pkgver and checksums in a temporary PKGBUILD copy).
# Runs natively with makepkg on Arch/Omarchy, or inside archlinux:latest via Docker on other Linux hosts.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="${1:-/tmp/syllabary-arch-dist}"
LOCAL_BIN="${2:-}"
LOCAL_TAR="${3:-}"
mkdir -p "$OUT_DIR"

PKGVER_FROM_FILE="$(grep -E '^pkgver=' "$SCRIPT_DIR/PKGBUILD" | head -n 1 | cut -d= -f2)"
PKGVER="${PKGVER_OVERRIDE:-$PKGVER_FROM_FILE}"
BIN_NAME="syllabary-${PKGVER}-linux"
TAR_NAME="Syllabary-${PKGVER}.tar.gz"

WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

cp -a "$SCRIPT_DIR/PKGBUILD" "$SCRIPT_DIR/syllabary.desktop" "$SCRIPT_DIR/syllabary.xml" "$WORKDIR/"

if [[ -n "$LOCAL_BIN" ]]; then
  cp -L "$LOCAL_BIN" "$WORKDIR/$BIN_NAME"
elif ! command -v makepkg >/dev/null 2>&1; then
  if command -v gh >/dev/null 2>&1; then
    gh release download "v${PKGVER}" -R asteng88/Syllabary --pattern 'syllabary-linux' --output "$WORKDIR/$BIN_NAME"
  else
    curl -fsSL "https://github.com/asteng88/Syllabary/releases/download/v${PKGVER}/syllabary-linux" -o "$WORKDIR/$BIN_NAME"
  fi
fi

if [[ -n "$LOCAL_TAR" ]]; then
  cp -L "$LOCAL_TAR" "$WORKDIR/$TAR_NAME"
elif ! command -v makepkg >/dev/null 2>&1; then
  curl -fsSL "https://github.com/asteng88/Syllabary/archive/refs/tags/v${PKGVER}.tar.gz" -o "$WORKDIR/$TAR_NAME"
fi

if [[ -n "${PKGVER_OVERRIDE:-}" && "$PKGVER_OVERRIDE" != "$PKGVER_FROM_FILE" ]]; then
  TAR_SHA="$(sha256sum "$WORKDIR/$TAR_NAME" | awk '{print $1}')"
  DESKTOP_SHA="$(sha256sum "$WORKDIR/syllabary.desktop" | awk '{print $1}')"
  XML_SHA="$(sha256sum "$WORKDIR/syllabary.xml" | awk '{print $1}')"
  BIN_SHA="$(sha256sum "$WORKDIR/$BIN_NAME" | awk '{print $1}')"
  python3 - "$WORKDIR/PKGBUILD" "$PKGVER" "$TAR_SHA" "$DESKTOP_SHA" "$XML_SHA" "$BIN_SHA" <<'PY'
import re, sys
path, pkgver, tar_sha, desktop_sha, xml_sha, bin_sha = sys.argv[1:]
text = open(path, encoding="utf-8").read()
text = re.sub(r"^pkgver=.*$", f"pkgver={pkgver}", text, count=1, flags=re.M)
text = re.sub(
    r"^sha256sums=\([\s\S]*?^\)",
    f"sha256sums=(\n  '{tar_sha}'\n  '{desktop_sha}'\n  '{xml_sha}'\n)",
    text,
    count=1,
    flags=re.M,
)
text = re.sub(
    r"^sha256sums_x86_64=\([\s\S]*?^\)",
    f"sha256sums_x86_64=(\n  '{bin_sha}'\n)",
    text,
    count=1,
    flags=re.M,
)
open(path, "w", encoding="utf-8").write(text)
PY
fi

if command -v makepkg >/dev/null 2>&1; then
  (
    cd "$WORKDIR"
    PACKAGER="${PACKAGER:-asteng88 <https://station88retro.com>}" PKGDEST="$OUT_DIR" makepkg -f --noconfirm
  )
  pkg="$(ls "$OUT_DIR"/syllabary-*-x86_64.pkg.tar.zst | head -n 1)"
  (cd "$OUT_DIR" && sha256sum "$(basename "$pkg")" > "$(basename "$pkg").sha256")
else
  docker run --rm \
    -v "$WORKDIR:/staged:ro" \
    -v "$OUT_DIR:/out" \
    archlinux:latest \
    bash -euo pipefail -c '
      pacman -Syu --noconfirm base-devel namcap desktop-file-utils
      useradd -m builder
      mkdir -p /build/arch /build/out
      cp -a /staged/PKGBUILD /staged/syllabary.desktop /staged/syllabary.xml /staged/syllabary-*-linux /staged/Syllabary-*.tar.gz /build/arch/
      chown -R builder:builder /build
      su - builder -c "cd /build/arch && PACKAGER=\"asteng88 <https://station88retro.com>\" PKGDEST=/build/out makepkg -df --noconfirm"
      pkg="$(ls /build/out/syllabary-*-x86_64.pkg.tar.zst | head -n 1)"
      echo "=== Validating desktop entry ==="
      desktop-file-validate /build/arch/syllabary.desktop
      echo "=== Linting PKGBUILD & package with namcap ==="
      namcap /build/arch/PKGBUILD || true
      namcap "$pkg" || true
      echo "=== Auditing package file count & top entries ==="
      file_list="$(tar --zstd -tf "$pkg")"
      echo "Total archive entries: $(printf "%s\n" "$file_list" | wc -l)"
      printf "%s\n" "$file_list" | head -n 45
      echo "=== Installing package with pacman -U to verify ==="
      pacman -U --noconfirm "$pkg"
      pacman -Qi syllabary
      touch /tmp/empty_manifest.txt
      /usr/bin/syllabary --render-pdf-batch /tmp/empty_manifest.txt
      echo "=== Binary smoke test passed ==="
      cp -a "$pkg" /out/
      (cd /out && sha256sum "$(basename "$pkg")" > "$(basename "$pkg").sha256")
      chmod 644 /out/syllabary-*-x86_64.pkg.tar.zst*
    '
fi

ls -lh "$OUT_DIR"/syllabary-*-x86_64.pkg.tar.zst*
cat "$OUT_DIR"/syllabary-*-x86_64.pkg.tar.zst.sha256
