//! Metrics rendering (OBS-3, LAT-2, PLAN 1.5, T3.2).

use std::sync::Arc;
use std::time::Duration;

use superminigames_server::auth::AuthError;
use superminigames_server::auth::password::{HashPool, PasswordHasher};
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
    metrics.observe_tick_latency("chess", Duration::from_micros(1_000));
    metrics.observe_tick_latency("shogi", Duration::from_micros(1_000));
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
        text.contains("smg_tick_latency_seconds_sum{game=\"chess\"} 0.001"),
        "{text}"
    );
    assert!(
        text.contains("smg_tick_latency_seconds_count{game=\"chess\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("smg_tick_latency_seconds_bucket{game=\"chess\",le=\"+Inf\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("smg_tick_latency_seconds_sum{game=\"shogi\"} 0.001"),
        "each game's latency has its own series: {text}"
    );
    assert!(
        !text.contains("smg_tick_latency_seconds_sum 0.001"),
        "the labelled histogram has no pooled series"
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

/// OBS-3: the ARC-10 overload counter exists and counts.
// REQ: OBS-3, ARC-10
#[test]
fn t_obs_3_engine_overload_is_a_counter() {
    let metrics = Metrics::new();
    metrics.engine_overloaded();
    metrics.engine_overloaded();
    metrics.engine_overloaded();

    let text = metrics.render();
    assert!(
        text.contains("# TYPE smg_engine_overload_total counter"),
        "{text}"
    );
    assert!(text.contains("smg_engine_overload_total 3"), "{text}");
}

/// OBS-3, SEC-3: the hash pool queue depth is a gauge that reads the pool, and
/// it stays at zero until a job is actually waiting.
// REQ: OBS-3, SEC-3
#[test]
fn t_obs_3_hash_pool_queue_depth_is_a_gauge() {
    let metrics = Metrics::new();
    // SEC-3: before the pool is bound there is nothing to report, and an
    // unbound gauge must not pretend to be backed up.
    assert!(
        metrics.render().contains("smg_hash_pool_queue_depth 0\n"),
        "{}",
        metrics.render()
    );

    let hasher = PasswordHasher::new(8, 1, 1, None).expect("cheap parameters for a unit test");
    let pool = Arc::new(HashPool::new(Arc::new(hasher), 2));
    assert_eq!(pool.queue_depth(), 0, "an idle pool has no waiters");
    metrics.bind_hash_pool(Arc::clone(&pool));

    let text = metrics.render();
    assert!(
        text.contains("# TYPE smg_hash_pool_queue_depth gauge"),
        "{text}"
    );
    assert!(text.contains("smg_hash_pool_queue_depth 0"), "{text}");
}

/// SEC-3: a burst bigger than the bounded queue is refused immediately rather
/// than queued without bound, and the reported depth never exceeds the queue.
// REQ: SEC-3
#[tokio::test]
async fn t_sec_3_a_burst_is_refused_instead_of_queueing_without_bound() {
    let hasher = PasswordHasher::new(8, 1, 1, None).expect("cheap parameters for a unit test");
    // One slot and a queue of `size * 2` admissions: at most two callers can be
    // inside the pool at once.
    let pool = Arc::new(HashPool::new(Arc::new(hasher), 1));
    let normalized =
        superminigames_server::auth::password::normalize_password("correct horse battery staple")
            .expect("the fixture password meets the policy");

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let pool = Arc::clone(&pool);
        let normalized = normalized.clone();
        tasks.push(tokio::spawn(async move { pool.hash(normalized).await }));
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let depth = pool.queue_depth();
    assert!(
        depth <= 1,
        "SEC-3: a pool of one slot has at most one waiter, got {depth}"
    );
    assert_eq!(
        pool.queue_depth(),
        depth,
        "the depth is a reading, not a count"
    );

    let mut refused = 0;
    for task in tasks {
        match task.await.expect("the task joins") {
            Ok(_) => {}
            Err(AuthError::Busy) => refused += 1,
            Err(error) => panic!("an unexpected failure: {error}"),
        }
    }
    assert!(
        refused > 0,
        "SEC-3: eight callers against two admissions must refuse some of them"
    );
    assert_eq!(pool.queue_depth(), 0, "an idle pool has no waiters again");
}
