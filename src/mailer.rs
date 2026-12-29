use std::collections::HashSet;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::RwLock;

use lettre::address::Envelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::transport::smtp::{AsyncSmtpTransportBuilder, PoolConfig};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};

use crate::config::{
    CONNECT_TIMEOUT, Security, SmtpMailer, load_ca_certificate, parse_smtp_address,
};
use crate::error::{
    ConfigError, SmtpError, classify_lettre, invalid_message, is_stale_connection_error, timed_out,
};

/// Framework-agnostic asynchronous SMTP transport backed by `lettre` (`Tokio1` + `rustls`).
///
/// Each `SmtpTransport` owns a reusable connection pool. When a send times out or its future is
/// cancelled mid-flight, the transport automatically rotates to a fresh connection pool so an
/// out-of-sync SMTP connection is never reused.
///
/// Dropping the transport after the Tokio runtime has stopped is safe and will not panic.
pub struct SmtpTransport {
    builder: AsyncSmtpTransportBuilder,
    pool: RwLock<GuardedPool>,
    mailer: SmtpMailer,
}

impl SmtpTransport {
    /// Constructs a new transport from a validated [`SmtpMailer`] configuration.
    ///
    /// Must be called inside an active Tokio runtime because `lettre`'s connection pool spawns
    /// a background management task.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the mailer configuration fails validation or TLS parameters
    /// cannot be created for the configured host.
    pub fn new(mailer: SmtpMailer) -> Result<Self, ConfigError> {
        mailer.validate()?;

        let pool_config = PoolConfig::new()
            .max_size(mailer.pool_max_connections)
            .idle_timeout(mailer.pool_idle_timeout);

        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&mailer.host)
            .port(mailer.port)
            .timeout(Some(mailer.timeout.min(CONNECT_TIMEOUT)))
            .pool_config(pool_config);

        if let Some(domain) = mailer.ehlo_domain.as_deref() {
            builder = builder.hello_name(build_client_id(domain)?);
        }

        if let Some(username) = mailer.username.as_deref() {
            builder = builder.credentials(Credentials::new(
                username.to_owned(),
                mailer.password.clone().unwrap_or_default(),
            ));
        }

        let tls_params = || -> Result<TlsParameters, ConfigError> {
            let mut tls_builder = TlsParameters::builder(mailer.host.clone());
            if let Some(ca_path) = mailer.ca_cert_path.as_deref() {
                let cert = load_ca_certificate(ca_path)?;
                tls_builder = tls_builder.add_root_certificate(cert);
            }
            tls_builder
                .build_rustls()
                .map_err(|error| ConfigError::Tls(error.to_string()))
        };

        builder = match mailer.security() {
            Security::Tls => builder.tls(Tls::Wrapper(tls_params()?)),
            Security::StartTlsRequired => builder.tls(Tls::Required(tls_params()?)),
            Security::StartTlsIfOffered => builder.tls(Tls::Opportunistic(tls_params()?)),
            Security::Plaintext => builder.tls(Tls::None),
        };

        let client = builder.clone().build();
        Ok(Self {
            builder,
            pool: RwLock::new(GuardedPool::new(client)),
            mailer,
        })
    }

    /// Returns the configuration used to build this transport.
    #[must_use]
    pub const fn mailer(&self) -> &SmtpMailer {
        &self.mailer
    }

    /// Sends a pre-rendered MIME message to the given envelope sender and recipients.
    ///
    /// Recipients are deduplicated case-insensitively and internationalized domains are
    /// converted to ASCII (Punycode) via IDNA. The configured [`SmtpMailer::timeout`] is
    /// enforced across the entire send operation.
    ///
    /// If the send fails because a pooled connection was already closed or reset by the remote
    /// server (for example, an aggressive server idle timeout such as Mailpit), the transport
    /// rotates to a fresh connection pool and retries once within the remaining timeout budget.
    /// Real SMTP rejections (`4xx`/`5xx`), timeouts, and TLS errors are never retried here.
    ///
    /// # Errors
    ///
    /// Returns [`SmtpError`] if the envelope is invalid, the timeout elapses, or the SMTP
    /// server rejects or fails to accept the message.
    pub async fn send_raw(
        &self,
        sender: &str,
        recipients: &[&str],
        raw_mime: &[u8],
    ) -> Result<(), SmtpError> {
        let envelope = build_envelope(sender, recipients)?;
        let deadline = tokio::time::Instant::now() + self.mailer.timeout;

        match self.send_once(&envelope, raw_mime, deadline).await {
            Ok(()) => Ok(()),
            Err(SendAttemptError::Lettre(error)) if is_stale_connection_error(&error) => {
                self.rotate_pool();
                self.send_once(&envelope, raw_mime, deadline)
                    .await
                    .map_err(|err| err.into_smtp_error(&self.mailer))
            }
            Err(err) => Err(err.into_smtp_error(&self.mailer)),
        }
    }

    async fn send_once(
        &self,
        envelope: &Envelope,
        raw_mime: &[u8],
        deadline: tokio::time::Instant,
    ) -> Result<(), SendAttemptError> {
        let reset_guard = PoolResetGuard::arm(self);
        let client = self.client();
        let send_future = client.send_raw(envelope, raw_mime);

        match tokio::time::timeout_at(deadline, send_future).await {
            Ok(Ok(_response)) => {
                reset_guard.disarm();
                Ok(())
            }
            Ok(Err(error)) => {
                reset_guard.disarm();
                Err(SendAttemptError::Lettre(error))
            }
            Err(_elapsed) => Err(SendAttemptError::Timeout),
        }
    }

    fn client(&self) -> AsyncSmtpTransport<Tokio1Executor> {
        self.pool
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .client()
    }

    fn rotate_pool(&self) {
        let mut guard = self
            .pool
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = GuardedPool::new(self.builder.clone().build());
    }
}

