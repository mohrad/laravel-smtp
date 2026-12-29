use std::fmt;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use lettre::transport::smtp::client::Certificate;
use percent_encoding::percent_decode_str;
use url::{Host, Url};

use crate::error::ConfigError;

/// The name of the mail driver and default mailer registered by [`crate::SmtpServiceProvider`].
pub const DRIVER: &str = "smtp";

/// The name of the round-robin mail driver registered by [`crate::SmtpServiceProvider`].
pub const ROUND_ROBIN_DRIVER: &str = "smtp-round-robin";

/// Default SMTP host when `MAIL_HOST` and `MAIL_URL` are unset or empty.
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// Default SMTP port when `MAIL_PORT` and `MAIL_URL` port are unset or empty.
pub const DEFAULT_PORT: u16 = 587;

/// Default full-send timeout when `MAIL_TIMEOUT` is unset or empty (120 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// Default maximum number of idle connections kept in the SMTP pool.
pub const DEFAULT_POOL_MAX_CONNECTIONS: u32 = 10;

/// Default idle connection timeout for the SMTP pool (60 seconds).
pub const DEFAULT_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum TCP connect timeout passed to `lettre`, regardless of `MAIL_TIMEOUT`.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Standard SMTPS port using implicit TLS from the first byte.
pub(crate) const SMTPS_PORT: u16 = 465;

