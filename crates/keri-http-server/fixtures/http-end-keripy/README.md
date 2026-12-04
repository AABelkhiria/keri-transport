# HttpEnd reference vectors (keripy)

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/keripy.git`
- Commit: `4ce4cc79e06653f77342be1bf604086b89b1f090` (release `1.3.6`)
- Generated: 2026-12-03
- Sources: `src/keri/app/indirecting.py` (`HttpEnd.on_post`, `HttpEnd.on_put`), `src/keri/app/httping.py`
  (`parseCesrHttpRequest`, `streamCESRRequests`)
- Binary fields: `*_hex` fields are lowercase hexadecimal.

## Generation

From the repository root:

```bash
uv run --locked --project tools/reference-vectors python tools/reference-vectors/http_end_keripy.py --write   # or --check
```

Set `DYLD_LIBRARY_PATH` to your libsodium location if pysodium cannot find it.

## Contents

- `cases` (23 requests: 19 `POST`, 4 `PUT`): the status keripy's `HttpEnd` answered and the bytes
  it passed to its parser, empty when it refused the request.
