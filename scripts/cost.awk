# Input: elapsed seconds, ps %cpu (one logical core = 100), RSS KiB, ps CPU time.
# The progress file has elapsed seconds and completed app deliveries.
# The delivery log has each completion count and the preceding gap in ms.
BEGIN {
    if (capture) {
        tag = "MACTIVITY_QA_APP_SAMPLES"
        next_count = 1
    } else {
        if (profile != "soak" && profile != "default") fail("invalid profile")
        if (progress_file == "") fail("missing app progress file")
        if (delivery_file == "") fail("missing app delivery file")
        soak = (profile == "soak")
        duration = soak ? 1200 : 60
    }
}
function fail(reason) {
    print "FAIL " reason
    failed = 1
    exit 1
}
function valid_count(value) {
    return value ~ /^[1-9][0-9]*$/ && length(value) <= 9
}
function valid_gap(value) {
    return value ~ /^(0|[1-9][0-9]*)$/ && length(value) <= 9
}
function check_delivery(final_check,    receipt, fields) {
    if ((getline receipt < delivery_file) != 1 || split(receipt, fields, " ") != 2 ||
        !valid_count(fields[1]) || fields[1] + 0 != last_count + 1 || !valid_gap(fields[2]))
        fail(final_check ? "unclosed app delivery gap" : "missing or invalid app delivery at " NR)
    if (last_count >= first_count && fields[2] + 0 > 5000)
        fail("app delivery gap at " NR ": " fields[2] " ms")
}
capture {
    # Never persist unrelated stderr or even the contents of a bad record.
    # Once corrupted, the stream cannot regain a valid checkpoint.
    if (!corrupt && index($0, tag) == 1) {
        if ($0 != tag " " $2 " " $3 || !valid_count($2) || $2 + 0 != next_count ||
            !valid_gap($3) || (next_count == 1 && $3 != 0)) {
            print "invalid"
            corrupt = 1
        } else {
            print $2, $3
            next_count++
        }
        if (fflush() != 0) {
            corrupt = 1
            exit 1
        }
    }
    next
}
{
    if (NF != 4 || $1 !~ /^[0-9]+$/ || $2 !~ /^[0-9]+([.][0-9]+)?$/ ||
        $3 !~ /^[0-9]+$/ || $3 == 0 || length($4) > 12 ||
        $4 !~ /^[0-9]+:[0-5][0-9][.][0-9][0-9]$/)
        fail("invalid sample at " NR)
    if ($1 < (NR-1)*5 || $1 > (NR-1)*5+2) fail("cadence error at " NR)

    split($4, time, /[:.]/)
    cpu_time = (60 * time[1] + time[2]) * 100 + time[3]
    if (NR == 1) {
        first_cpu_time = cpu_time
        first_elapsed = $1
    } else if (cpu_time < last_cpu_time) {
        fail("CPU time regressed at " NR)
    }
    last_cpu_time = cpu_time

    if ((getline progress < progress_file) != 1 || split(progress, fields, " ") != 2 ||
        fields[1] !~ /^[0-9]+$/ || fields[1] + 0 != $1 || !valid_count(fields[2]))
        fail("missing or invalid app progress at " NR)
    count = fields[2] + 0
    if (NR == 1) first_count = count
    else if (count <= last_count) fail("app progress stalled or regressed at " NR)
    while (last_count < count) {
        check_delivery(0)
        last_count++
    }

    cpu += $2
    if ($3 > peak) peak = $3
    if ($1 >= 900 && $1 < 960) early += $3
    if ($1 >= 1140 && $1 < 1200) late += $3
}
END {
    if (capture) {
        if (corrupt) exit 1
        exit
    }
    if (failed) exit 1
    if (NR != duration/5+1) fail("incomplete run")
    if ((getline progress < progress_file) != 0) fail("unexpected app progress after final sample")
    # Close the gap straddling the last checkpoint without counting another sample.
    check_delivery(1)
    mean = cpu / NR
    time_mean = (last_cpu_time - first_cpu_time) / ($1 - first_elapsed)
    growth = (late - early) / 12 / 1024
    printf "samples=%d cpu_mean=%.2f%% cpu_time_mean=%.2f%% peak_MiB=%.1f app_samples=%d",
        NR, mean, time_mean, peak / 1024, last_count - first_count
    if (soak) printf " post_retention_growth_MiB=%.1f", growth
    print ""
    cpu_limit = soak ? 55 : 20
    # A process can be idle at each ps checkpoint but work between them.
    if (mean > cpu_limit) fail("CPU budget")
    if (time_mean == 0 || time_mean > cpu_limit) fail("cumulative CPU budget")
    # Check the requested profile, not just liveness. Allow scheduling jitter
    # and incomplete sweeps, but never accept a 1 Hz run as a 10 Hz run.
    expected = ($1 - first_elapsed) * (soak ? 10 : 1)
    completed = last_count - first_count
    if (completed < 0.8 * expected || completed > 1.1 * expected)
        fail("app sample cadence")
    if (peak > (soak ? 512 : 320) * 1024) fail("RSS peak budget")
    if (soak && growth > 32) fail("post-retention growth")
    print "PASS"
}
