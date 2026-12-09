//! [`HttpTransport`] against an in-process HTTP/1.1 server on loopback.

#[path = "support/loopback.rs"]
mod loopback;

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use keri_http_client::keri_http::error::HttpError;
use keri_http_client::keri_http::header::{HeaderName, HeaderValue};
use keri_http_client::keri_http::message::{DEFAULT_RESPONSE_BODY_LIMIT, Method, Request};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{HttpTransport, Transport, TransportError};
use tokio::net::TcpListener;

use crate::loopback::{Behaviour, Loopback, Step, chunk, chunked_head, last_chunk};

/// Long enough never to fire in a passing test.
const GENEROUS: Duration = Duration::from_secs(10);

fn transport() -> Result<HttpTransport, Box<dyn Error>> {
    Ok(HttpTransport::builder().deadline(GENEROUS).build()?)
}

fn get(url: &str) -> Result<Request, Box<dyn Error>> {
    Ok(Request::builder(Method::Get, RequestUrl::new(url)?).build()?)
}

#[tokio::test]
async fn every_method_reaches_the_wire_with_its_body() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply(
        "200 OK",
        &[("Content-Type", "application/json")],
        br#"{"ok":true}"#,
    ))
    .await?;
    let sender = transport()?;

    for (index, method) in Method::ALL.iter().copied().enumerate() {
        let body = format!(r#"{{"n":{index}}}"#);
        let request = Request::builder(method, RequestUrl::new(server.url(&format!("/receipts?n={index}")))?)
            .header(HeaderName::new("Content-Type")?, HeaderValue::new("application/json")?)
            .header(HeaderName::new("CESR-ATTACHMENT")?, HeaderValue::new("-AAB")?)
            .body(body.clone().into_bytes())
            .build()?;
        let response = sender.execute(request).await?;
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.body(), br#"{"ok":true}"#);
        assert_eq!(response.headers().get("content-type"), Some("application/json"));

        let seen = server.seen();
        let last = seen.last().ok_or("the server saw no request")?;
        assert_eq!(last.request_line, format!("{method} /receipts?n={index} HTTP/1.1"));
        assert_eq!(last.header("cesr-attachment"), Some("-AAB"));
        assert_eq!(last.body, body.as_bytes());
        assert_eq!(last.header("content-length"), Some(body.len().to_string().as_str()));
    }
    Ok(())
}

#[tokio::test]
async fn a_request_without_a_body_sends_none() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply("204 No Content", &[], b"")).await?;
    let response = transport()?.execute(get(&server.url("/ksn?pre=E1"))?).await?;
    assert_eq!(response.status().as_u16(), 204);
    assert_eq!(response.body(), b"");

    let seen = server.seen();
    let first = seen.first().ok_or("the server saw no request")?;
    assert_eq!(first.body, b"");
    assert_eq!(first.header("content-length"), None);
    Ok(())
}

#[tokio::test]
async fn the_path_reaches_the_wire_unrewritten() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply("200 OK", &[], b"")).await?;
    let sender = transport()?;
    let targets = [
        "/oobi/..",
        "/a/./b/../c",
        "/oobi/a%20name%20with%20%C3%B1!",
        "/%2e%2E/x?pre=E1&fn=0",
        "/log?",
    ];
    for target in targets {
        sender.execute(get(&server.url(target))?).await?;
    }
    let lines: Vec<String> = server.seen().into_iter().map(|seen| seen.request_line).collect();
    let expected: Vec<String> = targets.iter().map(|target| format!("GET {target} HTTP/1.1")).collect();
    assert_eq!(lines, expected);
    Ok(())
}

#[tokio::test]
async fn a_non_success_status_is_a_response() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply(
        "404 Not Found",
        &[("Content-Type", "text/plain")],
        b"missing",
    ))
    .await?;
    let response = transport()?.execute(get(&server.url("/ksn?pre=E1"))?).await?;
    assert!(response.status().is_client_error());
    assert_eq!(response.body(), b"missing");
    Ok(())
}

