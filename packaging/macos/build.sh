#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../.."

if [[ $(uname -s) != Darwin ]]; then
    echo "Для сборки требуются macOS и Xcode." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=12.0
if ! command -v qmake >/dev/null || [[ $(qmake -query QT_VERSION) != 6.9.* ]]; then
    echo "Добавьте каталог bin из Qt 6.9 в начало PATH." >&2
    exit 1
fi
QMAKE=$(command -v qmake)
export QMAKE
gst=${GSTREAMER_ROOT:-/Library/Frameworks/GStreamer.framework/Versions/1.0}
export PKG_CONFIG_PATH="$gst/lib/pkgconfig:$gst/share/pkgconfig"
export PKG_CONFIG_ALLOW_CROSS=1
pkg-config --atleast-version=1.28 gstreamer-webrtc-1.0
target=x86_64-apple-darwin
export CARGO_TARGET_DIR="$PWD/target"
cargo_args=(--locked --release --target "$target")
cargo build "${cargo_args[@]}"

work=$(mktemp -d "$CARGO_TARGET_DIR/monterey.XXXXXXXX")
app="$work/image/Jitsi Native.app"
contents="$app/Contents"
bin="$contents/MacOS/jitsi-native"
bundle="$contents/Resources/gstreamer"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp packaging/macos/Info.plist "$contents"
cp "$CARGO_TARGET_DIR/$target/release/jitsi-native" "$bin"
version=$(DYLD_FRAMEWORK_PATH="$(qmake -query QT_INSTALL_LIBS)" DYLD_LIBRARY_PATH="$gst/lib" "$bin" --version)
base=${version%%[-+]*}
plutil -insert CFBundleShortVersionString -string "$base" "$contents/Info.plist"
plutil -insert CFBundleVersion -string "${GITHUB_RUN_NUMBER:-1}" "$contents/Info.plist"
plutil -lint "$contents/Info.plist"
cp LICENSE NOTICE "$contents/Resources/"
cp sounds/LICENSE "$contents/Resources/jitsi-meet-LICENSE"
cp emoji/LICENSE "$contents/Resources/unicode-LICENSE"

# Compile while deploying Qt, but run tests only against the signed bundle
echo "[$(date -u +%T)] Compiling microphone tests"
cargo test "${cargo_args[@]}" --no-run &
test_build=$!
trap 'wait' EXIT

# Keep macdeployqt from processing every GStreamer plugin as a Qt dependency.
echo "[$(date -u +%T)] Deploying Qt"
if otool -l "$bin" | grep -F "path $gst/lib (offset " >/dev/null; then
    install_name_tool -delete_rpath "$gst/lib" "$bin"
fi
plugins=$(qmake -query QT_INSTALL_PLUGINS)
mkdir -p "$contents/PlugIns/imageformats"
cp "$plugins/imageformats/libqsvg.dylib" "$contents/PlugIns/imageformats/"
macdeployqt "$app" -qmldir="$PWD/qml" -no-strip -verbose=2

# QGuiApplication uses Qt Quick. The macOS style also imports Fusion and iOS.impl.
mv "$contents"/Frameworks/Qt{Widgets,Sql,QmlLocalStorage}.framework \
    "$contents"/PlugIns/{styles,sqldrivers,quick/libqmllocalstorageplugin.dylib} \
    "$contents/Resources/qml/QtQuick/LocalStorage" "$work/"
mv "$contents"/Frameworks/QtQuickControls2{FluentWinUI3,Imagine,Material,Universal}*.framework \
    "$contents"/PlugIns/quick/libqtquickcontrols2{fluentwinui3,imagine,material,universal}style*plugin.dylib \
    "$contents"/Resources/qml/QtQuick/Controls/{FluentWinUI3,Imagine,Material,Universal} \
    "$contents"/Resources/qml/QtQuick/Dialogs/quickimpl/qml/+{Imagine,Material,Universal} "$work/"

