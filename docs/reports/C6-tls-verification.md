# C6 — TLS verification report

**Date:** 2026-12-23 (replaces the report of 2026-11-26)  
**Scope:** TLS in `std.net.tls`, `std.net.http` and `std.net.ws`: what it does, where it runs, and what was tested.

## Decision

Super does not implement TLS itself. The earlier `std.net.tls`, an offline model of record framing without cryptography, was removed. TLS is now [rustls](https://github.com/rustls/rustls) 0.23 with aws-lc-rs in the host, behind the same API for client, server, HTTP and WebSocket.

**It is available under `super run` and `super test`, and in native binaries, which link the runtime library for it.** A binary built without that library has no TLS; HTTPS calls there fail with an error, they never fall back to plain text.

## What it does

| Capability | Status | Evidence |
|---|---|---|
| TLS 1.2 and 1.3, client and server | Works | `host_sys/tls.rs` tests; `openssl s_client` against the server negotiates 1.3 |
| Certificate chain, host name and expiry checks | Always on, no switch to turn them off | `untrusted_wrong_name_and_expired_certificates_are_refused`; `stdlib/net/tls.sr` tests |
| Trust in the system's authorities | Works; a built-in list is used when the system has none | One request to a public site on Linux |
| Additional authority | `TlsOptions.trust_ca`, `Client.trust_ca` | `tls.sr` tests, `tests/http_server.rs` |
| Client certificates (server side) | `ServeConfig.client_ca` | `https_client_certificates_and_renewal`, with `curl` |
| ALPN | HTTP server offers `http/1.1` | `https_with_curl_openssl_and_the_super_client` |
| New certificate without a restart | Files are checked every second; unusable ones are ignored | `a_renewed_certificate_is_picked_up_and_a_broken_one_ignored`, `https_client_certificates_and_renewal` |
| Truncated connections | Reported as an error, not as the end of the data | `a_truncated_stream_is_an_error_not_an_end` |
| Unusable PEM files | Error with the file name | `bad_tls_files_are_reported_by_name`, `bad_pem_is_reported` |
| WebSocket over TLS | Client and server | `https_with_curl_openssl_and_the_super_client`, `ws.sr` tests |

## What it does not do

- Revocation (OCSP, CRL) is not checked.
- The client cannot present a certificate of its own.
- The HTTP server speaks HTTP/1.1 only.
- There has been no independent review of this integration.

## Platforms

| Platform | Checked |
|---|---|
| Linux x86_64 | All tests above |
| Linux ARM64 | All tests above, in CI |
| Windows x86_64 | Host tests, HTTPS with `curl` and `openssl` from outside, client certificates and certificate renewal, in CI on Windows Server 2025 |
| macOS x86_64 and ARM64 | The same, in CI on macOS 15 |
| FreeBSD | Compiled; the TLS tests do not run there |

## Repeating it

```sh
cargo test --release -p super-host --lib tls
cargo test --release -p super-host --test http_kernel
cargo test --release -p super-cli --test http_server     # uses curl and openssl
super test stdlib/net
```

All certificates are generated while the tests run.
