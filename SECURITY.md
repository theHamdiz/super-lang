# Security policy

**Supported version:** **0.1.0** only. Older or unofficial forks are out of scope.

## Report privately

Use [GitHub private vulnerability reporting](https://github.com/theHamdiz/super-lang/security/advisories/new) on **super-lang**. Do not post exploit details in public issues before a fix is available.

## Response expectations

Single-maintainer project — acknowledge within **7 days** when possible; target fixes on a best-effort cadence. Critical installer or remote-code-execution issues take priority over documentation nits.

## In scope

- Memory errors in the compiler, the VM, the JIT or generated C that a `.sr` program can cause
- TLS connections that are accepted although the certificate should be refused
- Installer integrity failures (bypass of SHA256 verification)
- Documented misuse of `stdlib/sec` primitives that contradict published API contracts

## Out of scope (0.1.0)

- Laws that the checker cannot prove (a false law reported as `proved` is a bug: open an issue)
- Bugs in [rustls](https://github.com/rustls/rustls), which provides TLS (`docs/reports/C6-tls-verification.md`); please report them there
- **Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.** — a program built without the runtime library has no TLS and takes one connection at a time; do not use such a server in public
- Benchmark score disputes (use benchmark issue template)

## Hardening claims

See [docs/SAFETY_CLAIMS.md](docs/SAFETY_CLAIMS.md). To dispute a sentence in the documentation, use the **Security claim review** issue template.