# Qt uses AVFoundation for camera previews. Calls keep GStreamer's own FFmpeg.
media_plugins="$contents/PlugIns/multimedia"
test -f "$media_plugins/libdarwinmediaplugin.dylib"
if [[ -f "$media_plugins/libffmpegmediaplugin.dylib" ]]; then
    mv "$media_plugins/libffmpegmediaplugin.dylib" \
        "$contents"/Frameworks/lib{avcodec,avformat,avutil,swresample,swscale}.*.dylib "$work/"
fi

echo "[$(date -u +%T)] Bundling GStreamer"
bash packaging/macos/bundle-gstreamer.sh "$gst" "$contents"
if [[ -d "$gst/share/licenses" ]]; then
    ditto "$gst/share/licenses" "$bundle/licenses"
fi

# Thin both universal SDKs before signing, leaving the cached SDKs intact.
echo "[$(date -u +%T)] Keeping only Intel binaries"
mv "$app" "$work/universal.app"
ditto --arch x86_64 "$work/universal.app" "$app"
echo "[$(date -u +%T)] Checking Monterey compatibility"
lipo "$bin" -verify_arch x86_64
otool -arch x86_64 -l "$bin" | awk '$1 == "minos" && $2 ~ /^12\.0(\.0)?$/ { ok=1 } END { exit !ok }'
find "$contents" -type f \( -name '*.dylib' -o -name '*.so' -o -name gst-plugin-scanner \
    -o \( -name 'Qt*' ! -name '*.*' \) \) \
    -exec otool -arch all -hvl {} + | awk '
    /:$/ { file=$0 }
    $1 == "MH_MAGIC_64" && toupper($2) != "X86_64" {
        print file, "unexpected architecture", $2; failed=1
    }
    $1 == "minos" && $2 + 0 >= 12 && $2 !~ /^12\.0(\.0)?$/ {
        print file, "requires macOS", $2; failed=1
    }
    END { exit failed }'
echo "[$(date -u +%T)] Signing the app"
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

# The signed app is read-only from here, so compress it while running checks.
echo "[$(date -u +%T)] Creating the disk image"
ln -s /Applications "$work/image/Applications"
dmg=Jitsi-Native-Monterey-x86_64.dmg
(
    args=(-volname "Jitsi Native" -srcfolder "$work/image" -fs HFS+ -format ULMO)
    LC_ALL=C hdiutil create "${args[@]}" "$work/$dmg" 2>&1 | tee "$work/create.log" && exit 0
    status=$?
    # A busy temporary volume makes hdiutil create return 1, not EBUSY.
    grep -Fq "Resource busy" "$work/create.log" || exit "$status"
    sleep 2
    hdiutil create -ov "${args[@]}" "$work/$dmg"
) &
image_build=$!

# Ignore Qt and GStreamer search paths inherited from the build environment
echo "[$(date -u +%T)] Checking plugins and startup"
nm -U "$bin" >"$work/symbols"
for permission in Microphone Camera; do
    grep -F "qt_static_plugin_QDarwin${permission}PermissionPlugin" "$work/symbols"
    grep -F "_QDarwin${permission}PermissionRequest" "$work/symbols"
done
mkdir "$work/home"
[[ $(env -i HOME="$work/home" PATH=/usr/bin:/bin "$bin" --version) == "$version" ]]
echo "[$(date -u +%T)] Checking Qt camera preview"
clang++ -std=c++17 -arch x86_64 -F"$(qmake -query QT_INSTALL_LIBS)" \
    -framework QtCore -framework QtGui -framework QtMultimedia \
    -Wl,-rpath,"$contents/Frameworks" tests/macos-preview.cpp -o "$work/preview"
env -i HOME="$work/home" PATH=/usr/bin:/bin QT_PLUGIN_PATH="$contents/PlugIns" \
    DYLD_PRINT_LIBRARIES=1 "$work/preview" "$contents/PlugIns" >"$work/preview.log" 2>&1 || {
    cat "$work/preview.log" >&2
    exit 1
}
grep -F '/Jitsi Native.app/Contents/PlugIns/multimedia/libdarwinmediaplugin.dylib' "$work/preview.log"
if [[ -n ${GITHUB_OUTPUT:-} ]]; then
    echo "version=$version" >> "$GITHUB_OUTPUT"
