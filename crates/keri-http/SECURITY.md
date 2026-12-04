# Security Policy

Security fixes go to the latest `0.x` release.

## Reporting a vulnerability

Please report privately through GitHub's [private vulnerability reporting][gh-pvr] (*Security* →
*Report a vulnerability*), not a public issue. Include the version, a way to reproduce it, and the
impact you expect.

[gh-pvr]: https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability

## Threat model

All parsed input is assumed hostile. The crate holds no secret and does no I/O.

- No panics: no `unsafe`, `unwrap`, `expect` or fallible indexing; every rejection is a typed error.
- Every size is bounded: headers, URLs, bodies, and the bytes held for one event.
- Nothing is rewritten: a URL keeps its bytes, a repeated header name is refused, and header values
  cannot hold control bytes.
- Debug output of a request never shows its headers or body.

The crate does not validate the KERI messages it carries; the receiver must verify them.
