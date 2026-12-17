#!/bin/sh
set -eu

cd "$(dirname "$0")/../.."
release="${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release"
output="$release/Mactivity.app"
assets=packaging/macos
version=$(awk -F '"' '
    /^\[/ { package = ($0 == "[package]") }
    package && /^version[[:space:]]*=/ { print $2; exit }
' Cargo.toml)
build=${BUILD_NUMBER:-${GITHUB_RUN_NUMBER:-1}}
identity=${MACTIVITY_CODESIGN_IDENTITY:--}
case "$build" in
    *[!0-9]*) echo "Invalid build number: $build" >&2; exit 1 ;;
esac
test -n "$version"
test -x "$release/mactivity"

sign_bundle() {
    if [ "$identity" = - ]; then
        codesign --force --sign - "$1"
    else
        codesign --force --sign "$identity" --options runtime --timestamp "$1"
    fi
}

# Keep the previous output until the complete replacement is ready.
stage=$(mktemp -d "$release/.mactivity.XXXXXX")
cleanup() {
    if [ -d "$stage/previous" ] && [ ! -e "$output" ]; then
        mv "$stage/previous" "$output" || return 1
    fi
    rm -rf "$stage"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

app="$stage/Mactivity.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$release/mactivity" "$contents/MacOS/mactivity"
iconutil -c icns "$assets/Mactivity.iconset" -o "$contents/Resources/Mactivity.icns"
plist="$contents/Info.plist"
cp "$assets/Info.plist" "$plist"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace CFBundleVersion -string "$build" "$plist"

sparkle_archive=${SPARKLE_ARCHIVE:-}
sparkle_key=${MACTIVITY_SPARKLE_PUBLIC_KEY:-}
sparkle_feed=${MACTIVITY_SPARKLE_FEED_URL:-}
if [ -n "$sparkle_archive$sparkle_key$sparkle_feed" ]; then
    if [ ! -f "$sparkle_archive" ]; then
        echo "Sparkle requires the pinned official archive in SPARKLE_ARCHIVE." >&2
        exit 1
    fi
    sparkle_feed=${sparkle_feed:-$(plutil -extract SUFeedURL raw "$plist")}
    sparkle_key=${sparkle_key:-$(plutil -extract SUPublicEDKey raw "$plist")}
    if ! printf '%s\n' "$sparkle_feed" | LC_ALL=C grep -Eq '^https://[[:alnum:]][[:alnum:].-]*(:[0-9]{1,5})?/[^[:space:]#]+$' ||
        [ "$(printf '%s' "$sparkle_feed" | wc -l | tr -d ' ')" != 0 ]; then
        echo "Sparkle feed must be an HTTPS URL with a path and no credentials or fragment." >&2
        exit 1
    fi
    if [ "${#sparkle_key}" != 44 ] ||
        ! printf '%s\n' "$sparkle_key" | LC_ALL=C grep -Eq '^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$'; then
        echo "Sparkle needs a base64-encoded 32-byte EdDSA public key." >&2
        exit 1
    fi
    sparkle_sha256=34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e
    if [ "$(shasum -a 256 < "$sparkle_archive" | awk '{print $1}')" != "$sparkle_sha256" ]; then
        echo "Sparkle archive must match the pinned official 2.11.0 release." >&2
        exit 1
    fi
    mkdir "$stage/sparkle" "$contents/Frameworks"
    tar -xf "$sparkle_archive" -C "$stage/sparkle" Sparkle.framework LICENSE
    frameworks="$contents/Frameworks"
    ditto "$stage/sparkle/Sparkle.framework" "$frameworks/Sparkle.framework"
    cp "$stage/sparkle/LICENSE" "$contents/Resources/Sparkle-LICENSE.txt"

    app_minos=$(xcrun vtool -arch arm64 -show-build "$release/mactivity" | awk '$1 == "minos" { print $2; exit }')
    sparkle_minos=$(xcrun vtool -arch arm64 -show-build "$frameworks/Sparkle.framework/Sparkle" | awk '$1 == "minos" { print $2; exit }')
    test -n "$app_minos"
    test -n "$sparkle_minos"
    minos=$(awk -v app="$app_minos" -v sparkle="$sparkle_minos" 'BEGIN {
        split(app, a, "."); split(sparkle, s, ".")
        for (i = 1; i <= 3; i++) {
            if (a[i] + 0 != s[i] + 0) { print (a[i] + 0 > s[i] + 0 ? app : sparkle); exit }
        }
        print app
    }')
    xcrun --sdk macosx clang -arch arm64 -mmacosx-version-min="$minos" \
        -fobjc-arc -fvisibility=hidden -Wall -Wextra -Werror -dynamiclib \
        -F "$frameworks" -framework Foundation -framework Sparkle \
        -Wl,-rpath,@loader_path "$assets/sparkle-updater.m" \
        -o "$frameworks/MactivityUpdater.dylib"

    plutil -replace SUFeedURL -string "$sparkle_feed" "$plist"
    plutil -insert LSMinimumSystemVersion -string "$minos" "$plist"
    plutil -replace SUPublicEDKey -string "$sparkle_key" "$plist"
    plutil -insert SUVerifyUpdateBeforeExtraction -bool YES "$plist"
    plutil -insert SURequireSignedFeed -bool YES "$plist"
    plutil -insert SUSignedFeedFailureExpirationInterval -integer 0 "$plist"
    plutil -insert SUAllowsPackageUpdates -bool NO "$plist"

    sparkle="$frameworks/Sparkle.framework/Versions/Current"
    sign_bundle "$sparkle/Autoupdate"
    sign_bundle "$sparkle/Updater.app"
    for service in "$sparkle"/XPCServices/*.xpc; do
        sign_bundle "$service"
    done
    sign_bundle "$sparkle"
    sign_bundle "$frameworks/MactivityUpdater.dylib"
else
    for key in SUFeedURL SUPublicEDKey SUEnableAutomaticChecks SUScheduledCheckInterval; do
        plutil -remove "$key" "$plist"
    done
fi
plutil -lint "$plist"
sign_bundle "$app"
codesign --verify --deep --strict "$app"

if [ -L "$output" ]; then
    echo "Refusing to replace a symlink: $output" >&2
    exit 1
fi
if [ -d "$output" ]; then
    mv "$output" "$stage/previous"
fi
mv "$app" "$output"
printf '%s (version %s, build %s)\n' "$output" "$version" "$build"
