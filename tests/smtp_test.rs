#![allow(missing_docs)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use laravel::Application;
use laravel::mail::{self, Message};
use laravel::queue::Refused;
use laravel_smtp::{
    ConfigError, Encryption, EnvelopeFrom, RoundRobinMailer, RoundRobinTransport, SmtpError,
    SmtpErrorKind, SmtpMailer, SmtpServiceProvider, SmtpTransport,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

#[derive(Debug, Default, Clone)]
struct RecordedSession {
    ehlo: Vec<String>,
    auth_plain: Vec<String>,
    mail_from: Vec<String>,
    rcpt_to: Vec<String>,
    data: Vec<String>,
    connections: usize,
}

#[derive(Clone)]
struct MockBehavior {
    capabilities: Vec<String>,
    auth_reply: Option<String>,
    rcpt_reply: Option<String>,
    data_reply: Option<String>,
    /// Delay applied on the first connection's `DATA` completion only.
    first_data_delay: Option<Duration>,
    /// Close the first TCP connection immediately after acknowledging the first email,
    /// simulating an SMTP server (such as Mailpit) dropping an idle pooled connection.
    close_after_first_email: bool,
}

impl Default for MockBehavior {
    fn default() -> Self {
        Self {
            capabilities: vec!["SIZE 10485760".to_owned(), "8BITMIME".to_owned()],
            auth_reply: None,
            rcpt_reply: None,
            data_reply: None,
            first_data_delay: None,
            close_after_first_email: false,
        }
    }
}

struct MockSmtpServer {
    port: u16,
    recorded: Arc<Mutex<RecordedSession>>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl MockSmtpServer {
    async fn start(behavior: MockBehavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let recorded = Arc::new(Mutex::new(RecordedSession::default()));
        let recorded_clone = Arc::clone(&recorded);
        let (tx, mut rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            let mut connection_index = 0usize;
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        connection_index += 1;
                        let current_conn = connection_index;
                        let session = Arc::clone(&recorded_clone);
                        let cfg = behavior.clone();
                        tokio::spawn(async move {
                            session.lock().unwrap().connections += 1;
                            handle_connection(stream, current_conn, session, cfg).await;
                        });
                    }
                }
            }
        });

        Self {
            port,
            recorded,
            shutdown: Some(tx),
        }
    }

    fn snapshot(&self) -> RecordedSession {
        self.recorded.lock().unwrap().clone()
    }
}

impl Drop for MockSmtpServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_connection(
    stream: tokio::net::TcpStream,
    connection_index: usize,
    recorded: Arc<Mutex<RecordedSession>>,
    behavior: MockBehavior,
) {
    let (read_half, mut writer) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    if writer
        .write_all(b"220 mock.smtp.test ESMTP\r\n")
        .await
        .is_err()
    {
        return;
    }

    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line).await else {
            return;
        };
        if n == 0 {
            return;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let upper = trimmed.to_ascii_uppercase();

        if upper.starts_with("EHLO ") || upper.starts_with("HELO ") {
            let domain = trimmed[5..].trim().to_owned();
            recorded.lock().unwrap().ehlo.push(domain);
            if behavior.capabilities.is_empty() {
                let _ = writer.write_all(b"250 mock.smtp.test\r\n").await;
            } else {
                let _ = writer.write_all(b"250-mock.smtp.test\r\n").await;
                for (idx, cap) in behavior.capabilities.iter().enumerate() {
                    let sep = if idx + 1 == behavior.capabilities.len() {
                        ' '
                    } else {
                        '-'
                    };
                    let _ = writer
                        .write_all(format!("250{sep}{cap}\r\n").as_bytes())
                        .await;
                }
            }
        } else if upper.starts_with("AUTH PLAIN") {
            let payload = trimmed.split_whitespace().nth(2).map(ToOwned::to_owned);
            let encoded = if let Some(inline) = payload {
                inline
            } else {
                let _ = writer.write_all(b"334 \r\n").await;
                let mut auth_line = String::new();
                if reader.read_line(&mut auth_line).await.is_err() {
                    return;
                }
                auth_line.trim().to_owned()
            };
            recorded.lock().unwrap().auth_plain.push(encoded);
            if let Some(reply) = &behavior.auth_reply {
                let _ = writer.write_all(format!("{reply}\r\n").as_bytes()).await;
            } else {
                let _ = writer
                    .write_all(b"235 2.7.0 Authentication successful\r\n")
                    .await;
            }
        } else if upper.starts_with("MAIL FROM:") {
            let addr = trimmed[10..].trim().to_owned();
            recorded.lock().unwrap().mail_from.push(addr);
            let _ = writer.write_all(b"250 2.1.0 OK\r\n").await;
        } else if upper.starts_with("RCPT TO:") {
            let addr = trimmed[8..].trim().to_owned();
            recorded.lock().unwrap().rcpt_to.push(addr);
            if let Some(reply) = &behavior.rcpt_reply {
                let _ = writer.write_all(format!("{reply}\r\n").as_bytes()).await;
            } else {
                let _ = writer.write_all(b"250 2.1.5 OK\r\n").await;
            }
        } else if upper == "DATA" {
            if !handle_data(
                &mut reader,
                &mut writer,
                connection_index,
                &recorded,
                &behavior,
            )
            .await
            {
                return;
            }
        } else if upper == "RSET" || upper == "NOOP" {
            let _ = writer.write_all(b"250 OK\r\n").await;
        } else if upper == "QUIT" {
            let _ = writer.write_all(b"221 Bye\r\n").await;
            return;
        } else {
            let _ = writer.write_all(b"500 5.5.1 Unknown command\r\n").await;
        }
    }
}

