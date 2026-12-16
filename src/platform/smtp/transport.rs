//! SMTP login verification, message submission, TLS upgrade, and outcome classification.

use super::{
    assemble_message, base64_encode, resolve_host, tls_config, validate_port_tls, validate_sender,
    SmtpEnvelope, SmtpLine, SmtpMessage, SmtpReceipt, SmtpSession, DIRECT_DIALS, MESSAGE_BYTES_CAP,
    RECEIPT_TEXT_CAP, REPLY_LINE_CAP, TLS_IMPLICIT,
};
use crate::error::{Error, Result};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;

/// How one submission ended, classified for the delivery ledger
/// (CAD-786). The test-send path maps it back to its old
/// accepted/refused shape; the campaign worker translates it into
/// durable row states. `message`/`code` carry the server's answer —
/// bounded and secret-screened before they land anywhere.
pub enum SmtpOutcome {
    /// 250 after end-of-data: the server took the message.
    Accepted { code: u16, message: String },
    /// 4xx at any stage — not accepted, safe to retry later.
    Deferred { code: u16, message: String },
    /// 5xx — permanent.
    Rejected { code: u16, message: String },
    /// The exchange failed before the end-of-data `.` was written —
    /// the server provably never saw a complete message; retry is safe.
    NotSubmitted { message: String },
    /// The wire broke after the `.` terminator was written but
    /// before a reply was read — acceptance is unknowable, so the
    /// row is NEVER retried; the operator resolves it.
    Uncertain { message: String },
    /// CAD-1063: only the hosted platform path produces this — the
    /// platform's approval ledger holds the key until the owner (or a
    /// standing grant) clears it. Nothing was sent and nothing failed;
    /// the same bytes under the same key may be presented again.
    PendingApproval { message: String },
}

/// Where a dialog step failed.
pub(super) enum Fail {
    /// The server answered with a code outside the expected set;
    /// the text is the same refusal CAD-785 produced.
    Refused(u16, String),
    /// The exchange broke before a reply was read — connect, TLS,
    /// IO or a malformed/absent reply.
    Io(String),
}

fn refused_outcome(code: u16, message: String) -> SmtpOutcome {
    if (400..500).contains(&code) {
        SmtpOutcome::Deferred { code, message }
    } else {
        SmtpOutcome::Rejected { code, message }
    }
}

fn fail_outcome(fail: Fail, data_written: bool) -> SmtpOutcome {
    match fail {
        Fail::Refused(code, message) => refused_outcome(code, message),
        Fail::Io(message) => {
            if data_written {
                SmtpOutcome::Uncertain { message }
            } else {
                SmtpOutcome::NotSubmitted { message }
            }
        }
    }
}

/// Screen any server-supplied text against the secret before it
/// becomes a receipt, a row value, an error, or a log line. A hit
/// withholds the text, never the verdict.
pub(crate) fn screened(text: &str, secret: &[u8]) -> String {
    if carries_secret(text, secret) {
        return "SMTP submission refused".to_string();
    }
    let mut excerpt: String = text.chars().take(RECEIPT_TEXT_CAP).collect();
    if excerpt.len() != text.len() {
        excerpt.push('…');
    }
    excerpt
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    StaleConnection,
    Busy,
    UnsupportedProvider,
    UnsupportedDeployment,
    UnsupportedCustody,
    CustodyUnavailable,
    ConfigurationUnavailable,
    DnsFailed,
    DestinationRefused,
    ConnectFailed,
    TlsFailed,
    AuthFailed,
    Timeout,
    QuitFailed,
    VerificationFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Admission,
    Configuration,
    Dns,
    Connect,
    Tls,
    Auth,
    Quit,
}

#[derive(Clone, Copy, Debug)]
pub struct LoginFailure {
    pub code: FailureCode,
    pub step: Step,
}

struct DeadlineSocket<'d> {
    stream: TcpStream,
    deadline: &'d crate::platform::OpDeadline,
}

impl<'d> DeadlineSocket<'d> {
    fn new(stream: TcpStream, deadline: &'d crate::platform::OpDeadline) -> Self {
        Self { stream, deadline }
    }

