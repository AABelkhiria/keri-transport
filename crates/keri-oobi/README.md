# keri-oobi

KERI OOBI resolution in Rust, following [keripy](https://github.com/WebOfTrust/keripy)'s `Oobiery`:
the OOBI URL grammar, durable records, and a state machine that fetches, retries and aggregates.

| Module | Purpose |
|---|---|
| `url` | `OobiUrl`, the OOBI URL forms |
| `record` | `OobiRecord`, with keripy's field names, and `Cue` |
| `store` | The `OobiStore` trait and `MemoryOobiStore` |
| `oobiery` | `Oobiery`, the state machine with no I/O, and the `Handler` trait |
| `resolver` | `Resolver`, which drives an `Oobiery` over a `keri-http-client` transport |
| `moment` | `Moment`, the timestamp records carry |

The application supplies a `Handler` that parses and verifies the CESR streams and schemas OOBIs
serve; the crate does neither.

## Use

```bash
cargo add keri-oobi
```

```rust,no_run
use std::sync::Arc;

use keri_oobi::error::BoxError;
use keri_oobi::keri_http_client::HttpTransport;
use keri_oobi::moment::Moment;
use keri_oobi::oobiery::{Handler, Ingest, Oobiery, Served};
use keri_oobi::resolver::Resolver;
use keri_oobi::store::MemoryOobiStore;

struct Keystore;

impl Keystore {
    fn parse(&mut self, _stream: &[u8]) -> Result<(), BoxError> {
        Ok(())
    }

    fn knows(&self, _aid: &str) -> bool {
        false
    }
}

impl Handler for Keystore {
    fn ingest(&mut self, served: &Served<'_>) -> Result<Ingest, BoxError> {
        // Parse and verify every message; refuse the stream if any fails.
        if self.parse(served.stream()).is_err() {
            return Ok(Ingest::Refused);
        }
        // Accept only if the identifier the OOBI names is now known.
        Ok(match served.cid().or(served.aid()) {
            Some(aid) if self.knows(aid) => Ingest::Accepted,
            _ => Ingest::Refused,
        })
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let oobiery = Oobiery::new(MemoryOobiStore::new());
    let mut resolver = Resolver::new(oobiery, Keystore, Arc::new(HttpTransport::new()?));

    let url = "https://witness.example/oobi/EBfdlu8R27Fbx-ehrqwImnK-8Cm79sqbAQ4MmvEAYqao/witness";
    resolver.queue(url, Some("Alice"), Moment::now())?;
    for cue in resolver.round(Moment::now()).await? {
        println!("{} {}", cue.state.as_str(), cue.url);
    }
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
uv run --locked --project tools/reference-vectors python tools/reference-vectors/regenerate.py --check
```

Fuzz targets (`url`, `oobiery`) need a nightly toolchain:

```bash
cargo +nightly-2026-08-03 fuzz run url
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
