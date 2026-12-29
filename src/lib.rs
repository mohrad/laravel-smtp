//! `laravel-smtp` — a production-ready SMTP mail transport for `laravel-rust` (`0.6` and `0.7`)
//! built on [`lettre`] (`tokio1` + `rustls`), with no extra Cargo feature flags required.
//!
//! Features automatic TLS/STARTTLS, resilient connection pooling with stale-connection retry
//! and runtime-safe `Drop`, `MAIL_URL` DSN parsing, `MAIL_CA_CERT` private CA roots,
//! [`RoundRobinMailer`], opt-in `MAIL_ENVELOPE_FROM` / [`EnvelopeFrom`] (`Return-Path`),
//! `laravel::queue::Refused` classification for `5xx` errors, and zero-config local Mailpit
//! support on loopback hosts.
//!
//! # Quickstart (2 Steps)
//!
//! 1. Add the crate: `cargo add laravel-smtp`
//! 2. Register [`SmtpServiceProvider`] in your application:
//!
//! ```no_run
//! use std::process::ExitCode;
//!
//! use laravel::Application;
//! use laravel_smtp::SmtpServiceProvider;
//!
//! fn main() -> ExitCode {
//!     Application::configure()
//!         .with_providers(|providers| {
//!             providers.add(SmtpServiceProvider);
//!         })
//!         .run()
//! }
//! ```
//!
//! Then set `MAIL_MAILER=smtp` and your `MAIL_*` settings (or `MAIL_URL`) in `.env` and send
//! email through `laravel::mail`:
//!
//! ```no_run
//! use laravel::mail::{self, Message};
//!
//! # async fn example() -> laravel::Result<()> {
//! mail::to("alice@example.com")
//!     .send(Message::new().subject("Welcome").text("Hello from laravel-smtp!"))
//!     .await?;
//! # Ok(()) }
//! ```
//!
//! # Multiple Named & Round-Robin Mailers
//!
//! Add additional SMTP mailers or a [`RoundRobinMailer`] programmatically in
//! `src/config/mail.rs`:
//!
//! ```
//! use laravel::config::mail::Mail;
//! use laravel_smtp::{RoundRobinMailer, SmtpMailer};
//!
//! let mut mail = Mail::default();
//! mail.add_mailer(
//!     "transactional",
//!     SmtpMailer::new("smtp.example.com")
//!         .port(587)
//!         .credentials("user", "secret"),
//! );
//! mail.add_mailer(
//!     "pool",
//!     RoundRobinMailer::new([
//!         SmtpMailer::new("smtp-1.example.com").port(587),
//!         SmtpMailer::new("smtp-2.example.com").port(587),
//!     ]),
//! );
//! ```
//!
//! # Envelope Sender (`MAIL FROM` / Return-Path)
//!
//! `laravel-smtp` resolves the SMTP envelope sender in 3-tier precedence order:
//!
//! 1. **Per-message override:** `.with(EnvelopeFrom("bounce@example.com".into()))`
//! 2. **Mailer default (optional):** `MAIL_ENVELOPE_FROM` in `.env` (loaded via
//!    [`SmtpMailer::from_env`]) or [`SmtpMailer::envelope_from`]
//! 3. **Fallback (default):** the message's `From:` header (`email.from()`)
//!
//! Override the `Return-Path` for a single email without setting a global `.env` default (the
//! visible `From:` header stays unchanged):
//!
//! ```no_run
//! use laravel::mail::{self, Message};
//! use laravel_smtp::EnvelopeFrom;
//!
//! async fn send_invoice(recipient: &str) -> laravel::Result<()> {
//!     mail::to(recipient)
//!         .send(
//!             Message::new()
//!                 .from("hello@example.com")
//!                 .subject("Invoice #42")
//!                 .text("Your invoice is ready.")
//!                 .with(EnvelopeFrom("bounces@example.com".into())),
//!         )
//!         .await?;
//!
//!     Ok(())
//! }
//! ```
//!
//! Note that programmatic builders ([`SmtpMailer::new`] and [`SmtpMailer::from_url`]) do not
//! read `MAIL_ENVELOPE_FROM` from `.env`—call [`SmtpMailer::envelope_from`] explicitly when
//! configuring mailers in code.
//!
//! # Inspecting SMTP Errors
//!
//! Delivery failures are returned inside [`laravel::Error`] and can be downcast to
//! [`SmtpError`]. Permanent (`5xx`) rejections and invalid-recipient errors chain
//! [`laravel::queue::Refused`] via [`std::error::Error::source`] so queued emails fail without
//! retrying:
//!
//! ```
//! use laravel_smtp::{SmtpError, SmtpErrorKind};
//!
//! fn is_permanent_rejection(error: &laravel::Error) -> bool {
//!     error
//!         .downcast_ref::<SmtpError>()
//!         .is_some_and(|smtp| smtp.kind() == SmtpErrorKind::Permanent)
//! }
//! ```

mod adapter;
mod config;
mod error;
mod mailer;
mod round_robin;

pub use crate::adapter::{EnvelopeFrom, SmtpServiceProvider, register};
pub use crate::config::{
    DEFAULT_HOST, DEFAULT_POOL_IDLE_TIMEOUT, DEFAULT_POOL_MAX_CONNECTIONS, DEFAULT_PORT,
    DEFAULT_TIMEOUT, DRIVER, Encryption, ROUND_ROBIN_DRIVER, Security, SmtpMailer,
};
pub use crate::error::{ConfigError, SmtpError, SmtpErrorKind};
pub use crate::mailer::SmtpTransport;
pub use crate::round_robin::{RoundRobinMailer, RoundRobinTransport};