#[tokio::test]
async fn the_default_limit_admits_a_sixteen_mebibyte_answer_and_no_more() -> Result<(), Box<dyn Error>> {
    assert_eq!(DEFAULT_RESPONSE_BODY_LIMIT, 16 * 1024 * 1024);
    let exact = Loopback::start(Behaviour::reply(
        "200 OK",
        &[],
        &vec![b'e'; DEFAULT_RESPONSE_BODY_LIMIT],
    ))
    .await?;
    let response = transport()?.execute(get(&exact.url("/log?pre=E1&fn=0"))?).await?;
    assert_eq!(response.body().len(), DEFAULT_RESPONSE_BODY_LIMIT);

    let over = Loopback::start(Behaviour::reply(
        "200 OK",
        &[],
        &vec![b'e'; DEFAULT_RESPONSE_BODY_LIMIT + 1],
    ))
    .await?;
    let outcome = transport()?.execute(get(&over.url("/log?pre=E1&fn=0"))?).await;
    assert!(
        matches!(outcome, Err(TransportError::ResponseBodyTooLarge { limit, .. }) if limit == DEFAULT_RESPONSE_BODY_LIMIT),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test]
async fn reading_stops_at_the_request_limit() -> Result<(), Box<dyn Error>> {
    let body = vec![b'x'; 64 * 1024];
    let server = Loopback::start(Behaviour::reply("200 OK", &[], &body)).await?;
    let request = Request::builder(Method::Get, RequestUrl::new(server.url("/big"))?)
        .response_limit(1024)
        .build()?;

    match transport()?.execute(request).await {
        Err(TransportError::ResponseBodyTooLarge { limit, actual }) => {
            assert_eq!(limit, 1024);
            // Stopped at the first frame past the limit.
            assert!(actual > 1024 && actual < body.len(), "{actual}");
        }
        other => return Err(format!("expected a limit failure, got {other:?}").into()),
    }

    let exact = Request::builder(Method::Get, RequestUrl::new(server.url("/big"))?)
        .response_limit(body.len())
        .build()?;
    assert_eq!(transport()?.execute(exact).await?.body().len(), body.len());
    Ok(())
}

#[tokio::test]
async fn a_hung_server_trips_the_default_deadline() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![Step::Hold])).await?;
    let sender = HttpTransport::builder().deadline(Duration::from_millis(150)).build()?;
    let outcome = sender.execute(get(&server.url("/slow"))?).await;
    assert!(
        matches!(outcome, Err(TransportError::Timeout { milliseconds: 150 })),
        "{outcome:?}"
    );
    assert_eq!(server.accepted(), 1);
    Ok(())
}

#[tokio::test]
async fn a_request_deadline_overrides_the_default() -> Result<(), Box<dyn Error>> {
    let hung = Loopback::start(Behaviour::steps(vec![Step::Hold])).await?;
    let request = Request::builder(Method::Get, RequestUrl::new(hung.url("/slow"))?)
        .deadline(Duration::from_millis(120))
        .build()?;
    let outcome = transport()?.execute(request).await;
    assert!(
        matches!(outcome, Err(TransportError::Timeout { milliseconds: 120 })),
        "{outcome:?}"
    );

    let slow = Loopback::start(Behaviour::steps(vec![
        Step::Pause(Duration::from_millis(250)),
        Step::Write(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec()),
    ]))
    .await?;
    let short_default = HttpTransport::builder().deadline(Duration::from_millis(50)).build()?;
    let request = Request::builder(Method::Get, RequestUrl::new(slow.url("/slow"))?)
        .deadline(GENEROUS)
        .build()?;
    assert_eq!(short_default.execute(request).await?.body(), b"ok");
    Ok(())
}