async fn handle_data(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    connection_index: usize,
    recorded: &Arc<Mutex<RecordedSession>>,
    behavior: &MockBehavior,
) -> bool {
    let _ = writer
        .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
        .await;
    let mut body = String::new();
    loop {
        let mut data_line = String::new();
        let Ok(read) = reader.read_line(&mut data_line).await else {
            return false;
        };
        if read == 0 {
            return false;
        }
        if data_line == ".\r\n" || data_line == ".\n" {
            break;
        }
        body.push_str(&data_line);
    }
    recorded.lock().unwrap().data.push(body);

    if connection_index == 1
        && let Some(delay) = behavior.first_data_delay
    {
        tokio::time::sleep(delay).await;
    }

    if let Some(reply) = &behavior.data_reply {
        let _ = writer.write_all(format!("{reply}\r\n").as_bytes()).await;
    } else {
        let _ = writer.write_all(b"250 2.0.0 Queued\r\n").await;
    }

    if connection_index == 1 && behavior.close_after_first_email {
        let _ = writer.shutdown().await;
        return false;
    }
    true
}

fn has_refused_cause(err: &laravel::Error) -> bool {
    err.chain()
        .any(<dyn std::error::Error + 'static>::is::<Refused>)
}

fn app_with_envs<const N: usize>(envs: [(&str, &str); N]) -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(SmtpServiceProvider);
        })
        .with_envs(envs)
        .create()
}

#[tokio::test]
async fn sends_email_with_deduped_idna_recipients_and_strips_bcc_header() {
    let server = MockSmtpServer::start(MockBehavior::default()).await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_EHLO_DOMAIN", "mailer.acme.test"),
        ("MAIL_FROM_ADDRESS", "sender@acme.test"),
    ]);

    app.scope(async || {
        mail::to("alice@example.com")
            .cc(["ALICE@example.com", "bob@bücher.example"])
            .bcc("secret-audit@example.com")
            .send(
                Message::new()
                    .subject("Hello SMTP")
                    .text("Plain body from smtp.rs"),
            )
            .await
    })
    .await
    .unwrap();

    let recorded = server.snapshot();
    assert_eq!(recorded.ehlo, vec!["mailer.acme.test"]);
    assert_eq!(recorded.mail_from, vec!["<sender@acme.test>"]);
    assert_eq!(
        recorded.rcpt_to,
        vec![
            "<alice@example.com>",
            "<bob@xn--bcher-kva.example>",
            "<secret-audit@example.com>",
        ]
    );
    assert_eq!(recorded.data.len(), 1);
    let raw_data = &recorded.data[0];
    assert!(raw_data.contains("Subject: Hello SMTP"));
    assert!(raw_data.contains("Plain body from smtp.rs"));
    assert!(!raw_data.contains("secret-audit@example.com"));
}

