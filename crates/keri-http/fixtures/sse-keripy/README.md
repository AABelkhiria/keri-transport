# Server-sent event reference vectors (keripy, hio)

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/keripy.git`
- Commit: `4ce4cc79e06653f77342be1bf604086b89b1f090` (release `1.3.6`), with hio `0.6.19`
- Generated: 2026-12-03
- Sources: keripy `src/keri/app/indirecting.py` (`MailboxIterable`), hio
  `hio/core/http/httping.py` (`EventSource`)
- Binary fields: `stream` is text; `stream_hex` is lowercase hexadecimal, used when the stream is
  not UTF-8.

## Generation

From the repository root:

```bash
uv run --locked --project tools/reference-vectors python tools/reference-vectors/sse_keripy.py --write   # or --check
```

Set `DYLD_LIBRARY_PATH` to your libsodium location if pysodium cannot find it.

## Contents

63 streams: two mailbox streams written by keripy's `MailboxIterable`, and 61 edge cases.

- `hio`: what hio's `EventSource` read from the whole stream (events, last event id, `retry`,
  exception).
- `hio_byte_by_byte`: the same read one byte at a time, when it differs.
