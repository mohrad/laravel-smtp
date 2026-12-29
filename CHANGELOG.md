# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-12-29

### Added

- Opt-in SMTP envelope sender (`MAIL FROM` / Return-Path) support with zero breaking changes and clear 3-tier precedence: per-message `EnvelopeFrom` transport option (`smtp.envelope_from`), then mailer default (`MAIL_ENVELOPE_FROM` or `SmtpMailer::envelope_from`), then `email.from()`.
- Strict `ConfigError::InvalidEnvelopeFrom` validation naming `MAIL_ENVELOPE_FROM` for mailer defaults, and non-retryable `SmtpErrorKind::Message` (chaining `laravel::queue::Refused`) for invalid per-message `EnvelopeFrom` addresses.
- Unit and mock-SMTP integration tests verifying default behavior, `MAIL_ENVELOPE_FROM` / `.envelope_from(...)` overrides with untouched `From:` headers, and per-message `EnvelopeFrom` precedence.
- Expanded `README.md` and crate-level rustdoc examples for per-message `EnvelopeFrom` usage (without requiring a global `.env` default) and `crates.io` / `docs.rs` discoverability metadata.

### Fixed

- Automatically rotate the connection pool and retry once within the remaining `MAIL_TIMEOUT` budget when a remote SMTP server (such as Mailpit) closes an idle pooled connection, without masking or retrying real `4xx`/`5xx` rejections, timeouts, or TLS errors. Added a mock-SMTP regression test covering back-to-back delivery across closed idle sockets.

## [0.2.0] - 2026-12-29

### Added

- `MAIL_URL` DSN parsing (`smtp://` and `smtps://`) with URL-decoded credentials (preserving password whitespace), strict `ConfigError::InvalidUrl` validation without leaking passwords, explicit `MAIL_*` env precedence overrides, and programmatic `SmtpMailer::from_url(&str)`.
- Custom private CA root certificate support via `MAIL_CA_CERT` and `SmtpMailer::ca_cert_path`, appending PEM root certificates into `lettre`'s `rustls` verifier alongside system/webpki roots without disabling peer verification.
- Configurable connection pool limits via `MAIL_POOL_MAX_CONNECTIONS` (default `10`, `>= 1`), `MAIL_POOL_IDLE_TIMEOUT` (default `60s`, `>= 1s`), and `SmtpMailer::pool_max_connections` / `SmtpMailer::pool_idle_timeout` wired to `lettre::transport::smtp::PoolConfig`.
- `RoundRobinMailer` and `RoundRobinTransport` (`smtp-round-robin` driver) distributing sends across multiple SMTP backends in order via `AtomicUsize`, with integration tests against two in-process mock SMTP servers.

## [0.1.0] - 2026-12-29

### Added

- Initial SMTP mail transport for `laravel-rust` `0.6` and `0.7` (`>=0.6, <0.8`, `default-features = false`).
- Framework-agnostic core (`config.rs`, `error.rs`, `mailer.rs`) separated from the thin `adapter.rs` (`SmtpServiceProvider` and `register` helper).
- Standard Laravel `MAIL_*` environment variable parsing (`MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_ENCRYPTION`, `MAIL_SCHEME`, `MAIL_TIMEOUT`, `MAIL_EHLO_DOMAIN` with `APP_URL` host fallback) with lazy, strict fail-fast validation on first send.
- Safe encryption rules (`auto`, `tls`, `ssl`/`smtps`, `starttls`, `none`, and `MAIL_SCHEME` fallback) with automatic loopback support for local Mailpit development.
- Runtime-safe `lettre` (`tokio1-rustls-tls`) integration featuring a Tokio runtime-checked `Drop` guard, automatic connection pool rotation on timeout or cancellation, IDNA domain conversion, recipient deduplication, and `MAIL_PASSWORD` redaction in `Debug` output and echoed server errors.
- Structured error classification via `SmtpError` and `SmtpErrorKind`, chaining `laravel::queue::Refused` through `Error::source` for permanent `5xx` rejections and invalid/empty recipients while keeping `4xx`, timeouts, connection, protocol, and TLS failures retryable.
- Deterministic integration test suite backed by an in-process Tokio mock SMTP server, unit tests for environment parsing and encryption rules, and an optional `#[ignore]` local Mailpit smoke test.
- GitHub Actions CI workflow (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) across `laravel-rust` `0.6` and `0.7`, plus MIT license (`LICENSE-MIT`).