    fn install(&mut self) -> std::result::Result<(), LoginFault> {
        let remaining = self.deadline.remaining().ok_or(LoginFault::Timeout)?;
        self.stream
            .set_read_timeout(Some(remaining))
            .and_then(|()| self.stream.set_write_timeout(Some(remaining)))
            .map_err(|_| LoginFault::Io)
    }

    fn recheck(&self) -> std::result::Result<(), LoginFault> {
        if self.deadline.expired() {
            return Err(LoginFault::Timeout);
        }
        Ok(())
    }
}

impl std::io::Read for DeadlineSocket<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.install()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "budget"))?;
        let r = self.stream.read(buf);
        self.recheck()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "budget"))?;
        r
    }
}

impl std::io::Write for DeadlineSocket<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.install()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "budget"))?;
        let r = self.stream.write(buf);
        self.recheck()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "budget"))?;
        r
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.install()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "budget"))?;
        let r = self.stream.flush();
        self.recheck()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "budget"))?;
        r
    }
}

enum LoginWire<'d> {
    Plain(BufReader<DeadlineSocket<'d>>),
    Tls(Box<BufReader<rustls::StreamOwned<rustls::ClientConnection, DeadlineSocket<'d>>>>),
}

struct LoginSession<'d> {
    wire: LoginWire<'d>,
    deadline: &'d crate::platform::OpDeadline,
}

enum LoginFault {
    Io,
    Refused,
    Timeout,
}

impl LoginFault {
    fn classify(self, step: Step) -> LoginFailure {
        let code = match (self, step) {
            (LoginFault::Timeout, _) => FailureCode::Timeout,
            (LoginFault::Io, Step::Dns) => FailureCode::DnsFailed,
            (LoginFault::Io, Step::Connect) => FailureCode::ConnectFailed,
            (LoginFault::Io, Step::Tls) => FailureCode::TlsFailed,
            (LoginFault::Io, Step::Auth) => FailureCode::AuthFailed,
            (LoginFault::Io, Step::Quit) => FailureCode::QuitFailed,
            (LoginFault::Io, _) => FailureCode::VerificationFailed,
            (LoginFault::Refused, Step::Connect) => FailureCode::DestinationRefused,
            (LoginFault::Refused, Step::Tls) => FailureCode::TlsFailed,
            (LoginFault::Refused, Step::Auth) => FailureCode::AuthFailed,
            (LoginFault::Refused, Step::Quit) => FailureCode::QuitFailed,
            (LoginFault::Refused, _) => FailureCode::VerificationFailed,
        };
        LoginFailure { code, step }
    }
}

impl<'d> LoginSession<'d> {
    const REPLY_TOTAL_CAP: usize = 64 * 1024;
    const REPLY_MAX_LINES: usize = 100;

    fn read_reply(&mut self) -> std::result::Result<SmtpLine, LoginFault> {
        let mut text = String::new();
        let mut code = 0u16;
        let mut lines = 0usize;
        let mut wire_bytes = 0usize;
        loop {
            if lines >= Self::REPLY_MAX_LINES {
                return Err(LoginFault::Io);
            }
            if wire_bytes >= Self::REPLY_TOTAL_CAP {
                return Err(LoginFault::Io);
            }
            let line = self.read_line_capped()?;
            lines += 1;
            wire_bytes += line.len();
            if wire_bytes > Self::REPLY_TOTAL_CAP {
                return Err(LoginFault::Io);
            }
            if line.len() < 4 || !line.as_bytes().iter().take(3).all(|b| b.is_ascii_digit()) {
                return Err(LoginFault::Io);
            }
            let parsed: u16 = line[..3].parse().map_err(|_| LoginFault::Io)?;
            if code == 0 {
                code = parsed;
            } else if parsed != code {
                return Err(LoginFault::Io);
            }
            let payload = line[3..]
                .trim_end_matches(['\r', '\n'])
                .trim_start_matches(['-', ' ']);
            text.push_str(payload);
            match line.as_bytes().get(3) {
                Some(b' ') => return Ok(SmtpLine { code, text }),
                Some(b'-') => {
                    text.push('\n');
                    continue;
                }
                _ => return Err(LoginFault::Io),
            }
        }
    }

