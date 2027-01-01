#!/bin/bash
set -euo pipefail
gst=$1
contents=$2
bundle="$contents/Resources/gstreamer"
plugins="$bundle/lib/gstreamer-1.0"
scanner=libexec/gstreamer-1.0/gst-plugin-scanner
mkdir -p "$plugins" "$bundle/libexec/gstreamer-1.0"
cp "$gst/$scanner" "$bundle/$scanner"

# GStreamer loads these at runtime, so the linker cannot discover them.
modules=(
    coreelements app typefindfunctions
    webrtc nice dtls srtp sctp rtp rtpmanager
    osxaudio audioconvert audioresample audiomixer volume opus wavparse
    audiobuffersplit webrtcdsp audiotestsrc
    applemedia videoconvertscale videorate videoparsersbad videotestsrc
    vpx x264 openh264 libav
)
set --
for module in "${modules[@]}"; do
    set -- "$@" "$gst/lib/gstreamer-1.0/libgst$module.dylib"
done
cp "$@" "$plugins/"

# Follow the SDK's versioned install names, including indirect dependencies.
set -- "$@" "$contents/MacOS/jitsi-native" "$bundle/$scanner"
while true; do
    deps=$(otool -arch x86_64 -L "$@" |
        awk '$1 ~ /^@rpath\/[^/]+\.dylib$/ { print $1 }' | sort -u)
    set --
    while IFS= read -r path; do
        lib=${path#@rpath/}
        # otool -L also lists each dylib's own install name.
        [[ -z "$lib" || -f "$bundle/lib/$lib" || -f "$plugins/$lib" ]] && continue
        set -- "$@" "$gst/lib/$lib"
    done <<< "$deps"
    [[ $# -gt 0 ]] || break
    cp -L "$@" "$bundle/lib/"
done