#[tokio::test]
async fn provider_does_not_override_default_mailer_and_validates_lazily() {
    let app = app_with_envs([("MAIL_PORT", "not-a-number")]);

    // Default mailer remains `log`, so sending works even with an invalid unused `MAIL_PORT`.
    app.scope(async || {
        mail::to("dev@example.com")
            .send(Message::new().subject("Log test").text("Logged locally"))
            .await
    })
    .await
    .unwrap();

    // Explicitly using `smtp` triggers lazy validation and surfaces `ConfigError::InvalidPort`.
    let err = app
        .scope(async || {
            mail::mailer("smtp")
                .to("dev@example.com")
                .send(Message::new().subject("SMTP test").text("Should fail"))
                .await
        })
        .await
        .unwrap_err();

    let config_err = err
        .downcast_ref::<ConfigError>()
        .expect("expected ConfigError");
    assert_eq!(
        *config_err,
        ConfigError::InvalidPort("not-a-number".to_owned())
    );
    assert!(config_err.to_string().contains("MAIL_PORT"));
}

#[tokio::test]
async fn authenticates_and_redacts_password_if_echoed_in_server_reply() {
    let secret = "super-s3cr3t-password!";
    let server = MockSmtpServer::start(MockBehavior {
        capabilities: vec!["AUTH PLAIN".to_owned()],
        auth_reply: Some(format!("535 5.7.8 Auth failed for password {secret}")),
        ..MockBehavior::default()
    })
    .await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_USERNAME", "smtp-user"),
        ("MAIL_PASSWORD", secret),
    ]);

    let err = app
        .scope(async || {
            mail::to("alice@example.com")
                .send(Message::new().subject("Auth test").text("Hello"))
                .await
        })
        .await
        .unwrap_err();

    let recorded = server.snapshot();
    assert_eq!(recorded.auth_plain.len(), 1);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&recorded.auth_plain[0])
        .unwrap();
    assert_eq!(decoded, format!("\0smtp-user\0{secret}").into_bytes());

    let smtp_err = err.downcast_ref::<SmtpError>().expect("expected SmtpError");
    assert_eq!(smtp_err.kind(), SmtpErrorKind::Permanent);
    assert_eq!(smtp_err.code(), Some(535));
    assert!(smtp_err.is_refused());
    assert!(has_refused_cause(&err));

    assert!(!err.to_string().contains(secret));
    assert!(!format!("{smtp_err:?}").contains(secret));
    assert!(smtp_err.to_string().contains("[redacted]"));
}

#[tokio::test]
async fn permanent_5xx_rejection_is_classified_as_refused() {
    let server = MockSmtpServer::start(MockBehavior {
        rcpt_reply: Some("550 5.1.1 User unknown".to_owned()),
        ..MockBehavior::default()
    })
    .await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
    ]);

    let err = app
        .scope(async || {
            mail::to("nobody@example.com")
                .send(Message::new().subject("Bounce").text("Hello"))
                .await
        })
        .await
        .unwrap_err();

    let smtp_err = err.downcast_ref::<SmtpError>().expect("expected SmtpError");
    assert_eq!(smtp_err.kind(), SmtpErrorKind::Permanent);
    assert_eq!(smtp_err.code(), Some(550));
    assert!(smtp_err.is_refused());
    assert!(has_refused_cause(&err));
    assert_eq!(server.snapshot().connections, 1);
}

#[tokio::test]
async fn transient_4xx_rejection_is_retryable_and_not_refused() {
    let server = MockSmtpServer::start(MockBehavior {
        data_reply: Some("451 4.7.1 Try again later".to_owned()),
        ..MockBehavior::default()
    })
    .await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
    ]);

    let err = app
        .scope(async || {
            mail::to("alice@example.com")
                .send(Message::new().subject("Deferred").text("Hello"))
                .await
        })
        .await
        .unwrap_err();

    let smtp_err = err.downcast_ref::<SmtpError>().expect("expected SmtpError");
    assert_eq!(smtp_err.kind(), SmtpErrorKind::Transient);
    assert_eq!(smtp_err.code(), Some(451));
    assert!(!smtp_err.is_refused());
    assert!(!has_refused_cause(&err));
    assert_eq!(server.snapshot().connections, 1);
}

