use super::super::*;
use super::RECORD_BODY_BYTES;
use crate::store::app_runs::material_digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a customer was asked and answered, recorded with the consent
/// change (CAD-1053). Granting requires one; withdrawing does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentMethod {
    InPerson,
    WebForm,
    Written,
    Imported,
    Other,
}

impl ConsentMethod {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::InPerson => "in_person",
            Self::WebForm => "web_form",
            Self::Written => "written",
            Self::Imported => "imported",
            Self::Other => "other",
        }
    }
}

pub const CONSENT_NOTE_MAX: usize = 280;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentProvenance {
    pub method: ConsentMethod,
    pub note: Option<String>,
}

impl ConsentProvenance {
    /// Parse an untrusted `{method, note?}` value. Refusals name the
    /// shape, never the content.
    pub fn parse(value: &Value) -> Result<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| Error::rejected("consent provenance must be an object"))?;
        if object.keys().any(|key| key != "method" && key != "note") {
            return Err(Error::rejected("consent provenance has unsupported fields"));
        }
        let method: ConsentMethod = serde_json::from_value(
            object.get("method").cloned().unwrap_or(Value::Null),
        )
        .map_err(|_| {
            Error::rejected(
                "consent method must be in_person, web_form, written, imported or other",
            )
        })?;
        let note = match object.get("note") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => {
                let text = text.trim();
                if text.chars().count() > CONSENT_NOTE_MAX || text.chars().any(char::is_control) {
                    return Err(Error::rejected(
                        "consent note is at most 280 characters with no control characters",
                    ));
                }
                (!text.is_empty()).then(|| text.to_string())
            }
            Some(_) => return Err(Error::rejected("consent note must be text")),
        };
        Ok(Self { method, note })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsentTransition {
    None,
    Withdraw,
    Grant,
}

pub(super) fn consent_transition(
    before: &CustomerConsent,
    after: &CustomerConsent,
) -> ConsentTransition {
    let channels = [
        (before.email.as_str(), after.email.as_str()),
        (
            before.sms.as_ref().map_or("unknown", ConsentState::as_str),
            after.sms.as_ref().map_or("unknown", ConsentState::as_str),
        ),
    ];
    let mut result = ConsentTransition::None;
    for (was, now) in channels {
        if was == now {
            continue;
        }
        if now == "granted" {
            return ConsentTransition::Grant;
        }
        result = ConsentTransition::Withdraw;
    }
    result
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConsentState {
    Granted,
    Denied,
    Unknown,
}

impl ConsentState {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Denied => "denied",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomerConsent {
    pub email: ConsentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sms: Option<ConsentState>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomerProfile {
    pub schema: u32,
    pub display_name: String,
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub consent: CustomerConsent,
}

/// The only profile refusal: a unit struct, so a wrong value can
/// never echo private data into logs or error frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileRefused;
impl std::fmt::Display for ProfileRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("record profile exceeds its supported shape or bounds")
    }
}

/// Bounded single-@ shape check only; deliverability is a later
/// slice's problem. Shared by profile validation and CSV row
/// classification so both refuse exactly the same addresses.
pub fn email_shape_valid(email: &str) -> bool {
    let mut parts = email.split('@');
    email.len() <= 254
        && !email
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        && matches!((parts.next(), parts.next(), parts.next()), (Some(user), Some(domain), None) if !user.is_empty() && domain.contains('.') && !domain.is_empty())
}

/// Bounded telephone shape: diallable characters with at least seven
/// digits. Formatting is preserved verbatim; validity is shape only.
pub fn phone_shape_valid(phone: &str) -> bool {
    phone.len() >= 7
        && phone.len() <= 24
        && phone.bytes().filter(|b| b.is_ascii_digit()).count() >= 7
        && phone
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b' ' | b'-' | b'(' | b')' | b'.'))
}

/// Bounded record-source label: the same tag grammar as `tags`.
pub fn source_shape_valid(source: &str) -> bool {
    !source.is_empty()
        && source.len() <= 40
        && source
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Bounded display-name shape shared by profile validation and CSV
/// row classification so both refuse exactly the same names.
pub fn display_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && name.trim() == name
        && !name.chars().any(char::is_control)
}

/// Bounded tag shape shared by profile validation and CSV row
/// classification.
pub fn tag_valid(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 40
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Revision actor: `operator` or `agent:<alias>`. Derive it from the
/// caller, never from request text; bound it and refuse control bytes.
pub fn record_actor_valid(actor: &str) -> bool {
    !actor.is_empty() && actor.len() <= 128 && !actor.chars().any(char::is_control)
}

impl CustomerProfile {
    /// Parse an untrusted profile value. Refusals name the shape, never
    /// the content — a wrong value must not echo private data into
    /// logs or error frames.
    pub fn parse(body: &Value) -> std::result::Result<Self, ProfileRefused> {
        let profile: Self = serde_json::from_value(body.clone()).map_err(|_| ProfileRefused)?;
        profile.validate().map_err(|_| ProfileRefused)?;
        Ok(profile)
    }

    pub(super) fn validate(&self) -> Result<()> {
        if self.schema != 1 || !display_name_valid(&self.display_name) {
            return Err(Error::rejected(
                "record profile exceeds its supported shape or bounds",
            ));
        }
        if let Some(email) = &self.email {
            // Bounded single-@ shape check only; deliverability is a
            // later slice's problem. No content is echoed on refusal.
            if !email_shape_valid(email) {
                return Err(Error::rejected(
                    "record profile exceeds its supported shape or bounds",
                ));
            }
        }
        if let Some(phone) = &self.phone {
            if !phone_shape_valid(phone) {
                return Err(Error::rejected(
                    "record profile exceeds its supported shape or bounds",
                ));
            }
        }
        if let Some(source) = &self.source {
            if !source_shape_valid(source) {
                return Err(Error::rejected(
                    "record profile exceeds its supported shape or bounds",
                ));
            }
        }
        if self.tags.len() > 16 || self.tags.iter().any(|tag| !tag_valid(tag)) {
            return Err(Error::rejected(
                "record profile exceeds its supported shape or bounds",
            ));
        }
        let mut sorted = self.tags.clone();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != self.tags.len() {
            return Err(Error::rejected(
                "record profile exceeds its supported shape or bounds",
            ));
        }
        if serde_json::to_vec(self)
            .map_err(|e| Error::internal(e.to_string()))?
            .len()
            > RECORD_BODY_BYTES
        {
            return Err(Error::rejected(
                "record profile exceeds its supported shape or bounds",
            ));
        }
        Ok(())
    }

    pub(super) fn digest(&self, install_id: &str, context_id: &str) -> Result<String> {
        self.validate()?;
        Ok(material_digest(
            &json!({"domain":"cadence-app-record-v1","install_id":install_id,"context_id":context_id,"kind":"customer","profile":self}),
        ))
    }
}
