#!/bin/sh
# Only the Rust test harness runs. Do not start the desktop app from this suite.
set -eu
cd "$(dirname "$0")/.."

# Select scenarios by their full names so a new, unrelated test cannot
# silently replace one that was renamed, ignored or removed.
set -- \
    dashboard::tests::keyboard_visits_all_destinations_and_preserves_the_sample \
    dashboard::tests::dashboard_cards_reflow_and_rings_keep_their_semantics_in_both_themes \
    dashboard::tests::core_strip_keeps_individual_portrait_meters_in_one_row \
    dashboard::leaders::tests::diagnosis_leader_navigation \
    dashboard::insight::tests::diagnosis_inspector_modes \
    dashboard::history::tests::leader_selection_survives_history_and_live_rank_change \
    dashboard::history::tests::diagnosis_time_cursor \
    dashboard::history::expiry_tests::diagnosis_gap_expiry \
    dashboard::tests::power_flow_distinguishes_independent_consumption_missing_and_real_zero \
    dashboard::tests::details_battery_separates_input_consumption_and_flow_through_transitions \
    dashboard::tests::details_network_keeps_zero_and_denied_distinct_without_adding_vpn_rates \
    dashboard::network::route_tests::app_network_shows_one_state_when_all_rates_are_unsupported \
    dashboard::network::route_tests::app_network_keeps_rates_and_charts_when_support_is_mixed \
    dashboard::tests::details_storage_shared_volumes_and_physical_io_retain_independent_values \
    tests::cadence_selection_survives_tab_activation_and_visibility_changes \
    runtime::consent_tests::diagnosis_consent_matrix \
    runtime::resident_tests::diagnosis_resident_windows \
    runtime::resident_tests::edges::diagnosis_cached_interval

if [ "$#" -ne 18 ] || [ "$(printf '%s\n' "$@" | sort -u | wc -l)" -ne 18 ]; then
    echo '필수 UI 검사 18개를 중복 없이 지정하세요.' >&2
    exit 1
fi

result=$(cargo test --locked --bin mactivity -- --exact --test-threads=1 --color never "$@") || {
    printf '%s\n' "$result" >&2
    exit 1
}
printf '%s\n' "$result"
for scenario do
    if ! printf '%s\n' "$result" | grep -Fqx "test $scenario ... ok"; then
        printf '실행 또는 통과하지 않은 UI 검사: %s\n' "$scenario" >&2
        exit 1
    fi
done
