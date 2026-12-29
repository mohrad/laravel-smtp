use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::time::Duration;

use crate::error::ConfigError;

/// The name of the mail driver and default mailer registered by [`crate::SmtpServiceProvider`].
pub const DRIVER: &str = "smtp";

/// Default SMTP host when `MAIL_HOST` is unset or empty.
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// Default SMTP port when `MAIL_PORT` is unset or empty.
pub const DEFAULT_PORT: u16 = 587;

/// Default full-send timeout when `MAIL_TIMEOUT` is unset or empty (120 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// Maximum TCP connect timeout passed to `lettre`, regardless of `MAIL_TIMEOUT`.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Standard SMTPS port using implicit TLS from the first byte.
pub(crate) const SMTPS_PORT: u16 = 465;

/// How an SMTP connection should negotiate transport security.
///
/// The default, [`Encryption::Auto`], derives the security mode from the target host and port
/// so credentials are never transmitted in cleartext over non-loopback networks unless
/// explicitly opted into with [`Encryption::None`].
///
/// Supported `MAIL_ENCRYPTION` values (case-insensitive):
///
/// | Value | Variant | Behavior |
/// | --- | --- | --- |
/// | unset, empty, `null`, `auto` | [`Encryption::Auto`] | Automatic rule (see [`Encryption::resolve`]) |
/// | `tls` | [`Encryption::Tls`] | Implicit TLS on port `465`, required STARTTLS on all other ports |
/// | `ssl`, `smtps` | [`Encryption::ImplicitTls`] | Implicit TLS from the first byte on any port |
/// | `starttls` | [`Encryption::StartTls`] | Required STARTTLS on any port |
/// | `none` | [`Encryption::None`] | Plain text |
///
/// ```
/// use laravel_smtp::{Encryption, Security};
///
/// assert_eq!(Encryption::Auto.resolve("smtp.example.com", 587), Security::StartTlsRequired);
/// assert_eq!(Encryption::Auto.resolve("smtp.example.com", 465), Security::Tls);
/// assert_eq!(Encryption::Auto.resolve("localhost", 1025), Security::StartTlsIfOffered);
/// assert_eq!(Encryption::Tls.resolve("localhost", 1025), Security::StartTlsRequired);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Encryption {
    /// Port `465` uses implicit TLS; loopback hosts use STARTTLS if offered (falling back to
    /// plain text); all other hosts require STARTTLS.
    #[default]
    Auto,
    /// Encryption is always required: implicit TLS on port `465`, and required STARTTLS on
    /// every other port (including loopback hosts).
    Tls,
    /// Implicit TLS from the first byte on any port (`ssl` or `smtps`).
    ImplicitTls,
    /// Required STARTTLS upgrade on any port (`starttls`).
    StartTls,
    /// Unencrypted plain text (`none`).
    None,
}

/// The resolved wire-level security mode for a specific host and port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Security {
    /// Implicit TLS from the first byte.
    Tls,
    /// STARTTLS is mandatory; the send fails if the server does not advertise it.
    StartTlsRequired,
    /// STARTTLS is used when advertised by the server, otherwise plain text (loopback only).
    StartTlsIfOffered,
    /// Unencrypted plain text.
    Plaintext,
}

impl Encryption {
    /// Resolves the concrete [`Security`] mode for `host` and `port`.
    ///
    /// ```
    /// use laravel_smtp::{Encryption, Security};
    ///
    /// assert_eq!(Encryption::ImplicitTls.resolve("smtp.example.com", 587), Security::Tls);
    /// assert_eq!(Encryption::None.resolve("smtp.example.com", 587), Security::Plaintext);
    /// assert_eq!(Encryption::Auto.resolve("127.0.0.1", 1025), Security::StartTlsIfOffered);
    /// assert_eq!(Encryption::Auto.resolve("::1", 465), Security::Tls);
    /// ```
    #[must_use]
    pub fn resolve(self, host: &str, port: u16) -> Security {
        match self {
            Self::ImplicitTls => Security::Tls,
            Self::None => Security::Plaintext,
            Self::Tls | Self::Auto if port == SMTPS_PORT => Security::Tls,
            Self::Auto if is_loopback(host) => Security::StartTlsIfOffered,
            Self::Tls | Self::StartTls | Self::Auto => Security::StartTlsRequired,
        }
    }
}

impl FromStr for Encryption {
    type Err = ConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "auto" | "null" => Ok(Self::Auto),
            "tls" => Ok(Self::Tls),
            "ssl" | "smtps" => Ok(Self::ImplicitTls),
            "starttls" => Ok(Self::StartTls),
            "none" => Ok(Self::None),
            _ => Err(ConfigError::UnknownEncryption(value.trim().to_owned())),
        }
    }
}

