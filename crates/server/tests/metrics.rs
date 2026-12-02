//! Metrics rendering (OBS-3, LAT-2, PLAN 1.5, T3.2).

use std::time::Duration;

use superminigames_server::metrics::Metrics;

#[test]
// REQ: OBS-3
fn t_obs_3_counters_and_labels_render() {
    let metrics = Metrics::new();
    metrics.lobby_created();
    metrics.lobby_created();
    metrics.disconnect();
    metrics.match_completed();
    metrics.game_selected("chess");
    metrics.game_selected("chess");
    metrics.game_selected("shogi");
    metrics.set_live_matches(3);

    let text = metrics.render();
    assert!(
        text.contains("# TYPE smg_lobby_created_total counter"),
        "{text}"
    );
    assert!(text.contains("smg_lobby_created_total 2"), "{text}");
    assert!(text.contains("smg_disconnects_total 1"), "{text}");
    assert!(text.contains("smg_matches_completed_total 1"), "{text}");
    assert!(text.contains("smg_live_matches 3"), "{text}");
    assert!(
        text.contains("smg_game_selection_total{game=\"chess\"} 2"),
        "{text}"
    );
    assert!(
        text.contains("smg_game_selection_total{game=\"shogi\"} 1"),
        "{text}"
    );
}

#[test]
// REQ: OBS-3, LAT-2
fn t_obs_3_histograms_render_valid_lines() {
    let metrics = Metrics::new();
    metrics.observe_round_duration(Duration::from_millis(500));
    metrics.observe_tick_latency(Duration::from_micros(1_000));
    metrics.observe_server_turnaround(Duration::from_micros(2_000));

    let text = metrics.render();

    assert!(
        text.contains("# TYPE smg_round_duration_seconds histogram"),
        "{text}"
    );
    assert!(
        text.contains("smg_round_duration_seconds_bucket{le=\"0.5\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("smg_round_duration_seconds_bucket{le=\"+Inf\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("smg_round_duration_seconds_sum 0.5"),
        "{text}"
    );
    assert!(
        text.contains("smg_round_duration_seconds_count 1"),
        "{text}"
    );

    assert!(
        text.contains("smg_tick_latency_seconds_sum 0.001"),
        "{text}"
    );
    assert!(
        text.contains("smg_server_turnaround_seconds_sum 0.002"),
        "{text}"
    );
}

#[test]
// REQ: OBS-3
fn t_obs_3_every_line_is_a_comment_or_a_sample() {
    let metrics = Metrics::new();
    metrics.lobby_created();

    for line in metrics.render().lines() {
        let valid = line.starts_with("# HELP ")
            || line.starts_with("# TYPE ")
            || (!line.is_empty() && line.contains(' '));
        assert!(valid, "not a Prometheus line: {line:?}");
    }
}
