# Changelog

> Following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
> and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Require serde_json 1.0.157.

## [0.1.0] - 2026-12-04

### Added

- `ingest`: routes for `POST /` and `PUT /` that hand a received CESR stream to the application
  through `Destinations` and `Sink`.
- `oobi`: the `/oobi` routes, answered through `OobiAnswerer`.
- `Refusal`, the error the routes answer with.
- `blocking`, which runs blocking work on tokio's blocking pool.
