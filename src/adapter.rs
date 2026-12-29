use laravel::config::mail::{CustomMailer, MailerConfig};
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::mail::{
    Address, Drivers, Email, MailerDefinition, SentMessage, Transport, TransportOption,
};
use laravel::queue::Refused;
use serde::{Deserialize, Serialize};

use crate::config::{DRIVER, ROUND_ROBIN_DRIVER, SmtpMailer};
use crate::error::{ConfigError, SmtpError};
use crate::mailer::SmtpTransport;
use crate::round_robin::{RoundRobinMailer, RoundRobinTransport};

/// Per-message transport option overriding the SMTP envelope sender (`MAIL FROM` / Return-Path)
/// without modifying the message's `From:` header.
///
/// Useful for VERP bounce routing or dedicated return-path domains. Attach it with
/// [`laravel::mail::Message::with`]:
///
/// ```
/// use laravel::mail::Message;
/// use laravel_smtp::EnvelopeFrom;
///
/// let message = Message::new()
///     .subject("Invoice #42")
///     .text("Your invoice is ready.")
///     .with(EnvelopeFrom("bounces+inv42@example.com".into()));
/// ```
///
/// Precedence for resolving the SMTP `MAIL FROM` address:
///
/// 1. Per-message [`EnvelopeFrom`] option
/// 2. Mailer default (`MAIL_ENVELOPE_FROM` or [`SmtpMailer::envelope_from`])
/// 3. `email.from()` (default)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeFrom(pub String);

impl EnvelopeFrom {
    /// Creates a new [`EnvelopeFrom`] transport option from an email address.
    #[must_use]
    pub fn new(address: impl Into<String>) -> Self {
        Self(address.into())
    }
}

impl TransportOption for EnvelopeFrom {
    const NAME: &'static str = "smtp.envelope_from";
}

/// Service provider that registers the `smtp` and `smtp-round-robin` mail drivers and a mailer
/// named `smtp`.
///
/// Register `SmtpServiceProvider` in your application's `src/app.rs`:
///
/// ```no_run
/// use std::process::ExitCode;
///
/// use laravel::Application;
/// use laravel_smtp::SmtpServiceProvider;
///
/// fn main() -> ExitCode {
///     Application::configure()
///         .with_providers(|providers| {
///             providers.add(SmtpServiceProvider);
///         })
///         .run()
/// }
/// ```
///
/// The provider:
///
/// - Adds a mailer named `smtp` configured via [`SmtpMailer::from_env`], without overriding
///   `MAIL_MAILER` (the application's default mailer).
/// - Registers the `smtp` and `smtp-round-robin` transport drivers lazily so additional named
///   mailers can be added with [`laravel::config::mail::Mail::add_mailer`] using [`SmtpMailer`]
///   or [`RoundRobinMailer`].
/// - Defers validation until the first send through an SMTP mailer, so applications using
///   `MAIL_MAILER=log` locally will not fail at startup if unused `MAIL_*` variables are
///   invalid.
#[derive(Debug, Clone, Copy, Default)]
pub struct SmtpServiceProvider;

impl ServiceProvider for SmtpServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.mail.add_mailer(DRIVER, SmtpMailer::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        register(app.mail());
    }
}

/// Registers only the `smtp` and `smtp-round-robin` transport drivers without adding a default
/// `smtp` mailer.
///
/// Useful when an application prefers to define all mailers explicitly in `src/config/mail.rs`
/// or `Application::configure().with_config(...)`.
pub fn register(drivers: &mut Drivers) {
    drivers.extend(DRIVER, async |_app, definition| {
        let mailer =
            extract_mailer(&definition).map_err(|error| laravel::Error::new(500, error))?;
        SmtpTransport::new(mailer).map_err(|error| laravel::Error::new(500, error))
    });

    drivers.extend(ROUND_ROBIN_DRIVER, async |_app, definition| {
        let mailer =
            extract_round_robin(&definition).map_err(|error| laravel::Error::new(500, error))?;
        mailer
            .build_transport()
            .map_err(|error| laravel::Error::new(500, error))
    });
}

impl SmtpMailer {
    /// Parses SMTP mailer configuration from a Laravel [`Env`].
    ///
    /// Empty values count as unset. Invalid values are recorded and reported as a
    /// [`ConfigError`] when the transport is lazily constructed on first send.
    #[must_use]
    pub fn from_env(env: &Env) -> Self {
        Self::from_env_lookup(|key| env.get::<String>(key))
    }
}

impl From<SmtpMailer> for MailerConfig {
    fn from(mailer: SmtpMailer) -> Self {
        MailerConfig::custom(DRIVER).settings(mailer).into()
    }
}

impl From<RoundRobinMailer> for MailerConfig {
    fn from(mailer: RoundRobinMailer) -> Self {
        MailerConfig::custom(ROUND_ROBIN_DRIVER)
            .settings(mailer)
            .into()
    }
}

impl Transport for SmtpTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let recipients: Vec<&str> = email
            .to()
            .iter()
            .chain(email.cc())
            .chain(email.bcc())
            .map(Address::email)
            .collect();

        let per_message_sender = email.option::<EnvelopeFrom>()?;
        let sender = per_message_sender
            .as_ref()
            .map(|opt| opt.0.as_str())
            .or(self.mailer().envelope_from.as_deref())
            .unwrap_or_else(|| email.from().email());

        let raw_mime = email.to_mime().await?;

        self.send_raw(sender, &recipients, &raw_mime)
            .await
            .map_err(into_laravel_error)?;

        Ok(SentMessage::default())
    }
}

impl Transport for RoundRobinTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        self.next_transport().send(email).await
    }
}

fn extract_mailer(definition: &MailerDefinition) -> Result<SmtpMailer, ConfigError> {
    if let MailerConfig::Custom(CustomMailer { settings: None, .. }) = definition.config() {
        return Ok(SmtpMailer::default());
    }

    definition
        .settings::<SmtpMailer>()
        .cloned()
        .map_err(|_| ConfigError::InvalidMailerSettings(definition.name().to_owned()))
}

fn extract_round_robin(definition: &MailerDefinition) -> Result<RoundRobinMailer, ConfigError> {
    definition
        .settings::<RoundRobinMailer>()
        .cloned()
        .map_err(|_| ConfigError::InvalidMailerSettings(definition.name().to_owned()))
}

fn into_laravel_error(error: SmtpError) -> laravel::Error {
    let wrapped = if error.is_refused() {
        let refusal = Refused::new(error.to_string());
        error.with_source(refusal)
    } else {
        error
    };

    laravel::Error::new(500, wrapped)
}
