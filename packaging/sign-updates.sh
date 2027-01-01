#!/bin/bash
set +x
set -euo pipefail
tag=$1
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-dev\.[0-9]+)?$ ]]
: "${JITSI_UPDATE_SIGNING_KEY:?Set the ML-DSA-65 signing key in Actions secrets}"
public="$(dirname "$0")/update-key.b64"
linux=Jitsi-Native-Linux-x86_64.tar.gz
mac=Jitsi-Native-Monterey-x86_64.dmg
manifest=update-v1.json

entry() {
    local sum
    sum=$(sha512sum "$1")
    printf '"%s":{"bytes":%d,"sha512":"%s"}' "$1" "$(wc -c < "$1")" "${sum%% *}"
}
{
    printf '{"product":"jitsi-native","tag":"%s","files":{' "$tag"
    entry "$linux"
    printf ','
    entry "$mac"
    printf '}}\n'
} > "$manifest"
openssl pkeyutl -sign -rawin -inkey /dev/stdin -in "$manifest" -out update-v1.sig <<< "$JITSI_UPDATE_SIGNING_KEY"
unset JITSI_UPDATE_SIGNING_KEY
[[ $(wc -c < update-v1.sig) == 3309 ]]
openssl base64 -d -A -in "$public" | openssl pkeyutl -verify -rawin -pubin -keyform DER \
    -inkey /dev/stdin -in "$manifest" -sigfile update-v1.sig
