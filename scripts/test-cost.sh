#!/bin/sh
# Exercise the release gate without opening a window or needing a long run.
set -eu
cd "$(dirname "$0")"
export LC_ALL=C

# Replay an early wake at the fourth checkpoint without running the app.
bash -eu <<'CLOCK'
source ./qa-cost.sh
unset SECONDS
SECONDS=10
sleep() {
    if [[ $SECONDS == 10 && $1 == 5 ]]; then
        SECONDS=13
    else
        SECONDS=$((SECONDS + $1))
    fi
}
wait_for_checkpoint 15
[[ $SECONDS == 15 ]]
SECONDS=18
wait_for_checkpoint 15
[[ $SECONDS == 18 ]]
echo 'checkpoint: early wake and late observation ... ok'
CLOCK

# Use the same two Bash jobs as the live check, without starting the app.
for exited in app capture; do
    bash -eu -s "$exited" <<'JOBS'
source ./qa-cost.sh
sleep 30 &
capture=$!
sleep 30 &
app=$!
trap 'kill %1 %2 2>/dev/null || :; wait 2>/dev/null || :' EXIT
sampling_jobs_alive || { echo 'both jobs must start alive' >&2; exit 1; }
case "$1" in
    app) kill %2; wait "$app" 2>/dev/null || :; kill -0 %1 ;;
    capture) kill %1; wait "$capture" 2>/dev/null || :; kill -0 %2 ;;
esac
if sampling_jobs_alive; then
    echo "FAIL: exited $1 accepted while the other job was alive" >&2
    exit 1
fi
echo "cost check: exited $1 ... ok"
JOBS
done

fixtures=$(mktemp -d "${TMPDIR:-/tmp}/mactivity-cost-test.XXXXXXXX")
trap 'rm -f "$fixtures/cost" "$fixtures/progress" "$fixtures/records" "$fixtures/deliveries"; rmdir "$fixtures"' EXIT

failed=0
tag=MACTIVITY_QA_APP_SAMPLES
while read -r profile sample expected_status expected_output; do
    # `ps` observations stay valid when collection stops. The progress sidecar
    # independently records elapsed seconds and cumulative successful samples.
    awk -v profile="$profile" -v sample="$sample" -v progress="$fixtures/progress" \
        -v records="$fixtures/records" -v tag="$tag" 'BEGIN {
        duration = (profile == "default" || sample == "short") ? 60 : 1200
        rate = profile == "default" ? 1 : 10
        if (sample == "wrong-interval") rate = rate == 1 ? 10 : 1
        gap = sample == "sparse" ? 5000 : 1000 / rate
        for (t = 0; t <= duration; t += 5) {
            if (sample == "gap" && t == 600) continue
            cpu = sample == "cpu" ? 65 : 20
            if (profile == "default") cpu = t == 0 ? 0.8 : 0
            if (sample == "rounded-zero") cpu = 0
            rss = 128 * 1024 + (t < 900 ? t : 900) * 100
            if (sample == "growth" && t > 900) rss += (t - 900) * 200
            if (sample == "peak" && t == 500) rss = 800 * 1024
            if (sample == "bad" && t == 120) rss = "?"
            centis = 34 + t * (sample == "cumulative-cpu" ? 36 : 20)
            if (sample == "time-regression" && t == 30) centis = 34
            time = sprintf("%d:%02d.%02d", int(centis / 6000), int(centis / 100) % 60, centis % 100)
            if (sample == "invalid-time" && t == 30) time = "0:60.00"
            trailing_gap = (sample == "trailing-gap" || sample == "late-recovery") && t == duration
            elapsed = t + ((sample == "jitter" && t == 5) || trailing_gap)
            if (sample == "early" && t == 15) elapsed = 13
            if (sample == "late" && t == 15) elapsed = 18
            print elapsed, cpu, rss, time
            if (sample == "incomplete-tail" && t == duration) continue
            if (sample == "missing-baseline" && t == 0) continue
            completed_at = elapsed
            if (sample == "stalled") completed_at = 0
            if (sample == "stalled-tail" && t > duration - 30) completed_at = duration - 30
            if (sample == "stalled-then-recovered" && t == 30) completed_at = 25
            count = 7 + completed_at * rate
            # 10 Hz except for the 9.7 s between the 0.1 s and 9.8 s deliveries.
            if (sample == "hidden-gap" && t > 0) count -= (t == 5 ? 49 : 96)
            # Keep the 1195.1 s delivery, then none through the 1201 s checkpoint.
            if (trailing_gap) count = emitted + 1
            if (sample == "sparse") count = 7 + int(t / 5)
            if (sample == "jitter" && t > 0) count -= rate
            deliveries = count - (sample == "missing-delivery" && t == duration)
            while (emitted < deliveries) {
                emitted++
                measured_gap = emitted == 1 ? 0 : gap
                if (sample == "hidden-gap" && emitted == 9) measured_gap = 9700
                if (sample == "jitter" && emitted == 8) measured_gap += 1000
                if (sample == "warmup-gap" && emitted == 7) measured_gap = 9700
                print tag, emitted, measured_gap > records
            }
            if (sample == "count-regression" && t == 30) count = 1
            if (sample == "malformed-count" && t == 30) count = "999junk"
            print elapsed + (sample == "misaligned-progress" && t == 30), count > progress
        }
        # The first delivery after the final checkpoint closes the last gap.
        if (sample != "trailing-gap" && sample != "missing-delivery") {
            after = sample == "late-recovery" ? 6000 : gap
            print tag, emitted + 1, after > records
        }
    }' > "$fixtures/cost"

    status=0
    awk -v capture=1 -f cost.awk "$fixtures/records" > "$fixtures/deliveries"
    output=$(awk -v profile="$profile" -v progress_file="$fixtures/progress" \
        -v delivery_file="$fixtures/deliveries" -f cost.awk "$fixtures/cost") || status=$?
    if [ "$status" = "$expected_status" ] \
        && printf '%s\n' "$output" | grep -Eq "$expected_output" \
        && { [ "$expected_status" != 0 ] || printf '%s\n' "$output" | grep -Fxq PASS; }; then
        printf 'cost check: %s/%s ... ok\n' "$profile" "$sample"
    else
        printf '%s/%s: expected exit %s (%s), got %s: %s\n' \
            "$profile" "$sample" "$expected_status" "$expected_output" "$status" "$output" >&2
        failed=1
    fi
