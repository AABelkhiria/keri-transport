//! The retry schedules recorded in `fixtures/http-retry`, reproduced under [`Jitter::None`].

#[path = "support/executor.rs"]
mod executor;

use core::time::Duration;
use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;

use crate::executor::block_on;
use keri_http_client::keri_http::header::{HeaderName, HeaderValue, Headers};
use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::retry::{
    Clock, FixedJitter, GiveUpEvent, Jitter, RetryAfter, RetryAfterPolicy, RetryObserver, RetryPolicy, RetryScope,
    RetryingTransport, StopReason, TestClock,
};
use keri_http_client::{ScriptedTransport, Transport};
use serde::Deserialize;

const REFERENCE_SHA: &str = "91a04a5edd804425f42be75ffbf034f8d14e5cb2";
const FIXTURE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/http-retry/v1.json"));

#[derive(Debug, Deserialize)]
struct Fixture {
    schema_version: u8,
    upstream: String,
    reference_sha: String,
    generated_on: String,
    sources: Vec<String>,
    provenance: Provenance,
    wait_schedules: Vec<WaitSchedule>,
    integration_helper: IntegrationHelper,
    server_guidance_scan: GuidanceScan,
    reference_quirks: Quirks,
}

#[derive(Debug, Deserialize)]
struct Provenance {
    operation_name: String,
    typescript_version: String,
    note: String,
}

#[derive(Debug, Deserialize)]
struct WaitSchedule {
    name: String,
    options: WaitOptions,
    polls: u32,
    done: bool,
    delays_ms: Vec<u64>,
    note: String,
}

