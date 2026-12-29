use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::SmtpMailer;
use crate::error::{ConfigError, SmtpError};
use crate::mailer::SmtpTransport;

/// Configuration for a round-robin SMTP mailer distributing sends across multiple backends.
///
/// Like [`SmtpMailer`], `RoundRobinMailer` is cheap, synchronous, and cloneable so it can be
/// constructed outside a Tokio runtime (such as in `src/config/mail.rs`). When registered via
/// [`laravel::config::mail::Mail::add_mailer`], the underlying [`RoundRobinTransport`] is built
/// lazily on first send.
///
/// ```
/// use laravel_smtp::{RoundRobinMailer, SmtpMailer};
///
/// let mailer = RoundRobinMailer::new([
///     SmtpMailer::new("smtp-1.example.com").port(587),
///     SmtpMailer::new("smtp-2.example.com").port(587),
/// ]);
/// assert_eq!(mailer.mailers().len(), 2);
/// ```
#[derive(Debug, Clone)]
pub struct RoundRobinMailer {
    mailers: Vec<SmtpMailer>,
}

impl RoundRobinMailer {
    /// Creates a round-robin configuration from an iterator of [`SmtpMailer`] backends.
    #[must_use]
    pub fn new(mailers: impl IntoIterator<Item = SmtpMailer>) -> Self {
        Self {
            mailers: mailers.into_iter().collect(),
        }
    }

    /// Returns the configured backend mailers in rotation order.
    #[must_use]
    pub fn mailers(&self) -> &[SmtpMailer] {
        &self.mailers
    }

    /// Validates that at least one backend is configured and that every backend is valid.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyRoundRobin`] if no backends were configured, or the first
    /// backend [`ConfigError`] encountered.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.mailers.is_empty() {
            return Err(ConfigError::EmptyRoundRobin);
        }
        for mailer in &self.mailers {
            mailer.validate()?;
        }
        Ok(())
    }

    /// Builds a live [`RoundRobinTransport`] from the configured backend mailers.
    ///
    /// Must be called inside an active Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if no backends are configured or any backend fails validation.
    pub fn build_transport(&self) -> Result<RoundRobinTransport, ConfigError> {
        RoundRobinTransport::from_mailers(self.mailers.iter().cloned())
    }
}

/// Framework-agnostic SMTP transport that distributes sends across multiple [`SmtpTransport`]
/// backends in round-robin order using an [`AtomicUsize`].
pub struct RoundRobinTransport {
    transports: Vec<SmtpTransport>,
    next: AtomicUsize,
}

impl RoundRobinTransport {
    /// Creates a round-robin transport from already-constructed [`SmtpTransport`] instances.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyRoundRobin`] if `transports` is empty.
    pub fn new(transports: impl IntoIterator<Item = SmtpTransport>) -> Result<Self, ConfigError> {
        let transports: Vec<SmtpTransport> = transports.into_iter().collect();
        if transports.is_empty() {
            return Err(ConfigError::EmptyRoundRobin);
        }
        Ok(Self {
            transports,
            next: AtomicUsize::new(0),
        })
    }

    /// Creates a round-robin transport by building an [`SmtpTransport`] for each [`SmtpMailer`].
    ///
    /// Must be called inside an active Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyRoundRobin`] if `mailers` is empty, or the first backend
    /// [`ConfigError`] encountered.
    pub fn from_mailers(
        mailers: impl IntoIterator<Item = SmtpMailer>,
    ) -> Result<Self, ConfigError> {
        let mut transports = Vec::new();
        for mailer in mailers {
            transports.push(SmtpTransport::new(mailer)?);
        }
        Self::new(transports)
    }

    /// Returns the underlying transports in rotation order.
    #[must_use]
    pub fn transports(&self) -> &[SmtpTransport] {
        &self.transports
    }

    /// Selects and returns the next backend transport in round-robin order.
    #[must_use]
    pub fn next_transport(&self) -> &SmtpTransport {
        let index = self.next.fetch_add(1, Ordering::Relaxed) % self.transports.len();
        &self.transports[index]
    }

    /// Sends a pre-rendered MIME message via the next backend transport in rotation.
    ///
    /// # Errors
    ///
    /// Returns any [`SmtpError`] reported by the selected backend transport.
    pub async fn send_raw(
        &self,
        sender: &str,
        recipients: &[&str],
        raw_mime: &[u8],
    ) -> Result<(), SmtpError> {
        self.next_transport()
            .send_raw(sender, recipients, raw_mime)
            .await
    }
}

impl fmt::Debug for RoundRobinTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoundRobinTransport")
            .field("transports", &self.transports)
            .field("next", &self.next.load(Ordering::Relaxed))
            .finish()
    }
}
