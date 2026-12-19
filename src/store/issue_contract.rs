//! Pure issue-domain value types and input-line helpers shared by `store`
//! and `issue` without creating an upward `store -> issue` dependency.

use std::ops::Deref;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A validated immutable identity; an app name is never its fallback.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct InstallationId(String);

impl InstallationId {
    pub fn parse(value: &str) -> Result<Self> {
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::rejected("invalid installation ID"));
        }
        Ok(Self(value.into()))
    }
}
impl Deref for InstallationId {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl PartialEq<&str> for InstallationId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}
impl<'de> Deserialize<'de> for InstallationId {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

pub(crate) fn bad_value_char(c: char) -> bool {
    /// `\p{Cf}` ∪ `\p{Default_Ignorable_Code_Point}` — `Cf` stays named
    /// because Unicode holds a few format controls outside the class.
    static INVISIBLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\p{Cf}\p{Default_Ignorable_Code_Point}]")
            .expect("a constant Unicode-category pattern compiles")
    });
    c.is_control()
        || INVISIBLE.is_match(c.encode_utf8(&mut [0; 4]))
        || (c.is_whitespace() && c != ' ')
}

/// A provider caption remains byte-exact in its receipt. Only this derived
/// display line enters a rendered workflow, whose input grammar is deliberately
/// single-line to prevent provider data from becoming plan structure.
pub fn source_input_line(caption: &str) -> Result<String> {
    let clean: String = caption
        .chars()
        .map(|c| if bad_value_char(c) { ' ' } else { c })
        .collect();
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line.len() > 16 * 1024 {
        return Err(Error::rejected(
            "selected source caption is empty or too large after normalization",
        ));
    }
    Ok(line)
}
