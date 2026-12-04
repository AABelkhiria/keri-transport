# CESR over HTTP reference vectors (keripy)

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/keripy.git`
- Commit: `4ce4cc79e06653f77342be1bf604086b89b1f090` (release `1.3.6`)
- Generated: 2026-12-03
- Sources: `src/keri/app/httping.py` (`streamCESRRequests`), `src/keri/app/indirecting.py`
  (`HttpEnd.on_post`)
- Binary fields: `*_hex` fields are lowercase hexadecimal.

## Generation

From the repository root:

```bash
uv run --locked --project tools/reference-vectors python tools/reference-vectors/cesr_requests_keripy.py --write   # or --check
```

Set `DYLD_LIBRARY_PATH` to your libsodium location if pysodium cannot find it.

## Contents

- `client` (22 streams): the requests keripy's `streamCESRRequests` made for each stream, in
  order, or the exception it raised.
- `server` (13 requests): the status keripy's `HttpEnd` answered and the bytes it passed to its
  parser.
