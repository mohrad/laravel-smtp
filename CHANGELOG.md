# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
