# laravel-smtp

A production-ready SMTP mail transport for [Laravel Rust](https://laravel.com/rust) (`0.6` and `0.7`), built on `lettre` (`tokio1` + `rustls`) with a framework-agnostic core.

*Unofficial community crate — not affiliated with or endorsed by Laravel.*

## Why `laravel-smtp`?

- **Single dependency for `laravel-rust` `0.6` and `0.7`:** Pins `laravel-rust = { version = ">=0.6, <0.8", default-features = false }` so Cargo unifies cleanly with your app's version—no Cargo feature flags, and no unwanted `inertia` or `minijinja` features pulled into your build.
- **Lazy validation on first send:** `SmtpServiceProvider` registers the `"smtp"` driver without altering `MAIL_MAILER`, deferring validation until an SMTP mailer is actually invoked. Local environments running `MAIL_MAILER=log` never fail at boot over unused `MAIL_*` variables.
- **Runtime-safe `lettre` pooling:** Guards pool `Drop` when container singletons tear down after Tokio shutdown, enforces `MAIL_TIMEOUT` across the entire send operation, rotates the connection pool after a timeout or cancellation to prevent protocol desync, and redacts `MAIL_PASSWORD` from `Debug` output and echoed server errors.
- **Deterministic test suite:** Ships with an in-process Tokio mock SMTP server covering delivery, IDNA domains, auth, `4xx`/`5xx` classification, timeouts, pool rotation, and shutdown safety, plus an optional `#[ignore]` Mailpit smoke test.

## Supported Versions

| `laravel-smtp` | `laravel-rust` | Rust MSRV |
| --- | --- | --- |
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
| `MAIL_HOST` | SMTP server hostname or IP | `127.0.0.1` |
| `MAIL_PORT` | Server port (`1..=65535`) | `587` |
| `MAIL_USERNAME` | SMTP auth username | unset |
| `MAIL_PASSWORD` | SMTP auth password (whitespace preserved) | unset |
| `MAIL_ENCRYPTION` | Explicit transport encryption mode | automatic |
| `MAIL_SCHEME` | Fallback scheme (`smtp` or `smtps`) | unset |
| `MAIL_TIMEOUT` | Full-send deadline in seconds | `120` |
| `MAIL_EHLO_DOMAIN` | Client identity for `EHLO` | `APP_URL` host or machine hostname |

- **Empty values are treated as unset:** Blank or whitespace-only strings fall back to defaults (for `MAIL_PASSWORD`, only `""` is unset so intentional leading/trailing spaces are preserved).
- **Strict, lazy errors:** Malformed ports (`0` or non-numeric), non-positive timeouts, unknown encryption/scheme names, or setting `MAIL_PASSWORD` without `MAIL_USERNAME` return a `ConfigError` naming the offending variable on the mailer's first send instead of silently reverting to defaults.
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

## Multiple Mailers

Register additional SMTP mailers in `src/config/mail.rs` with the `SmtpMailer` builder (it is sync and cloneable, so it is safe to construct outside a Tokio runtime):

```rust
use std::time::Duration;

use laravel::config::mail::Mail;
use laravel::config::{self, Env};
use laravel_smtp::{Encryption, SmtpMailer};

#[config::section]
fn mail(env: &Env) -> Mail {
    let mut mail = Mail::from_env(env);

    mail.add_mailer(
        "notifications",
        SmtpMailer::new("relay.example.com")
            .port(587)
            .credentials("notify", env.require::<String>("NOTIFY_SMTP_PASSWORD"))
            .encryption(Encryption::StartTls)
            .timeout(Duration::from_secs(45)),
    );

    mail
}
```

Select the mailer per send with `mail::mailer("notifications")`. Applications managing all mailers manually can call `laravel_smtp::register(app.mail())` to register only the `"smtp"` driver.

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
