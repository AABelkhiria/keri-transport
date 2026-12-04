# Retry timing vectors

- Fixture schema: `v1`
- Upstream: `https://github.com/WebOfTrust/signify-ts.git`
- Commit: `91a04a5edd804425f42be75ffbf034f8d14e5cb2`
- Generated: 2026-08-23
- Sources: `src/keri/app/coring.ts` (`Operations.wait`), `test-integration/utils/retry.ts`
- Binary fields: none. Delays are integer milliseconds.

## Contents

- `wait_schedules`: the delays `Operations.wait` slept for five option sets, which `RetryPolicy`
  reproduces under `Jitter::None`.
- `integration_helper`: the defaults and delay expression of `retry.ts`.
- `server_guidance_scan`: upstream never reads `Retry-After` or handles `429` or `503`.
- `reference_quirks`: upstream behaviour this crate does not copy.