#[derive(Debug, Default, Deserialize)]
struct WaitOptions {
    #[serde(rename = "minSleep")]
    min_sleep: Option<u64>,
    #[serde(rename = "maxSleep")]
    max_sleep: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct IntegrationHelper {
    path: String,
    defaults: BTreeMap<String, u64>,
    delay_expression: String,
    production_delay_expression: String,
    formulas_are_identical: bool,
    retries_on_any_error: bool,
    note: String,
}

#[derive(Debug, Deserialize)]
struct GuidanceScan {
    roots: Vec<String>,
    files_scanned: u32,
    matches: BTreeMap<String, u32>,
    note: String,
}

#[derive(Debug, Deserialize)]
struct Quirks {
    production_polling_is_unbounded: UnboundedQuirk,
    production_abort_is_checked_after_sleeping: OrderQuirk,
    helper_abort_differs_from_production: AbortQuirk,
    no_jitter_anywhere: ExpressionQuirk,
    server_guidance_is_ignored: GuidanceQuirk,
    min_sleep_cannot_bind_at_the_defaults: FloorQuirk,
    an_equal_floor_and_ceiling_flattens_the_curve: DelaysQuirk,
    the_ceiling_binds_and_the_delay_stops_growing: DelaysQuirk,
    every_failure_is_retried_by_the_helper: CatchQuirk,
}

#[derive(Debug, Deserialize)]
struct UnboundedQuirk {
    #[serde(rename = "loop")]
    loop_form: String,
    has_deadline: bool,
    has_attempt_cap: bool,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct OrderQuirk {
    order: Vec<String>,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct AbortQuirk {
    helper_passes_signal: bool,
    production_passes_signal: bool,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct ExpressionQuirk {
    expression: String,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct GuidanceQuirk {
    matches: BTreeMap<String, u32>,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct FloorQuirk {
    default_min_sleep: u64,
    default_increase_factor: u64,
    first_delay_ms: u64,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct DelaysQuirk {
    delays_ms: Vec<u64>,
    note: String,
    rust_decision: String,
}

#[derive(Debug, Deserialize)]
struct CatchQuirk {
    catches: String,
    note: String,
    rust_decision: String,
}

fn fixture() -> Result<Fixture, Box<dyn Error>> {
    let fixture: Fixture = serde_json::from_str(FIXTURE)?;
    assert_eq!(fixture.schema_version, 1);
    assert_eq!(fixture.reference_sha, REFERENCE_SHA);
    assert_eq!(fixture.upstream, "https://github.com/WebOfTrust/signify-ts.git");
    assert_eq!(fixture.generated_on, "2026-08-23");
    assert_eq!(fixture.sources.len(), 2);
    assert!(fixture.sources.contains(&"src/keri/app/coring.ts".to_owned()));
    assert_eq!(fixture.provenance.operation_name, "witness.EPRE");
    assert_eq!(fixture.provenance.typescript_version, "5.9.2");
    assert_ne!(fixture.provenance.note, "");
    Ok(fixture)
}

/// Maps `increaseFactor`, `minSleep` and `maxSleep` to base delay, floor and ceiling.
fn policy_for(options: &WaitOptions, attempts: u32) -> Result<RetryPolicy, Box<dyn Error>> {
    Ok(RetryPolicy::builder()
        .base_delay(Duration::from_millis(50))
        .min_delay(Duration::from_millis(options.min_sleep.unwrap_or(10)))
        .max_delay(Duration::from_millis(options.max_sleep.unwrap_or(10_000)))
        .jitter(Jitter::None)
        .max_attempts(attempts)
        .without_deadline()
        .build()?)
}

#[test]
fn every_recorded_schedule_is_reproduced_exactly() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    assert_eq!(fixture.wait_schedules.len(), 5);

    for schedule in &fixture.wait_schedules {
        assert!(!schedule.note.is_empty(), "{}", schedule.name);
        assert!(schedule.done, "{}: the recorded poll never completed", schedule.name);
        // One sleep between each pair of polls.
        assert_eq!(
            u64::from(schedule.polls),
            schedule.delays_ms.len() as u64 + 1,
            "{}",
            schedule.name,
        );

        let attempts = schedule.polls.max(1);
        let policy = policy_for(&schedule.options, attempts)?;
        let ours: Vec<u64> = (0..schedule.delays_ms.len())
            .map(|attempt| {
                let attempt = u32::try_from(attempt).unwrap_or(u32::MAX);
                u64::try_from(policy.delay_for(attempt).as_millis()).unwrap_or(u64::MAX)
            })
            .collect();
        assert_eq!(ours, schedule.delays_ms, "schedule {}", schedule.name);
    }

    let by_name: BTreeMap<&str, &WaitSchedule> = fixture
        .wait_schedules
        .iter()
        .map(|schedule| (schedule.name.as_str(), schedule))
        .collect();
    assert_eq!(
        by_name.get("defaults").map(|schedule| schedule.delays_ms.as_slice()),
        Some([50, 100, 200, 400, 800, 1600, 3200, 6400].as_slice()),
    );
    assert_eq!(
        by_name.get("immediate").map(|schedule| schedule.delays_ms.len()),
        Some(0),
        "an operation already done never sleeps",
    );
    Ok(())
}

#[test]
fn the_recorded_schedule_is_driven_end_to_end_through_a_transport() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let schedule = fixture
        .wait_schedules
        .iter()
        .find(|schedule| schedule.name == "defaults")
        .ok_or("fixture has no `defaults` schedule")?;

    let mut scripted = ScriptedTransport::new();
    for _ in 0..schedule.delays_ms.len() {
        scripted = scripted.respond(Response::new(StatusCode::new(503)?, Headers::new(), Vec::new())?);
    }
    scripted = scripted.respond(Response::new(StatusCode::new(200)?, Headers::new(), Vec::new())?);

    let clock = Arc::new(TestClock::new());
    let attempts = schedule.polls;
    let transport = RetryingTransport::new(Arc::new(scripted), Arc::clone(&clock) as Arc<dyn Clock>)
        .with_policy(policy_for(&schedule.options, attempts)?);

    let request = Request::builder(Method::Get, RequestUrl::new("https://witness.example/operations/x")?).build()?;
    let answer = block_on(transport.execute(request));
    assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(200));

    let waited: Vec<u64> = clock
        .recorded_sleeps()
        .iter()
        .map(|delay| u64::try_from(delay.as_millis()).unwrap_or(u64::MAX))
        .collect();
    assert_eq!(waited, schedule.delays_ms);
    assert_eq!(
        clock.elapsed(),
        Duration::from_millis(schedule.delays_ms.iter().sum::<u64>()),
    );
    Ok(())
}

#[test]
fn the_two_upstream_formulas_are_one_formula() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let helper = &fixture.integration_helper;
    assert_eq!(helper.path, "test-integration/utils/retry.ts");
    assert_ne!(helper.note, "");

    assert!(helper.formulas_are_identical, "{}", helper.delay_expression);
    assert_eq!(helper.delay_expression, helper.production_delay_expression);
    assert!(helper.delay_expression.contains("Math.max"));
    assert!(helper.delay_expression.contains("2 ** retries * increaseFactor"));

    assert_eq!(helper.defaults.get("increaseFactor"), Some(&50));
    assert_eq!(helper.defaults.get("minSleep"), Some(&10));
    assert_eq!(helper.defaults.get("maxSleep"), Some(&1_000));
    assert_eq!(helper.defaults.get("timeout"), Some(&10_000));

    let default = |name: &str| {
        helper
            .defaults
            .get(name)
            .copied()
            .map(Duration::from_millis)
            .ok_or_else(|| format!("the helper records no {name}"))
    };
    let policy = RetryPolicy::builder()
        .base_delay(default("increaseFactor")?)
        .min_delay(default("minSleep")?)
        .max_delay(default("maxSleep")?)
        .deadline(default("timeout")?)
        .jitter(Jitter::None)
        .max_attempts(64)
        .build()?;
    let delays: Vec<u64> = (0..8)
        .map(|attempt| u64::try_from(policy.delay_for(attempt).as_millis()).unwrap_or(u64::MAX))
        .collect();
    // The helper's lower ceiling flattens four steps earlier.
    assert_eq!(delays, [50, 100, 200, 400, 800, 1000, 1000, 1000]);
    Ok(())
}

#[test]
fn the_recorded_client_never_reads_server_guidance() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let scan = &fixture.server_guidance_scan;
    assert_eq!(scan.roots, ["src", "test", "test-integration"]);
    assert_eq!(scan.files_scanned, 117);
    assert_ne!(scan.note, "");

    assert_eq!(scan.matches.len(), 6);
    for (needle, count) in &scan.matches {
        assert_eq!(*count, 0, "{needle} appears in the scanned tree after all");
    }

    let now = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    assert_eq!(RetryAfter::parse("30")?.delay_from(now), Duration::from_secs(30));
    assert_eq!(
        RetryAfter::parse("Tue, 14 Nov 2023 22:15:00 GMT")?.delay_from(now),
        Duration::from_secs(100),
    );
    Ok(())
}

#[test]
fn the_defects_are_pinned_and_not_reproduced() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    let quirks = &fixture.reference_quirks;