#[tokio::test]
async fn the_deadline_covers_reading_the_body() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![
        Step::Write(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nfive!".to_vec()),
        Step::Hold,
    ]))
    .await?;
    let sender = HttpTransport::builder().deadline(Duration::from_millis(150)).build()?;
    let outcome = sender.execute(get(&server.url("/trickle"))?).await;
    assert!(
        matches!(outcome, Err(TransportError::Timeout { milliseconds: 150 })),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_closed_port_is_a_connection_failure() -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    drop(listener);

    let url = format!("http://127.0.0.1:{port}/a?secret=1");
    let outcome = transport()?.execute(get(&url)?).await;
    let Err(TransportError::Connect { message }) = outcome else {
        return Err(format!("expected a connect failure, got {outcome:?}").into());
    };
    assert!(!message.is_empty() && message.chars().count() <= 256, "{message}");
    assert!(!message.contains("secret"), "{message}");
    Ok(())
}

#[tokio::test]
async fn a_server_that_hangs_up_is_a_connection_failure() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(Vec::new())).await?;
    let outcome = transport()?.execute(get(&server.url("/rude"))?).await;
    assert!(matches!(outcome, Err(TransportError::Connect { .. })), "{outcome:?}");
    Ok(())
}

#[tokio::test]
async fn an_invalid_status_is_refused() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![Step::Write(
        b"HTTP/1.1 999 Nonsense\r\nContent-Length: 0\r\n\r\n".to_vec(),
    )]))
    .await?;
    let outcome = transport()?.execute(get(&server.url("/odd"))?).await;
    assert!(
        matches!(
            outcome,
            Err(TransportError::Http {
                source: HttpError::InvalidStatus { status: 999 }
            })
        ),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_repeated_single_valued_header_fails_the_response() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply(
        "200 OK",
        &[("Content-Type", "application/json"), ("Content-Type", "text/plain")],
        b"{}",
    ))
    .await?;
    let outcome = transport()?.execute(get(&server.url("/dup"))?).await;
    assert!(matches!(outcome, Err(TransportError::Http { .. })), "{outcome:?}");
    Ok(())
}

#[tokio::test]
async fn an_added_single_valued_header_is_enforced_and_others_keep_their_first_value() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply(
        "200 OK",
        &[
            ("Signature", "a"),
            ("Signature", "b"),
            ("Vary", "first"),
            ("Vary", "second"),
        ],
        b"{}",
    ))
    .await?;

    let lenient = transport()?.execute(get(&server.url("/a"))?).await?;
    assert_eq!(lenient.headers().get("signature"), Some("a"));
    assert_eq!(lenient.headers().get("vary"), Some("first"));

    let strict = HttpTransport::builder()
        .deadline(GENEROUS)
        .single_valued_header(HeaderName::new("Signature")?)
        .build()?;
    let outcome = strict.execute(get(&server.url("/a"))?).await;
    assert!(matches!(outcome, Err(TransportError::Http { .. })), "{outcome:?}");
    Ok(())
}

#[tokio::test]
async fn plaintext_follows_the_policy() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply("200 OK", &[], b"ok")).await?;

    let strict = HttpTransport::builder().require_tls().build()?;
    let outcome = strict.execute(get(&server.url("/a"))?).await;
    assert!(
        matches!(
            outcome,
            Err(TransportError::Http {
                source: HttpError::InvalidUrl { .. }
            })
        ),
        "{outcome:?}"
    );
    assert_eq!(server.accepted(), 0);

    let localhost = server.url("/b").replace("127.0.0.1", "localhost");
    assert_eq!(transport()?.execute(get(&server.url("/a"))?).await?.body(), b"ok");
    assert_eq!(transport()?.execute(get(&localhost)?).await?.body(), b"ok");
    Ok(())
}

