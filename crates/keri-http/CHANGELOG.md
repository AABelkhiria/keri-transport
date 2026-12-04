# Changelog

> Following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
> and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-04

### Added

- `header`: `HeaderName`, `HeaderValue` and `Headers`.
- `url`: `RequestUrl`, an absolute `http` or `https` URL kept byte for byte.
- `message`: `Request`, `Response`, `Method` and `StatusCode`, with bounded bodies.
- `media`: the content types and header names KERI uses over HTTP.
- `cesr`: a CESR stream as one request per message, and back.
- `sse`: an incremental reader for server-sent event streams.