    // Upstream polls without bound; a policy here is always bounded.
    let unbounded = &quirks.production_polling_is_unbounded;
    assert_eq!(unbounded.loop_form, "while (true)");
    assert!(!unbounded.has_deadline);
    assert!(!unbounded.has_attempt_cap);
    assert!(RetryPolicy::builder().max_attempts(0).build().is_err());
    assert!(RetryPolicy::builder().max_attempts(u32::MAX).build().is_err());
    assert_eq!(RetryPolicy::default().max_attempts(), 5);
    assert!(RetryPolicy::default().deadline().is_some());

    // Aborting is checked after sleeping, and the two recorded loops differ.
    let order = &quirks.production_abort_is_checked_after_sleeping;
    assert_eq!(order.order.len(), 2);
    assert!(order.order.first().is_some_and(|step| step.contains("sleep")));
    let abort = &quirks.helper_abort_differs_from_production;
    assert!(abort.helper_passes_signal);
    assert!(!abort.production_passes_signal);

    // Upstream has no jitter; the default here jitters, and `Jitter::None` reproduces the schedule.
    let jitter = &quirks.no_jitter_anywhere;
    assert!(jitter.expression.contains("2 ** retries"));
    assert_eq!(RetryPolicy::default().jitter(), Jitter::Equal);
    let jittered = RetryPolicy::builder().base_delay(Duration::from_millis(800)).build()?;
    let shortest = jittered.delay_with_guidance(0, 0, None, std::time::SystemTime::UNIX_EPOCH);
    let longest = jittered.delay_with_guidance(0, u32::MAX, None, std::time::SystemTime::UNIX_EPOCH);
    assert_eq!(shortest, Duration::from_millis(400));
    assert_eq!(longest, Duration::from_millis(800));

