# Security

## Reporting a problem

Please don't open a public issue for a security problem. Report it privately with
[Report a vulnerability](https://github.com/horizonware/irkless-cli/security/advisories/new)
on this repository's Security tab.

Tell us which version you use (`irkless --version`), what an attacker could do, and
how to reproduce it. Please leave out passwords, tokens and your own tasks.

## Supported versions

Fixes go into the newest release. Please update before you report a problem.

## Checking a download

Every release has a `.sha256` file beside each download. Releases after 0.3.0 also
carry a signed record of the build that made them:

```sh
gh attestation verify irkless-aarch64-apple-darwin.tar.xz --repo horizonware/irkless-cli
```
