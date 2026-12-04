# keri-transport

Rust crates for moving [KERI](https://keri.one) messages over HTTP. Each crate is versioned and
published on its own.

| Crate | Purpose |
|---|---|
| [keri-http](crates/keri-http) | HTTP messages for KERI: headers, URLs, requests, responses, CESR over HTTP and server-sent events |
| [keri-http-client](crates/keri-http-client) | The HTTP client, with deadlines, retries and streaming |
| [keri-http-server](crates/keri-http-server) | The axum routes for received CESR streams and OOBI answers |
| [keri-http-auth](crates/keri-http-auth) | HTTP message signatures and request authentication |
| [keri-oobi](crates/keri-oobi) | OOBI resolution: the URL grammar, records and the resolution state machine |

`keri-http` has no dependencies. `keri-http-client`, `keri-http-server` and `keri-http-auth` build
on it, and `keri-oobi` builds on `keri-http-client`.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

Fixtures, fuzz targets and benchmarks live in each crate; its README says how to run them.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
