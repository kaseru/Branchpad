#!/bin/bash
# Build bản CPUI (release) và đóng gói thành "Branchpad CPUI.app" trong target/release.
# Không cài vào /Applications và không đụng bản GPUI (bundle id riêng). Xem plans/CPUI_MIGRATION_PLAN.md.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -p branchpad-cpui
APP="target/release/Branchpad CPUI.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/branchpad-cpui "$APP/Contents/MacOS/branchpad-cpui"
cp assets/icon/icon.icns "$APP/Contents/Resources/icon.icns"
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Branchpad CPUI</string>
  <key>CFBundleDisplayName</key><string>Branchpad CPUI</string>
  <key>CFBundleIdentifier</key><string>vn.kaseru.branchpad-cpui</string>
  <key>CFBundleExecutable</key><string>branchpad-cpui</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$APP" >/dev/null 2>&1 || echo "codesign ad-hoc failed (app still runs locally)"
du -sh "$APP"
echo "Built: $APP"