/// Configuration for an SMTP mailer.
///
/// `SmtpMailer` is cheap, synchronous, and cloneable so it can be constructed outside a Tokio
/// runtime (such as inside `ServiceProvider::config` or `src/config/mail.rs`). The live
/// connection-pooled [`crate::SmtpTransport`] is created lazily on the first send.
///
/// # Environment Variables
///
/// | Setting | Variable(s) | Default |
/// | --- | --- | --- |
/// | Host | `MAIL_HOST` | `127.0.0.1` |
/// | Port | `MAIL_PORT` | `587` |
/// | Username | `MAIL_USERNAME` | none |
/// | Password | `MAIL_PASSWORD` | none |
/// | Encryption | `MAIL_ENCRYPTION`, `MAIL_SCHEME` | automatic |
/// | Timeout | `MAIL_TIMEOUT` (seconds) | `120` |
/// | EHLO domain | `MAIL_EHLO_DOMAIN` (fallback: `APP_URL` host) | machine hostname |
///
/// Empty values count as unset. Invalid values are recorded and returned as a [`ConfigError`]
/// when [`SmtpMailer::validate`] or [`crate::SmtpTransport::new`] runs—never silently falling
/// back to defaults.
///
/// # Security
///
/// `password` is always redacted in [`fmt::Debug`] output.
///
/// ```
/// use std::time::Duration;
/// use laravel_smtp::{Encryption, SmtpMailer};
///
/// let mailer = SmtpMailer::new("smtp.example.com")
///     .port(587)
///     .credentials("user", "secret")
///     .encryption(Encryption::StartTls)
///     .timeout(Duration::from_secs(60))
///     .ehlo_domain("app.example.com");
///
/// assert!(!format!("{mailer:?}").contains("secret"));
/// ```
#[derive(Clone)]
#[non_exhaustive]
pub struct SmtpMailer {
    /// SMTP server hostname or IP address.
    pub host: String,
    /// SMTP server port (must be `1..=65535`).
    pub port: u16,
    /// Optional authentication username.
    pub username: Option<String>,
    /// Optional authentication password (redacted in `Debug` output and errors).
    pub password: Option<String>,
    /// Connection encryption policy.
    pub encryption: Encryption,
    /// Maximum duration for a complete send operation.
    pub timeout: Duration,
    /// Optional client identity sent in the SMTP `EHLO` command.
    pub ehlo_domain: Option<String>,
    /// First environment parsing error encountered, deferred until validation/transport build.
    invalid: Option<ConfigError>,
}

impl Default for SmtpMailer {
    fn default() -> Self {
        Self::new(DEFAULT_HOST)
    }
}