    fn read_line_capped(&mut self) -> std::result::Result<String, LoginFault> {
        let mut out = Vec::with_capacity(64);
        loop {
            let reader: &mut dyn BufRead = match &mut self.wire {
                LoginWire::Plain(reader) => reader,
                LoginWire::Tls(reader) => reader,
            };
            let available = reader.fill_buf().map_err(|e| login_fault_io(&e))?;
            if available.is_empty() {
                return Err(LoginFault::Io);
            }
            let room = REPLY_LINE_CAP + 1 - out.len().min(REPLY_LINE_CAP + 1);
            if room == 0 {
                return Err(LoginFault::Io);
            }
            let take = available.len().min(room);
            match available[..take].iter().position(|b| *b == b'\n') {
                Some(at) => {
                    out.extend_from_slice(&available[..=at]);
                    reader.consume(at + 1);
                    if out.len() > REPLY_LINE_CAP {
                        return Err(LoginFault::Io);
                    }
                    return String::from_utf8(out).map_err(|_| LoginFault::Io);
                }
                None => {
                    out.extend_from_slice(&available[..take]);
                    reader.consume(take);
                    if out.len() > REPLY_LINE_CAP {
                        return Err(LoginFault::Io);
                    }
                }
            }
        }
    }

    fn command(&mut self, text: &str, expect: &[u16]) -> std::result::Result<SmtpLine, LoginFault> {
        if text.contains(['\r', '\n']) {
            return Err(LoginFault::Io);
        }
        let writer: &mut dyn Write = match &mut self.wire {
            LoginWire::Plain(reader) => reader.get_mut(),
            LoginWire::Tls(reader) => reader.get_mut(),
        };
        writer
            .write_all(format!("{text}\r\n").as_bytes())
            .and_then(|()| writer.flush())
            .map_err(|e| login_fault_io(&e))?;
        let reply = self.read_reply()?;
        if !expect.contains(&reply.code) {
            return Err(LoginFault::Refused);
        }
        Ok(reply)
    }

    fn upgrade_tls(
        self,
        host: &str,
        tls: &Arc<rustls::ClientConfig>,
    ) -> std::result::Result<Self, LoginFault> {
        self.deadline.remaining().ok_or(LoginFault::Timeout)?;
        match self.wire {
            LoginWire::Plain(reader) => {
                let stream = reader.into_inner();
                let name = rustls::pki_types::ServerName::try_from(host.to_string())
                    .map_err(|_| LoginFault::Io)?;
                let connection =
                    rustls::ClientConnection::new(tls.clone(), name).map_err(|_| LoginFault::Io)?;
                Ok(Self {
                    wire: LoginWire::Tls(Box::new(BufReader::new(rustls::StreamOwned::new(
                        connection, stream,
                    )))),
                    deadline: self.deadline,
                })
            }
            LoginWire::Tls(_) => Err(LoginFault::Io),
        }
    }
}

fn login_fault_io(e: &std::io::Error) -> LoginFault {
    if e.kind() == std::io::ErrorKind::TimedOut || e.kind() == std::io::ErrorKind::WouldBlock {
        LoginFault::Timeout
    } else {
        LoginFault::Io
    }
}

fn login_auth(
    session: &mut LoginSession,
    username: &str,
    secret: &str,
) -> std::result::Result<bool, LoginFault> {
    let challenge = session.command("AUTH LOGIN", &[234, 235, 334, 500, 502, 504, 535])?;
    if challenge.code == 235 {
        return Ok(true);
    }
    if challenge.code != 334 {
        return Ok(false);
    }
    let user = session.command(&base64_encode(username.as_bytes()), &[234, 235, 334])?;
    if user.code == 235 {
        return Ok(true);
    }
    if user.code != 334 {
        return Err(LoginFault::Refused);
    }
    let pass = session.command(&base64_encode(secret.as_bytes()), &[235, 535])?;
    match pass.code {
        235 => Ok(true),
        _ => Err(LoginFault::Refused),
    }
}

fn plain_auth(
    session: &mut LoginSession,
    username: &str,
    secret: &str,
) -> std::result::Result<bool, LoginFault> {
    let mut combined = Vec::with_capacity(username.len() + secret.len() + 2);
    combined.push(0u8);
    combined.extend_from_slice(username.as_bytes());
    combined.push(0u8);
    combined.extend_from_slice(secret.as_bytes());
    let reply = session.command(
        &format!("AUTH PLAIN {}", base64_encode(&combined)),
        &[235, 535, 500, 502, 504],
    )?;
    match reply.code {
        235 => Ok(true),
        535 => Err(LoginFault::Refused),
        _ => Ok(false),
    }
}

