#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
BIN_PATH="$ROOT_DIR/bin/omni-server"
[ -x "$BIN_PATH" ] || BIN_PATH="$ROOT_DIR/omni-server"
[ -x "$BIN_PATH" ] || BIN_PATH="$ROOT_DIR/target/release/omni-server"

if [ ! -x "$BIN_PATH" ]; then
  echo "[ERROR] omni-server binary not found. Run: cargo build --release --workspace"
  exit 1
fi

OS="$(uname -s)"
if [ "$OS" = "Darwin" ]; then
  PLIST="$HOME/Library/LaunchAgents/com.omniagent.daemon.plist"
  mkdir -p "$HOME/Library/LaunchAgents"
  cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.omniagent.daemon</string>
  <key>ProgramArguments</key>
  <array>
    <string>$BIN_PATH</string>
    <string>--workspace</string>
    <string>$HOME</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict>
</plist>
EOF
  launchctl unload "$PLIST" 2>/dev/null || true
  launchctl load "$PLIST"
  echo "[OK] Installed macOS LaunchAgent: $PLIST"
  echo "     Omni Agent daemon is now running at http://127.0.0.1:18790/"
else
  UNIT_DIR="$HOME/.config/systemd/user"
  UNIT_FILE="$UNIT_DIR/omni-agent.service"
  mkdir -p "$UNIT_DIR"
  cat > "$UNIT_FILE" <<EOF
[Unit]
Description=Omni Agent Local Background Daemon
After=network.target

[Service]
ExecStart=$BIN_PATH --workspace $HOME
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF
  systemctl --user daemon-reload
  systemctl --user enable --now omni-agent.service
  echo "[OK] Installed & started Linux systemd user service: $UNIT_FILE"
  echo "     Omni Agent daemon is now running at http://127.0.0.1:18790/"
fi
