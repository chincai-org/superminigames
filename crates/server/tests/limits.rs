//! Rate-limit primitives and admission control (SEC-9, SRV-4, SEC-21, SEC-5,
//! PERF-7, T3.2).

use std::sync::Arc;
use std::time::Duration;

use superminigames_server::limits::{self, RateLimit, RateLimiter};
use superminigames_server::metrics::Metrics;
use superminigames_server::supervisor::{AdmissionError, Supervisor};

#[tokio::test(start_paused = true)]
// REQ: SEC-9
async fn t_sec_9_burst_then_refuse_then_refill() {
    // 5 inputs per minute, so one token every 12 seconds.
    let mut limiter = RateLimiter::new(RateLimit::new(5, Duration::from_secs(60)));

    for _ in 0..5 {
        assert!(limiter.check("conn-1"), "the burst is allowed");
    }
    assert!(!limiter.check("conn-1"), "the sixth input is refused");

    // Keys are independent buckets.
    assert!(limiter.check("conn-2"));

    // The virtual clock refills exactly one token after 12 s.
    tokio::time::advance(Duration::from_secs(12)).await;
    assert!(limiter.check("conn-1"), "one token has refilled");
    assert!(!limiter.check("conn-1"), "only one token refilled");

    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(limiter.check("conn-1"), "a full window refills the bucket");
}

#[test]
// REQ: SEC-9, SRV-4, SEC-21
fn t_sec_9_named_limits_match_the_spec() {
    assert_eq!(limits::INPUT.burst, 20);
    assert_eq!(limits::INPUT.window, Duration::from_secs(1));

    assert_eq!(limits::FAILED_JOIN.burst, 5);
    assert_eq!(limits::FAILED_JOIN.window, Duration::from_secs(60));

    assert_eq!(limits::LOBBY_CREATE.burst, 5);
    assert_eq!(limits::LOBBY_CREATE.window, Duration::from_secs(60));

    assert_eq!(limits::MAIL_PER_ADDRESS.burst, 3);
    assert_eq!(limits::MAIL_PER_ADDRESS.window, Duration::from_secs(3_600));

    assert_eq!(limits::MAIL_PER_IP.burst, 10);
    assert_eq!(limits::MAIL_PER_IP.window, Duration::from_secs(3_600));
}

#[test]
// REQ: SEC-5
fn t_sec_5_login_backoff_doubles_and_caps() {
    let backoff = limits::LOGIN_BACKOFF;

    assert_eq!(backoff.delay(0), Duration::ZERO);
    assert_eq!(backoff.delay(backoff.free_attempts), Duration::ZERO);
    assert_eq!(
        backoff.delay(backoff.free_attempts + 1),
        backoff.base,
        "the first throttled attempt waits one base delay"
    );
    assert_eq!(
        backoff.delay(backoff.free_attempts + 2),
        backoff.base * 2,
        "the delay doubles per further failure"
    );
    assert_eq!(backoff.delay(u32::MAX), backoff.cap, "the delay is capped");
}

#[tokio::test]
// REQ: PERF-7, SEC-17
async fn t_perf_7_admission_refuses_at_the_limit_and_releases_on_drop() {
    let metrics = Arc::new(Metrics::new());
    let supervisor = Arc::new(Supervisor::new(1, Arc::clone(&metrics)));

    let admission = supervisor.try_admit().expect("the first match is admitted");
    assert_eq!(supervisor.live_matches(), 1);
    assert!(supervisor.is_at_capacity());
    assert_eq!(
        supervisor.try_admit().err(),
        Some(AdmissionError::Busy),
        "the second match is refused with ServerBusy (PERF-7)"
    );

    drop(admission);
    assert_eq!(supervisor.live_matches(), 0);
    assert!(
        supervisor.try_admit().is_ok(),
        "dropping the guard frees the slot"
    );
}

#[tokio::test]
// REQ: PLAN 1.7
async fn t3_2_spawn_isolates_a_panic_and_counts_it() {
    let metrics = Arc::new(Metrics::new());
    let supervisor = Arc::new(Supervisor::new(4, Arc::clone(&metrics)));

    let handle = supervisor.spawn(async { panic!("supervised task panics") });
    handle
        .await
        .expect("a supervised panic must be caught, not surfaced on the JoinHandle");

    let rendered = metrics.render();
    assert!(
        rendered.contains("smg_task_panics_total 1"),
        "the panic counter must record the isolated panic: {rendered}"
    );
}
