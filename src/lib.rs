//! `smtp.rs` (`laravel-smtp`) — an SMTP mail transport for Laravel Rust (`0.6` and `0.7`)
//! built on [`lettre`].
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
//! Configure your `.env` using standard Laravel mail variables (`MAIL_MAILER=smtp`,
//! `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_ENCRYPTION`,
//! `MAIL_SCHEME`, `MAIL_TIMEOUT`, `MAIL_EHLO_DOMAIN`), then send mail with `laravel::mail`:
//!
//! ```no_run
//! use laravel::mail::{self, Message};
//!
//! # async fn example() -> laravel::Result<()> {
//! mail::to("alice@example.com")
//!     .send(Message::new().subject("Welcome").text("Hello from smtp.rs!"))
//!     .await?;
//! # Ok(()) }
//! ```
//!
//! # Multiple Named Mailers
//!
//! Add additional SMTP mailers programmatically in `src/config/mail.rs`:
//!
//! ```
//! use laravel::config::mail::Mail;
//! use laravel_smtp::SmtpMailer;
//!
//! let mut mail = Mail::default();
//! mail.add_mailer(
//!     "transactional",
//!     SmtpMailer::new("smtp.example.com")
//!         .port(587)
//!         .credentials("user", "secret"),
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

pub use crate::adapter::{SmtpServiceProvider, register};
pub use crate::config::{
    DEFAULT_HOST, DEFAULT_PORT, DEFAULT_TIMEOUT, DRIVER, Encryption, Security, SmtpMailer,
};
pub use crate::error::{ConfigError, SmtpError, SmtpErrorKind};
pub use crate::mailer::SmtpTransport;
