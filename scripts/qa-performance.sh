#!/bin/sh
# Run separately from the parallel suite to keep timing distributions comparable.
set -eu
cd "$(dirname "$0")/.."
scenario=dashboard_model::performance::sustained_many_owners
result=$(cargo test --locked --bin mactivity -- --exact --ignored \
    --test-threads=1 --color never --show-output "$scenario") || {
    printf '%s\n' "$result" >&2
    exit 1
}
printf '%s\n' "$result"
if ! printf '%s\n' "$result" | grep -Fqx "test $scenario ... ok"; then
    printf '성능 검사 미실행: %s\n' "$scenario" >&2
    exit 1
fi