done <<'CASES'
default stable 0 ^samples=13([[:space:]]|$)
default rounded-zero 0 ^samples=13([[:space:]]|$)
default jitter 0 ^samples=13([[:space:]]|$)
default early 1 ^FAIL.cadence.error.at.4$
default late 1 ^FAIL.cadence.error.at.4$
default warmup-gap 0 ^samples=13([[:space:]]|$)
default sparse 1 cadence
soak sparse 1 cadence
default wrong-interval 1 cadence
soak wrong-interval 1 cadence
soak stable 0 ^samples=241([[:space:]]|$)
soak jitter 0 ^samples=241([[:space:]]|$)
soak hidden-gap 1 app.delivery.gap.*9700
soak trailing-gap 1 ^FAIL.*gap
soak late-recovery 1 ^FAIL.*gap.*6000
soak cpu 1 CPU
soak growth 1 growth
soak peak 1 peak
soak short 1 incomplete
soak gap 1 cadence
soak bad 1 invalid
default cumulative-cpu 1 cumulative.CPU
default time-regression 1 CPU.time.regressed
default invalid-time 1 invalid
default stalled 1 progress
default stalled-then-recovered 1 progress
soak stalled-tail 1 progress
soak incomplete-tail 1 progress
default missing-baseline 1 progress
default count-regression 1 progress
default malformed-count 1 progress
default misaligned-progress 1 progress
default missing-delivery 1 invalid.app.delivery
CASES

# The production stderr filter must drop unrelated output and must not let a
# later valid count conceal a corrupt record between two checkpoints.
while IFS='|' read -r scenario second third expected_status expected_records; do
    status=0
    output=$(printf '%s\n' 'unrelated diagnostic' "$tag 1 0" "$tag $second" "$tag $third" |
        awk -v capture=1 -f cost.awk) || status=$?
    if [ "$status" = "$expected_status" ] &&
        [ "$output" = "$(printf '%s' "$expected_records" | tr ',' '\n')" ]; then
        printf 'stderr capture: %s ... ok\n' "$scenario"
    else
        printf 'stderr capture: %s: unexpected exit %s or captured records: %s\n' \
            "$scenario" "$status" "$output" >&2
        failed=1
    fi
done <<'CASES'
sequential|2 100|3 100|0|1 0,2 100,3 100
missing-record|3 100|2 100|1|1 0,invalid
malformed-record|2x 100|2 100|1|1 0,invalid
duplicate-record|1 100|2 100|1|1 0,invalid
missing-gap|2|2 100|1|1 0,invalid
malformed-gap|2 100junk|2 100|1|1 0,invalid
extra-field|2 100 junk|2 100|1|1 0,invalid
CASES
exit "$failed"
