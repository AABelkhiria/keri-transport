//! [`HttpTransport`] costs: building one, and a plain and a streamed GET over loopback.

use std::error::Error;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use keri_http_client::keri_http::message::{Method, Request};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{HttpTransport, Transport};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;

const BODY: &[u8] = br#"{"v":"KERI10JSON000000_","t":"rpy","r":"/ksn/E1"}"#;

/// Answers every request on a connection: chunked events for `/events`, a fixed body otherwise.
async fn serve(mut stream: TcpStream) -> Result<(), std::io::Error> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                return Ok(());
            }
            buffer.extend_from_slice(chunk.get(..read).unwrap_or_default());
            continue;
        };
        let events = buffer.starts_with(b"GET /events ");
        buffer.drain(..end.saturating_add(4));
        let mut answer = Vec::new();
        if events {
            answer.extend_from_slice(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
            );
            for _ in 0..4 {
                answer.extend_from_slice(format!("{:x}\r\n", BODY.len() + 8).as_bytes());
                answer.extend_from_slice(b"data: ");
                answer.extend_from_slice(BODY);
                answer.extend_from_slice(b"\n\n\r\n");
            }
            answer.extend_from_slice(b"0\r\n\r\n");
        } else {
            answer.extend_from_slice(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                    BODY.len()
                )
                .as_bytes(),
            );
            answer.extend_from_slice(BODY);
        }
        stream.write_all(&answer).await?;
    }
}

/// Starts the server and returns its port.
fn start(runtime: &Runtime) -> Result<u16, Box<dyn Error>> {
    let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
    let port = listener.local_addr()?.port();
    runtime.spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream));
        }
    });
    Ok(port)
}

fn benchmark_build(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("setup");
    group.sample_size(20);
    group.bench_function("http_transport_build", |bencher| {
        bencher.iter(|| {
            HttpTransport::builder()
                .deadline(Duration::from_secs(30))
                .build()
                .is_ok()
        });
    });
    group.finish();
}

fn benchmark_loopback(criterion: &mut Criterion) {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else {
        return;
    };
    let Ok(port) = start(&runtime) else {
        return;
    };
    let Ok(transport) = HttpTransport::new() else {
        return;
    };
    let request = |path: &str| {
        RequestUrl::new(format!("http://127.0.0.1:{port}{path}"))
            .ok()
            .and_then(|url| Request::builder(Method::Get, url).build().ok())
    };
    let (Some(ksn), Some(events)) = (request("/ksn?pre=E1"), request("/events")) else {
        return;
    };

    criterion.bench_function("loopback/get", |bencher| {
        bencher.iter(|| {
            runtime
                .block_on(transport.execute(ksn.clone()))
                .map(|response| response.body().len())
        });
    });

    criterion.bench_function("loopback/stream_four_chunks", |bencher| {
        bencher.iter(|| {
            runtime.block_on(async {
                let mut stream = transport.open(events.clone()).await.ok()?;
                let mut total = 0_usize;
                while let Ok(Some(chunk)) = stream.next_chunk().await {
                    total = total.saturating_add(chunk.len());
                }
                Some(total)
            })
        });
    });
}

criterion_group!(benches, benchmark_build, benchmark_loopback);
criterion_main!(benches);