#[tokio::test]
async fn timeout_rotates_pool_so_subsequent_send_succeeds() {
    let server = MockSmtpServer::start(MockBehavior {
        first_data_delay: Some(Duration::from_millis(400)),
        ..MockBehavior::default()
    })
    .await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_TIMEOUT", "0.15"),
    ]);

    let first_err = app
        .scope(async || {
            mail::to("alice@example.com")
                .send(Message::new().subject("First").text("Slow"))
                .await
        })
        .await
        .unwrap_err();

    let smtp_err = first_err
        .downcast_ref::<SmtpError>()
        .expect("expected SmtpError");
    assert_eq!(smtp_err.kind(), SmtpErrorKind::Timeout);
    assert_eq!(smtp_err.code(), None);
    assert!(!smtp_err.is_refused());
    assert!(!has_refused_cause(&first_err));

    // Second send uses the rotated fresh pool and succeeds immediately.
    app.scope(async || {
        mail::to("alice@example.com")
            .send(Message::new().subject("Second").text("Fast"))
            .await
    })
    .await
    .unwrap();

    let recorded = server.snapshot();
    assert!(recorded.connections >= 2);
    assert_eq!(recorded.data.len(), 2);
}

#[tokio::test]
async fn supports_multiple_named_mailers_programmatically() {
    let primary = MockSmtpServer::start(MockBehavior::default()).await;
    let bulk = MockSmtpServer::start(MockBehavior::default()).await;
    let primary_port = primary.port.to_string();

    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(SmtpServiceProvider);
        })
        .with_envs([
            ("MAIL_MAILER", "smtp"),
            ("MAIL_HOST", "127.0.0.1"),
            ("MAIL_PORT", &primary_port),
        ])
        .with_config(move |config, _| {
            config.mail.add_mailer(
                "bulk",
                SmtpMailer::new("127.0.0.1")
                    .port(bulk.port)
                    .encryption(Encryption::None),
            );
        })
        .create();

    app.scope(async || {
        mail::to("one@example.com")
            .send(Message::new().subject("Primary").text("Default mailer"))
            .await?;

        mail::mailer("bulk")
            .to("two@example.com")
            .send(Message::new().subject("Bulk").text("Named mailer"))
            .await?;

        Ok::<(), laravel::Error>(())
    })
    .await
    .unwrap();

    assert_eq!(primary.snapshot().rcpt_to, vec!["<one@example.com>"]);
    assert_eq!(bulk.snapshot().rcpt_to, vec!["<two@example.com>"]);
}

#[tokio::test]
async fn invalid_or_empty_recipients_return_refused_message_error() {
    let transport = SmtpTransport::new(
        SmtpMailer::new("127.0.0.1")
            .port(1025)
            .encryption(Encryption::None),
    )
    .unwrap();

    let empty_err = transport
        .send_raw("sender@example.com", &[], b"Subject: Hi\r\n\r\nBody")
        .await
        .unwrap_err();
    assert_eq!(empty_err.kind(), SmtpErrorKind::Message);
    assert!(empty_err.is_refused());

    let bad_addr_err = transport
        .send_raw(
            "sender@example.com",
            &["not-an-email"],
            b"Subject: Hi\r\n\r\nBody",
        )
        .await
        .unwrap_err();
    assert_eq!(bad_addr_err.kind(), SmtpErrorKind::Message);
    assert!(bad_addr_err.is_refused());
}

#[tokio::test]
async fn connection_refused_is_retryable_connection_error() {
    // Bind and immediately drop a listener to grab an unused local port.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unused_port = listener.local_addr().unwrap().port();
    drop(listener);

    let transport = SmtpTransport::new(
        SmtpMailer::new("127.0.0.1")
            .port(unused_port)
            .encryption(Encryption::None),
    )
    .unwrap();

    let err = transport
        .send_raw(
            "sender@example.com",
            &["alice@example.com"],
            b"Subject: Hi\r\n\r\nBody",
        )
        .await
        .unwrap_err();

    assert_eq!(err.kind(), SmtpErrorKind::Connection);
    assert!(!err.is_refused());
}

#[test]
fn dropping_transport_after_tokio_runtime_shutdown_does_not_panic() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let transport = rt.block_on(async {
        SmtpTransport::new(
            SmtpMailer::new("127.0.0.1")
                .port(1025)
                .encryption(Encryption::None),
        )
        .unwrap()
    });

    drop(rt);
    // Dropping outside any Tokio runtime must not panic.
    drop(transport);
}