#[tokio::test]
async fn dropping_the_future_cancels_the_request() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![Step::AwaitClose])).await?;
    let sender = transport()?;
    let outcome = tokio::time::timeout(Duration::from_millis(200), sender.execute(get(&server.url("/x"))?)).await;
    assert!(outcome.is_err(), "the server never answers");
    tokio::time::timeout(GENEROUS, server.closed()).await?;
    Ok(())
}

#[tokio::test]
async fn one_transport_reuses_its_pool_behind_the_trait() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::reply("200 OK", &[], b"ok")).await?;
    let sender: Arc<dyn Transport> = Arc::new(transport()?);
    for index in 0..3 {
        assert_eq!(
            sender.execute(get(&server.url(&format!("/{index}")))?).await?.body(),
            b"ok"
        );
    }
    assert_eq!(server.seen().len(), 3);
    assert_eq!(server.accepted(), 1);
    Ok(())
}

#[tokio::test]
async fn a_stream_delivers_chunks_as_they_arrive() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![
        chunked_head("text/event-stream"),
        chunk(b"data: one\n\n"),
        Step::AwaitRelease,
        chunk(b"data: two\n\n"),
        last_chunk(),
    ]))
    .await?;
    let mut stream = transport()?.open(get(&server.url("/events"))?).await?;
    assert_eq!(stream.status().as_u16(), 200);
    assert_eq!(stream.headers().get("content-type"), Some("text/event-stream"));

    // Arrives while the server holds the rest back.
    assert_eq!(stream.next_chunk().await?, Some(b"data: one\n\n".to_vec()));
    server.release();
    assert_eq!(stream.next_chunk().await?, Some(b"data: two\n\n".to_vec()));
    assert_eq!(stream.next_chunk().await?, None);
    Ok(())
}

#[tokio::test]
async fn a_stream_has_no_total_size_limit() -> Result<(), Box<dyn Error>> {
    let mut steps = vec![chunked_head("text/event-stream")];
    steps.extend((0..8).map(|_| chunk(&[b'z'; 1024])));
    steps.push(last_chunk());
    let server = Loopback::start(Behaviour::steps(steps)).await?;
    let request = Request::builder(Method::Get, RequestUrl::new(server.url("/events"))?)
        .response_limit(16)
        .build()?;

    let mut stream = transport()?.open(request).await?;
    let mut total = 0;
    while let Some(chunk) = stream.next_chunk().await? {
        total += chunk.len();
    }
    assert_eq!(total, 8 * 1024);
    Ok(())
}

#[tokio::test]
async fn the_deadline_bounds_a_stream_only_until_its_headers() -> Result<(), Box<dyn Error>> {
    let hung = Loopback::start(Behaviour::steps(vec![Step::Hold])).await?;
    let short = HttpTransport::builder()
        .deadline(Duration::from_millis(150))
        .idle_timeout(GENEROUS)
        .build()?;
    let outcome = short.open(get(&hung.url("/events"))?).await;
    assert!(
        matches!(outcome, Err(TransportError::Timeout { milliseconds: 150 })),
        "{outcome:?}"
    );

    let late = Loopback::start(Behaviour::steps(vec![
        chunked_head("text/event-stream"),
        Step::Pause(Duration::from_millis(300)),
        chunk(b"data: late\n\n"),
        last_chunk(),
    ]))
    .await?;
    let mut stream = short.open(get(&late.url("/events"))?).await?;
    assert_eq!(stream.next_chunk().await?, Some(b"data: late\n\n".to_vec()));
    Ok(())
}

