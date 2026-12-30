#!/usr/bin/env bash
# Builds the release opentunnel-server binary with dist/website embedded, targeting Inferno (Debian 13 / glibc 2.41,
# x86_64). Builds natively on Linux x86_64 when host glibc <= MAX_GLIBC (e.g. ubuntu-24.04 with glibc 2.39); otherwise
# builds inside the pinned rust:1-bookworm Docker image (glibc 2.36) so newer-glibc hosts never link GLIBC_2.42+.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-./out/opentunnel-server}"
MAX_GLIBC="${MAX_GLIBC:-2.41}"
# Matches Dockerfile's pinned rust:1-bookworm digest (Debian 12, glibc 2.36).
RUST_IMAGE="rust:1-bookworm@sha256:e12566d5abc17a0da741628782cdb504b68b8961f5bfcf677936bf3e8b32de29"

cd "$REPO"
mkdir -p "$(dirname "$OUT")"
OUT_ABS="$(cd "$(dirname "$OUT")" && pwd)/$(basename "$OUT")"

version_le() {
  local highest
  highest="$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1)"
  [[ "$highest" == "$2" ]]
}

if [[ "${INFERNO_PREBUILT:-}" == "1" && -x "$OUT_ABS" ]]; then
  echo "using prebuilt $OUT_ABS"
else
if [[ ! -d node_modules ]]; then
  bun install --frozen-lockfile
fi
bunx vite build

use_docker="${INFERNO_BUILD_DOCKER:-}"
if [[ -z "$use_docker" ]]; then
  use_docker=1
  if [[ "$(uname -s)-$(uname -m)" == "Linux-x86_64" ]]; then
    host_glibc="$(ldd --version 2>/dev/null | head -n 1 | grep -oE '[0-9]+\.[0-9]+$' || true)"
    if [[ -n "$host_glibc" ]] && version_le "$host_glibc" "$MAX_GLIBC"; then
      use_docker=0
    fi
  fi
fi

if [[ "$use_docker" == "0" ]]; then
  echo "building natively (host glibc ${host_glibc} <= ${MAX_GLIBC})"
  cargo build --release --locked -p opentunnel-server --features embed-website
  cp target/release/opentunnel-server "$OUT_ABS"
else
  echo "building in Docker (${RUST_IMAGE}) for glibc <= ${MAX_GLIBC}"
  docker run --rm --platform linux/amd64 \
    -v "$REPO:/src:ro" \
    -v "$(dirname "$OUT_ABS"):/out" \
    -v opentunnel-inferno-cargo-registry:/usr/local/cargo/registry \
    -v opentunnel-inferno-target:/target \
    -e CARGO_TARGET_DIR=/target \
    -e OPENTUNNEL_WEBSITE_DIR=/src/dist/website \
    -w /src \
    "$RUST_IMAGE" \
    bash -euo pipefail -c "
      cargo build --release --locked -p opentunnel-server --features embed-website
      install -m 0755 /target/release/opentunnel-server /out/$(basename "$OUT_ABS")
      chown $(id -u):$(id -g) /out/$(basename "$OUT_ABS")
    "
fi
fi

if [[ "$(uname -s)" == "Linux" ]]; then
  if ! command -v objdump >/dev/null 2>&1; then
    echo "error: objdump is required to verify glibc version of $OUT_ABS" >&2
    rm -f "$OUT_ABS"
    exit 1
  fi
  max_found="$(
    objdump -T "$OUT_ABS" 2>/dev/null \
      | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' \
      | sed 's/^GLIBC_//' \
      | sort -Vu \
      | tail -n 1 || true
  )"
  if [[ -n "$max_found" ]]; then
    if ! version_le "$max_found" "$MAX_GLIBC"; then
      echo "error: $OUT_ABS requires GLIBC_${max_found}, exceeding MAX_GLIBC=${MAX_GLIBC} (Inferno runs Debian 13 / glibc 2.41)" >&2
      objdump -T "$OUT_ABS" | grep -E "GLIBC_${max_found}\b" >&2 || true
      rm -f "$OUT_ABS"
      exit 1
    fi
    echo "glibc check ok: max GLIBC_${max_found} <= ${MAX_GLIBC}"
  else
    echo "glibc check ok: no GLIBC_* versioned symbols"
  fi
fi

"$REPO/scripts/check-ca-roots.sh" "$OUT_ABS"
