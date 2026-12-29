#![allow(missing_docs)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use laravel::config::Env;
use laravel_smtp::{
    ConfigError, DEFAULT_HOST, DEFAULT_POOL_IDLE_TIMEOUT, DEFAULT_POOL_MAX_CONNECTIONS,
    DEFAULT_PORT, DEFAULT_TIMEOUT, Encryption, RoundRobinMailer, Security, SmtpMailer,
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
    assert_eq!(mailer.envelope_from, None);
    assert_eq!(mailer.ca_cert_path, None);
    assert_eq!(mailer.pool_max_connections, DEFAULT_POOL_MAX_CONNECTIONS);
    assert_eq!(mailer.pool_idle_timeout, DEFAULT_POOL_IDLE_TIMEOUT);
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
    assert_eq!(mailer.envelope_from, None);
    assert_eq!(mailer.ca_cert_path, None);
    assert_eq!(mailer.pool_max_connections, DEFAULT_POOL_MAX_CONNECTIONS);
    assert_eq!(mailer.pool_idle_timeout, DEFAULT_POOL_IDLE_TIMEOUT);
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

#[test]
fn parses_mail_url_and_decodes_credentials() {
    let mailer =
        SmtpMailer::from_url("smtp://user%40acme.test:%20p%40ss%3Aw0rd%20@smtp.acme.test:2525")
            .unwrap();
    assert_eq!(mailer.host, "smtp.acme.test");
    assert_eq!(mailer.port, 2525);
    assert_eq!(mailer.username.as_deref(), Some("user@acme.test"));
    assert_eq!(mailer.password.as_deref(), Some(" p@ss:w0rd "));
    assert_eq!(mailer.encryption, Encryption::Auto);
    assert!(!format!("{mailer:?}").contains("p@ss:w0rd"));

    let smtps = SmtpMailer::from_url("smtps://mailer:secret@smtp.acme.test").unwrap();
    assert_eq!(smtps.host, "smtp.acme.test");
    assert_eq!(smtps.port, 465);
    assert_eq!(smtps.encryption, Encryption::ImplicitTls);

    let ipv6 = SmtpMailer::from_url("smtp://[::1]:1025").unwrap();
    assert_eq!(ipv6.host, "::1");
    assert_eq!(ipv6.port, 1025);
    assert_eq!(ipv6.security(), Security::StartTlsIfOffered);
}

#[test]
fn explicit_env_vars_override_mail_url_fields() {
    let mailer = mailer_from(&[
        ("MAIL_URL", "smtps://dsn-user:dsn-pass@dsn.example.com:465"),
        ("MAIL_HOST", "override.example.com"),
        ("MAIL_PORT", "2525"),
        ("MAIL_USERNAME", "override-user"),
        ("MAIL_PASSWORD", " override-pass "),
        ("MAIL_ENCRYPTION", "starttls"),
    ]);

    assert_eq!(mailer.host, "override.example.com");
    assert_eq!(mailer.port, 2525);
    assert_eq!(mailer.username.as_deref(), Some("override-user"));
    assert_eq!(mailer.password.as_deref(), Some(" override-pass "));
    assert_eq!(mailer.encryption, Encryption::StartTls);
    assert!(mailer.validate().is_ok());

    // Empty env values do not clear fields parsed from MAIL_URL.
    let kept = mailer_from(&[
        ("MAIL_URL", "smtps://dsn-user:dsn-pass@dsn.example.com:465"),
        ("MAIL_HOST", "  "),
        ("MAIL_PORT", ""),
        ("MAIL_USERNAME", ""),
        ("MAIL_PASSWORD", ""),
        ("MAIL_ENCRYPTION", ""),
        ("MAIL_SCHEME", ""),
    ]);
    assert_eq!(kept.host, "dsn.example.com");
    assert_eq!(kept.port, 465);
    assert_eq!(kept.username.as_deref(), Some("dsn-user"));
    assert_eq!(kept.password.as_deref(), Some("dsn-pass"));
    assert_eq!(kept.encryption, Encryption::ImplicitTls);
    assert!(kept.validate().is_ok());

    // MAIL_SCHEME=smtp overrides smtps:// from MAIL_URL.
    let scheme_override = mailer_from(&[
        ("MAIL_URL", "smtps://dsn.example.com:465"),
        ("MAIL_SCHEME", "smtp"),
    ]);
    assert_eq!(scheme_override.encryption, Encryption::Auto);
    assert!(scheme_override.validate().is_ok());
}

#[test]
fn invalid_mail_url_fails_strictly_without_exposing_password() {
    let secret = "super-secret-dsn-pass";
    let bad_urls = [
        format!("http://user:{secret}@smtp.example.com:587"),
        format!("not a valid url {secret}"),
        "smtp://:587".to_owned(),
        format!("smtp://user:{secret}@smtp.example.com:0"),
    ];

    for bad in &bad_urls {
        let direct_err = SmtpMailer::from_url(bad).unwrap_err();
        assert!(matches!(direct_err, ConfigError::InvalidUrl(_)));
        assert!(direct_err.to_string().contains("MAIL_URL"));
        assert!(!direct_err.to_string().contains(secret));
        assert!(!format!("{direct_err:?}").contains(secret));

        let env_err = mailer_from(&[("MAIL_URL", bad)]).validate().unwrap_err();
        assert!(matches!(env_err, ConfigError::InvalidUrl(_)));
        assert!(env_err.to_string().contains("MAIL_URL"));
        assert!(!env_err.to_string().contains(secret));
    }
}

#[test]
fn mail_ca_cert_errors_name_variable_on_missing_or_invalid_pem() {
    let missing_path = "/nonexistent/path/to/laravel-smtp-ca.pem";
    let missing_err = mailer_from(&[("MAIL_CA_CERT", missing_path)])
        .validate()
        .unwrap_err();
    assert!(matches!(missing_err, ConfigError::InvalidCaCert(_)));
    assert!(missing_err.to_string().contains("MAIL_CA_CERT"));

    let temp_path = std::env::temp_dir().join(format!(
        "laravel-smtp-invalid-ca-{}.pem",
        std::process::id()
    ));
    std::fs::write(&temp_path, b"not a valid pem certificate").unwrap();

    let invalid_err = SmtpMailer::new("smtp.example.com")
        .ca_cert_path(PathBuf::from(&temp_path))
        .validate()
        .unwrap_err();
    let _ = std::fs::remove_file(&temp_path);

    assert!(matches!(invalid_err, ConfigError::InvalidCaCert(_)));
    assert!(invalid_err.to_string().contains("MAIL_CA_CERT"));
}

#[test]
fn pool_limits_parse_and_validate_strictly() {
    let valid = mailer_from(&[
        ("MAIL_POOL_MAX_CONNECTIONS", "24"),
        ("MAIL_POOL_IDLE_TIMEOUT", "90"),
    ]);
    assert_eq!(valid.pool_max_connections, 24);
    assert_eq!(valid.pool_idle_timeout, Duration::from_secs(90));
    assert!(valid.validate().is_ok());

    for bad_max in ["0", "-1", "abc"] {
        let err = mailer_from(&[("MAIL_POOL_MAX_CONNECTIONS", bad_max)])
            .validate()
            .unwrap_err();
        assert_eq!(
            err,
            ConfigError::InvalidPoolMaxConnections(bad_max.to_owned())
        );
        assert!(err.to_string().contains("MAIL_POOL_MAX_CONNECTIONS"));
    }

    for bad_idle in ["0", "0.5", "-10", "abc", "NaN", "inf"] {
        let err = mailer_from(&[("MAIL_POOL_IDLE_TIMEOUT", bad_idle)])
            .validate()
            .unwrap_err();
        assert_eq!(
            err,
            ConfigError::InvalidPoolIdleTimeout(bad_idle.to_owned())
        );
        assert!(err.to_string().contains("MAIL_POOL_IDLE_TIMEOUT"));
    }

    let zero_max = SmtpMailer::new("smtp.example.com")
        .pool_max_connections(0)
        .validate()
        .unwrap_err();
    assert!(matches!(
        zero_max,
        ConfigError::InvalidPoolMaxConnections(_)
    ));

    let short_idle = SmtpMailer::new("smtp.example.com")
        .pool_idle_timeout(Duration::from_millis(500))
        .validate()
        .unwrap_err();
    assert!(matches!(short_idle, ConfigError::InvalidPoolIdleTimeout(_)));

    let overridden = mailer_from(&[
        ("MAIL_POOL_MAX_CONNECTIONS", "0"),
        ("MAIL_POOL_IDLE_TIMEOUT", "0"),
    ])
    .pool_max_connections(4)
    .pool_idle_timeout(Duration::from_secs(15));
    assert!(overridden.validate().is_ok());
}

#[test]
fn empty_round_robin_mailer_fails_validation() {
    let err = RoundRobinMailer::new([]).validate().unwrap_err();
    assert_eq!(err, ConfigError::EmptyRoundRobin);
}

#[test]
fn mail_envelope_from_parses_and_validates() {
    // Unset and empty count as None
    assert_eq!(mailer_from(&[]).envelope_from, None);
    assert_eq!(
        mailer_from(&[("MAIL_ENVELOPE_FROM", "   ")]).envelope_from,
        None
    );

    // Valid address (including IDNA domain)
    let valid = mailer_from(&[("MAIL_ENVELOPE_FROM", "  bounces@acme.test  ")]);
    assert_eq!(valid.envelope_from.as_deref(), Some("bounces@acme.test"));
    assert!(valid.validate().is_ok());

    let idna_valid = SmtpMailer::new("smtp.acme.test").envelope_from("bounces@bücher.example");
    assert!(idna_valid.validate().is_ok());

    // Invalid address fails with ConfigError naming MAIL_ENVELOPE_FROM
    for bad in [
        "not-an-email",
        "missing-domain@",
        "@missing-local",
        "a b@example.com",
    ] {
        let err = mailer_from(&[("MAIL_ENVELOPE_FROM", bad)])
            .validate()
            .unwrap_err();
        assert_eq!(err, ConfigError::InvalidEnvelopeFrom(bad.to_owned()));
        assert!(err.to_string().contains("MAIL_ENVELOPE_FROM"));

        let builder_err = SmtpMailer::new("smtp.acme.test")
            .envelope_from(bad)
            .validate()
            .unwrap_err();
        assert_eq!(
            builder_err,
            ConfigError::InvalidEnvelopeFrom(bad.to_owned())
        );
    }
}
