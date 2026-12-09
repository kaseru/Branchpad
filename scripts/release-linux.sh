#!/bin/bash
# Build bản release cho Linux, đóng gói thành file nén (binary + file .desktop + icon)
# rồi cài cho người dùng hiện tại (~/.local).
#
#   scripts/release-linux.sh               # build + đóng gói + cài vào ~/.local
#   scripts/release-linux.sh --no-install  # chỉ build + đóng gói: target/release/bundle/branchpad-linux-<arch>.tar.gz
#
# Gói hệ thống cần để build (Ubuntu): pkg-config libwayland-dev libxkbcommon-dev (xem README).
set -euo pipefail

cd "$(dirname "$0")/.."
arch="$(uname -m)"
cargo build --release -p branchpad

out="target/release/bundle"
dir="$out/branchpad-linux-$arch"
rm -rf "$dir"
mkdir -p "$dir"
cp target/release/branchpad "$dir/branchpad"
cp scripts/linux/branchpad.desktop "$dir/branchpad.desktop"
cp assets/icon/icon.png "$dir/branchpad.png"
tar -C "$out" -czf "$dir.tar.gz" "branchpad-linux-$arch"
echo "đã đóng gói: $dir.tar.gz"

if [[ "${1:-}" != "--no-install" ]]; then
    bin="$HOME/.local/bin"
    apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons"
    mkdir -p "$bin" "$apps" "$icons"
    # Chép sang file tạm rồi đổi tên: app đang chạy vẫn giữ bản cũ, không lỗi "Text file busy".
    cp "$dir/branchpad" "$bin/.branchpad.new" && mv -f "$bin/.branchpad.new" "$bin/branchpad"
    cp "$dir/branchpad.png" "$icons/branchpad.png"
    sed -e "s|^Exec=.*|Exec=$bin/branchpad %F|" -e "s|^Icon=.*|Icon=$icons/branchpad.png|" \
        "$dir/branchpad.desktop" > "$apps/branchpad.desktop"
    command -v update-desktop-database >/dev/null && update-desktop-database "$apps" || true
    echo "đã cài: $bin/branchpad (mở từ danh sách ứng dụng: Branchpad)"
fi