#[tokio::test]
async fn round_robin_mailer_alternates_across_mock_servers() {
    let server_a = MockSmtpServer::start(MockBehavior::default()).await;
    let server_b = MockSmtpServer::start(MockBehavior::default()).await;

    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(SmtpServiceProvider);
        })
        .with_config(move |config, _| {
            config.mail.add_mailer(
                "round-robin",
                RoundRobinMailer::new([
                    SmtpMailer::new("127.0.0.1")
                        .port(server_a.port)
                        .encryption(Encryption::None),
                    SmtpMailer::new("127.0.0.1")
                        .port(server_b.port)
                        .encryption(Encryption::None),
                ]),
            );
        })
        .create();

    app.scope(async || {
        for idx in 1..=4 {
            mail::mailer("round-robin")
                .to(format!("user{idx}@example.com"))
                .send(
                    Message::new()
                        .subject(format!("Msg {idx}"))
                        .text(format!("Body {idx}")),
                )
                .await?;
        }
        Ok::<(), laravel::Error>(())
    })
    .await
    .unwrap();

    assert_eq!(
        server_a.snapshot().rcpt_to,
        vec!["<user1@example.com>", "<user3@example.com>"]
    );
    assert_eq!(
        server_b.snapshot().rcpt_to,
        vec!["<user2@example.com>", "<user4@example.com>"]
    );
}

#[tokio::test]
async fn round_robin_transport_alternates_raw_sends() {
    let server_a = MockSmtpServer::start(MockBehavior::default()).await;
    let server_b = MockSmtpServer::start(MockBehavior::default()).await;

    let transport = RoundRobinTransport::from_mailers([
        SmtpMailer::new("127.0.0.1")
            .port(server_a.port)
            .encryption(Encryption::None)
            .pool_max_connections(2)
            .pool_idle_timeout(Duration::from_secs(30)),
        SmtpMailer::new("127.0.0.1")
            .port(server_b.port)
            .encryption(Encryption::None)
            .pool_max_connections(2)
            .pool_idle_timeout(Duration::from_secs(30)),
    ])
    .unwrap();

    for idx in 1..=3 {
        let rcpt = format!("raw{idx}@example.com");
        transport
            .send_raw(
                "sender@example.com",
                &[rcpt.as_str()],
                b"Subject: Hi\r\n\r\nHi",
            )
            .await
            .unwrap();
    }

    assert_eq!(
        server_a.snapshot().rcpt_to,
        vec!["<raw1@example.com>", "<raw3@example.com>"]
    );
    assert_eq!(server_b.snapshot().rcpt_to, vec!["<raw2@example.com>"]);
}

#[tokio::test]
async fn mail_url_env_sends_with_decoded_credentials() {
    let server = MockSmtpServer::start(MockBehavior {
        capabilities: vec!["AUTH PLAIN".to_owned()],
        ..MockBehavior::default()
    })
    .await;
    let dsn = format!(
        "smtp://alice%40acme.test:secret%20pass@127.0.0.1:{}",
        server.port
    );

    let app = app_with_envs([("MAIL_MAILER", "smtp"), ("MAIL_URL", &dsn)]);

    app.scope(async || {
        mail::to("bob@example.com")
            .send(
                Message::new()
                    .subject("Via DSN")
                    .text("Sent using MAIL_URL"),
            )
            .await
    })
    .await
    .unwrap();

    let recorded = server.snapshot();
    assert_eq!(recorded.rcpt_to, vec!["<bob@example.com>"]);
    assert_eq!(recorded.auth_plain.len(), 1);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&recorded.auth_plain[0])
        .unwrap();
    assert_eq!(decoded, b"\0alice@acme.test\0secret pass");
}