    // Upstream ignores `Retry-After`; this crate honours it up to a cap.
    let guidance = &quirks.server_guidance_is_ignored;
    assert!(guidance.matches.values().all(|count| *count == 0));
    assert!(matches!(
        RetryPolicy::default().retry_after(),
        RetryAfterPolicy::Honor { .. }
    ));

    // The floor cannot bind at the defaults.
    let floor = &quirks.min_sleep_cannot_bind_at_the_defaults;
    assert_eq!(floor.default_min_sleep, 10);
    assert_eq!(floor.default_increase_factor, 50);
    assert_eq!(floor.first_delay_ms, 50);
    let policy = RetryPolicy::builder()
        .base_delay(Duration::from_millis(50))
        .min_delay(Duration::from_millis(10))
        .jitter(Jitter::None)
        .build()?;
    assert_eq!(policy.delay_for(0), Duration::from_millis(50));

    // The flat curve and the binding ceiling.
    let flat = &quirks.an_equal_floor_and_ceiling_flattens_the_curve;
    assert!(flat.delays_ms.iter().all(|delay| *delay == 500));
    let ceiling = &quirks.the_ceiling_binds_and_the_delay_stops_growing;
    assert_eq!(ceiling.delays_ms.last(), Some(&10_000));

    // The upstream helper retries every failure; this crate retries only transient ones.
    let catches = &quirks.every_failure_is_retried_by_the_helper;
    assert_eq!(catches.catches, "catch (err)");
    assert!(fixture.integration_helper.retries_on_any_error);
    assert_eq!(RetryPolicy::default().scope(), RetryScope::RepeatableOnly);
    assert!(!RetryScope::RepeatableOnly.admits(Method::Post));

    for (name, note, decision) in [
        ("unbounded", &unbounded.note, &unbounded.rust_decision),
        ("abort_order", &order.note, &order.rust_decision),
        ("abort_differs", &abort.note, &abort.rust_decision),
        ("no_jitter", &jitter.note, &jitter.rust_decision),
        ("guidance", &guidance.note, &guidance.rust_decision),
        ("floor", &floor.note, &floor.rust_decision),
        ("flat", &flat.note, &flat.rust_decision),
        ("ceiling", &ceiling.note, &ceiling.rust_decision),
        ("catches", &catches.note, &catches.rust_decision),
    ] {
        assert!(!note.is_empty(), "{name} records no observation");
        assert!(!decision.is_empty(), "{name} records no decision");
    }
    Ok(())
}

#[test]
fn a_deadline_ends_a_sequence_the_recorded_client_would_run_forever() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    assert!(!fixture.reference_quirks.production_polling_is_unbounded.has_deadline);

    let mut scripted = ScriptedTransport::new();
    for _ in 0..64 {
        scripted = scripted.respond(Response::new(StatusCode::new(503)?, Headers::new(), Vec::new())?);
    }
    let clock = Arc::new(TestClock::new());
    let transport = RetryingTransport::new(Arc::new(scripted), Arc::clone(&clock) as Arc<dyn Clock>)
        .with_policy(
            RetryPolicy::builder()
                .base_delay(Duration::from_millis(50))
                .min_delay(Duration::from_millis(10))
                .max_delay(Duration::from_secs(10))
                .deadline(Duration::from_secs(5))
                .max_attempts(1_000)
                .jitter(Jitter::None)
                .build()?,
        )
        .with_jitter_source(Arc::new(FixedJitter::new(0)));