impl fmt::Debug for SmtpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpTransport")
            .field("mailer", &self.mailer)
            .finish_non_exhaustive()
    }
}

enum SendAttemptError {
    Lettre(lettre::transport::smtp::Error),
    Timeout,
}

impl SendAttemptError {
    fn into_smtp_error(self, mailer: &SmtpMailer) -> SmtpError {
        match self {
            Self::Lettre(error) => classify_lettre(&error, mailer),
            Self::Timeout => timed_out(mailer),
        }
    }
}

/// Guards `lettre`'s connection pool against panicking when dropped outside a Tokio runtime.
///
/// Laravel drops container singletons after the Tokio runtime stops (at CLI exit or server
/// shutdown). Without this guard, `lettre`'s pool `Drop` calls `tokio::spawn` and panics.
struct GuardedPool(Option<AsyncSmtpTransport<Tokio1Executor>>);

impl GuardedPool {
    const fn new(client: AsyncSmtpTransport<Tokio1Executor>) -> Self {
        Self(Some(client))
    }

    fn client(&self) -> AsyncSmtpTransport<Tokio1Executor> {
        self.0.clone().expect("pool is only taken during Drop")
    }
}

impl Drop for GuardedPool {
    fn drop(&mut self) {
        if let Some(client) = self.0.take() {
            if tokio::runtime::Handle::try_current().is_ok() {
                drop(client);
            } else {
                // Process is shutting down without a Tokio runtime; OS reclaims sockets.
                std::mem::forget(client);
            }
        }
    }
}

/// Rotates the transport's connection pool if a send future is dropped before completing
/// (such as on timeout or task cancellation).
struct PoolResetGuard<'a>(Option<&'a SmtpTransport>);

impl<'a> PoolResetGuard<'a> {
    const fn arm(transport: &'a SmtpTransport) -> Self {
        Self(Some(transport))
    }

    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for PoolResetGuard<'_> {
    fn drop(&mut self) {
        if let Some(transport) = self.0
            && tokio::runtime::Handle::try_current().is_ok()
        {
            transport.rotate_pool();
        }
    }
}

/// Builds a `lettre` SMTP envelope with IDNA ASCII domain conversion and deduplicated recipients.
fn build_envelope(sender: &str, recipients: &[&str]) -> Result<Envelope, SmtpError> {
    let from = parse_address(sender)?;

    let mut seen = HashSet::new();
    let mut to = Vec::with_capacity(recipients.len());
    for raw in recipients {
        let addr = parse_address(raw)?;
        if seen.insert(addr.to_string().to_ascii_lowercase()) {
            to.push(addr);
        }
    }

    Envelope::new(Some(from), to).map_err(|_| invalid_message("message has no recipients"))
}

fn parse_address(raw: &str) -> Result<lettre::Address, SmtpError> {
    parse_smtp_address(raw).map_err(invalid_message)
}

fn build_client_id(domain: &str) -> Result<ClientId, ConfigError> {
    let trimmed = domain.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(ConfigError::InvalidEhloDomain(domain.to_owned()));
    }

    let bare = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);

    if let Ok(v4) = bare.parse::<Ipv4Addr>() {
        return Ok(ClientId::Ipv4(v4));
    }
    if let Ok(v6) = bare.parse::<Ipv6Addr>() {
        return Ok(ClientId::Ipv6(v6));
    }

    Ok(ClientId::Domain(trimmed.to_owned()))
}
