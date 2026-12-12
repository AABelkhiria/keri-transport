# Changelog

> Following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
> and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Require keri-http-client 0.1.1.

### Fixed

- Require serde_json 1.0.157.

## [0.1.1] - 2026-12-08

### Fixed

- An empty `KERI-AID` header names nobody: it no longer replaces the identifier an OOBI's record
  holds.

## [0.1.0] - 2026-12-04

### Added

- `url`: `OobiUrl`, the OOBI URL forms.
- `record`: `OobiRecord`, serialized with keripy's field names, `State` and `Cue`.
- `store`: the `OobiStore` trait and `MemoryOobiStore`.
- `oobiery`: `Oobiery`, the resolution state machine, and the `Handler` trait.
- `resolver`: `Resolver`, which drives an `Oobiery` over a transport.
- `moment`: `Moment`, a UTC timestamp written as keripy writes it.
