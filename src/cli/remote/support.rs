use super::super::*;
use cadence_agent::remote_cli::RemoteTarget;

fn support_receipt(value: &Value) -> bool {
    let id = value.get("id").and_then(Value::as_str).unwrap_or("");
    id.len() == 20
        && id.starts_with("SUP-")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        && value.get("subject").and_then(Value::as_str).is_some()
        && matches!(
            value.get("impact").and_then(Value::as_str),
            Some("blocked" | "degraded" | "question")
        )
        && matches!(
            value.get("status").and_then(Value::as_str),
            Some("open" | "in_progress" | "resolved")
        )
        && matches!(
            value.get("source").and_then(Value::as_str),
            Some("board" | "cli" | "mcp")
        )
        && value.get("createdAt").and_then(Value::as_i64).is_some()
        && value.get("updatedAt").and_then(Value::as_i64).is_some()
}

pub(super) fn support(
    target: RemoteTarget,
    action: &super::commands::SupportAction,
    timeout: u64,
) -> Result<i32> {
    use super::commands::SupportAction;
    use std::io::Read;
    // This transport spends the stored member login, not an agent credential.
    if target.identity.is_some()
        || std::env::var_os("CADENCE_ALIAS").is_some()
        || std::env::var_os("CADENCE_GRANT_TOKEN").is_some()
    {
        return Err(Error::rejected(
            "remote `support` refused for a managed caller: use the Board or CLI from an authorized human session. Nothing was sent",
        ));
    }
    cadence_agent::remote_cli::refuse_non_human_actor(Some(&target), "support")?;
    let (method, suffix, body) = match action {
        SupportAction::New {
            subject,
            impact,
            file,
            request_id,
        } => {
            let reader: Box<dyn Read> = if file.as_os_str() == "-" {
                Box::new(std::io::stdin())
            } else {
                Box::new(
                    std::fs::File::open(file)
                        .map_err(|_| Error::rejected("cannot open support description file"))?,
                )
            };
            let mut bytes = Vec::new();
            reader
                .take(16_001)
                .read_to_end(&mut bytes)
                .map_err(|_| Error::rejected("cannot read support description"))?;
            if bytes.len() > 16_000 {
                return Err(Error::rejected("support description is too long"));
            }
            let description = String::from_utf8(bytes)
                .map_err(|_| Error::rejected("support description must be UTF-8"))?;
            let request_id = request_id.unwrap_or_else(uuid::Uuid::new_v4);
            eprintln!("support request id: {request_id} (retain for --request-id if the outcome is unknown)");
            (
                "POST",
                String::new(),
                Some(json!({
                    "requestId": request_id.to_string(),
                    "subject": subject,
                    "impact": impact.as_str(),
                    "description": description,
                })),
            )
        }
        SupportAction::Status { id } => {
            if id.len() != 20
                || !id.starts_with("SUP-")
                || !id[4..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
            {
                return Err(Error::rejected(
                    "support case id must be SUP- followed by 16 uppercase hex digits",
                ));
            }
            ("GET", format!("/{id}"), None)
        }
        SupportAction::Ls { offset } => ("GET", format!("?offset={offset}"), None),
    };
    let answer = cadence_agent::remote_cli::support_request(
        &target,
        method,
        &suffix,
        body.as_ref(),
        timeout,
    )?;
    let valid = match action {
        SupportAction::New { impact, .. } => {
            support_receipt(&answer) && answer["impact"] == impact.as_str()
        }
        SupportAction::Status { id } => support_receipt(&answer) && answer["id"] == *id,
        SupportAction::Ls { .. } => {
            answer.get("hasMore").and_then(Value::as_bool).is_some()
                && answer
                    .get("cases")
                    .and_then(Value::as_array)
                    .is_some_and(|cases| cases.iter().all(support_receipt))
        }
    };
    if !valid {
        return Err(if method == "POST" {
            Error::unknown("support response was invalid; the case may have been saved; repeat only with the same --request-id and input")
        } else {
            Error::rejected("support response was invalid")
        });
    }
    print_json(&answer);
    Ok(0)
}

#[cfg(test)]
mod support_tests {
    use super::*;

    #[test]
    fn support_receipt_requires_complete_public_case() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/agenticos/hosted-technical-support.json"
        ))
        .unwrap();
        let mut receipt = fixture["receipt"].clone();
        assert!(support_receipt(&receipt));
        receipt["id"] = json!("SUP-0123456789abcdef");
        assert!(!support_receipt(&receipt));
        receipt["id"] = json!("SUP-0123456789ABCDEF");
        receipt.as_object_mut().unwrap().remove("updatedAt");
        assert!(!support_receipt(&receipt));
    }
}
