# Security Policy

Security fixes go to the latest `0.x` release.

## Reporting a vulnerability

Please report privately through GitHub's [private vulnerability reporting][gh-pvr] (*Security* →
*Report a vulnerability*), not a public issue. Include the version, a way to reproduce it, and the
impact you expect.

[gh-pvr]: https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability

## Threat model

Every request is assumed hostile. The crate holds no secret.

- No panics: no `unsafe`, `unwrap`, `expect` or fallible indexing; every refusal is a status.
- Bodies are bounded, 16 MiB unless the router is built with another limit, and resolving and
  delivering a stream must finish within a deadline, 30 seconds by default. Header sizes are
  bounded by the HTTP server the router runs on.
- A header the routes read must arrive once and as text; otherwise the request is refused.
- A `500` answer never describes its cause.

The crate does not parse, verify or authenticate what it receives: the application's sink must.
