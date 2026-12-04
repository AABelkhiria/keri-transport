# KERI request-authentication reference vectors

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/signify-ts.git`
- Commit: `91a04a5edd804425f42be75ffbf034f8d14e5cb2`
- Generated: 2026-08-19
- Sources: `src/keri/core/httping.ts`, `src/keri/core/authing.ts`, `test/core/httping.test.ts`,
  `test/core/authing.test.ts`
- Binary fields: none. Values are header text or UTF-8 signature bases; signatures are qualified
  Base64.

Generate and verify from the repository root:

```bash
npm ci --prefix tools/reference-vectors
node tools/reference-vectors/authing.mjs --write   # regenerate
node tools/reference-vectors/authing.mjs --check   # verify determinism
```

## Capture and determinism

signify-ts never returns the bytes it signs or checks, so the generator wraps the signer and
verifier to record them. Every `signature_base` is therefore the reference's own output.

The global `Date` is frozen at `2021-01-01T00:00:00.000Z`, the instant the upstream tests use, so
`created` is `1609459200`. The `clock` block records both.

## Signature material

`signer` is `salter.signer()` with its defaults over the public test salt `0123456789abcdef`:
Ed25519, transferable, empty path, low tier, production Argon2 profile. The Rust test re-derives it
and checks the verification key before using any vector. No secret is stored.

## Contents

`siginput_cases` records seven `siginput` calls with their inputs, the base signed, the
`Signature-Input` emitted, the signature, and the reference's re-parse:

- `httping_unit_test`: the upstream `httping.test.ts` case (signature `0BAJWoDv…`), with a
  mixed-case covered list that the base keeps verbatim.
- `derived_components_only`: only `@method` and `@path`.
- `header_components_only`: no derived component.
- `every_parameter`: all six parameters, pinning their order.
- `no_parameters`: only `created`.
- `percent_encoded_path`: a path with percent escapes, written verbatim.
- `latin1_header_value`: a Latin-1 value, UTF-8 encoded into the base; anything above Latin-1 is
  refused by the reference.

`authenticator_sign_cases` records two `Authenticater.sign` calls, including the upstream
`authing.test.ts` case (signature `0BChvN_BW…`), which Rust reproduces byte for byte.

`authenticator_verify_cases` records three `Authenticater.verify` calls: the valid response, and the
same response checked against another path and another method, each with its reconstructed base.

`desiginput_cases` records three parses. `two_entry_dictionary` pins the member separator, a comma
and a space.

## Reference behaviour Rust refuses or changes

- `created` is read from the clock; in Rust it is a parameter.
- An absent covered header is silently dropped. Rust returns `MissingCoveredHeader`.
- Unknown derived components such as `@authority` cover nothing. Rust signs and strictly parses only
  `@method` and `@path`.
- A parameter is escaped in the header but not in the base (`keyid=a"b\c` against
  `keyid="a\"b\\c"`). Rust refuses such values.
- A semicolon in a parameter forges a parameter (`keyid="a;alg=forged"`).
- A newline in a path forges a base line (`"@method": DELETE`). `RequestTarget` validates method
  and path.
- An empty covered list is accepted and binds nothing.
- Field names keep their case in the covered list and base. keripy lower-cases them, so mixed case
  does not interoperate; `default_components()` uses lower case.
- Duplicate headers are joined with `", "`. `Headers` refuses a repeated name.
- `desiginput` requires `created` and rejects a malformed dictionary; both rejections are recorded.
- A duplicate label replaces the earlier input. Rust returns `DuplicateLabel`.
- `verify` hardcodes the `signify` label. In Rust the label is a constructor parameter.
- `verify` reads only the first signage. Rust searches every signage and requires exactly one match.
- `verify` returns `false` for a missing header but throws for a bad signature. Rust returns a
  distinct error per failure.

The tests read the checked-in fixture and need neither Node nor the network.