#[tokio::test]
async fn an_idle_stream_times_out() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![
        chunked_head("text/event-stream"),
        chunk(b"data: one\n\n"),
        Step::Hold,
    ]))
    .await?;
    let sender = HttpTransport::builder()
        .deadline(GENEROUS)
        .idle_timeout(Duration::from_millis(150))
        .build()?;
    let mut stream = sender.open(get(&server.url("/events"))?).await?;
    assert!(stream.next_chunk().await?.is_some());
    let outcome = stream.next_chunk().await;
    assert!(
        matches!(outcome, Err(TransportError::Timeout { milliseconds: 150 })),
        "{outcome:?}"
    );
    assert_eq!(stream.next_chunk().await?, None);

    // Unset, the idle timeout is the request's deadline.
    let request = Request::builder(Method::Get, RequestUrl::new(server.url("/events"))?)
        .deadline(Duration::from_millis(120))
        .build()?;
    let mut stream = transport()?.open(request).await?;
    assert!(stream.next_chunk().await?.is_some());
    assert!(matches!(
        stream.next_chunk().await,
        Err(TransportError::Timeout { milliseconds: 120 })
    ));
    Ok(())
}

#[tokio::test]
async fn a_server_closing_mid_stream_is_a_failure() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![
        chunked_head("text/event-stream"),
        chunk(b"data: one\n\n"),
    ]))
    .await?;
    let mut stream = transport()?.open(get(&server.url("/events"))?).await?;
    assert_eq!(stream.next_chunk().await?, Some(b"data: one\n\n".to_vec()));
    let outcome = stream.next_chunk().await;
    assert!(
        matches!(outcome, Err(TransportError::InvalidResponse { .. })),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test]
async fn dropping_a_stream_closes_the_connection() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![
        chunked_head("text/event-stream"),
        chunk(b"data: one\n\n"),
        Step::AwaitClose,
    ]))
    .await?;
    let mut stream = transport()?.open(get(&server.url("/events"))?).await?;
    assert!(stream.next_chunk().await?.is_some());
    drop(stream);
    tokio::time::timeout(GENEROUS, server.closed()).await?;
    Ok(())
}

#[tokio::test]
async fn a_stream_checks_its_headers_too() -> Result<(), Box<dyn Error>> {
    let server = Loopback::start(Behaviour::steps(vec![Step::Write(
        b"HTTP/1.1 200 OK\r\nContent-Type: a\r\nContent-Type: b\r\nContent-Length: 0\r\n\r\n".to_vec(),
    )]))
    .await?;
    let outcome = transport()?.open(get(&server.url("/events"))?).await;
    assert!(matches!(outcome, Err(TransportError::Http { .. })), "{outcome:?}");
    Ok(())
}

/// Refusing addresses, with host names answered from a script.
mod addresses {
    use std::collections::BTreeMap;
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use keri_http_client::keri_http::message::Response;
    use keri_http_client::{AddressPolicy, LookupFuture, Resolver};

    use super::*;

    /// Answers each name with its scripted addresses, and counts the lookups.
    #[derive(Debug, Default)]
    struct Scripted {
        hosts: BTreeMap<&'static str, Vec<IpAddr>>,
        asked: AtomicUsize,
    }

    impl Resolver for Scripted {
        fn lookup(&self, host: &str) -> LookupFuture {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let found = self.hosts.get(host).cloned().unwrap_or_default();
            Box::pin(async move { Ok(found) })
        }
    }