/// Minimum allowed pool idle timeout (1 second).
const MIN_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(1);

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
/// | DSN | `MAIL_URL` | none |
/// | Host | `MAIL_HOST` | `127.0.0.1` |
/// | Port | `MAIL_PORT` | `587` (`465` for `smtps://` URL) |
/// | Username | `MAIL_USERNAME` | none |
/// | Password | `MAIL_PASSWORD` | none |
/// | Encryption | `MAIL_ENCRYPTION`, `MAIL_SCHEME` | automatic |
/// | Timeout | `MAIL_TIMEOUT` (seconds) | `120` |
/// | EHLO domain | `MAIL_EHLO_DOMAIN` (fallback: `APP_URL` host) | machine hostname |
/// | Envelope sender | `MAIL_ENVELOPE_FROM` (`MAIL FROM` / Return-Path) | `email.from()` |
/// | Private CA cert | `MAIL_CA_CERT` (PEM file path) | none |
/// | Pool max connections | `MAIL_POOL_MAX_CONNECTIONS` | `10` |
/// | Pool idle timeout | `MAIL_POOL_IDLE_TIMEOUT` (seconds) | `60` |
///
/// Empty values count as unset. Explicit `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`,
/// `MAIL_PASSWORD`, `MAIL_ENCRYPTION`, and `MAIL_SCHEME` override the corresponding fields
/// parsed from `MAIL_URL`. Invalid values are recorded and returned as a [`ConfigError`] when
/// [`SmtpMailer::validate`] or [`crate::SmtpTransport::new`] runs—never silently falling back
/// to defaults.
///
/// # Security
///
/// `password` is always redacted in [`fmt::Debug`] output, and `MAIL_URL` parse errors never
/// echo the raw DSN string.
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
///     .ehlo_domain("app.example.com")
///     .pool_max_connections(20)
///     .pool_idle_timeout(Duration::from_secs(90));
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
    /// Optional default SMTP envelope sender (`MAIL FROM` / Return-Path), overriding
    /// `email.from()` while leaving the `From:` header unchanged.
    pub envelope_from: Option<String>,
    /// Optional path to a PEM-encoded custom CA root certificate file.
    pub ca_cert_path: Option<PathBuf>,
    /// Maximum number of idle connections kept in the connection pool (must be `>= 1`).
    pub pool_max_connections: u32,
    /// Idle timeout before unused pooled connections are closed (must be `>= 1s`).
    pub pool_idle_timeout: Duration,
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
    /// [`Encryption::Auto`], a 120-second timeout, and pool limits of 10 connections / 60s idle.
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
            envelope_from: None,
            ca_cert_path: None,
            pool_max_connections: DEFAULT_POOL_MAX_CONNECTIONS,
            pool_idle_timeout: DEFAULT_POOL_IDLE_TIMEOUT,
            invalid: None,
        }
    }

    /// Constructs a mailer configuration from an SMTP DSN URL such as
    /// `smtp://user:pass@smtp.example.com:587` or `smtps://user:pass@smtp.example.com:465`.
    ///
    /// Supports `smtp` (automatic encryption, default port `587`) and `smtps` (implicit TLS,
    /// default port `465`). Percent-encoded usernames and passwords are decoded while preserving
    /// leading and trailing spaces in passwords.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::InvalidUrl`] if the URL is malformed, uses an unsupported scheme,
    /// omits a host, specifies port `0`, or contains non-UTF-8 percent-encoded credentials, or
    /// [`ConfigError::PasswordWithoutUsername`] if a password is present without a username.
    pub fn from_url(url: &str) -> Result<Self, ConfigError> {
        let parsed = parse_dsn(url)?;
        let mut mailer = Self::new(parsed.host);
        mailer.port = parsed.port;
        mailer.username = parsed.username;
        mailer.password = parsed.password;
        mailer.encryption = parsed.encryption;
        mailer.validate()?;
        Ok(mailer)
    }

    /// Parses mailer configuration using a framework-agnostic environment variable lookup.
    ///
    /// Empty values count as unset. Explicit `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`,
    /// `MAIL_PASSWORD`, `MAIL_ENCRYPTION`, and `MAIL_SCHEME` override fields from `MAIL_URL`.
    /// Any invalid value is stored and surfaced on [`SmtpMailer::validate`] or transport
    /// construction without silently substituting a default.
    #[must_use]
    pub fn from_env_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let mut mailer = Self::new(DEFAULT_HOST);
        let mut errors: Vec<ConfigError> = Vec::new();
        let mut url_encryption: Option<Encryption> = None;

        if let Some(raw_url) = read_trimmed(&lookup, "MAIL_URL") {
            match parse_dsn(&raw_url) {
                Ok(parsed) => {
                    mailer.host = parsed.host;
                    mailer.port = parsed.port;
                    mailer.username = parsed.username;
                    mailer.password = parsed.password;
                    url_encryption = Some(parsed.encryption);
                }
                Err(error) => errors.push(error),
            }
        }

        if let Some(host) = read_trimmed(&lookup, "MAIL_HOST") {
            mailer.host = host;
        }

        if let Some(raw_port) = read_trimmed(&lookup, "MAIL_PORT") {
            match raw_port.parse::<u16>() {
                Ok(port) if port != 0 => mailer.port = port,
                _ => errors.push(ConfigError::InvalidPort(raw_port)),
            }
        }

        if let Some(username) = read_trimmed(&lookup, "MAIL_USERNAME") {
            mailer.username = Some(username);
        }

        // Preserve leading and trailing spaces in passwords since they may be significant.
        if let Some(password) = lookup("MAIL_PASSWORD").filter(|value| !value.is_empty()) {
            mailer.password = Some(password);
        }

        let parsed_encryption =
            read_trimmed(&lookup, "MAIL_ENCRYPTION").map(|value| value.parse::<Encryption>());
        let parsed_scheme = read_trimmed(&lookup, "MAIL_SCHEME").map(|value| parse_scheme(&value));

        for result in [&parsed_encryption, &parsed_scheme] {
            if let Some(Err(error)) = result {
                errors.push(error.clone());
            }
        }

        mailer.encryption = match (parsed_encryption, parsed_scheme, url_encryption) {
            (Some(Ok(encryption)), _, _) if encryption != Encryption::Auto => encryption,
            (_, Some(Ok(scheme_encryption)), _) => scheme_encryption,
            (_, _, Some(dsn_encryption)) => dsn_encryption,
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

        mailer.envelope_from = read_trimmed(&lookup, "MAIL_ENVELOPE_FROM");

        mailer.ca_cert_path = read_trimmed(&lookup, "MAIL_CA_CERT").map(PathBuf::from);

        if let Some(raw_max) = read_trimmed(&lookup, "MAIL_POOL_MAX_CONNECTIONS") {
            match raw_max.parse::<u32>() {
                Ok(max) if max >= 1 => mailer.pool_max_connections = max,
                _ => errors.push(ConfigError::InvalidPoolMaxConnections(raw_max)),
            }
        }

        if let Some(raw_idle) = read_trimmed(&lookup, "MAIL_POOL_IDLE_TIMEOUT") {
            let parsed = raw_idle
                .parse::<f64>()
                .ok()
                .filter(|seconds| seconds.is_finite() && *seconds >= 1.0)
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .filter(|duration| *duration >= MIN_POOL_IDLE_TIMEOUT);

            match parsed {
                Some(idle) => mailer.pool_idle_timeout = idle,
                None => errors.push(ConfigError::InvalidPoolIdleTimeout(raw_idle)),
            }
        }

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

    /// Sets the default SMTP envelope sender (`MAIL FROM` / Return-Path) for this mailer.
    ///
    /// Overrides `email.from()` at the SMTP envelope layer while leaving the message's `From:`
    /// header untouched. Can still be overridden per message via [`crate::EnvelopeFrom`].
    #[must_use]
    pub fn envelope_from(mut self, address: impl Into<String>) -> Self {
        self.envelope_from = Some(address.into());
        if matches!(self.invalid, Some(ConfigError::InvalidEnvelopeFrom(_))) {
            self.invalid = None;
        }
        self
    }

    /// Sets a path to a PEM-encoded custom CA root certificate file trusted alongside the
    /// default system/webpki roots.
    #[must_use]
    pub fn ca_cert_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.ca_cert_path = Some(path.into());
        if matches!(self.invalid, Some(ConfigError::InvalidCaCert(_))) {
            self.invalid = None;
        }
        self
    }

    /// Sets the maximum number of idle connections retained by the SMTP connection pool.
    #[must_use]
    pub fn pool_max_connections(mut self, max_connections: u32) -> Self {
        self.pool_max_connections = max_connections;
        if matches!(
            self.invalid,
            Some(ConfigError::InvalidPoolMaxConnections(_))
        ) {
            self.invalid = None;
        }
        self
    }

    /// Sets how long unused connections remain open in the SMTP connection pool.
    #[must_use]
    pub fn pool_idle_timeout(mut self, idle_timeout: Duration) -> Self {
        self.pool_idle_timeout = idle_timeout;
        if matches!(self.invalid, Some(ConfigError::InvalidPoolIdleTimeout(_))) {
            self.invalid = None;
        }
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
    /// empty, the port is `0`, the timeout is zero, a password is set without a username,
    /// `ehlo_domain` contains whitespace or control characters, `ca_cert_path` cannot be read
    /// or contains invalid PEM data, `pool_max_connections` is `0`, or `pool_idle_timeout` is
    /// less than 1 second.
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
        if let Some(envelope_from) = self.envelope_from.as_deref() {
            parse_smtp_address(envelope_from)
                .map_err(|_| ConfigError::InvalidEnvelopeFrom(envelope_from.to_owned()))?;
        }
        if self.pool_max_connections < 1 {
            return Err(ConfigError::InvalidPoolMaxConnections(
                self.pool_max_connections.to_string(),
            ));
        }
        if self.pool_idle_timeout < MIN_POOL_IDLE_TIMEOUT {
            return Err(ConfigError::InvalidPoolIdleTimeout(format!(
                "{}",
                self.pool_idle_timeout.as_secs_f64()
            )));
        }
        if let Some(path) = self.ca_cert_path.as_deref() {
            let _ = load_ca_certificate(path)?;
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
            .field("envelope_from", &self.envelope_from)
            .field("ca_cert_path", &self.ca_cert_path)
            .field("pool_max_connections", &self.pool_max_connections)
            .field("pool_idle_timeout", &self.pool_idle_timeout)
            .field("invalid", &self.invalid)
            .finish()
    }
}

