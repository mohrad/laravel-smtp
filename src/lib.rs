//! `laravel-smtp` — an SMTP mail transport for `laravel-rust` (`0.6` and `0.7`) built on
//! [`lettre`], with no extra Cargo feature flags required.
//!
//! Uses standard Laravel `MAIL_*` environment variables (`MAIL_URL`, `MAIL_HOST`, `MAIL_PORT`,
//! `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_ENCRYPTION`, `MAIL_SCHEME`, `MAIL_TIMEOUT`,
//! `MAIL_EHLO_DOMAIN`, `MAIL_ENVELOPE_FROM`, `MAIL_CA_CERT`, `MAIL_POOL_MAX_CONNECTIONS`,
//! `MAIL_POOL_IDLE_TIMEOUT`) and works out of the box with local Mailpit servers on loopback
//! hosts.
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
