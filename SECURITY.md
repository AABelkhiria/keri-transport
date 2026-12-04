# Security Policy

## Supported versions

Security fixes go to the latest `0.x` release of each crate. Older `0.x` versions are not patched.

## Reporting a vulnerability

Please don't open a public issue for something you think is exploitable.

Use GitHub's [private vulnerability reporting][gh-pvr] on this repository instead: *Security* →
*Report a vulnerability*. Include the crate and version, a way to reproduce it, and the impact you
expect. Never send real seeds, salts, private keys or passcodes.

[gh-pvr]: https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability

## Threat models

Each crate states what it defends against and what it leaves to the application:

- [keri-http](crates/keri-http/SECURITY.md)
- [keri-http-client](crates/keri-http-client/SECURITY.md)
- [keri-http-server](crates/keri-http-server/SECURITY.md)
- [keri-http-auth](crates/keri-http-auth/SECURITY.md)
- [keri-oobi](crates/keri-oobi/SECURITY.md)
