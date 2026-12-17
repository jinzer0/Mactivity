#!/bin/sh
set -eu
umask 077

cd "$(dirname "$0")/../.."
if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ]; then
    echo 'Run only on a disposable GitHub-hosted Actions runner.' >&2
    exit 1
fi
: "${RUNNER_TEMP:?Missing Actions temporary directory}"
: "${BUILD_NUMBER:?Missing build number}"
: "${APPLE_CERTIFICATE_P12_BASE64:?Missing Developer ID certificate}"
: "${APPLE_CERTIFICATE_PASSWORD:?Missing certificate password}"
: "${APPLE_NOTARY_KEY_BASE64:?Missing notarization key}"
: "${APPLE_NOTARY_KEY_ID:?Missing notarization key ID}"
: "${APPLE_NOTARY_ISSUER_ID:?Missing notarization issuer ID}"

out="$RUNNER_TEMP/mactivity-dist"
[ ! -e "$out" ]
stage=$(mktemp -d "$RUNNER_TEMP/mactivity-signing.XXXXXX")
keychain="$stage/signing.keychain-db"
cleanup() {
    security delete-keychain "$keychain" >/dev/null 2>&1 || :
    rm -rf "$stage"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

printf '%s' "$APPLE_CERTIFICATE_P12_BASE64" | base64 -D > "$stage/certificate.p12"
printf '%s' "$APPLE_NOTARY_KEY_BASE64" | base64 -D > "$stage/notary.p8"
unset APPLE_CERTIFICATE_P12_BASE64 APPLE_NOTARY_KEY_BASE64
keychain_password=$(openssl rand -hex 32)
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
# The job runs on a disposable hosted runner; make this the only user keychain.
security list-keychains -d user -s "$keychain"
security import "$stage/certificate.p12" -k "$keychain" -f pkcs12 \
    -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
unset APPLE_CERTIFICATE_PASSWORD
rm "$stage/certificate.p12"
security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$keychain" >/dev/null
unset keychain_password
identity=$(security find-identity -v -p codesigning "$keychain" |
    awk '/"Developer ID Application: .+ \(397452Z366\)"/ { print $2 }')
case "$identity" in
    ''|*[!0-9A-Fa-f]*) echo 'Expected one Developer ID Application identity for team 397452Z366.' >&2; exit 1 ;;
esac

SPARKLE_ARCHIVE="$RUNNER_TEMP/Sparkle-2.11.0.tar.xz" \
    MACTIVITY_CODESIGN_IDENTITY="$identity" \
    sh packaging/macos/build-app.sh
app="${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/Mactivity.app"
version=$(plutil -extract CFBundleShortVersionString raw -o - "$app/Contents/Info.plist")
case "$version" in ''|*[!0-9.]*) echo 'Expected a numeric release version.' >&2; exit 1 ;; esac
filename="Mactivity-$version-mac-arm64"

ditto -c -k --sequesterRsrc --keepParent "$app" "$stage/submission.zip"
xcrun notarytool submit "$stage/submission.zip" \
    --key "$stage/notary.p8" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER_ID" \
    --wait --timeout 25m --output-format json > "$stage/notarization.json"
status=$(plutil -extract status raw -o - "$stage/notarization.json")
if [ "$status" != Accepted ]; then
    printf 'Apple notarization status: %s (submission %s)\n' \
        "$status" "$(plutil -extract id raw -o - "$stage/notarization.json")" >&2
    exit 1
fi
xcrun stapler staple "$app"

mkdir "$stage/dist" "$stage/verified"
ditto -c -k --sequesterRsrc --keepParent "$app" "$stage/dist/$filename.zip"
ditto -x -k "$stage/dist/$filename.zip" "$stage/verified"
verified="$stage/verified/Mactivity.app"
codesign --verify --deep --strict "$verified"
xcrun stapler validate "$verified"
spctl --assess --type execute -v "$verified"
image="$stage/dist/$filename.dmg"
sh packaging/macos/build-dmg.sh "$app" "$image" "$identity"
xcrun notarytool submit "$image" \
    --key "$stage/notary.p8" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER_ID" \
    --wait --timeout 25m --output-format json > "$stage/dmg-notarization.json"
rm "$stage/notary.p8"
[ "$(plutil -extract status raw -o - "$stage/dmg-notarization.json")" = Accepted ]
xcrun stapler staple "$image"
xcrun stapler validate "$image"
codesign --verify --strict "$image"
spctl --assess --type open --context context:primary-signature -v "$image"
(cd "$stage/dist" && shasum -a 256 "$filename.zip" "$filename.dmg" > SHA256SUMS)
cp "$stage/notarization.json" "$stage/dist/"
cp "$stage/dmg-notarization.json" "$stage/dist/"
mv "$stage/dist" "$out"