pub fn verify_login(
    envelope: &SmtpEnvelope,
    addresses: &[std::net::SocketAddr],
    extra_ca_pem: Option<&[u8]>,
    deadline: &crate::platform::OpDeadline,
) -> std::result::Result<(), LoginFailure> {
    if envelope.host == "localhost" && !addresses.iter().all(|a| a.ip().is_loopback()) {
        return Err(LoginFailure {
            code: FailureCode::DestinationRefused,
            step: Step::Dns,
        });
    }
    let remaining = || {
        deadline.remaining().ok_or(LoginFailure {
            code: FailureCode::Timeout,
            step: Step::Connect,
        })
    };
    let mut stream = None;
    DIRECT_DIALS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    for addr in addresses {
        match TcpStream::connect_timeout(addr, remaining()?) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(_) => {
                deadline.remaining().ok_or(LoginFailure {
                    code: FailureCode::Timeout,
                    step: Step::Connect,
                })?;
            }
        }
    }
    let stream = stream.ok_or(LoginFailure {
        code: FailureCode::ConnectFailed,
        step: Step::Connect,
    })?;
    let tls = tls_config(extra_ca_pem).map_err(|_| LoginFailure {
        code: FailureCode::VerificationFailed,
        step: Step::Configuration,
    })?;
    let mut session = LoginSession {
        wire: LoginWire::Plain(BufReader::new(DeadlineSocket::new(stream, deadline))),
        deadline,
    };
    if envelope.tls_mode == TLS_IMPLICIT {
        session = session
            .upgrade_tls(&envelope.host, &tls)
            .map_err(|f| f.classify(Step::Tls))?;
        let greeting = session.read_reply().map_err(|f| f.classify(Step::Tls))?;
        if greeting.code != 220 {
            return Err(LoginFailure {
                code: FailureCode::TlsFailed,
                step: Step::Tls,
            });
        }
    } else {
        let greeting = session
            .read_reply()
            .map_err(|f| f.classify(Step::Connect))?;
        if greeting.code != 220 {
            return Err(LoginFailure {
                code: FailureCode::DestinationRefused,
                step: Step::Connect,
            });
        }
        let ehlo = session
            .command(&format!("EHLO {EHLO_NAME}"), &[250])
            .map_err(|f| f.classify(Step::Connect))?;
        if !advertises(&ehlo.text, "STARTTLS") {
            return Err(LoginFailure {
                code: FailureCode::TlsFailed,
                step: Step::Tls,
            });
        }
        session
            .command("STARTTLS", &[220])
            .map_err(|f| f.classify(Step::Tls))?;
        session = session
            .upgrade_tls(&envelope.host, &tls)
            .map_err(|f| f.classify(Step::Tls))?;
    }
    let ehlo = session
        .command(&format!("EHLO {EHLO_NAME}"), &[250])
        .map_err(|f| f.classify(Step::Auth))?;
    let mechanisms = auth_mechanisms(&ehlo.text);
    let secret = std::str::from_utf8(&envelope.secret).map_err(|_| LoginFailure {
        code: FailureCode::VerificationFailed,
        step: Step::Auth,
    })?;
    let mut authenticated = false;
    if mechanisms.iter().any(|name| name == "LOGIN") {
        authenticated = login_auth(&mut session, &envelope.username, secret)
            .map_err(|f| f.classify(Step::Auth))?;
    }
    if !authenticated && mechanisms.iter().any(|name| name == "PLAIN") {
        authenticated = plain_auth(&mut session, &envelope.username, secret)
            .map_err(|f| f.classify(Step::Auth))?;
    }
    if !authenticated {
        return Err(LoginFailure {
            code: FailureCode::AuthFailed,
            step: Step::Auth,
        });
    }
    session
        .command("QUIT", &[221])
        .map_err(|f| f.classify(Step::Quit))?;
    Ok(())
}
/// CAD-1126: the "build" half of a submission, shared by the direct
/// socket path and the hosted `smtp.internal` pass-through so both put
/// the exact same bytes (Date, Message-ID, List-Unsubscribe, ...) on
/// the wire. Validates the envelope and returns the RFC 5322 message.
pub fn prepare_message(
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    content_digest: &str,
) -> Result<String> {
    validate_port_tls(&envelope.host, envelope.port, &envelope.tls_mode)?;
    if envelope.secret.iter().any(|b| *b == b'\r' || *b == b'\n') {
        return Err(Error::rejected(
            "SMTP secret exceeds its supported shape or bounds",
        ));
    }
    std::str::from_utf8(&envelope.secret)
        .map_err(|_| Error::rejected("SMTP secret exceeds its supported shape or bounds"))?;
    assemble_message(envelope, message, content_digest)
}

