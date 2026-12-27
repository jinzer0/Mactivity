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
: "${PREVIOUS_APPCAST:?Missing published appcast}"
sh packaging/macos/check-appcast.sh "$PREVIOUS_APPCAST" "$BUILD_NUMBER" new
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

submit_for_notarization() {
    result=0
    xcrun notarytool submit "$2" \
        --key "$stage/notary.p8" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER_ID" \
        --wait --timeout 25m --output-format json 2>/dev/null > "$3" || result=$?

    # A failed wait can still return a submission ID. Never print raw output.
    python3 -I -S - "$1" "$3" "$result" <<'PY'
import json
import re
import sys

def reject_non_json_number(_):
    raise ValueError("Invalid JSON number")


kind, path, result = sys.argv[1:]
try:
    with open(path, encoding="utf-8") as receipt:
        pairs = json.load(receipt, object_pairs_hook=tuple, parse_constant=reject_non_json_number)
except (OSError, ValueError, RecursionError):
    pairs = ()

fields = dict(pairs) if isinstance(pairs, tuple) else {}
if isinstance(pairs, tuple) and len(fields) != len(pairs):
    fields = {}
submission = fields.get("id")
has_uuid = isinstance(submission, str) and re.fullmatch(
    r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", submission
) is not None
status = fields.get("status")
if result == "0" and has_uuid and status == "Accepted":
    sys.exit(0)

details = [f"Apple notarization failed ({kind})"]
if has_uuid:
    details.append(f"submission {submission}")
if status in ("Accepted", "Invalid", "Rejected", "In Progress"):
    details.append(f"status {status}")
print(": ".join(details), file=sys.stderr)
sys.exit(int(result) or 1)
PY
}

ditto -c -k --sequesterRsrc --keepParent "$app" "$stage/submission.zip"
submit_for_notarization ZIP "$stage/submission.zip" "$stage/notarization.json"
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
submit_for_notarization DMG "$image" "$stage/dmg-notarization.json"
rm "$stage/notary.p8"
xcrun stapler staple "$image"
xcrun stapler validate "$image"
codesign --verify --strict "$image"
spctl --assess --type open --context context:primary-signature -v "$image"
(cd "$stage/dist" && shasum -a 256 "$filename.zip" "$filename.dmg" > SHA256SUMS)
cp "$stage/notarization.json" "$stage/dist/"
cp "$stage/dmg-notarization.json" "$stage/dist/"
mv "$stage/dist" "$out"
