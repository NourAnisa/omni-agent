#!/usr/bin/env bash
# Omni Agent — 1-Command Installer for macOS (Apple Silicon / Intel) & Linux (x64 / ARM64)
set -euo pipefail

echo "=============================================="
echo "  Omni Agent — macOS & Linux Quick Installer"
echo "=============================================="

INSTALL_DIR="${HOME}/.local/share/omni-agent"
BIN_DIR="${HOME}/.local/bin"
mkdir -p "${BIN_DIR}"

if ! command -v git >/dev/null 2>&1; then
  echo "Error: git is required. Please install git first."
  exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "Installing Rust toolchain (rustup)..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  source "${HOME}/.cargo/env"
fi

if [ -d "${INSTALL_DIR}/.git" ]; then
  echo "Updating existing Omni Agent source..."
  git -C "${INSTALL_DIR}" pull --ff-only origin main
else
  echo "Cloning Omni Agent..."
  git clone --depth 1 https://github.com/NourAnisa/omni-agent.git "${INSTALL_DIR}"
fi

echo "Building lightweight stripped release binaries (omni-desktop & omni)..."
cd "${INSTALL_DIR}"
cargo build --release -p agent-server --bin omni-desktop -p agent-cli --bin omni
cp -f target/release/omni-desktop "${BIN_DIR}/omni-desktop"
cp -f target/release/omni "${BIN_DIR}/omni"
chmod +x "${BIN_DIR}/omni-desktop" "${BIN_DIR}/omni"
cargo clean

OS="$(uname -s)"
if [ "${OS}" = "Linux" ]; then
  APP_DIR="${HOME}/.local/share/applications"
  mkdir -p "${APP_DIR}"
  cat > "${APP_DIR}/omni-agent.desktop" <<EOF
[Desktop Entry]
Name=Omni Agent
Comment=Unified Rust Autonomous AI Agent
Exec=${BIN_DIR}/omni-desktop
Icon=${INSTALL_DIR}/assets/icon_64.png
Terminal=false
Type=Application
Categories=Development;Utility;
EOF
  echo "Created Linux desktop launcher: ${APP_DIR}/omni-agent.desktop"
elif [ "${OS}" = "Darwin" ]; then
  APP_BUNDLE="${HOME}/Applications/Omni Agent.app"
  mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"
  cat > "${APP_BUNDLE}/Contents/MacOS/OmniAgent" <<EOF
#!/usr/bin/env bash
exec "${BIN_DIR}/omni-desktop"
EOF
  chmod +x "${APP_BUNDLE}/Contents/MacOS/OmniAgent"
  cp -f "${INSTALL_DIR}/assets/icon_64.png" "${APP_BUNDLE}/Contents/Resources/icon.png"
  cat > "${APP_BUNDLE}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Omni Agent</string>
  <key>CFBundleExecutable</key><string>OmniAgent</string>
  <key>CFBundleIdentifier</key><string>dev.nouranisa.omni-agent</string>
  <key>CFBundleVersion</key><string>1.6.0</string>
</dict></plist>
EOF
  echo "Created macOS App Bundle: ${APP_BUNDLE}"
fi

echo ""
echo "Done! Add ${BIN_DIR} to your PATH if needed, then run:"
echo "  omni-desktop"
