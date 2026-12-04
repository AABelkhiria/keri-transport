# keri-http

HTTP messages for KERI services in Rust, with no I/O and no dependencies. The wire formats are
checked against [keripy](https://github.com/WebOfTrust/keripy).

| Module | Purpose |
|---|---|
| `header` | Validated header names and values, and a collection that refuses duplicates |
| `url` | An absolute `http` or `https` URL, kept byte for byte |
| `message` | `Request`, `Response`, `Method` and `StatusCode`, with bounded bodies |
| `media` | The content types and header names KERI uses over HTTP |
| `cesr` | A CESR stream as one request per message, and back |
| `sse` | An incremental reader for server-sent event streams |

## Use

```bash
cargo add keri-http
```

```rust
use keri_http::header::{HeaderName, HeaderValue};
use keri_http::media;
use keri_http::message::{Method, Request};
use keri_http::url::RequestUrl;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let request = Request::builder(Method::Post, RequestUrl::new("https://witness.example/receipts")?)
        .header(HeaderName::new("Content-Type")?, HeaderValue::new(media::CESR_JSON)?)
        .body(br#"{"v":"KERI10JSON00012b_"}"#.to_vec())
        .build()?;

    assert_eq!(request.url().path(), "/receipts");
    Ok(())
}
```

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test
```

Fixtures are generated from a pinned keripy:

```bash
uv run --locked --python 3.12 --project tools/reference-vectors python tools/reference-vectors/regenerate.py --check
```

Fuzz targets (`cesr`, `sse`, `message`) need a nightly toolchain:

```bash
cargo +nightly-2026-08-03 fuzz run cesr
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
