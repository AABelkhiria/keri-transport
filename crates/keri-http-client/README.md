# keri-http-client

The HTTP client for KERI services in Rust. It sends
[keri-http](https://crates.io/crates/keri-http) requests over hyper and rustls, with deadlines,
bounded response bodies, optional retries and streamed responses.

| Module | Purpose |
|---|---|
| `transport` | The `Transport` trait: `execute` for a whole response, `open` for a stream |
| `http_client` | `HttpTransport` and its builder |
| `stream` | `ResponseStream`, a response read chunk by chunk |
| `scripted` | `ScriptedTransport`, answers from a script for tests |
| `retry` | `RetryingTransport` and `RetryPolicy` |
| `cesr` | `post_stream`, a CESR stream sent as one `POST` per message |
| `events` | `EventStream`, a streamed response read as server-sent events |

## Use

```bash
cargo add keri-http-client
```

```rust,no_run
use keri_http_client::keri_http::message::{Method, Request};
use keri_http_client::keri_http::url::RequestUrl;
use keri_http_client::{HttpTransport, Transport};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Build one transport and share it; it holds the connection pool.
    let transport = HttpTransport::new()?;

    let url = RequestUrl::new("https://witness.example/oobi")?;
    let response = transport.execute(Request::builder(Method::Get, url).build()?).await?;
    println!("{} {} bytes", response.status(), response.body().len());
    Ok(())
}
```

`http://` is allowed only to loopback unless the builder says otherwise. Link-local and metadata
addresses are always refused, judged on the address a host resolves to; `AddressPolicy` can also
deny loopback and private ranges.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test
```

Fuzz targets (`retry`, `transport`) need a nightly toolchain:

```bash
cargo +nightly-2026-08-03 fuzz run retry
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