/// Submit one message, returning the classified outcome (CAD-786).
/// `Err` is only for local grammar failures — enrollment validation,
/// message assembly — never a wire result. Every `Ok` variant's
/// text is already secret-screened.
pub fn send_outcome(
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    content_digest: &str,
    extra_ca_pem: Option<&[u8]>,
) -> Result<SmtpOutcome> {
    let body = prepare_message(envelope, message, content_digest)?;
    let secret_text = std::str::from_utf8(&envelope.secret)
        .map_err(|_| Error::rejected("SMTP secret exceeds its supported shape or bounds"))?;
    let tls = tls_config(extra_ca_pem)?;
    let addresses = resolve_host(&envelope.host, envelope.port)?;
    let outcome = send_inner(envelope, message, &body, &tls, secret_text, &addresses);
    Ok(screened_outcome(outcome, &envelope.secret))
}

/// Screen every wire result against the credential before it can leave the
/// adapter.
fn screened_outcome(
    outcome: std::result::Result<SmtpReceipt, SmtpOutcome>,
    secret: &[u8],
) -> SmtpOutcome {
    match outcome {
        Ok(receipt) => SmtpOutcome::Accepted {
            code: receipt.code,
            message: screened(&receipt.message, secret),
        },
        Err(SmtpOutcome::Accepted { code, message }) => SmtpOutcome::Accepted {
            code,
            message: screened(&message, secret),
        },
        Err(SmtpOutcome::Deferred { code, message }) => SmtpOutcome::Deferred {
            code,
            message: screened(&message, secret),
        },
        Err(SmtpOutcome::Rejected { code, message }) => SmtpOutcome::Rejected {
            code,
            message: screened(&message, secret),
        },
        Err(SmtpOutcome::NotSubmitted { message }) => SmtpOutcome::NotSubmitted {
            message: screened(&message, secret),
        },
        Err(SmtpOutcome::Uncertain { message }) => SmtpOutcome::Uncertain {
            message: screened(&message, secret),
        },
        Err(SmtpOutcome::PendingApproval { message }) => SmtpOutcome::PendingApproval {
            message: screened(&message, secret),
        },
    }
}

/// Submit one message (CAD-785 test-send shape kept verbatim):
/// `Ok` is an SMTP-accepted receipt; every other outcome is the
/// same `rejected` refusal text the old pipeline produced, screened
/// against the secret exactly as before.
pub fn send(
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    content_digest: &str,
    extra_ca_pem: Option<&[u8]>,
) -> Result<SmtpReceipt> {
    match send_outcome(envelope, message, content_digest, extra_ca_pem)? {
        SmtpOutcome::Accepted { code, message } => Ok(SmtpReceipt {
            accepted: true,
            code,
            message,
        }),
        SmtpOutcome::Deferred { message, .. }
        | SmtpOutcome::Rejected { message, .. }
        | SmtpOutcome::NotSubmitted { message }
        | SmtpOutcome::Uncertain { message }
        | SmtpOutcome::PendingApproval { message } => Err(Error::rejected(message)),
    }
}

