#!/bin/sh
set -eu
cd "$(dirname "$0")"

if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "$1" != --apple-emoji ]; }; then
    echo "Использование: ./install.sh [--apple-emoji]" >&2
    exit 2
fi

bin="$HOME/.local/bin/jitsi-native"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
if [ ! -x target/release/jitsi-native ]; then
    cargo build --release --locked
fi

if [ "${1:-}" = --apple-emoji ]; then
    font="$data/jitsi-native/AppleColorEmoji.ttf"
    digest=e37c7af6265ac4a0af6d57bc65e86109a776d9966e8343334557f63da482516f
    if [ ! -f "$font" ] || ! printf '%s  %s\n' "$digest" "$font" | sha256sum --check --status; then
        mkdir -p "$data/jitsi-native"
        download=$(mktemp "$font.XXXXXXXX")
        printf '%s\n' 'Загрузка Apple Color Emoji для Jitsi Native (111 МБ)'
        curl --fail --location --proto '=https' --retry 2 --connect-timeout 15 --remove-on-error \
            --output "$download" \
            https://github.com/samuelngs/apple-emoji-ttf/releases/download/macos-26-20260722-484daf4e/AppleColorEmoji-Linux.ttf
        printf '%s  %s\n' "$digest" "$download" | sha256sum --check
        mv -f -- "$download" "$font"
    fi
    printf 'Apple Color Emoji: %s\n' "$font"
fi

install -Dm755 target/release/jitsi-native "$bin"
install -Dm644 packaging/jitsi-native.svg "$data/icons/hicolor/scalable/apps/jitsi-native.svg"
install -Dm644 LICENSE "$data/licenses/jitsi-native/LICENSE"
install -Dm644 NOTICE "$data/licenses/jitsi-native/NOTICE"
install -Dm644 sounds/LICENSE "$data/licenses/jitsi-native/jitsi-meet-LICENSE"
install -Dm644 emoji/LICENSE "$data/licenses/jitsi-native/unicode-LICENSE"
desktop-file-install --dir="$data/applications" --set-key=Exec --set-value="\"$bin\"" packaging/jitsi-native.desktop
printf 'Установлено в %s\n' "$bin"
