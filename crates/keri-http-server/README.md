# keri-http-server

The [axum](https://crates.io/crates/axum) routes KERI services share, in Rust: CESR streams
received over HTTP and OOBI answers. Statuses are checked against
[keripy](https://github.com/WebOfTrust/keripy).

| Module | Purpose |
|---|---|
| `ingest` | `POST /` and `PUT /`: a received CESR stream handed to the application |
| `oobi` | `GET /oobi/...`, answered by the application |

The application supplies what happens to a stream (`Destinations`, `Sink`) and what an OOBI
answers (`OobiAnswerer`). The crate does not parse or verify KERI messages.

## Use

```bash
cargo add keri-http-server
```

```rust
use std::sync::Arc;

use keri_http_server::ingest::{self, Destinations, Reply, Sink};
use keri_http_server::Refusal;

struct Witness;

impl Destinations for Witness {
    type Sink = Self;

    async fn resolve(&self, _destination: Option<&str>) -> Result<Self, Refusal> {
        Ok(Self)
    }
}

impl Sink for Witness {
    async fn deliver(self, stream: Vec<u8>) -> Result<Reply, Refusal> {
        // Parse the whole stream; refuse one that does not parse with `Refusal::bad_request`.
        // Hand each message on, whatever becomes of it.
        let _ = stream;
        // `204`: the stream was received, not that its messages were accepted.
        Ok(Reply::Accepted)
    }
}

let router: keri_http_server::axum::Router = ingest::router(Arc::new(Witness));
```

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test
```

Fixtures are generated from a pinned keripy:

```bash
uv run --locked --project tools/reference-vectors python tools/reference-vectors/regenerate.py --check
```

The fuzz target needs a nightly toolchain:

```bash
cargo +nightly-2026-08-03 fuzz run ingest
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