/// Parses and validates an SMTP address, converting internationalized domains to ASCII
/// (Punycode) via IDNA.
pub(crate) fn parse_smtp_address(raw: &str) -> Result<lettre::Address, String> {
    let (local, domain) = raw
        .rsplit_once('@')
        .ok_or_else(|| format!("`{raw}` is not a valid email address (missing `@`)"))?;

    let ascii_domain = idna::domain_to_ascii(domain)
        .map_err(|error| format!("`{raw}` has an invalid domain ({error})"))?;

    lettre::Address::from_str(&format!("{local}@{ascii_domain}"))
        .map_err(|error| format!("`{raw}` is not a valid email address ({error})"))
}

/// Loads and validates a PEM-encoded CA certificate file for `lettre`'s `rustls` verifier.
pub(crate) fn load_ca_certificate(path: &Path) -> Result<Certificate, ConfigError> {
    let pem_bytes = std::fs::read(path).map_err(|error| {
        ConfigError::InvalidCaCert(format!("could not read `{}`: {error}", path.display()))
    })?;

    Certificate::from_pem(&pem_bytes).map_err(|error| {
        ConfigError::InvalidCaCert(format!(
            "failed to parse PEM certificate in `{}`: {error}",
            path.display()
        ))
    })
}

struct ParsedDsn {
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
    encryption: Encryption,
}