#[tokio::test]
async fn envelope_from_precedence_overrides_mail_from_without_changing_from_header() {
    let server = MockSmtpServer::start(MockBehavior::default()).await;
    let port = server.port.to_string();

    // 1. Default behavior: uses email.from() in MAIL FROM.
    let default_app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_FROM_ADDRESS", "hello@acme.test"),
    ]);

    default_app
        .scope(async || {
            mail::to("user@example.com")
                .send(Message::new().subject("Default envelope").text("Body 1"))
                .await
        })
        .await
        .unwrap();

    // 2. Mailer-level MAIL_ENVELOPE_FROM overrides MAIL FROM, keeps From: header untouched.
    let env_app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_FROM_ADDRESS", "hello@acme.test"),
        ("MAIL_ENVELOPE_FROM", "bounces@return.acme.test"),
    ]);

    env_app
        .scope(async || {
            mail::to("user@example.com")
                .send(Message::new().subject("Mailer default").text("Body 2"))
                .await
        })
        .await
        .unwrap();

    // 3. Per-message EnvelopeFrom option overrides mailer default, keeps From: header untouched.
    env_app
        .scope(async || {
            mail::to("user@example.com")
                .send(
                    Message::new()
                        .subject("Per-message VERP")
                        .text("Body 3")
                        .with(EnvelopeFrom("bounce+order42@verp.acme.test".into())),
                )
                .await
        })
        .await
        .unwrap();

    // 4. Programmatic .envelope_from(...) builder on a named mailer overrides MAIL FROM.
    let builder_app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(SmtpServiceProvider);
        })
        .with_envs([("MAIL_FROM_ADDRESS", "billing@acme.test")])
        .with_config(move |config, _| {
            config.mail.add_mailer(
                "billing",
                SmtpMailer::new("127.0.0.1")
                    .port(server.port)
                    .encryption(Encryption::None)
                    .envelope_from("returns@billing.acme.test"),
            );
        })
        .create();

    builder_app
        .scope(async || {
            mail::mailer("billing")
                .to("user@example.com")
                .send(Message::new().subject("Builder override").text("Body 4"))
                .await
        })
        .await
        .unwrap();

    let recorded = server.snapshot();
    assert_eq!(
        recorded.mail_from,
        vec![
            "<hello@acme.test>",
            "<bounces@return.acme.test>",
            "<bounce+order42@verp.acme.test>",
            "<returns@billing.acme.test>",
        ]
    );
    assert_eq!(recorded.data.len(), 4);
    assert!(recorded.data[0].contains("hello@acme.test"));
    assert!(recorded.data[1].contains("hello@acme.test"));
    assert!(!recorded.data[1].contains("bounces@return.acme.test"));
    assert!(recorded.data[2].contains("hello@acme.test"));
    assert!(!recorded.data[2].contains("bounce+order42@verp.acme.test"));
    assert!(recorded.data[3].contains("billing@acme.test"));
    assert!(!recorded.data[3].contains("returns@billing.acme.test"));
}

#[tokio::test]
async fn invalid_per_message_envelope_from_returns_refused_message_error() {
    let server = MockSmtpServer::start(MockBehavior::default()).await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_FROM_ADDRESS", "hello@acme.test"),
    ]);

    let err = app
        .scope(async || {
            mail::to("user@example.com")
                .send(
                    Message::new()
                        .subject("Bad envelope")
                        .text("Body")
                        .with(EnvelopeFrom("not-a-valid-address".into())),
                )
                .await
        })
        .await
        .unwrap_err();

    let smtp_err = err.downcast_ref::<SmtpError>().expect("expected SmtpError");
    assert_eq!(smtp_err.kind(), SmtpErrorKind::Message);
    assert!(smtp_err.is_refused());
    assert!(has_refused_cause(&err));
}

#[tokio::test]
async fn retries_once_on_fresh_connection_when_server_closes_idle_pooled_socket() {
    let server = MockSmtpServer::start(MockBehavior {
        close_after_first_email: true,
        ..MockBehavior::default()
    })
    .await;
    let port = server.port.to_string();

    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", &port),
        ("MAIL_POOL_IDLE_TIMEOUT", "60"),
    ]);

    app.scope(async || {
        mail::to("first@example.com")
            .send(Message::new().subject("First").text("Opens connection 1"))
            .await?;

        // Give the kernel a moment to deliver TCP FIN while still well within the 60s idle window.
        tokio::time::sleep(Duration::from_millis(25)).await;

        mail::to("second@example.com")
            .send(
                Message::new()
                    .subject("Second")
                    .text("Recovers on fresh connection 2"),
            )
            .await?;

        Ok::<(), laravel::Error>(())
    })
    .await
    .unwrap();

    let recorded = server.snapshot();
    assert_eq!(recorded.connections, 2);
    assert_eq!(
        recorded.rcpt_to,
        vec!["<first@example.com>", "<second@example.com>"]
    );
    assert_eq!(recorded.data.len(), 2);
}

#[tokio::test]
#[ignore = "requires a local Mailpit server running on 127.0.0.1:1025"]
async fn sends_real_email_to_local_mailpit() {
    let app = app_with_envs([
        ("MAIL_MAILER", "smtp"),
        ("MAIL_HOST", "127.0.0.1"),
        ("MAIL_PORT", "1025"),
    ]);

    app.scope(async || {
        mail::to("recipient@example.test")
            .send(
                Message::new()
                    .subject("laravel-smtp Mailpit smoke test")
                    .text("Delivered through Mailpit with automatic loopback encryption."),
            )
            .await
    })
    .await
    .unwrap();
}
