use std::error::Error as StdError;
use std::fmt;

use lettre::transport::smtp::Error as LettreError;

use crate::config::{Encryption, SMTPS_PORT, SmtpMailer};

/// Configuration validation failure surfaced when constructing an [`crate::SmtpTransport`].
///
/// Every variant names the offending environment variable or setting in its [`fmt::Display`]
/// output so misconfigurations are immediately actionable.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    /// `MAIL_ENCRYPTION` contained an unrecognized value.
    UnknownEncryption(String),
    /// `MAIL_SCHEME` contained a value other than `smtp` or `smtps`.
    UnknownScheme(String),
    /// `MAIL_PORT` was not an integer in `1..=65535`, or `port(0)` was configured in code.
    InvalidPort(String),
    /// `MAIL_TIMEOUT` was not a positive number of seconds, or a zero duration was set in code.
    InvalidTimeout(String),
    /// `MAIL_PASSWORD` was configured without `MAIL_USERNAME`.
    PasswordWithoutUsername,
    /// `MAIL_HOST` (or programmatic host) was empty.
    EmptyHost,
    /// `MAIL_EHLO_DOMAIN` (or programmatic EHLO domain) was empty or contained invalid characters.
    InvalidEhloDomain(String),
    /// `MAIL_ENVELOPE_FROM` (or programmatic envelope sender) was not a valid email address.
    InvalidEnvelopeFrom(String),
    /// `MAIL_URL` was malformed, used an unsupported scheme, or omitted a host.
    InvalidUrl(String),
    /// `MAIL_CA_CERT` could not be read or did not contain valid PEM-encoded certificate data.
    InvalidCaCert(String),
    /// `MAIL_POOL_MAX_CONNECTIONS` was not an integer `>= 1`, or `0` was configured in code.
    InvalidPoolMaxConnections(String),
    /// `MAIL_POOL_IDLE_TIMEOUT` was not a number of seconds `>= 1`, or `< 1s` was set in code.
    InvalidPoolIdleTimeout(String),
    /// A round-robin mailer was configured with zero backend mailers.
    EmptyRoundRobin,
    /// TLS parameters could not be initialized for the configured host.
    Tls(String),
    /// A mailer using the `smtp` driver had settings that were not an [`SmtpMailer`].
    InvalidMailerSettings(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownEncryption(value) => write!(
                f,
                "invalid MAIL_ENCRYPTION `{value}`: expected one of `tls`, `ssl`, `smtps`, \
                 `starttls`, `none`, `auto`, or `null`"
            ),
            Self::UnknownScheme(value) => write!(
                f,
                "invalid MAIL_SCHEME `{value}`: expected `smtp` or `smtps`"
            ),
            Self::InvalidPort(value) => write!(
                f,
                "invalid MAIL_PORT `{value}`: expected an integer between 1 and 65535"
            ),
            Self::InvalidTimeout(value) => write!(
                f,
                "invalid MAIL_TIMEOUT `{value}`: expected a positive number of seconds"
            ),
            Self::PasswordWithoutUsername => f.write_str(
                "invalid SMTP configuration: MAIL_PASSWORD is set without MAIL_USERNAME",
            ),
            Self::EmptyHost => f.write_str("invalid MAIL_HOST: host must not be empty"),
            Self::InvalidEhloDomain(value) => write!(
                f,
                "invalid MAIL_EHLO_DOMAIN `{value}`: expected a non-empty hostname or IP literal \
                 without whitespace or control characters"
            ),
            Self::InvalidEnvelopeFrom(value) => write!(
                f,
                "invalid MAIL_ENVELOPE_FROM `{value}`: expected a valid email address"
            ),
            Self::InvalidUrl(reason) => write!(f, "invalid MAIL_URL: {reason}"),
            Self::InvalidCaCert(reason) => write!(f, "invalid MAIL_CA_CERT: {reason}"),
            Self::InvalidPoolMaxConnections(value) => write!(
                f,
                "invalid MAIL_POOL_MAX_CONNECTIONS `{value}`: expected an integer >= 1"
            ),
            Self::InvalidPoolIdleTimeout(value) => write!(
                f,
                "invalid MAIL_POOL_IDLE_TIMEOUT `{value}`: expected a number of seconds >= 1"
            ),
            Self::EmptyRoundRobin => {
                f.write_str("invalid round-robin mailer: at least one backend mailer is required")
            }
            Self::Tls(reason) => write!(f, "invalid SMTP TLS configuration: {reason}"),
            Self::InvalidMailerSettings(name) => write!(
                f,
                "mailer `{name}` uses the `smtp` driver but its settings are not `SmtpMailer`"
            ),
        }
    }
}

