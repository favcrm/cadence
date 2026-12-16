use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

use super::{MAX_I18N_LOCALES, valid_locale_tag};
use crate::error::{Error, Result};
use crate::issue::valid_tag;

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenNavigation {
    pub section_query: String,
    pub default_section: String,
    pub sections: Vec<ScreenSection>,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSectionI18n {
    pub label: String,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSection {
    pub id: String,
    pub label: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::unique_opt_section_i18n"
    )]
    pub i18n: Option<BTreeMap<String, ScreenSectionI18n>>,
}

impl ScreenNavigation {
    pub(super) fn validate(&self) -> Result<()> {
        // Only app-owned keys can be declared; host authority/routing keys
        // never become a package-selected destination.
        const RESERVED: &[&str] = &[
            "app",
            "install",
            "install_id",
            "context",
            "context_id",
            "ctx",
            "actor",
            "identity",
            "auth",
            "token",
            "key",
            "session",
            "session_key",
            "origin",
            "project",
            "workspace",
            "conversation",
            "thread",
            "message",
            "view",
            "appview",
            "record",
            "record_id",
            "segment",
            "segment_id",
            "screen",
            "contract-preview",
            "nonce",
            "proof",
            "generation",
            "digest",
        ];
        let key = self.section_query.as_bytes();
        if key.is_empty()
            || key.len() > 32
            || !key[0].is_ascii_lowercase()
            || !key
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            || RESERVED.contains(&self.section_query.as_str())
        {
            return Err(Error::rejected(
                "navigation section_query must be an app-owned query key",
            ));
        }
        if self.sections.is_empty() || self.sections.len() > 8 {
            return Err(Error::rejected("navigation requires 1..8 sections"));
        }
        let has_disallowed_ctrl = |s: &str| {
            s.chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        };
        let mut seen = HashSet::new();
        for section in &self.sections {
            if !valid_tag(&section.id)
                || !seen.insert(&section.id)
                || section.label.trim().is_empty()
                || section.label.encode_utf16().count() > 40
                || has_disallowed_ctrl(&section.label)
            {
                return Err(Error::rejected("invalid or duplicate navigation section"));
            }
            if let Some(i18n) = &section.i18n {
                if i18n.is_empty() || i18n.len() > MAX_I18N_LOCALES {
                    return Err(Error::rejected(
                        "navigation section i18n requires 1..=8 locales",
                    ));
                }
                let mut seen_locales = HashSet::new();
                for (locale, entry) in i18n {
                    if !valid_locale_tag(locale)
                        || !seen_locales.insert(locale.to_ascii_lowercase())
                        || entry.label.trim().is_empty()
                        || entry.label.encode_utf16().count() > 40
                        || has_disallowed_ctrl(&entry.label)
                    {
                        return Err(Error::rejected(
                            "invalid navigation section i18n locale or label",
                        ));
                    }
                }
            }
        }
        if !seen.contains(&self.default_section) {
            return Err(Error::rejected(
                "navigation default_section is not declared",
            ));
        }
        Ok(())
    }
}
