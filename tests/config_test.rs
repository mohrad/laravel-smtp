#![allow(missing_docs)]

use std::collections::HashMap;
use std::time::Duration;

use laravel::config::Env;
use laravel_smtp::{
    ConfigError, DEFAULT_HOST, DEFAULT_PORT, DEFAULT_TIMEOUT, Encryption, Security, SmtpMailer,
};

fn mailer_from(pairs: &[(&str, &str)]) -> SmtpMailer {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    SmtpMailer::from_env_lookup(|key| map.get(key).cloned())
}

#[test]
fn defaults_match_laravel_conventions() {
    let mailer = mailer_from(&[]);
    assert_eq!(mailer.host, DEFAULT_HOST);
    assert_eq!(mailer.port, DEFAULT_PORT);
    assert_eq!(mailer.username, None);
    assert_eq!(mailer.password, None);
    assert_eq!(mailer.encryption, Encryption::Auto);
    assert_eq!(mailer.timeout, DEFAULT_TIMEOUT);
    assert_eq!(mailer.ehlo_domain, None);
    assert!(mailer.validate().is_ok());
}

#[test]
fn empty_env_values_count_as_unset() {
    let mailer = mailer_from(&[
        ("MAIL_HOST", "   "),
        ("MAIL_PORT", ""),
        ("MAIL_USERNAME", "  "),
        ("MAIL_PASSWORD", ""),
        ("MAIL_ENCRYPTION", " "),
        ("MAIL_SCHEME", ""),
        ("MAIL_TIMEOUT", "  "),
        ("MAIL_EHLO_DOMAIN", ""),
        ("APP_URL", ""),
    ]);

    assert_eq!(mailer.host, DEFAULT_HOST);
    assert_eq!(mailer.port, DEFAULT_PORT);
    assert_eq!(mailer.username, None);
    assert_eq!(mailer.password, None);
    assert_eq!(mailer.encryption, Encryption::Auto);
    assert_eq!(mailer.timeout, DEFAULT_TIMEOUT);
    assert_eq!(mailer.ehlo_domain, None);
    assert!(mailer.validate().is_ok());
}

#[test]
fn password_preserves_whitespace_and_is_redacted_in_debug() {
    let mailer = mailer_from(&[
        ("MAIL_USERNAME", "  alice  "),
        ("MAIL_PASSWORD", "  top-secret-pass  "),
    ]);

    assert_eq!(mailer.username.as_deref(), Some("alice"));
    assert_eq!(mailer.password.as_deref(), Some("  top-secret-pass  "));
    assert!(mailer.validate().is_ok());

    let debug_output = format!("{mailer:?}");
    assert!(!debug_output.contains("top-secret-pass"));
    assert!(debug_output.contains("[redacted]"));
}

#[test]
fn encryption_parsing_and_case_insensitivity() {
    assert_eq!("".parse::<Encryption>().unwrap(), Encryption::Auto);
    assert_eq!("auto".parse::<Encryption>().unwrap(), Encryption::Auto);
    assert_eq!("NULL".parse::<Encryption>().unwrap(), Encryption::Auto);
    assert_eq!("TLS".parse::<Encryption>().unwrap(), Encryption::Tls);
    assert_eq!(
        "ssl".parse::<Encryption>().unwrap(),
        Encryption::ImplicitTls
    );
    assert_eq!(
        "SMTPS".parse::<Encryption>().unwrap(),
        Encryption::ImplicitTls
    );
    assert_eq!(
        "StartTls".parse::<Encryption>().unwrap(),
        Encryption::StartTls
    );
    assert_eq!("NONE".parse::<Encryption>().unwrap(), Encryption::None);

    let err = "bogus".parse::<Encryption>().unwrap_err();
    assert_eq!(err, ConfigError::UnknownEncryption("bogus".to_owned()));
    assert!(err.to_string().contains("MAIL_ENCRYPTION"));
}

