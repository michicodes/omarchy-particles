#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
PLUGIN_DIR="${HOME}/.config/omarchy/plugins/particles.network"
CONFIG_DIR="${HOME}/.config/omarchy-particles"

if [[ ! -x "${REPO_DIR}/target/release/omarchy-particles" ]]; then
  echo "Building omarchy-particles (release)..."
  (cd "${REPO_DIR}" && cargo build --release)
fi

echo "Installing binary to ${BIN_DIR}/omarchy-particles"
install -Dm755 "${REPO_DIR}/target/release/omarchy-particles" "${BIN_DIR}/omarchy-particles"

echo "Installing Omarchy plugin to ${PLUGIN_DIR}"
mkdir -p "${PLUGIN_DIR}"
install -m644 "${REPO_DIR}/plugin/manifest.json" "${PLUGIN_DIR}/manifest.json"
install -m644 "${REPO_DIR}/plugin/Service.qml" "${PLUGIN_DIR}/Service.qml"

if [[ ! -f "${CONFIG_DIR}/config.toml" ]]; then
  echo "Writing default config to ${CONFIG_DIR}/config.toml"
  mkdir -p "${CONFIG_DIR}"
  install -m644 "${REPO_DIR}/config.example.toml" "${CONFIG_DIR}/config.toml"
else
  echo "Keeping existing config at ${CONFIG_DIR}/config.toml"
fi

if command -v omarchy-shell >/dev/null 2>&1; then
  echo "Reloading Omarchy shell plugins..."
  omarchy-shell shell reloadPlugins >/dev/null 2>&1 || true
fi

echo "Done! Try: omarchy-shell particles.network show"