    let request = Request::builder(Method::Get, RequestUrl::new("https://witness.example/operations/x")?).build()?;
    let answer = block_on(transport.execute(request));
    assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(503));
    // 50+100+200+400+800+1600 = 3150; the next wait of 3200 would pass five seconds.
    assert_eq!(
        clock.recorded_sleeps().iter().map(Duration::as_millis).sum::<u128>(),
        3_150,
    );
    assert!(clock.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[test]
fn guidance_the_recorded_client_ignores_is_honoured_and_capped() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    assert!(fixture.server_guidance_scan.matches.values().all(|count| *count == 0));

    let mut headers = Headers::new();
    headers.insert(HeaderName::new("Retry-After")?, HeaderValue::new("3600")?)?;
    let scripted = ScriptedTransport::new()
        .respond(Response::new(StatusCode::new(429)?, headers, Vec::new())?)
        .respond(Response::new(StatusCode::new(200)?, Headers::new(), Vec::new())?);

    let clock = Arc::new(TestClock::new());
    let transport = RetryingTransport::new(Arc::new(scripted), Arc::clone(&clock) as Arc<dyn Clock>).with_policy(
        RetryPolicy::builder()
            .max_attempts(3)
            .jitter(Jitter::None)
            .without_deadline()
            .retry_after(RetryAfterPolicy::Honor {
                maximum: Duration::from_secs(30),
            })
            .build()?,
    );

    let request = Request::builder(Method::Get, RequestUrl::new("https://witness.example/ksn?pre=E1")?).build()?;
    let answer = block_on(transport.execute(request));
    assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(200));
    // Asked for an hour, capped at 30 s.
    assert_eq!(clock.recorded_sleeps(), [Duration::from_secs(30)]);
    Ok(())
}

#[test]
fn a_post_the_helper_would_have_repeated_is_not_repeated() -> Result<(), Box<dyn Error>> {
    let fixture = fixture()?;
    assert!(fixture.integration_helper.retries_on_any_error);

    let scripted = Arc::new(
        ScriptedTransport::new()
            .respond(Response::new(StatusCode::new(503)?, Headers::new(), Vec::new())?)
            .respond(Response::new(StatusCode::new(200)?, Headers::new(), Vec::new())?),
    );
    let observer = Arc::new(GiveUpRecorder::default());
    let transport = RetryingTransport::new(Arc::clone(&scripted) as Arc<dyn Transport>, Arc::new(TestClock::new()))
        .with_policy(RetryPolicy::builder().max_attempts(5).jitter(Jitter::None).build()?)
        .with_observer(Arc::clone(&observer) as Arc<dyn RetryObserver>);

    let request = Request::builder(Method::Post, RequestUrl::new("https://witness.example/receipts")?)
        .body(br#"{"v":"KERI10JSON"}"#.to_vec())
        .build()?;
    let answer = block_on(transport.execute(request));
    assert_eq!(answer.map(|response| response.status().as_u16()).ok(), Some(503));
    assert_eq!(scripted.answered(), 1, "the POST was repeated");
    assert_eq!(
        observer.give_ups().first().map(|event| event.reason),
        Some(StopReason::MethodNotRepeatable),
    );
    Ok(())
}

/// Records why each sequence ended.
#[derive(Debug, Default)]
struct GiveUpRecorder {
    events: std::sync::Mutex<Vec<GiveUpEvent>>,
}

impl GiveUpRecorder {
    fn give_ups(&self) -> Vec<GiveUpEvent> {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl RetryObserver for GiveUpRecorder {
    fn on_give_up(&self, event: &GiveUpEvent) {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(event.clone());
    }
}