impl SmtpMailer {
    /// Creates a new mailer configuration for `host` with defaults: port `587`, no credentials,
    /// [`Encryption::Auto`], and a 120-second timeout.
    #[must_use]
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: DEFAULT_PORT,
            username: None,
            password: None,
            encryption: Encryption::Auto,
            timeout: DEFAULT_TIMEOUT,
            ehlo_domain: None,
            invalid: None,
        }
    }

    /// Parses mailer configuration using a framework-agnostic environment variable lookup.
    ///
    /// Empty values count as unset. Any invalid value is stored and surfaced on
    /// [`SmtpMailer::validate`] or transport construction without silently substituting a
    /// default.
    #[must_use]
    pub fn from_env_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let host = read_trimmed(&lookup, "MAIL_HOST").unwrap_or_else(|| DEFAULT_HOST.to_owned());
        let mut mailer = Self::new(host);
        let mut errors: Vec<ConfigError> = Vec::new();

        if let Some(raw_port) = read_trimmed(&lookup, "MAIL_PORT") {
            match raw_port.parse::<u16>() {
                Ok(port) if port != 0 => mailer.port = port,
                _ => errors.push(ConfigError::InvalidPort(raw_port)),
            }
        }

        mailer.username = read_trimmed(&lookup, "MAIL_USERNAME");
        // Preserve leading and trailing spaces in passwords since they may be significant.
        mailer.password = lookup("MAIL_PASSWORD").filter(|value| !value.is_empty());

        let parsed_encryption =
            read_trimmed(&lookup, "MAIL_ENCRYPTION").map(|value| value.parse::<Encryption>());
        let parsed_scheme = read_trimmed(&lookup, "MAIL_SCHEME").map(|value| parse_scheme(&value));

        for result in [&parsed_encryption, &parsed_scheme] {
            if let Some(Err(error)) = result {
                errors.push(error.clone());
            }
        }

        mailer.encryption = match (parsed_encryption, parsed_scheme) {
            (Some(Ok(encryption)), _) if encryption != Encryption::Auto => encryption,
            (_, Some(Ok(scheme_encryption))) => scheme_encryption,
            _ => Encryption::Auto,
        };

        if let Some(raw_timeout) = read_trimmed(&lookup, "MAIL_TIMEOUT") {
            let parsed = raw_timeout
                .parse::<f64>()
                .ok()
                .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .filter(|duration| !duration.is_zero());

            match parsed {
                Some(timeout) => mailer.timeout = timeout,
                None => errors.push(ConfigError::InvalidTimeout(raw_timeout)),
            }
        }

        mailer.ehlo_domain = read_trimmed(&lookup, "MAIL_EHLO_DOMAIN").or_else(|| {
            read_trimmed(&lookup, "APP_URL").and_then(|url| extract_app_url_host(&url))
        });

        mailer.invalid = errors.into_iter().next();
        mailer
    }

    /// Parses mailer configuration directly from the process environment (`std::env::var`).
    #[must_use]
    pub fn from_std_env() -> Self {
        Self::from_env_lookup(|key| std::env::var(key).ok())
    }

    /// Sets the SMTP server host.
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    /// Sets the SMTP server port.
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        if matches!(self.invalid, Some(ConfigError::InvalidPort(_))) {
            self.invalid = None;
        }
        self
    }

    /// Sets SMTP authentication credentials.
    #[must_use]
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }

    /// Sets the connection encryption policy.
    #[must_use]
    pub fn encryption(mut self, encryption: Encryption) -> Self {
        self.encryption = encryption;
        if matches!(
            self.invalid,
            Some(ConfigError::UnknownEncryption(_) | ConfigError::UnknownScheme(_))
        ) {
            self.invalid = None;
        }
        self
    }

    /// Sets the maximum duration allowed for a complete send operation.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        if matches!(self.invalid, Some(ConfigError::InvalidTimeout(_))) {
            self.invalid = None;
        }
        self
    }

    /// Sets the domain or IP literal presented in the SMTP `EHLO` command.
    #[must_use]
    pub fn ehlo_domain(mut self, domain: impl Into<String>) -> Self {
        self.ehlo_domain = Some(domain.into());
        self
    }

    /// Returns the resolved [`Security`] mode for this mailer's host, port, and encryption.
    #[must_use]
    pub fn security(&self) -> Security {
        self.encryption.resolve(&self.host, self.port)
    }

    /// Validates this mailer configuration, returning the first [`ConfigError`] if invalid.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] if any environment variable failed parsing, or if the host is
    /// empty, the port is `0`, the timeout is zero, a password is set without a username, or
    /// `ehlo_domain` contains whitespace or control characters.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(error) = &self.invalid {
            return Err(error.clone());
        }
        if self.host.trim().is_empty() {
            return Err(ConfigError::EmptyHost);
        }
        if self.port == 0 {
            return Err(ConfigError::InvalidPort("0".to_owned()));
        }
        if self.timeout.is_zero() {
            return Err(ConfigError::InvalidTimeout("0".to_owned()));
        }
        if self.password.is_some() && self.username.is_none() {
            return Err(ConfigError::PasswordWithoutUsername);
        }
        if let Some(domain) = self.ehlo_domain.as_deref() {
            let trimmed = domain.trim();
            if trimmed.is_empty()
                || trimmed
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control())
            {
                return Err(ConfigError::InvalidEhloDomain(domain.to_owned()));
            }
        }
        Ok(())
    }
}

impl fmt::Debug for SmtpMailer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpMailer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[redacted]"))
            .field("encryption", &self.encryption)
            .field("timeout", &self.timeout)
            .field("ehlo_domain", &self.ehlo_domain)
            .field("invalid", &self.invalid)
            .finish()
    }
}

fn parse_scheme(value: &str) -> Result<Encryption, ConfigError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "smtps" => Ok(Encryption::ImplicitTls),
        "smtp" => Ok(Encryption::Auto),
        _ => Err(ConfigError::UnknownScheme(value.trim().to_owned())),
    }
}

fn read_trimmed<F>(lookup: &F, key: &str) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    lookup(key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Returns `true` when `host` identifies the local machine (`localhost`, `127.0.0.0/8`, `::1`,
/// or an IPv4-mapped loopback IPv6 address).
pub(crate) fn is_loopback(host: &str) -> bool {
    let normalized = host.trim().trim_end_matches('.');
    let normalized = normalized
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(normalized);

    if normalized.eq_ignore_ascii_case("localhost") {
        return true;
    }

    match normalized.parse::<IpAddr>() {
        Ok(IpAddr::V6(addr)) => {
            addr.is_loopback() || addr.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Ok(addr) => addr.is_loopback(),
        Err(_) => false,
    }
}

/// Extracts a valid non-loopback, non-IP domain name from `APP_URL` for use as the `EHLO`
/// domain fallback.
pub(crate) fn extract_app_url_host(url: &str) -> Option<String> {
    let without_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = without_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    // Bracketed IPv6 literals are IP addresses, not domains.
    if host_port.starts_with('[') {
        return None;
    }
    let host = host_port
        .split(':')
        .next()?
        .trim_end_matches('.')
        .to_ascii_lowercase();

    let is_valid_domain = host.contains('.')
        && !host.starts_with('.')
        && !host.contains("..")
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '.')
        && host.parse::<IpAddr>().is_err()
        && !is_loopback(&host)
        && !host.ends_with(".localhost");

    is_valid_domain.then_some(host)
}