    fn scripted(hosts: &[(&'static str, &[&str])]) -> Result<Arc<Scripted>, Box<dyn Error>> {
        let mut script = Scripted::default();
        for (name, addresses) in hosts {
            let parsed: Result<Vec<IpAddr>, _> = addresses.iter().map(|address| address.parse()).collect();
            script.hosts.insert(name, parsed?);
        }
        Ok(Arc::new(script))
    }

    fn transport(resolver: &Arc<Scripted>, policy: AddressPolicy) -> Result<HttpTransport, Box<dyn Error>> {
        Ok(HttpTransport::builder()
            .allow_plaintext()
            .address_policy(policy)
            .resolver(Arc::clone(resolver) as Arc<dyn Resolver>)
            .build()?)
    }

    async fn server() -> Result<Loopback, Box<dyn Error>> {
        Loopback::start(Behaviour::reply("200 OK", &[], b"ok")).await
    }

    /// The server's URL with `host` in place of its address.
    fn named(server: &Loopback, host: &str) -> String {
        server.url("/a").replace("127.0.0.1", host)
    }

    fn refused(outcome: &Result<Response, TransportError>) -> bool {
        matches!(outcome, Err(TransportError::Refused { .. }))
    }

    #[tokio::test]
    async fn a_name_is_judged_by_the_address_it_resolves_to() -> Result<(), Box<dyn Error>> {
        let server = server().await?;
        let names = scripted(&[
            ("witness.example", &["127.0.0.1"]),
            ("metadata.example", &["169.254.169.254"]),
            ("mapped.example", &["::ffff:169.254.169.254"]),
            ("both.example", &["169.254.169.254", "127.0.0.1"]),
            ("inside.example", &["10.0.0.1", "fd00::1"]),
        ])?;
        let open = transport(&names, AddressPolicy::default())?;

        assert_eq!(
            open.execute(get(&named(&server, "witness.example"))?).await?.body(),
            b"ok"
        );
        assert!(refused(&open.execute(get(&named(&server, "metadata.example"))?).await));
        assert!(refused(&open.execute(get(&named(&server, "mapped.example"))?).await));
        // Only the allowed address of a name is connected to.
        assert_eq!(open.execute(get(&named(&server, "both.example"))?).await?.body(), b"ok");
        assert!(open.open(get(&named(&server, "metadata.example"))?).await.is_err());
        assert_eq!(server.accepted(), 2);

        let strict = transport(&names, AddressPolicy::new().deny_loopback().deny_private())?;
        for host in ["witness.example", "both.example", "inside.example"] {
            assert!(refused(&strict.execute(get(&named(&server, host))?).await), "{host}");
        }
        assert_eq!(server.accepted(), 2);
        assert_eq!(names.asked.load(Ordering::SeqCst), 8);
        Ok(())
    }

    #[tokio::test]
    async fn an_address_written_out_is_refused_without_a_lookup() -> Result<(), Box<dyn Error>> {
        let server = server().await?;
        let names = scripted(&[])?;
        let open = transport(&names, AddressPolicy::default())?;
        for url in [
            "http://169.254.169.254/latest/meta-data",
            "http://[::ffff:169.254.169.254]/a",
            "http://[fe80::1]/a",
            "https://100.100.100.200/a",
        ] {
            assert!(refused(&open.execute(get(url)?).await), "{url}");
        }
        assert_eq!(open.execute(get(&server.url("/a"))?).await?.body(), b"ok");

        let strict = transport(&names, AddressPolicy::new().deny_loopback())?;
        assert!(refused(&strict.execute(get(&server.url("/a"))?).await));
        assert!(refused(
            &strict.execute(get(&named(&server, "[::ffff:127.0.0.1]"))?).await
        ));
        assert_eq!(server.accepted(), 1);
        assert_eq!(names.asked.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[tokio::test]
    async fn a_redirect_is_answered_and_not_followed() -> Result<(), Box<dyn Error>> {
        let server = Loopback::start(Behaviour::reply(
            "302 Found",
            &[("Location", "http://169.254.169.254/latest/meta-data")],
            b"",
        ))
        .await?;
        let names = scripted(&[])?;
        let response = transport(&names, AddressPolicy::default())?
            .execute(get(&server.url("/oobi"))?)
            .await?;
        assert_eq!(response.status().as_u16(), 302);
        assert_eq!(server.accepted(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_name_without_an_address_fails_to_connect() -> Result<(), Box<dyn Error>> {
        let names = scripted(&[("nowhere.example", &[])])?;
        let outcome = transport(&names, AddressPolicy::default())?
            .execute(get("http://nowhere.example/a")?)
            .await;
        assert!(matches!(outcome, Err(TransportError::Connect { .. })), "{outcome:?}");
        Ok(())
    }
}
