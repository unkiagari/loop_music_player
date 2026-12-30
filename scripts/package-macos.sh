#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(awk -F'"' '/^version *=/ {print $2; exit}' Cargo.toml)
out=${CARGO_TARGET_DIR:-target}/release
app="$out/LoopMusicPlayer.app"
zip="$out/LoopMusicPlayer_${version}_macos_arm64.zip"

[[ $(rustc -vV | awk '/^host:/ {print $2}') == aarch64-apple-darwin ]] || {
    echo "Use native Apple Silicon Rust" >&2
    exit 1
}
cargo build --release --locked
tmp=$(mktemp -d "$out/package.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
contents="$tmp/LoopMusicPlayer.app/Contents"
icons="$tmp/agari.iconset"
mkdir -p "$contents/MacOS" "$contents/Resources" "$icons"
install -m755 "$out/loop_music_player" "$contents/MacOS/LoopMusicPlayer"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        px=$((size * scale))
        suffix=""
        if ((scale == 2)); then suffix="@2x"; fi
        src=assets/agari.svg
        if ((px == 256)); then src=assets/agari.png; fi
        sips -s format png -z "$px" "$px" "$src" \
            --out "$icons/icon_${size}x${size}${suffix}.png" >/dev/null
    done
done
iconutil -c icns "$icons" -o "$contents/Resources/agari.icns"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.loopmusicplayer.LoopMusicPlayer</string>
<key>CFBundleExecutable</key><string>LoopMusicPlayer</string>
<key>CFBundleName</key><string>LoopMusicPlayer</string>
<key>CFBundleIconFile</key><string>agari.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$tmp/LoopMusicPlayer.app"
rm -rf "$app"
mv "$tmp/LoopMusicPlayer.app" "$app"
codesign --verify --strict "$app"
ditto -c -k --norsrc --keepParent "$app" "$zip"
echo "$app"
echo "$zip"
