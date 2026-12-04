//! Retries, timeouts, cancellation and streams through the public API, on tokio's paused clock.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use keri_http_client::keri_http::header::Headers;
use keri_http_client::keri_http::message::{Method, Request, Response, StatusCode};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::retry::{Clock, Jitter, RetryPolicy, RetryingTransport, TokioClock};
use keri_http_client::{ScriptedStream, ScriptedTransport, Transport, TransportError};
use tokio::time::Instant;

fn get() -> Result<Request, Box<dyn Error>> {
    Ok(Request::builder(Method::Get, RequestUrl::new("https://witness.example/ksn?pre=E1")?).build()?)
}

fn status(code: u16) -> Result<Response, Box<dyn Error>> {
    Ok(Response::new(StatusCode::new(code)?, Headers::new(), Vec::new())?)
}

fn retrying(inner: &Arc<ScriptedTransport>) -> Result<RetryingTransport, Box<dyn Error>> {
    Ok(RetryingTransport::new(
        Arc::clone(inner) as Arc<dyn Transport>,
        Arc::new(TokioClock) as Arc<dyn Clock>,
    )
    .with_policy(
        RetryPolicy::builder()
            .max_attempts(5)
            .base_delay(Duration::from_millis(50))
            .jitter(Jitter::None)
            .build()?,
    ))
}

#[tokio::test(start_paused = true)]
async fn timeouts_and_transient_statuses_are_retried_on_schedule() -> Result<(), Box<dyn Error>> {
    let inner = Arc::new(
        ScriptedTransport::new()
            .fail(TransportError::Timeout { milliseconds: 30_000 })
            .respond(status(503)?)
            .fail(TransportError::connect("refused"))
            .respond(status(200)?),
    );
    let started = Instant::now();
    let response = retrying(&inner)?.execute(get()?).await?;
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(inner.answered(), 4);
    // 50 + 100 + 200 ms of paused time.
    assert_eq!(started.elapsed(), Duration::from_millis(350));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_policy_deadline_ends_the_sequence_on_the_tokio_clock() -> Result<(), Box<dyn Error>> {
    let inner = ScriptedTransport::new();
    for _ in 0..20 {
        inner.push_response(status(503)?);
    }
    let inner = Arc::new(inner);
    let transport = RetryingTransport::new(Arc::clone(&inner) as Arc<dyn Transport>, Arc::new(TokioClock)).with_policy(
        RetryPolicy::builder()
            .max_attempts(100)
            .base_delay(Duration::from_millis(50))
            .deadline(Duration::from_secs(1))
            .jitter(Jitter::None)
            .build()?,
    );
    let started = Instant::now();
    let response = transport.execute(get()?).await?;
    assert_eq!(response.status().as_u16(), 503);
    // 50 + 100 + 200 + 400 = 750 ms; the next 800 ms wait would pass the deadline.
    assert_eq!(started.elapsed(), Duration::from_millis(750));
    assert_eq!(inner.answered(), 5);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cancelling_during_a_wait_stops_the_sequence() -> Result<(), Box<dyn Error>> {
    let inner = Arc::new(
        ScriptedTransport::new()
            .respond(status(503)?)
            .respond(status(503)?)
            .respond(status(200)?),
    );
    let transport = retrying(&inner)?;
    // The second wait runs from 50 to 150 ms; cancel inside it.
    let outcome = tokio::time::timeout(Duration::from_millis(75), transport.execute(get()?)).await;
    assert!(outcome.is_err());
    assert_eq!(inner.answered(), 2);
    assert_eq!(inner.remaining(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stream_is_opened_once_and_read_until_it_goes_quiet() -> Result<(), Box<dyn Error>> {
    let inner = Arc::new(
        ScriptedTransport::new().stream(
            ScriptedStream::new(StatusCode::new(200)?, Headers::new())
                .chunk(b"data: one\n\n".to_vec())
                .chunk(Vec::new())
                .chunk(b"data: two\n\n".to_vec())
                .hold_open(),
        ),
    );
    let transport: Arc<dyn Transport> = Arc::new(retrying(&inner)?);
    let mut stream = transport.open(get()?).await?;
    assert_eq!(stream.next_chunk().await?, Some(b"data: one\n\n".to_vec()));
    assert_eq!(stream.next_chunk().await?, Some(b"data: two\n\n".to_vec()));
    // The stream stays open; the consumer bounds its own wait.
    assert!(
        tokio::time::timeout(Duration::from_secs(60), stream.next_chunk())
            .await
            .is_err()
    );
    assert_eq!(inner.answered(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_failure_mid_stream_reaches_the_consumer_once() -> Result<(), Box<dyn Error>> {
    let inner = ScriptedTransport::new().stream(
        ScriptedStream::new(StatusCode::new(200)?, Headers::new())
            .chunk(b"data: one\n\n".to_vec())
            .fail(TransportError::Timeout { milliseconds: 150 }),
    );
    let mut stream = inner.open(get()?).await?;
    assert!(stream.next_chunk().await?.is_some());
    assert!(matches!(
        stream.next_chunk().await,
        Err(TransportError::Timeout { milliseconds: 150 })
    ));
    assert_eq!(stream.next_chunk().await?, None);
    Ok(())
}
