use super::*;

#[test]
fn date_header_is_rfc5322_utc() {
    let at = |iso: &str| rfc5322_date(crate::issue::time::parse_iso(iso).unwrap());
    assert_eq!(
        at("2026-10-03T04:40:00Z"),
        "Sat, 03 Oct 2026 04:40:00 +0000"
    );
    assert_eq!(
        at("1970-01-01T00:00:00Z"),
        "Thu, 01 Jan 1970 00:00:00 +0000"
    );
    assert_eq!(
        at("2024-02-29T23:59:59Z"),
        "Thu, 29 Feb 2024 23:59:59 +0000"
    );
}

#[test]
fn message_id_uses_the_sender_domain_and_dates_are_not_epoch() {
    let envelope = SmtpEnvelope {
        host: "smtp.relay.test".into(),
        port: 587,
        tls_mode: "starttls".into(),
        username: "u".into(),
        secret: zeroize::Zeroizing::new(b"never-in-the-message".to_vec()),
        sender: "News@Example.COM".into(),
        sender_name: String::new(),
    };
    let message = SmtpMessage {
        to: "a@b.test".into(),
        subject: "s".into(),
        html: "<p>h</p>".into(),
        text: "t".into(),
        unsubscribe_url: String::new(),
        idempotency_key: Some(format!("sha256:{}", "ab12".repeat(16))),
    };
    let out = assemble_message(&envelope, &message, "sha256:d").unwrap();
    let id = out.lines().find(|l| l.starts_with("Message-ID:")).unwrap();
    assert_eq!(
        id,
        format!("Message-ID: <{}@example.com>", "ab12".repeat(16))
    );
    assert!(!out.contains("cadence.invalid"));
    assert!(!out.contains("never-in-the-message"));
    let date = out.lines().find(|l| l.starts_with("Date: ")).unwrap();
    assert!(date.ends_with(" +0000") && date.contains(", "), "{date}");
    let mut forged = message;
    forged.idempotency_key = Some("k\r\nBcc: x@evil.test".into());
    assert!(assemble_message(&envelope, &forged, "sha256:d").is_err());
}

#[test]
fn enrollment_grammar_accepts_only_the_two_encrypted_submissions() {
    let base = json!({
        "host": "mail.example.com",
        "username": "sender",
        "secret": "s3cret-value",
        "sender": "news@example.com",
    });
    for (port, mode) in [(465u64, "implicit"), (587u64, "starttls")] {
        let mut params = base.clone();
        params["port"] = json!(port);
        params["tls_mode"] = json!(mode);
        parse_enrollment(&params).unwrap();
    }
    for (port, mode) in [
        (25u64, "starttls"),
        (587u64, "implicit"),
        (465u64, "starttls"),
        (2525u64, "starttls"),
        (443u64, "implicit"),
    ] {
        let mut params = base.clone();
        params["port"] = json!(port);
        params["tls_mode"] = json!(mode);
        assert!(parse_enrollment(&params).is_err(), "{port}/{mode}");
    }
    // The isolated-test host may use ephemeral loopback ports,
    // but the TLS mode stays mandatory with no plaintext option.
    for (port, mode) in [
        (465u64, "implicit"),
        (587u64, "starttls"),
        (40211u64, "implicit"),
        (51997u64, "starttls"),
    ] {
        let mut params = base.clone();
        params["host"] = json!("localhost");
        params["port"] = json!(port);
        params["tls_mode"] = json!(mode);
        parse_enrollment(&params).unwrap();
    }
    for mode in ["plain", "opportunistic", "none"] {
        let mut params = base.clone();
        params["host"] = json!("localhost");
        params["port"] = json!(40211u64);
        params["tls_mode"] = json!(mode);
        assert!(parse_enrollment(&params).is_err(), "localhost/{mode}");
    }
}

#[test]
fn enrollment_refuses_plaintext_surface_and_placeholders() {
    let good = || {
        json!({
            "host": "mail.example.com", "port": 587, "tls_mode": "starttls",
            "username": "sender", "secret": "s3cret-value",
            "sender": "news@example.com",
        })
    };
    // Opaque token material never participates.
    let mut params = good();
    params["token"] = json!("opaque");
    assert!(parse_enrollment(&params).is_err());
    // IP literals are not DNS submission hosts.
    for host in ["127.0.0.1", "::1", "10.0.0.9"] {
        let mut params = good();
        params["host"] = json!(host);
        assert!(parse_enrollment(&params).is_err(), "{host}");
    }
    // Preview placeholders are never senders.
    for sender in ["noreply@cadence.invalid", "x@y", "not-an-address", "a@b"] {
        let mut params = good();
        params["sender"] = json!(sender);
        assert!(parse_enrollment(&params).is_err(), "{sender}");
    }
    // `localhost` is the isolated-test allowance.
    let mut params = good();
    params["host"] = json!("localhost");
    params["port"] = json!(465);
    params["tls_mode"] = json!("implicit");
    parse_enrollment(&params).unwrap();
}