#[test]
fn encryption_resolution_rules() {
    // Auto on remote hosts
    assert_eq!(
        Encryption::Auto.resolve("smtp.example.com", 465),
        Security::Tls
    );
    assert_eq!(
        Encryption::Auto.resolve("smtp.example.com", 587),
        Security::StartTlsRequired
    );
    assert_eq!(
        Encryption::Auto.resolve("mailpit", 1025),
        Security::StartTlsRequired
    );

    // Auto on loopback hosts
    for host in [
        "localhost",
        "LOCALHOST",
        "localhost.",
        "127.0.0.1",
        "127.0.1.9",
        "::1",
        "[::1]",
        "::ffff:127.0.0.1",
    ] {
        assert_eq!(
            Encryption::Auto.resolve(host, 1025),
            Security::StartTlsIfOffered,
            "failed for loopback host {host}"
        );
        assert_eq!(
            Encryption::Auto.resolve(host, 465),
            Security::Tls,
            "port 465 should always use implicit TLS for {host}"
        );
    }

    // Explicit `tls`: implicit TLS on 465, required STARTTLS everywhere else (including loopback)
    assert_eq!(Encryption::Tls.resolve("localhost", 465), Security::Tls);
    assert_eq!(
        Encryption::Tls.resolve("localhost", 1025),
        Security::StartTlsRequired
    );
    assert_eq!(
        Encryption::Tls.resolve("smtp.example.com", 587),
        Security::StartTlsRequired
    );

    // Implicit TLS on any port
    assert_eq!(
        Encryption::ImplicitTls.resolve("smtp.example.com", 587),
        Security::Tls
    );
    assert_eq!(
        Encryption::ImplicitTls.resolve("127.0.0.1", 1025),
        Security::Tls
    );

    // Required STARTTLS on any port
    assert_eq!(
        Encryption::StartTls.resolve("smtp.example.com", 465),
        Security::StartTlsRequired
    );
    assert_eq!(
        Encryption::StartTls.resolve("127.0.0.1", 1025),
        Security::StartTlsRequired
    );

    // Plain text on any port
    assert_eq!(
        Encryption::None.resolve("smtp.example.com", 465),
        Security::Plaintext
    );
}

#[test]
fn mail_scheme_and_encryption_precedence() {
    let smtps = mailer_from(&[("MAIL_SCHEME", "smtps")]);
    assert_eq!(smtps.encryption, Encryption::ImplicitTls);
    assert!(smtps.validate().is_ok());

    let smtp = mailer_from(&[("MAIL_SCHEME", "smtp")]);
    assert_eq!(smtp.encryption, Encryption::Auto);
    assert!(smtp.validate().is_ok());

    // MAIL_ENCRYPTION takes precedence over MAIL_SCHEME when concrete
    let encryption_wins = mailer_from(&[("MAIL_SCHEME", "smtps"), ("MAIL_ENCRYPTION", "starttls")]);
    assert_eq!(encryption_wins.encryption, Encryption::StartTls);
    assert!(encryption_wins.validate().is_ok());

    // MAIL_ENCRYPTION=null or auto defers to MAIL_SCHEME
    for defer in ["null", "auto", ""] {
        let scheme_wins = mailer_from(&[("MAIL_SCHEME", "smtps"), ("MAIL_ENCRYPTION", defer)]);
        assert_eq!(scheme_wins.encryption, Encryption::ImplicitTls);
        assert!(scheme_wins.validate().is_ok());
    }

    // Invalid MAIL_SCHEME still fails even when MAIL_ENCRYPTION is valid
    let bad_scheme = mailer_from(&[("MAIL_ENCRYPTION", "starttls"), ("MAIL_SCHEME", "sendmail")]);
    let err = bad_scheme.validate().unwrap_err();
    assert_eq!(err, ConfigError::UnknownScheme("sendmail".to_owned()));
    assert!(err.to_string().contains("MAIL_SCHEME"));
}