/// CAD-1085: submit the EXACT frozen RFC 5322 bytes one protected dispatch
/// committed to. `body` is the byte-exact message the commitment binds — no
/// re-assembly, no regenerated `Date`/`Message-ID` — and `addresses` is the
/// public address set the caller vetted, so the socket reaches exactly the
/// peer that was checked before the first protocol byte.
pub fn send_frozen(
    envelope: &SmtpEnvelope,
    recipient: &str,
    body: &str,
    addresses: &[SocketAddr],
    extra_ca_pem: Option<&[u8]>,
) -> Result<SmtpOutcome> {
    validate_sender(recipient).map_err(|_| Error::rejected("SMTP recipient is invalid"))?;
    validate_port_tls(&envelope.host, envelope.port, &envelope.tls_mode)?;
    if envelope.secret.iter().any(|b| *b == b'\r' || *b == b'\n') {
        return Err(Error::rejected(
            "SMTP secret exceeds its supported shape or bounds",
        ));
    }
    std::str::from_utf8(&envelope.secret)
        .map_err(|_| Error::rejected("SMTP secret exceeds its supported shape or bounds"))?;
    if body.len() > 2 * MESSAGE_BYTES_CAP || body.is_empty() || body.as_bytes().contains(&0) {
        return Err(Error::rejected(
            "SMTP frozen body exceeds its supported bounds",
        ));
    }
    // Only `to` is read by the dialog: MAIL FROM comes from the verified
    // envelope and the body is written verbatim.
    let message = SmtpMessage {
        to: recipient.to_string(),
        subject: String::new(),
        html: String::new(),
        text: String::new(),
        unsubscribe_url: String::new(),
        idempotency_key: None,
    };
    let secret_text = std::str::from_utf8(&envelope.secret)
        .map_err(|_| Error::rejected("SMTP secret exceeds its supported shape or bounds"))?;
    let tls = tls_config(extra_ca_pem)?;
    let outcome = send_inner(envelope, &message, body, &tls, secret_text, addresses);
    Ok(screened_outcome(outcome, &envelope.secret))
}

fn carries_secret(text: &str, secret: &[u8]) -> bool {
    let secret = String::from_utf8_lossy(secret);
    if secret.is_empty() {
        return false;
    }
    if text.contains(secret.as_ref()) {
        return true;
    }
    let chars: Vec<_> = secret.chars().collect();
    chars
        .windows(8)
        .any(|fragment| text.contains(&fragment.iter().collect::<String>()))
}

fn send_inner(
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    body: &str,
    tls: &Arc<rustls::ClientConfig>,
    secret: &str,
    addresses: &[SocketAddr],
) -> std::result::Result<SmtpReceipt, SmtpOutcome> {
    if envelope.tls_mode == TLS_IMPLICIT {
        send_implicit_tls(envelope, message, body, tls, secret, addresses)
    } else {
        send_starttls(envelope, message, body, tls, secret, addresses)
    }
}

/// Port 465: TLS first, then the SMTP dialog inside the verified
/// tunnel. The greeting is read only after the handshake — a server
/// that talks plaintext here is a hard refusal, not a fallback.
fn send_implicit_tls(
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    body: &str,
    tls: &Arc<rustls::ClientConfig>,
    secret: &str,
    addresses: &[SocketAddr],
) -> std::result::Result<SmtpReceipt, SmtpOutcome> {
    // TLS first: the handshake (with certificate verification)
    // completes on first I/O, before the SMTP greeting is read —
    // a server that talks plaintext here errors, never downgrades.
    let stream = SmtpSession::dial_resolved(addresses).map_err(|e| SmtpOutcome::NotSubmitted {
        message: e.to_string(),
    })?;
    let mut session =
        SmtpSession::tls(stream, &envelope.host, tls).map_err(|_| SmtpOutcome::NotSubmitted {
            message: "SMTP TLS negotiation failed".to_string(),
        })?;
    // The first read completes the handshake with certificate
    // verification: a rogue certificate or a plaintext speaker
    // fails here as a TLS refusal, never as a downgrade.
    let greeting = session
        .read_reply()
        .map_err(|_| SmtpOutcome::NotSubmitted {
            message: "SMTP TLS negotiation failed".to_string(),
        })?;
    if greeting.code != 220 {
        return Err(refused_outcome(
            greeting.code,
            "SMTP server greeting refused".to_string(),
        ));
    }
    dialog_authenticated(&mut session, envelope, message, body, secret)
}