impl StdError for ConfigError {}

/// Category of an [`SmtpError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SmtpErrorKind {
    /// Server rejected the message with a `5xx` permanent error (non-retryable).
    Permanent,
    /// Server deferred the message with a `4xx` transient error (retryable).
    Transient,
    /// The send operation exceeded the configured timeout (retryable).
    Timeout,
    /// TLS handshake, certificate verification, or STARTTLS upgrade failed (retryable).
    Tls,
    /// Network connection could not be established or was interrupted (retryable).
    Connection,
    /// SMTP protocol violation or unsupported server capability (retryable).
    Protocol,
    /// Message envelope was invalid, e.g., empty or malformed sender/recipients (non-retryable).
    Message,
}

/// Error returned when delivering an email over SMTP fails.
///
/// Inspect [`SmtpError::kind`] and [`SmtpError::code`] to classify failures programmatically.
/// Passwords are always redacted from error messages and [`fmt::Debug`] output.
///
/// When delivered through Laravel Rust's mail transport adapter, permanent (`5xx`) rejections
/// and invalid-message failures attach a `laravel::queue::Refused` cause via
/// [`StdError::source`] so queued emails fail immediately without retrying.
pub struct SmtpError {
    kind: SmtpErrorKind,
    code: Option<u16>,
    message: String,
    source: Option<Box<dyn StdError + Send + Sync + 'static>>,
}

impl SmtpError {
    /// Creates a new [`SmtpError`].
    pub(crate) fn new(kind: SmtpErrorKind, code: Option<u16>, message: String) -> Self {
        Self {
            kind,
            code,
            message,
            source: None,
        }
    }

    /// Attaches an underlying source error (used by the framework adapter to chain `Refused`).
    #[must_use]
    pub(crate) fn with_source(mut self, source: impl StdError + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// Returns the error classification.
    #[must_use]
    pub const fn kind(&self) -> SmtpErrorKind {
        self.kind
    }

    /// Returns the SMTP server's numeric reply code (`4xx` / `5xx`), if available.
    #[must_use]
    pub const fn code(&self) -> Option<u16> {
        self.code
    }

    /// Returns `true` if the failure is permanent and should not be retried by queues.
    #[must_use]
    pub const fn is_refused(&self) -> bool {
        matches!(self.kind, SmtpErrorKind::Permanent | SmtpErrorKind::Message)
    }
}

impl fmt::Debug for SmtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpError")
            .field("kind", &self.kind)
            .field("code", &self.code)
            .field("message", &self.message)
            .field("is_refused", &self.is_refused())
            .finish_non_exhaustive()
    }
}

impl fmt::Display for SmtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for SmtpError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|error| error as &(dyn StdError + 'static))
    }
}

/// Constructs a non-retryable envelope/message error.
pub(crate) fn invalid_message(reason: impl fmt::Display) -> SmtpError {
    SmtpError::new(
        SmtpErrorKind::Message,
        None,
        format!("cannot send email over SMTP: {reason}"),
    )
}

/// Constructs a retryable full-send timeout error.
pub(crate) fn timed_out(mailer: &SmtpMailer) -> SmtpError {
    let message = format!(
        "SMTP server {}:{} did not complete the send within {} seconds",
        mailer.host,
        mailer.port,
        mailer.timeout.as_secs_f64()
    );
    SmtpError::new(SmtpErrorKind::Timeout, None, message)
}