fi
# The inspector must match the plugin architecture even on an Apple Silicon host.
ditto --arch x86_64 "$gst/bin/gst-inspect-1.0" "$work/gst-inspect-1.0"
for element in appsrc appsink clocksync webrtcbin nicesrc dtlssrtpenc srtpenc sctpenc \
    rtpbin rtpfunnel rtpredenc rtprtxreceive rtpulpfecdec \
    osxaudiosrc osxaudiosink audiomixer audioconvert audioresample volume opusenc opusdec \
    audiobuffersplit webrtcdsp webrtcechoprobe wavparse audiotestsrc \
    avfvideosrc videoconvertscale videorate videotestsrc vp8enc vp8dec vp9enc vp9dec \
    x264enc openh264enc h264parse avdec_h264 h265parse avdec_h265; do
    if ! env -i HOME="$work/home" PATH=/usr/bin:/bin GST_REGISTRY="$work/plugins.bin" \
        DYLD_LIBRARY_PATH="$bundle/lib" \
        GST_PLUGIN_SYSTEM_PATH="$bundle/lib/gstreamer-1.0" \
        GST_PLUGIN_SCANNER="$bundle/libexec/gstreamer-1.0/gst-plugin-scanner" \
        "$work/gst-inspect-1.0" --exists "$element"; then
        echo "Не найден элемент GStreamer: $element" >&2
        exit 1
    fi
done
wait "$test_build"
echo "[$(date -u +%T)] Testing echo cancellation with bundled plugins"
DYLD_LIBRARY_PATH="$bundle/lib" DYLD_FRAMEWORK_PATH="$contents/Frameworks" \
    GST_REGISTRY_1_0="$work/test-plugins.bin" GST_PLUGIN_PATH_1_0="" \
    GST_PLUGIN_SYSTEM_PATH_1_0="$bundle/lib/gstreamer-1.0" \
    GST_PLUGIN_SCANNER_1_0="$bundle/libexec/gstreamer-1.0/gst-plugin-scanner" \
    cargo test "${cargo_args[@]}" media::tests::microphone_ -- \
        --include-ignored --test-threads=1 --nocapture &
test_run=$!
env -i HOME="$work/home" PATH=/usr/bin:/bin DYLD_PRINT_LIBRARIES=1 \
    "$bin" >"$work/startup.log" 2>&1 &
pid=$!
sleep 8
if ! kill "$pid" 2>/dev/null; then
    cat "$work/startup.log" >&2
    exit 1
fi
wait "$pid" || [[ $? == 143 ]]
grep -F '/Jitsi Native.app/Contents/Frameworks/QtCore.framework/' "$work/startup.log"
grep -F '/Jitsi Native.app/Contents/Frameworks/QtQuickControls2MacOSStyleImpl.framework/' "$work/startup.log"
grep -F '/Jitsi Native.app/Contents/Resources/gstreamer/lib/libgstreamer' "$work/startup.log"

wait "$image_build"
du -sk "$bundle" "$app"
stat -f '%N: %z bytes' "$work/$dmg"
hdiutil verify "$work/$dmg"
echo "[$(date -u +%T)] Checking the mounted disk image"
(
    mountpoint="$work/mounted"
    detach_test_image() {
        local status disk
        hdiutil detach "$mountpoint" && return 0
        status=$?
        [[ $status == 16 ]] || return "$status"
        # EBUSY can leave the image attached after its volume has unmounted.
        disk=$(plutil -extract system-entities.0.dev-entry raw "$work/mount.plist")
        hdiutil detach -force "$disk"
    }
    mkdir "$mountpoint"
    hdiutil attach -readonly -nobrowse -mountpoint "$mountpoint" -plist "$work/$dmg" >"$work/mount.plist"
    trap detach_test_image EXIT
    installed="$mountpoint/Jitsi Native.app"
    codesign --verify --deep --strict "$installed"
    [[ $(env -i HOME="$work/home" PATH=/usr/bin:/bin "$installed/Contents/MacOS/jitsi-native" --version) == "$version" ]]
)
wait "$test_run"
mv "$work/$dmg" "target/$dmg"
printf 'Приложение %s\nОбраз %s\n' "$app" "$PWD/target/$dmg"