/// Port 587: plaintext greeting, EHLO, then a MANDATORY STARTTLS —
/// a server that does not advertise it refuses before AUTH. AUTH
/// and the message run only inside the verified tunnel.
fn send_starttls(
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    body: &str,
    tls: &Arc<rustls::ClientConfig>,
    secret: &str,
    addresses: &[SocketAddr],
) -> std::result::Result<SmtpReceipt, SmtpOutcome> {
    let stream = SmtpSession::dial_resolved(addresses).map_err(|e| SmtpOutcome::NotSubmitted {
        message: e.to_string(),
    })?;
    let mut session = SmtpSession::plain(stream);
    let greeting = session
        .read_reply()
        .map_err(|e| SmtpOutcome::NotSubmitted {
            message: e.to_string(),
        })?;
    if greeting.code != 220 {
        return Err(refused_outcome(
            greeting.code,
            "SMTP server greeting refused".to_string(),
        ));
    }
    let ehlo = session
        .command(&format!("EHLO {EHLO_NAME}"), &[250])
        .map_err(|f| fail_outcome(f, false))?;
    if !advertises(&ehlo.text, "STARTTLS") {
        return Err(SmtpOutcome::NotSubmitted {
            message: "SMTP server does not offer STARTTLS — plaintext submission refused"
                .to_string(),
        });
    }
    session
        .command("STARTTLS", &[220])
        .map_err(|f| fail_outcome(f, false))?;
    // RFC 3207: the plaintext session is gone here; everything
    // below — including the second EHLO — runs inside the tunnel.
    // The post-upgrade EHLO completes the handshake first: a rogue
    // certificate fails here as a TLS refusal, before AUTH.
    let mut session =
        session
            .upgrade_tls(&envelope.host, tls)
            .map_err(|_| SmtpOutcome::NotSubmitted {
                message: "SMTP TLS negotiation failed".to_string(),
            })?;
    session
        .command(&format!("EHLO {EHLO_NAME}"), &[250])
        .map_err(|f| match f {
            Fail::Io(_) => SmtpOutcome::NotSubmitted {
                message: "SMTP TLS negotiation failed".to_string(),
            },
            Fail::Refused(code, message) => refused_outcome(code, message),
        })?;
    dialog_authenticated(&mut session, envelope, message, body, secret)
}

/// The EHLO client name is fixed operator-neutral text — never the
/// credential, never customer data.
const EHLO_NAME: &str = "cadence-smtp";

/// Post-handshake dialog shared by both ports: EHLO, mandatory
/// AUTH, one message, QUIT — all inside the verified tunnel. AUTH
/// LOGIN is attempted first (widest server support), then PLAIN on
/// a 5xx refusal. No credential ever crosses before this point. The
/// moment the `.` terminator is written the outcome can no longer
/// be `NotSubmitted` — a break after it is `Uncertain`.
fn dialog_authenticated(
    session: &mut SmtpSession,
    envelope: &SmtpEnvelope,
    message: &SmtpMessage,
    body: &str,
    secret: &str,
) -> std::result::Result<SmtpReceipt, SmtpOutcome> {
    let ehlo = session
        .command(&format!("EHLO {EHLO_NAME}"), &[250])
        .map_err(|f| fail_outcome(f, false))?;
    let mechanisms = auth_mechanisms(&ehlo.text);
    if mechanisms.is_empty() {
        return Err(SmtpOutcome::NotSubmitted {
            message: "SMTP server offers no authentication — unauthenticated submission refused"
                .to_string(),
        });
    }
    let mut authenticated = false;
    if mechanisms.iter().any(|name| name == "LOGIN") {
        authenticated = try_auth_login(session, &envelope.username, secret)
            .map_err(|f| fail_outcome(f, false))?;
    }
    if !authenticated && mechanisms.iter().any(|name| name == "PLAIN") {
        authenticated = try_auth_plain(session, &envelope.username, secret)
            .map_err(|f| fail_outcome(f, false))?;
    }
    if !authenticated {
        return Err(SmtpOutcome::NotSubmitted {
            message: "SMTP server offers no supported authentication — submission refused"
                .to_string(),
        });
    }
    session
        .command(&format!("MAIL FROM:<{}>", envelope.sender), &[250])
        .map_err(|f| fail_outcome(f, false))?;
    session
        .command(&format!("RCPT TO:<{}>", message.to), &[250, 251])
        .map_err(|f| fail_outcome(f, false))?;
    session
        .command("DATA", &[354])
        .map_err(|f| fail_outcome(f, false))?;
    // Dot-stuff per RFC 5321 §4.5.2, then the terminator. The
    // assembled body is CRLF throughout.
    let mut data = String::with_capacity(body.len() + 16);
    for line in body.split("\r\n") {
        if line.starts_with('.') {
            data.push('.');
        }
        data.push_str(line);
        data.push_str("\r\n");
    }
    data.push_str(".\r\n");
    session
        .writer()
        .write_all(data.as_bytes())
        .map_err(|_| SmtpOutcome::NotSubmitted {
            message: "SMTP transport failed".to_string(),
        })?;
    session
        .writer()
        .flush()
        .map_err(|_| SmtpOutcome::NotSubmitted {
            message: "SMTP transport failed".to_string(),
        })?;
    // The `.` terminator is on the wire: from here the server may
    // have accepted. Any further transport failure is `Uncertain`.
    let accepted = session.read_reply().map_err(|e| SmtpOutcome::Uncertain {
        message: e.to_string(),
    })?;
    if accepted.code != 250 {
        return Err(refused_outcome(
            accepted.code,
            format!(
                "SMTP server refused the message with code {}",
                accepted.code
            ),
        ));
    }
    // QUIT is courtesy after acceptance: a failure here never
    // un-accepts the message, so it is best-effort.
    let _ = session.command("QUIT", &[221]);
    Ok(SmtpReceipt {
        accepted: true,
        code: accepted.code,
        message: accepted.text,
    })
}

