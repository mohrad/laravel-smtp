# laravel-smtp

[![Crates.io](https://img.shields.io/crates/v/laravel-smtp.svg)](https://crates.io/crates/laravel-smtp)
[![Documentation](https://docs.rs/laravel-smtp/badge.svg)](https://docs.rs/laravel-smtp)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE-MIT)

Lightweight SMTP mail integration for [`laravel-rust`](https://crates.io/crates/laravel-rust) (`0.6` & `0.7`) powered by [`lettre`](https://crates.io/crates/lettre) (`0.11`).

Automatic **TLS/STARTTLS**, resilient connection pooling with stale-socket retry, zero extra feature flags, standard Laravel `MAIL_*` environment variables, out-of-the-box local **Mailpit**, `MAIL_URL` DSNs, `MAIL_CA_CERT` private CAs, `RoundRobinMailer`, and opt-in `MAIL_ENVELOPE_FROM` / `EnvelopeFrom` (`Return-Path`) overrides.

*Unofficial community crate — not affiliated with or endorsed by Laravel.*

## Why `laravel-smtp`?

- **Single dependency for `laravel-rust` `0.6` and `0.7`:** Pins `laravel-rust = { version = ">=0.6, <0.8", default-features = false }` so Cargo unifies cleanly with your app's version—no Cargo feature flags, and no unwanted `inertia` or `minijinja` features pulled into your build.
- **Lazy validation on first send:** `SmtpServiceProvider` registers the `"smtp"` and `"smtp-round-robin"` drivers without altering `MAIL_MAILER`, deferring validation until an SMTP mailer is actually invoked. Local environments running `MAIL_MAILER=log` never fail at boot over unused `MAIL_*` variables.
- **Runtime-safe `lettre` pooling:** Guards pool `Drop` when container singletons tear down after Tokio shutdown, enforces `MAIL_TIMEOUT` across the entire send operation, automatically rotates and retries once when a server closes an idle pooled connection, rotates the pool after a timeout or cancellation to prevent protocol desync, supports custom private CA roots and pool limits, and redacts `MAIL_PASSWORD` from `Debug` output and echoed server errors.
- **Deterministic test suite:** Ships with an in-process Tokio mock SMTP server covering delivery, `MAIL_URL`, round-robin rotation, IDNA domains, auth, `4xx`/`5xx` classification, timeouts, pool rotation, and shutdown safety, plus an optional `#[ignore]` Mailpit smoke test.

## Supported Versions

| `laravel-smtp` | `laravel-rust` | Rust MSRV |
| --- | --- | --- |
| `0.3.x` | `0.6`, `0.7` | `1.99` |
| `0.2.x` | `0.6`, `0.7` | `1.99` |
| `0.1.x` | `0.6`, `0.7` | `1.99` |

`rust-version = "1.99"` matches the `laravel-rust` `0.6`/`0.7` floor (verified on `rustc 1.101.0`).

## Quickstart

Install the crate:

```shell
cargo add laravel-smtp
```

Attach `SmtpServiceProvider` in `src/app.rs`:

```rust
use std::process::ExitCode;

use laravel::Application;
use laravel_smtp::SmtpServiceProvider;

fn main() -> ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(SmtpServiceProvider);
        })
        .run()
}
```

Set your SMTP connection in `.env`:

```ini
MAIL_MAILER=smtp
MAIL_HOST=smtp.example.com
MAIL_PORT=587
MAIL_USERNAME=postmaster@example.com
MAIL_PASSWORD=app-specific-secret
```

Deliver messages through `laravel::mail` as normal:

```rust
use laravel::mail::{self, Message};

mail::to("recipient@example.com")
    .send(Message::new().subject("Welcome").text("Hello from laravel-smtp!"))
    .await?;
```

## Configuration

| Variable | Purpose | Default |
| --- | --- | --- |
| `MAIL_URL` | Full SMTP DSN (`smtp://user:pass@host:587` or `smtps://user:pass@host:465`) | unset |
| `MAIL_HOST` | SMTP server hostname or IP | `127.0.0.1` |
| `MAIL_PORT` | Server port (`1..=65535`) | `587` (`465` for `smtps://`) |
| `MAIL_USERNAME` | SMTP auth username | unset |
| `MAIL_PASSWORD` | SMTP auth password (whitespace preserved) | unset |
| `MAIL_ENCRYPTION` | Explicit transport encryption mode | automatic |
| `MAIL_SCHEME` | Fallback scheme (`smtp` or `smtps`) | unset |
| `MAIL_TIMEOUT` | Full-send deadline in seconds | `120` |
| `MAIL_EHLO_DOMAIN` | Client identity for `EHLO` | `APP_URL` host or machine hostname |
| `MAIL_ENVELOPE_FROM` | Default SMTP envelope sender (`MAIL FROM` / Return-Path) | `email.from()` |
| `MAIL_CA_CERT` | Path to a PEM-encoded CA certificate for private/internal roots (peer verification remains enabled) | unset |
| `MAIL_POOL_MAX_CONNECTIONS` | Max idle connections kept in the pool (`>= 1`) | `10` |
| `MAIL_POOL_IDLE_TIMEOUT` | Pool idle timeout in seconds (`>= 1`) | `60` |

- **`MAIL_URL` precedence & decoding:** Explicit `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_ENCRYPTION`, and `MAIL_SCHEME` override the corresponding fields parsed from `MAIL_URL` when non-empty. Percent-encoded passwords in `MAIL_URL` are decoded with leading/trailing spaces preserved and are never echoed in `ConfigError` or `Debug` output.
- **Empty values & strict lazy errors:** Blank values count as unset (for `MAIL_PASSWORD`, only `""` is unset). Invalid values fail on first send with a `ConfigError` naming the offending variable (`MAIL_URL`, `MAIL_PORT`, `MAIL_TIMEOUT`, `MAIL_CA_CERT`, `MAIL_POOL_MAX_CONNECTIONS`, `MAIL_POOL_IDLE_TIMEOUT`, etc.) instead of silently falling back to defaults.
- **`EHLO` resolution:** When `MAIL_EHLO_DOMAIN` is unset, `APP_URL`'s host is used only if it is a dotted domain name and not an IP address, `localhost`, or `*.localhost`; otherwise the OS hostname is sent.

## Encryption

`MAIL_ENCRYPTION` is case-insensitive and resolves to a wire-level `Security` mode from the configured host and port:

| `MAIL_ENCRYPTION` | Port `465` | Loopback (`localhost`, `127.0.0.0/8`, `::1`) | Any other host |
| --- | --- | --- | --- |
| unset, empty, `null`, `auto` | Implicit TLS | Opportunistic STARTTLS (falls back to plain text) | Required STARTTLS |
| `tls` | Implicit TLS | Required STARTTLS | Required STARTTLS |
| `ssl`, `smtps` | Implicit TLS | Implicit TLS | Implicit TLS |
| `starttls` | Required STARTTLS | Required STARTTLS | Required STARTTLS |
| `none` | Plain text | Plain text | Plain text |

`MAIL_SCHEME` accepts `smtps` (implicit TLS) and `smtp` (automatic). If both are provided, `MAIL_ENCRYPTION` takes precedence unless it is `null` or `auto`. Invalid values in either variable fail validation.

## DSN / `MAIL_URL`

Configure SMTP in a single `.env` variable (`smtp://` uses automatic encryption with default port `587`; `smtps://` uses implicit TLS with default port `465`):

```ini
MAIL_MAILER=smtp
MAIL_URL=smtps://user%40example.com:s3cr3t%20pass@smtp.example.com:465
```

Or construct an `SmtpMailer` programmatically from a DSN:

```rust
use laravel_smtp::SmtpMailer;

let mailer = SmtpMailer::from_url("smtp://user:pass@smtp.example.com:587")?;
```

## Private CA & Pool Tuning

Trust an internal PEM root CA alongside the default system/webpki roots (without disabling peer or hostname verification) and tune `lettre`'s connection pool via `.env`:

```ini
MAIL_CA_CERT=/etc/ssl/certs/internal-ca.pem
MAIL_POOL_MAX_CONNECTIONS=20
MAIL_POOL_IDLE_TIMEOUT=90
```

Or programmatically on `SmtpMailer` in `src/config/mail.rs`:

```rust
use std::time::Duration;

use laravel::config::mail::Mail;
use laravel::config::{self, Env};
use laravel_smtp::{Encryption, SmtpMailer};

#[config::section]
fn mail(env: &Env) -> Mail {
    let mut mail = Mail::from_env(env);

    mail.add_mailer(
        "internal",
        SmtpMailer::new("smtp.corp.internal")
            .port(587)
            .credentials("relay", env.require::<String>("CORP_SMTP_PASSWORD"))
            .encryption(Encryption::StartTls)
            .ca_cert_path("/etc/ssl/certs/internal-ca.pem")
            .pool_max_connections(20)
            .pool_idle_timeout(Duration::from_secs(90)),
    );

    mail
}
```

Select a named mailer per send with `mail::mailer("internal")`. Applications managing all mailers manually can call `laravel_smtp::register(app.mail())` to register only the `"smtp"` and `"smtp-round-robin"` drivers.

## Round-Robin Mailer

Distribute sends across multiple `SmtpMailer` backends in order (backed by an `AtomicUsize`) using `RoundRobinMailer`:

```rust
use laravel::config::mail::Mail;
use laravel::config::{self, Env};
use laravel_smtp::{RoundRobinMailer, SmtpMailer};

#[config::section]
fn mail(env: &Env) -> Mail {
    let mut mail = Mail::from_env(env);

    mail.add_mailer(
        "round-robin",
        RoundRobinMailer::new([
            SmtpMailer::new("smtp-1.example.com")
                .port(587)
                .credentials("u1", env.require::<String>("SMTP_1_PASSWORD")),
            SmtpMailer::new("smtp-2.example.com")
                .port(587)
                .credentials("u2", env.require::<String>("SMTP_2_PASSWORD")),
        ]),
    );

    mail
}
```

Then send through the round-robin pool with `mail::mailer("round-robin")`.

## Envelope Sender (`MAIL FROM` / Return-Path)

The SMTP envelope sender (`MAIL FROM` / `Return-Path`) is resolved using a 3-tier precedence order:

1. **Per-message override (highest priority):** `.with(EnvelopeFrom("bounce@example.com".into()))`
2. **Mailer default (optional):** `MAIL_ENVELOPE_FROM=bounces@example.com` in `.env` (or `.envelope_from("...")` on `SmtpMailer`)
3. **Fallback (default):** when neither is set, `laravel-smtp` uses the message's `From:` header (`email.from()`)

You do **not** need to set a global `MAIL_ENVELOPE_FROM` in `.env` to use a custom return path for specific emails (such as VERP bounce routing or billing notifications). Attach `EnvelopeFrom` directly inside the function sending that email:

```rust
use laravel::mail::{self, Message};
use laravel_smtp::EnvelopeFrom;

pub async fn send_invoice(recipient: &str, invoice_id: u64) -> laravel::Result<()> {
    mail::to(recipient)
        .send(
            Message::new()
                .from("hello@example.com")
                .subject(format!("Invoice #{invoice_id}"))
                .text("Your invoice is ready.")
                .with(EnvelopeFrom("bounces@example.com".into())),
        )
        .await?;

    Ok(())
}
```

In this example, the visible `From:` header remains `hello@example.com`, while the SMTP `MAIL FROM` / `Return-Path` is set to `bounces@example.com` **only for that email**. Other emails sent without `EnvelopeFrom` continue using the mailer default or `email.from()`.

If you also want a mailer-wide default in `.env` (or programmatically via `SmtpMailer::envelope_from("bounces@example.com")`):

```ini
MAIL_ENVELOPE_FROM=bounces@example.com
```

- **Mailpit & testing note:** `MAIL_ENVELOPE_FROM` is loaded by `SmtpMailer::from_env(env)` (used automatically by `SmtpServiceProvider`'s `"smtp"` mailer). Programmatic builders (`SmtpMailer::new` and `SmtpMailer::from_url`) leave `envelope_from` unset unless you call `.envelope_from(...)` explicitly. In Mailpit, the envelope sender appears in the `Return-Path` header / raw view rather than the inbox `From` column.
- **Validation:** Invalid mailer defaults fail lazily with `ConfigError::InvalidEnvelopeFrom` (naming `MAIL_ENVELOPE_FROM`); invalid per-message `EnvelopeFrom` addresses fail with `SmtpErrorKind::Message` and chain `laravel::queue::Refused`.

## Errors and Queue Retries

Transport errors surface inside `laravel::Error` and downcast cleanly to `SmtpError`:

```rust
use laravel_smtp::{SmtpError, SmtpErrorKind};

if let Some(err) = error.downcast_ref::<SmtpError>() {
    tracing::warn!(kind = ?err.kind(), code = ?err.code(), refused = err.is_refused(), "{err}");
}
```

- **Non-retryable (`laravel::queue::Refused`):** `5xx` rejections (`SmtpErrorKind::Permanent`) and empty/malformed envelope addresses (`SmtpErrorKind::Message`) chain `laravel::queue::Refused` via `Error::source`, instructing Laravel's queue worker to fail the job immediately without retrying.
- **Retryable:** `4xx` deferrals (`Transient`), full-send timeouts (`Timeout`), TLS handshake/certificate errors (`Tls`), network failures (`Connection`), and protocol errors (`Protocol`) remain retryable under `MAIL_TRIES` / `MAIL_BACKOFF`.
- **Credential redaction:** `MAIL_PASSWORD` is masked as `[redacted]` in `Debug` output and scrubbed from error strings even if a remote server echoes it back in an error reply.

## Local Testing

Point `.env` at a local [Mailpit](https://mailpit.axllent.org/) instance with no extra encryption flags:

```ini
MAIL_MAILER=smtp
MAIL_HOST=127.0.0.1
MAIL_PORT=1025
```

Because `127.0.0.1` is loopback, `Encryption::Auto` negotiates plain text automatically when Mailpit does not advertise STARTTLS. When connecting to Mailpit over a non-loopback container hostname (for example `MAIL_HOST=mailpit` in Docker Compose), set `MAIL_ENCRYPTION=none`.

Run the built-in unit, mock-SMTP integration, and doc tests:

```shell
cargo test
```

Run the optional Mailpit smoke test against `127.0.0.1:1025`:

```shell
cargo test -- --ignored
```

## License

Licensed under the MIT License — see [LICENSE-MIT](LICENSE-MIT).
