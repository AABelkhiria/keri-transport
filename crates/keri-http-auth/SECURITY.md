# Security Policy

## Supported versions

Security fixes go to the latest `0.x` release. Older `0.x` versions are not patched.

## Reporting a vulnerability

Please don't open a public issue for something you think is exploitable. Use GitHub's
[private vulnerability reporting][gh-pvr] on this repository instead: *Security* → *Report a
vulnerability*.

[gh-pvr]: https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability

Include the version and platform, a reproduction, and the impact you expect. Use throwaway keys;
never send real seeds, salts, private keys or passcodes.

## Threat model

All header names and values, `Signature` and `Signature-Input` text, request methods and paths,
covered-component lists and signature material are treated as hostile.

The secret is the Ed25519 `Signer` (from keri-cesr) held by a `RequestSigner` or `ResponseSigner`.
It redacts its `Debug` output, exposes no raw bytes and zeroes its buffer on drop; this crate never
copies it out.

- Malformed input cannot panic: crate code has no `unsafe`, `unwrap`, `expect`, panicking macro or
  fallible indexing, and every rejection is a typed error.
- Every parser enforces a ceiling (`MAX_HEADER_VALUE_BYTES`, `MAX_HEADER_BYTES`,
  `MAX_SIGNATURE_INPUT_BYTES`, `MAX_SIGNATURE_BASE_BYTES`, `MAX_COMPONENTS` and others) before it
  allocates.
- The grammar is strict. Tags and values exclude every delimiter, so a field cannot be forged.
  Repeated header names, repeated labels, items without a value and unknown flags are refused, not
  normalized. When signing or verifying a response, an absent covered header is an error.
- `RequestVerifier` is lenient to accept what KERIA accepts: the sender chooses its coverage (even
  none), an absent covered header adds no line, and `keyid` is ignored; the key comes only from
  `KeyLookup`. Its rejections share one `Display` text, so they are safe to show a peer.
- Only the `Signature-Input` with the expected label is checked, and exactly one signature must
  carry that label.

## Randomness

This crate reads no entropy and no clock. Keys come from the caller and `created` is a parameter.

## Known limitations

- Replay is not detected by default. `ResponseVerifier` returns `created` to the caller, and
  `RequestVerifier` accepts any `created` until it is given a `Freshness`.
- `canonical_path` maps several raw paths to one, so they share a signature. Route on the canonical
  path, never the raw one.
- Where Signify implementations disagree about a header's spelling, both spellings are refused.

## Dependencies

The production dependencies are `keri-cesr` (with its `crypto` feature) and `keri-http`, both by
this crate's author. `cargo deny` and the resolved graph are reviewed before each release.
