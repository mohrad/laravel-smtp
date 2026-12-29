//! `laravel-smtp` — an SMTP mail transport for Laravel Rust (`0.6` and `0.7`) built on
//! [`lettre`].
//!
//! # Quickstart
//!
//! Register [`SmtpServiceProvider`] in your Laravel Rust application:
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
//! Configure your `.env` using `MAIL_URL` or standard Laravel mail variables (`MAIL_MAILER=smtp`,
//! `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_ENCRYPTION`,
//! `MAIL_SCHEME`, `MAIL_TIMEOUT`, `MAIL_EHLO_DOMAIN`, `MAIL_CA_CERT`,
//! `MAIL_POOL_MAX_CONNECTIONS`, `MAIL_POOL_IDLE_TIMEOUT`), then send mail with `laravel::mail`:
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
