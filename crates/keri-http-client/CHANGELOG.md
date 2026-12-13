# Changelog

> Following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
> and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.2] - 2026-12-13

### Changed

- TLS uses the Graviola crypto provider, and offers the post-quantum X25519MLKEM768 key exchange
  first. `HttpTransportBuilder::build` refuses a CPU Graviola cannot use with
  `TransportError::Connect`.
- Require getrandom 0.4.4.

## [0.1.1] - 2026-12-09

### Added

- `AddressPolicy`: which addresses a transport may connect to, checked on the resolved address.
- `HttpTransportBuilder::address_policy` and `HttpTransport::address_policy`.
- `Resolver` and `HttpTransportBuilder::resolver`, to look host names up another way.

### Changed

- `HttpTransport` refuses link-local, metadata, multicast, broadcast and reserved addresses
  with `TransportError::Refused`.

## [0.1.0] - 2026-12-04

### Added

- `Transport`: `execute` for a whole response, `open` for a streamed one.
- `HttpTransport`, over hyper and rustls, with deadlines and bounded response bodies.
- `ResponseStream` and `BodyStream`, for streamed bodies.
- `ScriptedTransport` and `ScriptedStream`, for tests.
- `retry`: `RetryingTransport` and `RetryPolicy`, with backoff, jitter and `Retry-After`.
- `RequestOrigin`, a request's method and path without its query.
- `cesr::post_stream`, which sends a CESR stream as one `POST` per message.
- `events::EventStream`, which reads a streamed response as server-sent events.
- `TransportError`.
