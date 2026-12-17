#!/bin/sh
set -eu

[ "$#" -eq 3 ] || { echo 'Usage: build-dmg.sh Mactivity.app OUTPUT.dmg SIGNING_IDENTITY' >&2; exit 2; }
app=$1
image=$2
identity=$3
[ -d "$app" ] && [ ! -e "$image" ] && [ ! -L "$image" ]
codesign --verify --deep --strict "$app"

stage=$(mktemp -d "${TMPDIR:-/tmp}/mactivity-dmg-layout.XXXXXX")
trap 'rm -rf "$stage"' EXIT
trap 'exit 1' HUP INT TERM
ditto "$app" "$stage/Mactivity.app"
ln -s /Applications "$stage/Applications"
hdiutil create -fs HFS+ -format UDZO -volname Mactivity -srcfolder "$stage" "$image"
codesign --sign "$identity" --timestamp "$image"
codesign --verify --strict "$image"
