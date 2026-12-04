# Oobiery reference vectors (keripy)

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/keripy.git`
- Commit: `4ce4cc79e06653f77342be1bf604086b89b1f090` (release `1.3.6`)
- Generated: 2026-12-03
- Sources: `src/keri/app/oobiing.py` (`Oobiery.processFlows`, `processOobis`, `processClients`, `processRetries`,
  `processMOOBIs`, `request`, `processMultiOobiRpy`), `src/keri/end/ending.py` (`OOBI_RE`, `DOOBI_RE`, `WOOBI_RE`),
  `src/keri/db/basing.py` (`OobiRecord`)
- Binary fields: `*_hex` fields are lowercase hexadecimal.

## Generation

From the repository root:

```bash
uv run --locked --project tools/reference-vectors python tools/reference-vectors/oobiery_keripy.py --write   # or --check
```

Set `DYLD_LIBRARY_PATH` to your libsodium location if pysodium cannot find it.

## Contents

- `scenarios` (46 scenarios, 60 passes): the OOBIs queued, then for each `processFlows` call the clock, the
  canned responses, the five OOBI tables, the cues, the streams parsed, the contacts and schemas recorded, and
  any exception keripy raised. `schemas` holds what keripy's `Schemer` made of each body offered to it.
