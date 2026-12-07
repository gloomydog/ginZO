#!/bin/sh
# ginZO をデスクトップ（アプリ一覧・ドック）に登録する。
# ビルド済みの実行ファイルを ~/.local/bin に、アイコンと .desktop を ~/.local/share に置く。
# 取り消し: ./install-desktop.sh --uninstall
set -eu
cd "$(dirname "$0")"
BIN="$HOME/.local/bin"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
ICONS="$DATA/icons/hicolor"

remove() {
    # $1: 実行ファイル・アイコンの名前
    rm -f "$BIN/$1" "$DATA/applications/$1.desktop"
    for s in 64 128 256 512 1024; do rm -f "$ICONS/${s}x${s}/apps/$1.png"; done
}

# 改名前（matrix-gui）の登録は消しておく（データは ginZO の初回起動時に移る）
remove matrix-gui

if [ "${1:-}" = "--uninstall" ]; then
    remove ginzo
    echo "Removed."
    exit 0
fi

cargo build --release
install -Dm755 target/release/ginzo "$BIN/ginzo"
for s in 64 128 256 512; do
    if command -v magick >/dev/null 2>&1; then
        mkdir -p "$ICONS/${s}x${s}/apps"
        magick assets/icon-1024.png -filter Lanczos -resize "${s}x${s}" -strip "$ICONS/${s}x${s}/apps/ginzo.png"
    fi
done
install -Dm644 assets/icon-1024.png "$ICONS/1024x1024/apps/ginzo.png"
# Exec を絶対パスにする（~/.local/bin が PATH に無い環境向け）
tmp=$(mktemp)
sed "s|^Exec=.*|Exec=$BIN/ginzo|" assets/ginzo.desktop > "$tmp"
install -Dm644 "$tmp" "$DATA/applications/ginzo.desktop"
rm -f "$tmp"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DATA/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$ICONS" 2>/dev/null || true
echo "Installed. ginZO should now appear in your application menu."
