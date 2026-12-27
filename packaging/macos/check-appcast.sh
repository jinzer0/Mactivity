#!/bin/sh
set -eu

[ "$#" = 3 ] || { echo 'Usage: check-appcast.sh APPCAST BUILD release|new|repair' >&2; exit 1; }
candidate=
case "$3" in
    release) candidate=$(sh "$(dirname "$0")/cargo-version.sh") ;;
    new|repair) ;;
    *) echo 'Invalid appcast check mode.' >&2; exit 1 ;;
esac

# XPath number() accepts fractions and rounds large integers. Compare exact
# integers instead, and bind every build to its own item in the Sparkle namespace.
python3 -I -S - "$1" "$2" "$3" "$candidate" <<'PY'
import re
import sys
from xml.etree import ElementTree as ET

path, build, mode, candidate = sys.argv[1:]
sparkle = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"

def build_number(text: str) -> int:
    if not re.fullmatch(r"[1-9][0-9]*", text):
        sys.exit("Expected a positive integer build number without leading zeros.")
    return int(text)

def version(text: str) -> tuple[int, ...]:
    if not re.fullmatch(r"(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}", text):
        sys.exit("Expected a numeric X.Y.Z release version.")
    return tuple(map(int, text.split(".")))

def field(item: ET.Element, name: str) -> str:
    fields = item.findall(sparkle + name)
    if len(fields) != 1 or len(fields[0]) or not fields[0].text:
        sys.exit(f"Expected one sparkle:{name} per appcast item.")
    return fields[0].text

limit = 2 * 1024 * 1024
try:
    with open(path, "rb") as feed:
        xml = feed.read(limit + 1)
    if len(xml) > limit or b"<!DOCTYPE" in xml or b"\0" in xml:
        sys.exit("Invalid or oversized appcast.")
    root = ET.fromstring(xml.decode("utf-8"))
except (OSError, UnicodeError, ET.ParseError):
    sys.exit("Cannot read a valid appcast.")

items = root.findall("channel/item")
if root.tag != "rss" or len(root.findall("channel")) != 1 or not items:
    sys.exit("Expected a non-empty appcast channel.")
number = build_number(build)
published = [build_number(field(item, "version")) for item in items]
if mode == "repair":
    if published.count(number) != 1:
        sys.exit("Repair requires exactly one matching published build.")
elif number <= max(published):
    sys.exit(f"Build {number} must be higher than the latest published build ({max(published)}).")

if mode == "release":
    latest = max(version(field(item, "shortVersionString")) for item in items)
    if version(candidate) <= latest:
        sys.exit("Cargo version must be newer than every published version.")
    print(f"Eligible: {candidate} build {number}; published maximum build {max(published)}.")
PY
