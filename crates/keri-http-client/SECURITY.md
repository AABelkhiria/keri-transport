# Security Policy

Security fixes go to the latest `0.x` release.

## Reporting a vulnerability

Please report privately through GitHub's [private vulnerability reporting][gh-pvr] (*Security* →
*Report a vulnerability*), not a public issue. Include the version, a way to reproduce it, and the
impact you expect.

[gh-pvr]: https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability

## Threat model

Every server is assumed hostile: it can send any status, headers and body, slowly or never.

- No panics: crate-owned code has no `unsafe`, `unwrap`, `expect` or fallible indexing. Errors are
  typed and never copy a header value or a body.
- Memory is bounded: a whole response is read up to the request's limit (16 MiB by default, 64 MiB
  at most). A streamed body has no total limit; the consumer bounds what it buffers.
- Time is bounded: every exchange has a deadline (30 seconds by default), each stream chunk an
  idle timeout, and every retry schedule an attempt cap.
- Headers a caller reads, such as `content-type` and `retry-after`, must arrive once.
- TLS is rustls with the platform's certificate roots. `http://` is refused except to loopback
  unless the caller opts in.
- Only `GET` is retried by default.

The crate does not authenticate responses or verify the KERI messages they carry.
