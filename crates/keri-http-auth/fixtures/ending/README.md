# KERI `Signature` header reference vectors

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/signify-ts.git`
- Commit: `91a04a5edd804425f42be75ffbf034f8d14e5cb2`
- Generated: 2026-08-19
- Sources: `src/keri/end/ending.ts`, `test/end/ending.test.ts`
- Binary fields: none. Values are ASCII header text; signatures are qualified Base64.

Generate and verify from the repository root:

```bash
npm ci --prefix tools/reference-vectors
node tools/reference-vectors/ending.mjs --write   # regenerate
node tools/reference-vectors/ending.mjs --check   # verify determinism
```

## Signature material

`signers` matches the upstream `ending.test.ts`: the public test salt `0123456789abcdef`, paths
`Hilga00` to `Hilga02`, low tier, and the temporary Argon2 profile. The Rust test re-derives all
three signers and checks their keys and signatures before using any vector. No secret is stored.

## Contents

`cases` records seven headers with their inputs, exact bytes, and the reference's re-parse
(`reparsed`):

- `indexed_default_tags`: each marker tagged with its signature's index.
- `named_indexed`: explicit tags (`siger0`…).
- `indexed_cesr_full`: every parameter, in the reference's order.
- `unindexed_default_tags`: each marker tagged with its verification key.
- `combined`: two signages in one header, as merged repeated headers produce.
- `authing_single_named_unindexed`: one named unindexed marker, the shape every request carries.
- `opaque_kind`: a non-CESR `kind`, whose values stay uninterpreted.

## Reference behaviour Rust refuses or changes

- Tags and values are interpolated unescaped, so `a";b="c` forges header fields. Rust validates both
  as `FieldText`.
- `String.replace` removes only the first space, so a second one ends up in a tag (` 1`) or breaks
  parsing. Rust skips whitespace around `,` and `;`.
- An item without a value, or an empty string, throws a `TypeError`. Rust returns `MalformedItem`.
- A value containing `=` is truncated and quotes are stripped anywhere; signify-ts and keripy
  disagree here. Rust refuses both.
- `indexed` is true unless it matches `FALSY`, whose `false` and `0` entries are not strings, so
  `indexed="0"`, `maybe` and the empty string read as true. Rust accepts only the ten spellings the
  reference tables can match.
- A repeated tag silently replaces the earlier signature.
- A marker tagged with a parameter name (such as `signer`) becomes that parameter. Rust reserves the
  five parameter names.
- An empty signage is accepted.
- The `indexed` flag can contradict the markers. In Rust it is derived from the marker type, and an
  unnamed unindexed marker without a key is a construction error.

The tests read the checked-in fixture and need neither Node nor the network.