#[test]
fn sender_name_refuses_quoted_string_breakers() {
    // `header_address` interpolates the display name into a
    // quoted string with no escaping, so `"` and `\` would both
    // break out or splice an escape into the header.
    assert!(validate_sender_name("CRM News").is_ok());
    assert!(validate_sender_name("").is_ok());
    for name in ["News \"dept\"", "News \\ sales", "a\nb", "héllo"] {
        assert!(validate_sender_name(name).is_err(), "{name:?}");
    }
}

#[test]
fn custody_round_trips_and_rejects_foreign_documents() {
    let enrollment = SmtpEnrollment {
        host: "mail.example.com".into(),
        port: 587,
        tls_mode: "starttls".into(),
        username: "sender".into(),
        secret: b"s3cret".to_vec(),
        sender: "news@example.com".into(),
        sender_name: "News".into(),
    };
    let bytes = custody_bytes(&enrollment).unwrap();
    let (envelope, projection) = custody_decode(&bytes).unwrap();
    assert_eq!(envelope.host, "mail.example.com");
    assert_eq!(projection.sender, "news@example.com");
    assert!(!projection.to_json().to_string().contains("s3cret"));
    assert!(!String::from_utf8_lossy(&bytes).contains("token"));
    let mut foreign: Value = serde_json::from_slice(&bytes).unwrap();
    foreign["provider"] = json!("other");
    assert!(custody_decode(&serde_json::to_vec(&foreign).unwrap()).is_err());
    assert!(custody_decode(b"not json").is_err());
}

fn sample_enrollment(secret: String) -> SmtpEnrollment {
    SmtpEnrollment {
        host: "mail.example.com".into(),
        port: 465,
        tls_mode: "implicit".into(),
        username: "mailer@example.com".into(),
        secret: secret.into_bytes(),
        sender: "news@example.com".into(),
        sender_name: "News".into(),
    }
}

#[test]
fn cad1064_projection_faults_are_typed_and_secret_free() {
    let good = custody_bytes(&sample_enrollment("qwlzxmnbvc".into())).unwrap();
    assert!(project_custody(&good).is_ok());
    // Corrupt: not JSON, wrong field count, wrong schema.
    let mut extra: Value = serde_json::from_slice(&good).unwrap();
    extra["extra"] = json!(1);
    for bytes in [
        b"not json".to_vec(),
        b"{}".to_vec(),
        serde_json::to_vec(&extra).unwrap(),
    ] {
        let fault = project_custody(&bytes).unwrap_err();
        assert_eq!(fault, ProjectionFault::CustodyCorrupt);
        assert_eq!(fault.code(), "custody_corrupt");
    }
    // Leak: a legacy record whose secret overlaps the username
    // (custody_bytes does not screen; enrollment does).
    let leaky = custody_bytes(&sample_enrollment("zzmailer@example.comzz".into())).unwrap();
    let fault = project_custody(&leaky).unwrap_err();
    assert_eq!(fault, ProjectionFault::WithheldLeak);
    assert_eq!(fault.code(), "withheld_leak");
    assert!(!format!("{fault:?}{}", fault.code()).contains("mailer"));
}

#[test]
fn cad1064_enrollment_refuses_overlap_and_strips_spaces() {
    let params = |secret: &str| {
        json!({"host": "mail.example.com", "port": 465, "tls_mode": "implicit",
            "username": "mailer@example.com", "secret": secret,
            "sender": "news@example.com"})
    };
    for overlap in [
        "xxmailer@example.comxx",
        "mail.example.com1",
        "xnews@example.comx",
    ] {
        let error = parse_enrollment(&params(overlap)).unwrap_err().to_string();
        assert!(error.contains("different password"), "{error}");
        assert!(!error.contains(overlap), "echoed: {error}");
    }
    // Grouped app password: spaces are formatting.
    let grouped = ["qwlz", "xmnb", "vcpo", "iuyt"].join(" ");
    let parsed = parse_enrollment(&params(&grouped)).unwrap();
    assert_eq!(parsed.secret, b"qwlzxmnbvcpoiuyt");
    // A secret that is nothing but spaces is still empty.
    assert!(parse_enrollment(&params("   ")).is_err());
    // Tabs and newlines stay refused.
    assert!(parse_enrollment(&params("qwlz\txmnbvcpo")).is_err());
}

#[test]
fn descriptor_validates_against_the_reviewed_table() {
    use crate::platform::PlatformAdapter;
    let adapter = SmtpAdapter::default();
    let descriptor = adapter.connection_descriptor().unwrap();
    descriptor.validate(adapter.table()).unwrap();
    assert_eq!(descriptor.enrollment_shapes, vec!["smtp"]);
    // Foreign shapes — `password`, `oauth` — refuse even though
    // the sibling `token` shape stays allowed by the grammar.
    for shape in ["password", "oauth", "api_key"] {
        let mut bad = descriptor.clone();
        bad.enrollment_shapes = vec![shape.into()];
        assert!(bad.validate(adapter.table()).is_err(), "{shape}");
    }
}