fn parse_dsn(raw_url: &str) -> Result<ParsedDsn, ConfigError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::InvalidUrl("URL must not be empty".to_owned()));
    }

    // Never include `raw_url` in error messages because it may contain a password.
    let parsed = Url::parse(trimmed)
        .map_err(|_| ConfigError::InvalidUrl("malformed SMTP URL".to_owned()))?;

    let (encryption, default_port) = match parsed.scheme().to_ascii_lowercase().as_str() {
        "smtp" => (Encryption::Auto, DEFAULT_PORT),
        "smtps" => (Encryption::ImplicitTls, SMTPS_PORT),
        other => {
            return Err(ConfigError::InvalidUrl(format!(
                "unsupported scheme `{other}`: expected `smtp` or `smtps`"
            )));
        }
    };

    let host = match parsed.host() {
        Some(Host::Domain(domain)) if !domain.is_empty() => domain.to_owned(),
        Some(Host::Ipv4(addr)) => addr.to_string(),
        Some(Host::Ipv6(addr)) => addr.to_string(),
        _ => return Err(ConfigError::InvalidUrl("missing host".to_owned())),
    };

    let port = match parsed.port() {
        Some(0) => {
            return Err(ConfigError::InvalidUrl(
                "port must be between 1 and 65535".to_owned(),
            ));
        }
        Some(port) => port,
        None => default_port,
    };

    let username = if parsed.username().is_empty() {
        None
    } else {
        let decoded = percent_decode_str(parsed.username())
            .decode_utf8()
            .map_err(|_| ConfigError::InvalidUrl("username is not valid UTF-8".to_owned()))?;
        let trimmed_user = decoded.trim();
        (!trimmed_user.is_empty()).then(|| trimmed_user.to_owned())
    };

    let password = match parsed.password() {
        Some(raw_pass) => {
            let decoded = percent_decode_str(raw_pass)
                .decode_utf8()
                .map_err(|_| ConfigError::InvalidUrl("password is not valid UTF-8".to_owned()))?;
            // Preserve leading and trailing spaces in decoded passwords.
            (!decoded.is_empty()).then(|| decoded.into_owned())
        }
        None => None,
    };

    Ok(ParsedDsn {
        host,
        port,
        username,
        password,
        encryption,
    })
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
