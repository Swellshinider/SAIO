# Security policy

## Supported versions

| Version | Supported |
| --- | --- |
| `0.1.x` (beta) and latest release | Yes |
| Older pre-releases | No |

## Reporting a vulnerability

Report security vulnerabilities privately through
[GitHub Security Advisories](https://github.com/Swellshinider/SAIO/security/advisories/new).
Do not open a public issue or pull request for a security report.

Include:

- SAIO version (`saio --version`) and operating system;
- affected component or workflow step;
- steps to reproduce or a proof of concept;
- expected security impact.

Reports receive an acknowledgment within 5 business days. Triage, fixes, and disclosure
coordination happen inside the private advisory before public release.

## Scope and security model

- SAIO's runtime, process, secret, sandbox, and auto-updater guarantees are documented in
  [docs/security.md](docs/security.md).
- Release downloads ship `SHA256SUMS.txt` and GitHub SLSA build provenance attestations; see
  [docs/installation.md#verify-a-download](docs/installation.md#verify-a-download).
- Release binaries are unsigned, so Windows SmartScreen prompts on first launch are expected
  behavior rather than a vulnerability.
- Actions explicitly permitted by the operator's own profile, tool policy, or workflow
  configuration (such as Autonomous Git actions, configured shell commands, or authorized HTTP
  and Discord destinations) are operator-configured behavior.
