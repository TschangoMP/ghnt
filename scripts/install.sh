#!/bin/sh
# GHNT binary installer (`curl --proto '=https' --tlsv1.2 -LsSf https://github.com/TschangoMP/ghnt/releases/latest/download/install.sh | sh`)
# Downloads a prebuilt glibc/macOS release archive, verifies its SHA-256 checksum, and installs `ghnt`.
set -eu

REPO="${GHNT_REPO:-TschangoMP/ghnt}"
VERSION="${GHNT_VERSION:-latest}"
INSTALL_DIR="${GHNT_INSTALL_DIR:-${HOME}/.local/bin}"
DRY_RUN=0

for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=1 ;;
    -h|--help)
      cat <<'EOF'
Usage: install.sh [--dry-run]

Environment variables:
  GHNT_VERSION       Release tag (e.g. v0.3.0) or "latest" (default: latest)
  GHNT_INSTALL_DIR   Destination directory (default: ~/.local/bin)
  GHNT_REPO          GitHub repository owner/name (default: TschangoMP/ghnt)
EOF
      exit 0
      ;;
    *)
      echo "error: unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done

if ! printf '%s' "$REPO" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$'; then
  echo "error: invalid GHNT_REPO: $REPO" >&2
  exit 1
fi
if [ "$VERSION" != "latest" ]; then
  if ! printf '%s' "$VERSION" | grep -Eq '^v?[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$'; then
    echo "error: invalid GHNT_VERSION: $VERSION" >&2
    exit 1
  fi
fi

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Linux)
      case "$arch" in
        x86_64|amd64) echo "x86_64-unknown-linux-gnu" ;;
        aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
        *)
          echo "error: unsupported Linux architecture: $arch" >&2
          exit 1
          ;;
      esac
      ;;
    Darwin)
      case "$arch" in
        arm64|aarch64) echo "aarch64-apple-darwin" ;;
        x86_64) echo "x86_64-apple-darwin" ;;
        *)
          echo "error: unsupported macOS architecture: $arch" >&2
          exit 1
          ;;
      esac
      ;;
    *)
      echo "error: unsupported OS: $os (download the Windows .zip from GitHub Releases or run 'cargo binstall --git https://github.com/TschangoMP/ghnt ghnt')" >&2
      exit 1
      ;;
  esac
}

verify_sha256() {
  file="$1"
  sums_file="$2"
  archive_name="$(basename "$file")"
  expected="$(awk -v name="$archive_name" '$2 == name || $2 == "*" name { print $1; exit }' "$sums_file")"
  if ! printf '%s' "$expected" | grep -Eq '^[0-9a-f]{64}$'; then
    echo "error: valid 64-hex checksum entry for $archive_name not found in SHA256SUMS.txt" >&2
    exit 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$file" | awk '{ print $1 }')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$file" | awk '{ print $1 }')"
  else
    echo "error: neither sha256sum nor shasum found; refusing unverified install" >&2
    exit 1
  fi
  if [ "$actual" != "$expected" ]; then
    echo "error: SHA-256 mismatch for $archive_name (expected $expected, got $actual)" >&2
    exit 1
  fi
}

TARGET="$(detect_target)"
ARCHIVE="ghnt-${TARGET}.tar.xz"

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  case "$VERSION" in
    v*) TAG="$VERSION" ;;
    *) TAG="v${VERSION}" ;;
  esac
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
fi

ARCHIVE_URL="${BASE_URL}/${ARCHIVE}"
SUMS_URL="${BASE_URL}/SHA256SUMS.txt"

if [ "$DRY_RUN" -eq 1 ]; then
  echo "target:      ${TARGET}"
  echo "archive:     ${ARCHIVE_URL}"
  echo "checksums:   ${SUMS_URL}"
  echo "install_dir: ${INSTALL_DIR}"
  exit 0
fi

if ! command -v curl >/dev/null 2>&1; then
  echo "error: curl is required" >&2
  exit 1
fi
if ! command -v tar >/dev/null 2>&1; then
  echo "error: tar is required" >&2
  exit 1
fi

TMPDIR="$(mktemp -d)"
cleanup() { rm -rf "$TMPDIR"; }
trap cleanup EXIT INT TERM

echo "Downloading ${ARCHIVE_URL} ..."
curl -fsSL --proto '=https' --tlsv1.2 --max-redirs 5 --connect-timeout 15 --max-time 120 "$ARCHIVE_URL" -o "${TMPDIR}/${ARCHIVE}"
curl -fsSL --proto '=https' --tlsv1.2 --max-redirs 5 --connect-timeout 15 --max-time 60 "$SUMS_URL" -o "${TMPDIR}/SHA256SUMS.txt"

echo "Verifying SHA-256 checksum ..."
verify_sha256 "${TMPDIR}/${ARCHIVE}" "${TMPDIR}/SHA256SUMS.txt"

mkdir -p "${TMPDIR}/extract"
tar -xJf "${TMPDIR}/${ARCHIVE}" -C "${TMPDIR}/extract"

BIN_SRC="${TMPDIR}/extract/ghnt-${TARGET}/ghnt"
if [ ! -f "$BIN_SRC" ]; then
  echo "error: expected ghnt-${TARGET}/ghnt binary not found inside ${ARCHIVE}" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
install -m 755 "$BIN_SRC" "${INSTALL_DIR}/ghnt"
echo "Installed ghnt to ${INSTALL_DIR}/ghnt"

case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo "Note: add ${INSTALL_DIR} to your PATH (e.g. export PATH=\"${INSTALL_DIR}:\$PATH\")"
    ;;
esac

"${INSTALL_DIR}/ghnt" --version
