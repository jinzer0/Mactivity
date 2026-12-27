#!/bin/sh
set -eu

# Read the same package version for the release gate and Info.plist.
awk -F '"' '
    /^\[/ { package = ($0 == "[package]") }
    package && /^version[[:space:]]*=/ { print $2; exit }
' Cargo.toml
