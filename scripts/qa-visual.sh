#!/bin/sh
# Requires a Metal device, not a desktop window or a running Mactivity app.
set -eu
cd "$(dirname "$0")/.."

set -- dashboard::visual_regression::overview_matches_offscreen_pixels \
    dashboard::visual_regression::destinations_match_offscreen_pixels \
    dashboard::visual_regression::mini_matches_offscreen_pixels
result=$(cargo test --locked --bin mactivity -- --exact \
    --test-threads=1 --color never --show-output "$@") || {
    printf '%s\n' "$result" >&2
    exit 1
}
printf '%s\n' "$result"
# Cargo exits successfully even if the name stopped matching any test.
for scenario do
    if ! printf '%s\n' "$result" | grep -Fqx "test $scenario ... ok"; then
        printf 'Visual regression test did not run: %s\n' "$scenario" >&2
        exit 1
    fi
done

# Account for every baseline, not just each Rust test. Keep duplicates in
# the sorted output: a repeated capture cannot stand in for a missing one.
set -- src/dashboard/visual_regression/*.png
if [ "$#" -ne 42 ]; then
    printf 'Expected 42 visual baselines, found %s\n' "$#" >&2
    exit 1
fi
expected=$(printf '%s\n' "$@" | LC_ALL=C sort)
actual=$(printf '%s\n' "$result" |
    awk -F: '/^src\/dashboard\/visual_regression\/[^:]+\.png: [0-9]+ pixels differ; first: / {print $1}' |
    LC_ALL=C sort)
if [ "$actual" != "$expected" ]; then
    printf 'Visual comparisons must match each baseline exactly once:\n%s\n' "$actual" >&2
    exit 1
fi
printf 'Verified %s distinct visual baselines exactly once each.\n' "$#"
