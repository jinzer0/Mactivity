#!/bin/bash
# Opt-in native test. Launch only our release binary, never a user's installation.
wait_for_checkpoint() {
    local delay
    # An early wake is not a sample. Leave late readings to the cadence check.
    while (( (delay = $1 - SECONDS) > 0 )); do
        sleep "$delay"
    done
}

sampling_jobs_alive() {
    # Bash can report success for a multi-target kill when only one job lives.
    kill -0 %1 2>/dev/null && kill -0 %2 2>/dev/null
}

if [[ ${BASH_SOURCE[0]} != "$0" ]]; then return 0; fi

set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."
case "${1:-}" in
    default) interval=1000; duration=60 ;;
    soak) interval=100; duration=1200 ;;
    *) echo 'usage: bash scripts/qa-cost.sh default|soak' >&2; exit 2 ;;
esac

binary=${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/mactivity
test -x "$binary" || { echo 'Build the arm64 release first.' >&2; exit 1; }
home=$(mktemp -d "${TMPDIR:-/tmp}/mactivity-cost.XXXXXXXX")
cleanup() {
    trap '' HUP INT TERM
    # Only these two shell jobs are ours. Job specs avoid signaling a stale PID;
    # a wedged app must not delay teardown or outlive its isolated HOME.
    kill -KILL %1 %2 2>/dev/null || :
    wait 2>/dev/null
    rm -rf -- "$home"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM

fail() {
    echo "FAIL $1" >&2
    exit 1
}

settings="$home/Library/Application Support/Mactivity"
mkdir -p "$settings"
printf '%s\n' "$interval" > "$settings/interval-ms"
mkfifo "$home/stderr"
awk -v capture=1 -f scripts/cost.awk < "$home/stderr" > "$home/deliveries" &
HOME="$home" MACTIVITY_QA_APP_SAMPLES=1 "$binary" 2> "$home/stderr" > /dev/null &
pid=$!
echo "READY interval_ms=$interval duration_s=$duration"
# First launch, font and shader setup are not steady-state monitoring.
sleep 10
SECONDS=0
for ((target=0; target<=duration; target+=5)); do
    wait_for_checkpoint "$target"
    sampling_jobs_alive || fail 'release app or progress capture exited'
    reading=$(ps -p "$pid" -o ppid=,stat=,%cpu=,rss=,time=) || fail 'release app exited'
    read -r parent state cpu rss cpu_time extra <<< "$reading"
    [[ $parent == "$$" && -n $state && $state != Z* && -z $extra ]] ||
        fail 'release app is not a live child'
    receipt=$(tail -n 1 "$home/deliveries")
    elapsed=$SECONDS
    printf '%s %s %s %s\n' "$elapsed" "$cpu" "$rss" "$cpu_time" | tee -a "$home/samples"
    printf '%s %s\n' "$elapsed" "${receipt%% *}" >> "$home/progress"
done
# The app reports a gap only when its next sweep completes. Allow one gap
# plus whole-second clock rounding; the checker uses the app's measured ms.
deadline=$((SECONDS + 6))
while [[ $(tail -n 1 "$home/deliveries") == "$receipt" ]] && ((SECONDS < deadline)); do
    sleep 0.1
done
sampling_jobs_alive || fail 'release app or progress capture exited'
awk -v profile="$1" -v progress_file="$home/progress" -v delivery_file="$home/deliveries" \
    -f scripts/cost.awk "$home/samples"