fn try_auth_login(
    session: &mut SmtpSession,
    username: &str,
    secret: &str,
) -> std::result::Result<bool, Fail> {
    let challenge = session.command("AUTH LOGIN", &[234, 235, 334, 500, 502, 504, 535])?;
    if challenge.code == 235 {
        return Ok(true);
    }
    if challenge.code != 334 {
        return Ok(false);
    }
    let user = session.command(&base64_encode(username.as_bytes()), &[234, 235, 334])?;
    if user.code == 235 {
        return Ok(true);
    }
    if user.code != 334 {
        return Err(Fail::Refused(
            user.code,
            "SMTP authentication refused".to_string(),
        ));
    }
    let pass = session.command(&base64_encode(secret.as_bytes()), &[235, 535])?;
    match pass.code {
        235 => Ok(true),
        535 => Err(Fail::Refused(
            535,
            "SMTP authentication refused".to_string(),
        )),
        code => Err(Fail::Refused(
            code,
            "SMTP authentication refused".to_string(),
        )),
    }
}

fn try_auth_plain(
    session: &mut SmtpSession,
    username: &str,
    secret: &str,
) -> std::result::Result<bool, Fail> {
    let mut combined = Vec::with_capacity(username.len() + secret.len() + 2);
    combined.push(0u8);
    combined.extend_from_slice(username.as_bytes());
    combined.push(0u8);
    combined.extend_from_slice(secret.as_bytes());
    let reply = session.command(
        &format!("AUTH PLAIN {}", base64_encode(&combined)),
        &[235, 535, 500, 502, 504],
    )?;
    match reply.code {
        235 => Ok(true),
        535 => Err(Fail::Refused(
            535,
            "SMTP authentication refused".to_string(),
        )),
        _ => Ok(false),
    }
}

/// First whitespace-delimited token per EHLO line, uppercased.
fn ehlo_capabilities(ehlo: &str) -> Vec<String> {
    ehlo.lines()
        .filter_map(|line| {
            line.split_whitespace()
                .next()
                .map(|token| token.to_ascii_uppercase())
        })
        .collect()
}

fn advertises(ehlo: &str, keyword: &str) -> bool {
    ehlo_capabilities(ehlo)
        .iter()
        .any(|capability| capability == keyword)
}

/// Mechanisms named by an `AUTH` EHLO line, uppercased.
fn auth_mechanisms(ehlo: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in ehlo.lines() {
        let mut tokens = line.split_whitespace();
        if tokens
            .next()
            .is_some_and(|head| head.eq_ignore_ascii_case("AUTH"))
        {
            out.extend(tokens.map(|name| name.to_ascii_uppercase()));
        }
    }
    out
}
