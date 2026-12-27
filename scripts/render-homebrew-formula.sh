#!/bin/sh
# Render Homebrew formula (Formula/ghnt.rb) from a release version and SHA256SUMS.txt.
set -eu

if [ "$#" -lt 2 ]; then
  echo "Usage: $0 <version> <SHA256SUMS.txt> [owner/repo]" >&2
  exit 2
fi

RAW_VER="$1"
SUMS_FILE="$2"
REPO="${3:-TschangoMP/ghnt}"
VERSION="${RAW_VER#v}"
TAG="v${VERSION}"

# Strict input validation prevents Ruby string/heredoc injection
case "$VERSION" in
  *[!0-9A-Za-z.-]*|"")
    echo "error: invalid version: $RAW_VER" >&2
    exit 1
    ;;
esac
if ! printf '%s' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$'; then
  echo "error: version must be semver (got: $RAW_VER)" >&2
  exit 1
fi
if ! printf '%s' "$REPO" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$'; then
  echo "error: invalid owner/repo: $REPO" >&2
  exit 1
fi

lookup_sha() {
  name="$1"
  val="$(awk -v n="$name" '$2 == n || $2 == "*" n { print $1; exit }' "$SUMS_FILE")"
  if ! printf '%s' "$val" | grep -Eq '^[0-9a-f]{64}$'; then
    echo "error: missing or malformed 64-hex SHA-256 entry for $name in $SUMS_FILE" >&2
    exit 1
  fi
  printf '%s' "$val"
}

SHA_MAC_ARM="$(lookup_sha "ghnt-aarch64-apple-darwin.tar.xz")"
SHA_MAC_X64="$(lookup_sha "ghnt-x86_64-apple-darwin.tar.xz")"
SHA_LIN_ARM="$(lookup_sha "ghnt-aarch64-unknown-linux-gnu.tar.xz")"
SHA_LIN_X64="$(lookup_sha "ghnt-x86_64-unknown-linux-gnu.tar.xz")"

cat <<EOF
class Ghnt < Formula
  desc "Observability and benchmarking dashboard for local and hybrid LLMs"
  homepage "https://github.com/${REPO}"
  version "${VERSION}"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/${REPO}/releases/download/${TAG}/ghnt-aarch64-apple-darwin.tar.xz"
      sha256 "${SHA_MAC_ARM}"
    else
      url "https://github.com/${REPO}/releases/download/${TAG}/ghnt-x86_64-apple-darwin.tar.xz"
      sha256 "${SHA_MAC_X64}"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/${REPO}/releases/download/${TAG}/ghnt-aarch64-unknown-linux-gnu.tar.xz"
      sha256 "${SHA_LIN_ARM}"
    else
      url "https://github.com/${REPO}/releases/download/${TAG}/ghnt-x86_64-unknown-linux-gnu.tar.xz"
      sha256 "${SHA_LIN_X64}"
    end
  end

  def install
    bin.install "ghnt"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/ghnt --version")
  end
end
EOF
