#!/usr/bin/env bash
set -euo pipefail

# Bypass rsproxy.cn both for new toolchain syncs and for preinstalled
# container toolchains whose cached multirust-channel-manifest.toml bakes in
# mirror URLs.
export RUSTUP_DIST_SERVER="https://static.rust-lang.org"
export RUSTUP_UPDATE_ROOT="https://static.rust-lang.org/rustup"

if [ -z "${HTTPS_PROXY:-}${https_proxy:-}${ALL_PROXY:-}${all_proxy:-}" ] && [ -n "${OUTBOUND_PROXY:-}" ]; then
  export HTTPS_PROXY="$OUTBOUND_PROXY"
  export ALL_PROXY="$OUTBOUND_PROXY"
fi

rustup_home="${RUSTUP_HOME:-/usr/local/rustup}"
if [ -d "$rustup_home/toolchains" ]; then
  for manifest in "$rustup_home"/toolchains/*/lib/rustlib/multirust-channel-manifest.toml; do
    if [ -f "$manifest" ]; then
      sed -i.bak -E 's|https?://rsproxy\.cn/|https://static.rust-lang.org/|g' "$manifest"
      rm -f "${manifest}.bak"
    fi
  done
fi

exec rustup "$@"