#[test]
fn invalid_env_values_fail_strictly_naming_variable() {
    for bad_port in ["0", "-1", "abc", "70000"] {
        let err = mailer_from(&[("MAIL_PORT", bad_port)])
            .validate()
            .unwrap_err();
        assert_eq!(err, ConfigError::InvalidPort(bad_port.to_owned()));
        assert!(err.to_string().contains("MAIL_PORT"));
    }

    for bad_timeout in ["0", "-10", "abc", "NaN", "inf"] {
        let err = mailer_from(&[("MAIL_TIMEOUT", bad_timeout)])
            .validate()
            .unwrap_err();
        assert_eq!(err, ConfigError::InvalidTimeout(bad_timeout.to_owned()));
        assert!(err.to_string().contains("MAIL_TIMEOUT"));
    }

    let err = mailer_from(&[("MAIL_ENCRYPTION", "rot13")])
        .validate()
        .unwrap_err();
    assert_eq!(err, ConfigError::UnknownEncryption("rot13".to_owned()));
    assert!(err.to_string().contains("MAIL_ENCRYPTION"));

    let err = mailer_from(&[("MAIL_PASSWORD", "secret")])
        .validate()
        .unwrap_err();
    assert_eq!(err, ConfigError::PasswordWithoutUsername);
    assert!(err.to_string().contains("MAIL_USERNAME"));

    let err = SmtpMailer::new("   ").validate().unwrap_err();
    assert_eq!(err, ConfigError::EmptyHost);
    assert!(err.to_string().contains("MAIL_HOST"));

    let err = SmtpMailer::new("smtp.example.com")
        .port(0)
        .validate()
        .unwrap_err();
    assert_eq!(err, ConfigError::InvalidPort("0".to_owned()));

    let err = SmtpMailer::new("smtp.example.com")
        .timeout(Duration::ZERO)
        .validate()
        .unwrap_err();
    assert_eq!(err, ConfigError::InvalidTimeout("0".to_owned()));

    let err = SmtpMailer::new("smtp.example.com")
        .ehlo_domain("bad domain")
        .validate()
        .unwrap_err();
    assert_eq!(err, ConfigError::InvalidEhloDomain("bad domain".to_owned()));
    assert!(err.to_string().contains("MAIL_EHLO_DOMAIN"));
}

#[test]
fn ehlo_domain_falls_back_to_valid_app_url_host_only() {
    assert_eq!(
        mailer_from(&[("APP_URL", "https://App.Example.COM:8443/dashboard?a=1")])
            .ehlo_domain
            .as_deref(),
        Some("app.example.com")
    );
    assert_eq!(
        mailer_from(&[("APP_URL", "https://user:pass@mail.example.org./path")])
            .ehlo_domain
            .as_deref(),
        Some("mail.example.org")
    );

    // Explicit MAIL_EHLO_DOMAIN wins over APP_URL
    assert_eq!(
        mailer_from(&[
            ("APP_URL", "https://app.example.com"),
            ("MAIL_EHLO_DOMAIN", "custom.mailer.test"),
        ])
        .ehlo_domain
        .as_deref(),
        Some("custom.mailer.test")
    );

    // Loopback, IPs, and dotless hostnames are ignored for APP_URL fallback
    for ignored in [
        "http://localhost:8000",
        "http://app.localhost:8000",
        "http://127.0.0.1:8000",
        "http://192.168.1.10",
        "http://[::1]:8000",
        "http://intranet:8000",
        "http://..bad",
    ] {
        assert_eq!(
            mailer_from(&[("APP_URL", ignored)]).ehlo_domain,
            None,
            "APP_URL `{ignored}` should not be used as EHLO domain"
        );
    }
}

#[test]
fn programmatic_builder_overrides_clear_matching_env_errors() {
    let fixed = mailer_from(&[
        ("MAIL_PORT", "invalid"),
        ("MAIL_ENCRYPTION", "unknown"),
        ("MAIL_TIMEOUT", "0"),
    ])
    .port(2525)
    .encryption(Encryption::None)
    .timeout(Duration::from_secs(45));

    assert_eq!(fixed.port, 2525);
    assert_eq!(fixed.encryption, Encryption::None);
    assert_eq!(fixed.timeout, Duration::from_secs(45));
    assert!(fixed.validate().is_ok());
}

#[test]
fn parses_from_laravel_env() {
    let env = Env::from_iter([
        ("MAIL_HOST", "smtp.acme.test"),
        ("MAIL_PORT", "2525"),
        ("MAIL_USERNAME", "postmaster"),
        ("MAIL_PASSWORD", "hunter2"),
        ("MAIL_ENCRYPTION", "starttls"),
        ("MAIL_TIMEOUT", "45"),
        ("APP_URL", "https://acme.test"),
    ]);

    let mailer = SmtpMailer::from_env(&env);
    assert_eq!(mailer.host, "smtp.acme.test");
    assert_eq!(mailer.port, 2525);
    assert_eq!(mailer.username.as_deref(), Some("postmaster"));
    assert_eq!(mailer.password.as_deref(), Some("hunter2"));
    assert_eq!(mailer.encryption, Encryption::StartTls);
    assert_eq!(mailer.timeout, Duration::from_secs(45));
    assert_eq!(mailer.ehlo_domain.as_deref(), Some("acme.test"));
    assert!(mailer.validate().is_ok());
}
