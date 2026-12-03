#!/bin/sh
set -eu

input=$1
output=$2
: "${BRAHMIN_AUTHENTICODE_P12:?Set the path to the Authenticode PKCS#12 file.}"
: "${BRAHMIN_AUTHENTICODE_PASSWORD_FILE:?Set the path to the PKCS#12 password file.}"
: "${BRAHMIN_AUTHENTICODE_TIMESTAMP_URL:?Set the RFC 3161 timestamp URL.}"

signer=${OSSLSIGNCODE:-osslsigncode}
command -v "$signer" >/dev/null || {
    echo 'Install osslsigncode to sign the Windows pack installer.' >&2
    exit 1
}

destination=$(dirname "$output")
mkdir -p "$destination"
stage=$(mktemp -d "$destination/.signing.XXXXXXXX")
trap 'rm -f "$stage/installer.exe"; rmdir "$stage"' EXIT
trap 'exit 1' HUP INT TERM

"$signer" sign -pkcs12 "$BRAHMIN_AUTHENTICODE_P12" \
    -readpass "$BRAHMIN_AUTHENTICODE_PASSWORD_FILE" \
    -h sha256 -n 'B for Brahmin Pack Installer' \
    -ts "$BRAHMIN_AUTHENTICODE_TIMESTAMP_URL" -in "$input" -out "$stage/installer.exe"

set -- verify -in "$stage/installer.exe"
if [ -n "${BRAHMIN_AUTHENTICODE_CA_FILE:-}" ]; then
    set -- "$@" -CAfile "$BRAHMIN_AUTHENTICODE_CA_FILE"
fi
if [ -n "${BRAHMIN_AUTHENTICODE_TSA_CA_FILE:-}" ]; then
    set -- "$@" -TSA-CAfile "$BRAHMIN_AUTHENTICODE_TSA_CA_FILE"
fi
"$signer" "$@"
mv -f "$stage/installer.exe" "$output"
