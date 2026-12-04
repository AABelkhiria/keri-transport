# Security Policy

Security fixes go to the latest `0.x` release.

## Reporting a vulnerability

Please report privately through GitHub's [private vulnerability reporting][gh-pvr] (*Security* →
*Report a vulnerability*), not a public issue. Include the version, a way to reproduce it, and the
impact you expect.

[gh-pvr]: https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability

## Threat model

Every OOBI URL and everything a server answers is assumed hostile. The crate holds no secret.

- No panics: no `unsafe`, `unwrap`, `expect` or fallible indexing.
- Nothing an OOBI serves is trusted or verified here. The application's `Handler` must parse and
  verify CESR streams and schemas; a multi-OOBI answer is unsigned and only names more URLs to
  fetch.
- Work is bounded: a not-found OOBI is retried a fixed number of times, a multi-OOBI answer may
  list at most 64 URLs and cannot list itself or a multi-OOBI that is waiting on it, and each
  fetch has the transport's deadline and response limit.
- Only `http` and `https` URLs are fetched, and plaintext is subject to the transport's policy.

Resolving an OOBI makes a request to a URL someone else chose. An application that accepts OOBIs
from untrusted parties should restrict which hosts its transport may reach.
