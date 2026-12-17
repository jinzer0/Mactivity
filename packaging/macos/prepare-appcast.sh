#!/bin/sh
set -eu

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

[ "$#" = 7 ] || fail "Usage: prepare-appcast.sh ZIP vX.Y.Z ZIP_SHA256 SPARKLE_ARCHIVE OUTPUT_DIR PREVIOUS_APPCAST REPAIR_LATEST"
zip=$1
tag=$2
expected=$3
sparkle=$4
output=$5
previous=$6
repair=$7
private_key=${SPARKLE_PRIVATE_KEY:-}
unset SPARKLE_PRIVATE_KEY

case "$tag" in *[!v.0-9]*) fail "Invalid release tag." ;; esac
printf '%s' "$tag" | LC_ALL=C grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail "Invalid release tag."
printf '%s' "$expected" | LC_ALL=C grep -Eiq '^[0-9a-f]{64}$' || fail "Invalid ZIP SHA-256."
[ "${#expected}" = 64 ] || fail "Invalid ZIP SHA-256."
expected=$(printf '%s' "$expected" | tr '[:upper:]' '[:lower:]')
version=${tag#v}
filename=Mactivity-"$version"-mac-arm64.zip
[ "$(basename "$zip")" = "$filename" ] || fail "Expected $filename."
[ ! -e "$output" ] || fail "The appcast output path already exists."

digest() {
    shasum -a 256 < "$1" | awk '{print $1}'
}

[ "$(digest "$zip")" = "$expected" ] || fail "The draft ZIP does not match the supplied SHA-256."
[ "$(digest "$sparkle")" = 34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e ] ||
    fail "Sparkle archive does not match the pinned official 2.11.0 release."

stage=$(mktemp -d "${TMPDIR:-/tmp}/mactivity-appcast.XXXXXX")
trap 'rm -rf "$stage"' EXIT
trap 'exit 1' HUP INT TERM
ditto -x -k "$zip" "$stage/unpacked"
app="$stage/unpacked/Mactivity.app"
plist="$app/Contents/Info.plist"
template="$(dirname "$0")/Info.plist"
read_plist() {
    plutil -extract "$1" raw -o - "$2"
}

[ "$(read_plist CFBundleShortVersionString "$plist")" = "$version" ] || fail "Bundle version does not match the tag."
build=$(read_plist CFBundleVersion "$plist")
case "$build" in ''|0*|*[!0-9]*) fail "Invalid bundle build number." ;; esac
case "$repair" in true|false) ;; *) fail "Invalid repair mode." ;; esac
if [ -n "$previous" ]; then
    versions='/rss/channel/item/*[local-name()="version"]'
    count=$(xmllint --nonet --xpath "count($versions)" "$previous")
    items=$(xmllint --nonet --xpath 'count(/rss/channel/item)' "$previous")
    [ "$count" -gt 0 ] && [ "$items" -eq "$count" ] || fail "The previous appcast must have one build number per item."
    [ "$(xmllint --nonet --xpath "count($versions[not(number(.) = number(.))])" "$previous")" = 0 ] ||
        fail "The previous appcast contains non-numeric build numbers."
    if [ "$repair" = true ]; then
        [ "$(xmllint --nonet --xpath "count($versions[.='$build'])" "$previous")" = 1 ] ||
            fail "Repair must use a build already in the previous appcast."
    else
        [ "$(xmllint --nonet --xpath "count($versions[number(.) >= $build])" "$previous")" = 0 ] ||
            fail "The new build number must be higher than all previous build numbers."
    fi
elif [ "$repair" = true ]; then
    fail "Repair requires the previous appcast."
fi
for key in CFBundleIdentifier SUFeedURL SUPublicEDKey; do
    [ "$(read_plist "$key" "$plist")" = "$(read_plist "$key" "$template")" ] ||
        fail "The release has a different $key than the packaging template."
done
[ "$(read_plist SURequireSignedFeed "$plist")" = true ] || fail "The bundle does not require signed feeds."
[ "$(read_plist SUVerifyUpdateBeforeExtraction "$plist")" = true ] || fail "The bundle does not verify signatures before extracting updates."
[ "$(lipo -archs "$app/Contents/MacOS/mactivity")" = arm64 ] || fail "Expected the arm64-only executable."
test -f "$app/Contents/Frameworks/MactivityUpdater.dylib"
test -f "$app/Contents/Frameworks/Sparkle.framework/Sparkle"
codesign --verify --deep --strict "$app"
codesign -dv --verbose=4 "$app" 2>"$stage/signature"
grep -q '^TeamIdentifier=397452Z366$' "$stage/signature" || fail "Unexpected Developer ID team."
grep -q '^Authority=Developer ID Application:' "$stage/signature" || fail "Expected a Developer ID Application signature."
grep -q '^CodeDirectory .*runtime' "$stage/signature" || fail "The bundle is missing Hardened Runtime."
xcrun stapler validate "$app"
spctl --assess --type execute -v "$app"

tar -xf "$sparkle" -C "$stage" ./bin/generate_appcast
mkdir "$stage/updates"
cp "$zip" "$stage/updates/$filename"
if [ -n "$previous" ]; then
    cp "$previous" "$stage/updates/appcast.xml"
fi
prefix="https://github.com/jinzer0/Mactivity/releases/download/$tag/"
test -n "$private_key" || fail "SPARKLE_PRIVATE_KEY is not available."
printf '%s\n' "$private_key" |
    "$stage/bin/generate_appcast" \
        --ed-key-file - --maximum-versions 0 --maximum-deltas 0 \
        --download-url-prefix "$prefix" "$stage/updates"

appcast="$stage/updates/appcast.xml"
unset private_key
[ -s "$appcast" ] || fail "Sparkle did not produce appcast.xml."
mkdir "$output"
cp "$appcast" "$output/appcast.xml"
printf '%s  %s\n%s  appcast.xml\n' "$expected" "$filename" "$(digest "$appcast")" > "$output/SHA256SUMS"