/// Classifies a `lettre` SMTP error into an [`SmtpError`] with password redaction.
pub(crate) fn classify_lettre(error: &LettreError, mailer: &SmtpMailer) -> SmtpError {
    let (kind, action) = if error.is_permanent() {
        (SmtpErrorKind::Permanent, "rejected the email")
    } else if error.is_transient() {
        (SmtpErrorKind::Transient, "deferred the email")
    } else if error.is_timeout() {
        (SmtpErrorKind::Timeout, "timed out")
    } else if error.is_tls() || has_tls_cause(error) {
        (SmtpErrorKind::Tls, "failed the TLS handshake")
    } else if error.is_client() || error.is_response() {
        (
            SmtpErrorKind::Protocol,
            "encountered an SMTP protocol error",
        )
    } else {
        (SmtpErrorKind::Connection, "could not be reached")
    };

    let code = error
        .status()
        .and_then(|status| status.to_string().parse::<u16>().ok());

    let mut message = format!(
        "SMTP server {}:{} {action}: {error}",
        mailer.host, mailer.port
    );

    if kind == SmtpErrorKind::Tls {
        message.push_str(
            ". Certificate verification or the TLS handshake failed; certificates are verified \
             against standard public root CAs",
        );
        if mailer.encryption == Encryption::ImplicitTls && mailer.port != SMTPS_PORT {
            message.push_str(
                ". Port 587 typically uses `MAIL_ENCRYPTION=starttls` rather than implicit TLS",
            );
        }
    }

    if error_chain_lowercase(error).contains("starttls is not supported") {
        message.push_str(
            ". The server does not advertise STARTTLS; for a trusted local relay under a \
             non-loopback hostname (such as Docker Mailpit), set `MAIL_ENCRYPTION=none`",
        );
    }

    SmtpError::new(
        kind,
        code,
        redact_password(message, mailer.password.as_deref()),
    )
}

fn error_chain_lowercase(error: &dyn StdError) -> String {
    let mut combined = error.to_string().to_ascii_lowercase();
    let mut current = error.source();
    while let Some(cause) = current {
        combined.push_str(" | ");
        combined.push_str(&cause.to_string().to_ascii_lowercase());
        current = cause.source();
    }
    combined
}

fn has_tls_cause(error: &LettreError) -> bool {
    const INDICATORS: [&str; 8] = [
        "certificate",
        "handshake",
        "corrupt message",
        "invalid content type",
        "fatal alert",
        "tls error",
        "rustls",
        "unknownissuer",
    ];
    let text = error_chain_lowercase(error);
    INDICATORS.iter().any(|indicator| text.contains(indicator))
}

/// Returns `true` when `error` indicates a pooled connection was already closed or reset by the
/// remote server, making a single retry on a fresh connection safe.
///
/// Explicitly excludes `4xx`/`5xx` SMTP rejections, timeouts, TLS failures, client protocol
/// errors, and initial `ConnectionRefused` errors.
pub(crate) fn is_stale_connection_error(error: &LettreError) -> bool {
    const STALE_INDICATORS: [&str; 7] = [
        "incomplete response",
        "unexpected eof",
        "broken pipe",
        "connection reset",
        "connection aborted",
        "connection closed",
        "not connected",
    ];

    if error.is_permanent()
        || error.is_transient()
        || error.is_timeout()
        || error.is_tls()
        || error.is_client()
        || has_tls_cause(error)
    {
        return false;
    }

    if error
        .status()
        .is_some_and(|status| status.to_string() == "221")
    {
        return true;
    }

    if has_stale_io_cause(error) {
        return true;
    }

    let text = error_chain_lowercase(error);
    if text.contains("connection refused") {
        return false;
    }

    STALE_INDICATORS
        .iter()
        .any(|indicator| text.contains(indicator))
}

fn has_stale_io_cause(error: &dyn StdError) -> bool {
    let mut current = error.source();
    while let Some(cause) = current {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            return matches!(
                io_err.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::NotConnected
            );
        }
        current = cause.source();
    }
    false
}

/// Replaces any occurrence of `password` in `message` with `[redacted]`.
pub(crate) fn redact_password(message: String, password: Option<&str>) -> String {
    match password {
        Some(secret) if !secret.is_empty() => message.replace(secret, "[redacted]"),
        _ => message,
    }
}
