use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer};

use super::{MAX_I18N_LOCALES, ScreenNavigation, unique_btreemap, valid_locale_tag};
use crate::error::{Error, Result};

/// Most views one screen may declare.
pub const MAX_VIEWS: usize = 20;
/// Most params one view may declare.
pub const MAX_VIEW_PARAMS: usize = 6;
/// Most values one `enum` param may list.
const MAX_VIEW_ENUM_VALUES: usize = 20;
/// Longest declared enum value and longest route/card param value, UTF-16 units.
pub const MAX_VIEW_PARAM_VALUE: usize = 200;
/// Longest view label, UTF-16 units (the `view_ref` card's `view_label` bound).
const MAX_VIEW_LABEL: usize = 60;
/// Longest label for one enum value, UTF-16 units (a navigation section label's bound).
const MAX_VIEW_OPTION_LABEL: usize = 40;
/// Longest view card localized title, UTF-16 units.
const MAX_VIEW_CARD_TITLE: usize = 60;
/// Longest view card localized subtitle, UTF-16 units.
const MAX_VIEW_CARD_SUBTITLE: usize = 160;
/// Most param fields a view card may surface.
const MAX_VIEW_CARD_FIELDS: usize = 4;
/// Most action buttons a view card may declare.
const MAX_VIEW_CARD_ACTIONS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenViewCardIcon {
    Mic,
    Edit,
    Upload,
    Document,
    Sparkle,
    Calendar,
    List,
    View,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenViewCardActionRun {
    OpenView,
    OpenEditable,
    AudioStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenViewCardActionStyle {
    Primary,
    Secondary,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewCardField {
    pub param: String,
    #[serde(deserialize_with = "unique_view_card_locale_map")]
    pub label: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewCardAction {
    pub run: ScreenViewCardActionRun,
    #[serde(deserialize_with = "unique_view_card_locale_map")]
    pub label: BTreeMap<String, String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_action_style"
    )]
    pub style: Option<ScreenViewCardActionStyle>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_action_params"
    )]
    pub params: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewCard {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_icon"
    )]
    pub icon: Option<ScreenViewCardIcon>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_locale_map"
    )]
    pub title: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_locale_map"
    )]
    pub subtitle: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_fields"
    )]
    pub fields: Option<Vec<ScreenViewCardField>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_actions"
    )]
    pub actions: Option<Vec<ScreenViewCardAction>>,
}

/// CAD-2555: one declared app view — a named, parameterised place in a
/// screen ("Profit and loss" for a date range). A declaration only; it grants
/// nothing, and the host re-checks every route and card against it.
#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenView {
    pub id: String,
    /// Locale → label; at least one locale.
    #[serde(deserialize_with = "unique_view_label")]
    pub label: BTreeMap<String, String>,
    /// A declared navigation section.
    pub section: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "unique_view_params"
    )]
    pub params: BTreeMap<String, ScreenViewParam>,
    /// CAD-3142: optional data-only card configuration rendered on host cards and Canvas header.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_view_card"
    )]
    pub card: Option<ScreenViewCard>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenViewParamType {
    Date,
    String,
    Enum,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewParam {
    #[serde(rename = "type")]
    pub kind: ScreenViewParamType,
    /// `enum` only: the allowed values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// CAD-2710, `enum` only: value → locale → text the board shows in place
    /// of the humanized value. Optional per value; the values themselves do
    /// not change.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unique_option_labels"
    )]
    pub labels: Option<OptionLabelMap>,
}

/// An enum param's `labels`: value → locale → text.
pub type OptionLabelMap = BTreeMap<String, BTreeMap<String, String>>;

/// One value's locale → text map, a repeated locale refused.
struct LocaleLabels(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for LocaleLabels {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        unique_btreemap(d, "option label locale").map(Self)
    }
}

/// An enum param's `labels`, a repeated value or locale refused.
struct OptionLabels(BTreeMap<String, LocaleLabels>);

impl<'de> Deserialize<'de> for OptionLabels {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        unique_btreemap(d, "option label value").map(Self)
    }
}

fn unique_option_labels<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<OptionLabelMap>, D::Error> {
    // Absent is `None` (serde `default`); a present `labels` must be an object, so `null` is refused.
    let labels = OptionLabels::deserialize(d)?;
    Ok(Some(
        labels
            .0
            .into_iter()
            .map(|(value, l)| (value, l.0))
            .collect(),
    ))
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A route/card param name: `[a-z_]{1,24}`.
pub fn valid_view_param_name(name: &str) -> bool {
    (1..=24).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// A route/card param value: plain text, `1..=200` UTF-16 units, no control
/// characters. Types, dates and enums are the declaration's to check.
pub fn valid_view_param_value(value: &str) -> bool {
    let units = value.encode_utf16().count();
    (1..=MAX_VIEW_PARAM_VALUE).contains(&units)
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn unique_view_label<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error> {
    unique_btreemap(d, "view label locale")
}

fn unique_view_params<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, ScreenViewParam>, D::Error> {
    unique_btreemap(d, "view param")
}

fn unique_view_card_locale_map<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error> {
    unique_btreemap(d, "view card label locale")
}

fn non_null_view_card<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ScreenViewCard>, D::Error> {
    ScreenViewCard::deserialize(d).map(Some)
}

fn non_null_card_icon<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ScreenViewCardIcon>, D::Error> {
    ScreenViewCardIcon::deserialize(d).map(Some)
}

fn non_null_card_locale_map<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<BTreeMap<String, String>>, D::Error> {
    unique_btreemap(d, "view card locale").map(Some)
}

fn non_null_card_fields<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<ScreenViewCardField>>, D::Error> {
    Vec::<ScreenViewCardField>::deserialize(d).map(Some)
}

fn non_null_card_actions<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<ScreenViewCardAction>>, D::Error> {
    Vec::<ScreenViewCardAction>::deserialize(d).map(Some)
}

fn non_null_action_style<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ScreenViewCardActionStyle>, D::Error> {
    ScreenViewCardActionStyle::deserialize(d).map(Some)
}

fn non_null_action_params<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<BTreeMap<String, String>>, D::Error> {
    unique_btreemap(d, "view card action param").map(Some)
}

fn is_valid_calendar_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        value[0..4].parse::<u16>(),
        value[5..7].parse::<u8>(),
        value[8..10].parse::<u8>(),
    ) else {
        return false;
    };
    if !(100..=9999).contains(&year) || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

fn valid_card_locale_map(texts: &BTreeMap<String, String>, max_units: usize) -> bool {
    !texts.is_empty()
        && texts.len() <= MAX_I18N_LOCALES
        && texts.iter().all(|(locale, text)| {
            valid_locale_tag(locale)
                && !text.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
                && text.encode_utf16().count() <= max_units
                && !text
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        })
}

/// The declared views of one screen, validated against its navigation.
pub(super) fn validate_views(views: &[ScreenView], nav: Option<&ScreenNavigation>) -> Result<()> {
    let Some(nav) = nav else {
        return Err(Error::rejected("views require navigation"));
    };
    if views.is_empty() || views.len() > MAX_VIEWS {
        return Err(Error::rejected(format!(
            "views require 1..={MAX_VIEWS} entries"
        )));
    }
    let has_disallowed_ctrl = |s: &str| {
        s.chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    };
    let mut seen = HashSet::new();
    for view in views {
        let id = view.id.as_bytes();
        if id.is_empty()
            || id.len() > 32
            || !id
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            || !seen.insert(view.id.as_str())
        {
            return Err(Error::rejected("invalid or duplicate view id"));
        }
        if view.label.is_empty() || view.label.len() > MAX_I18N_LOCALES {
            return Err(Error::rejected("view label requires 1..=8 locales"));
        }
        for (locale, label) in &view.label {
            if !valid_locale_tag(locale)
                || label.trim().is_empty()
                || label.encode_utf16().count() > MAX_VIEW_LABEL
                || has_disallowed_ctrl(label)
            {
                return Err(Error::rejected("invalid view label locale or text"));
            }
        }
        if !nav.sections.iter().any(|s| s.id == view.section) {
            return Err(Error::rejected("view section is not declared"));
        }
        // The route's record id grammar (`[a-z0-9_-]{1,64}`).
        if let Some(record) = &view.record_id
            && (record.is_empty()
                || record.len() > 64
                || !record.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                }))
        {
            return Err(Error::rejected("invalid view record_id"));
        }
        if view.params.len() > MAX_VIEW_PARAMS {
            return Err(Error::rejected(format!(
                "a view declares at most {MAX_VIEW_PARAMS} params"
            )));
        }
        for (name, param) in &view.params {
            if !valid_view_param_name(name) {
                return Err(Error::rejected("invalid view param name"));
            }
            if param.labels.is_some() && param.kind != ScreenViewParamType::Enum {
                return Err(Error::rejected("only an enum view param declares labels"));
            }
            match (param.kind, &param.values) {
                (ScreenViewParamType::Enum, Some(values)) => {
                    let mut distinct = HashSet::new();
                    if values.is_empty()
                        || values.len() > MAX_VIEW_ENUM_VALUES
                        || !values
                            .iter()
                            .all(|v| valid_view_param_value(v) && distinct.insert(v.as_str()))
                    {
                        return Err(Error::rejected("invalid view enum values"));
                    }
                    if param.labels.as_ref().is_some_and(|l| l.is_empty()) {
                        return Err(Error::rejected("invalid view enum labels"));
                    }
                    for (value, texts) in param.labels.iter().flatten() {
                        if !values.contains(value)
                            || texts.is_empty()
                            || texts.len() > MAX_I18N_LOCALES
                            || !texts.iter().all(|(locale, text)| {
                                valid_locale_tag(locale)
                                    // Blank = only Unicode White_Space or U+FEFF (`trim` keeps U+FEFF).
                                    && !text.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
                                    && text.encode_utf16().count() <= MAX_VIEW_OPTION_LABEL
                                    && !has_disallowed_ctrl(text)
                            })
                        {
                            return Err(Error::rejected("invalid view enum labels"));
                        }
                    }
                }
                (ScreenViewParamType::Enum, None) => {
                    return Err(Error::rejected("an enum view param requires values"));
                }
                (_, Some(_)) => {
                    return Err(Error::rejected("only an enum view param declares values"));
                }
                (_, None) => {}
            }
        }
        if let Some(card) = &view.card {
            if card.icon.is_none()
                && card.title.is_none()
                && card.subtitle.is_none()
                && card.fields.is_none()
                && card.actions.is_none()
            {
                return Err(Error::rejected("view card cannot be empty"));
            }
            if let Some(title) = &card.title
                && !valid_card_locale_map(title, MAX_VIEW_CARD_TITLE)
            {
                return Err(Error::rejected("invalid view card title"));
            }
            if let Some(subtitle) = &card.subtitle
                && !valid_card_locale_map(subtitle, MAX_VIEW_CARD_SUBTITLE)
            {
                return Err(Error::rejected("invalid view card subtitle"));
            }
            if let Some(fields) = &card.fields {
                if fields.is_empty() || fields.len() > MAX_VIEW_CARD_FIELDS {
                    return Err(Error::rejected("invalid view card fields count"));
                }
                let mut seen_params = HashSet::new();
                for field in fields {
                    if !view.params.contains_key(&field.param)
                        || !seen_params.insert(field.param.as_str())
                        || !valid_card_locale_map(&field.label, MAX_VIEW_OPTION_LABEL)
                    {
                        return Err(Error::rejected("invalid view card field"));
                    }
                }
            }
            if let Some(actions) = &card.actions {
                if actions.is_empty() || actions.len() > MAX_VIEW_CARD_ACTIONS {
                    return Err(Error::rejected("invalid view card actions count"));
                }
                let primary_count = actions
                    .iter()
                    .filter(|a| a.style == Some(ScreenViewCardActionStyle::Primary))
                    .count();
                if primary_count > 1 {
                    return Err(Error::rejected(
                        "view card allows at most one primary action",
                    ));
                }
                for action in actions {
                    if !valid_card_locale_map(&action.label, MAX_VIEW_OPTION_LABEL) {
                        return Err(Error::rejected("invalid view card action label"));
                    }
                    if let Some(params) = &action.params {
                        if params.is_empty() {
                            return Err(Error::rejected("view card action params cannot be empty"));
                        }
                        for (name, value) in params {
                            let Some(decl) = view.params.get(name) else {
                                return Err(Error::rejected(
                                    "view card action param is not declared",
                                ));
                            };
                            if !valid_view_param_value(value) {
                                return Err(Error::rejected(
                                    "invalid view card action param value",
                                ));
                            }
                            match decl.kind {
                                ScreenViewParamType::Enum => {
                                    if !decl
                                        .values
                                        .as_ref()
                                        .is_some_and(|vals| vals.iter().any(|v| v == value))
                                    {
                                        return Err(Error::rejected(
                                            "view card action param value is not in enum",
                                        ));
                                    }
                                }
                                ScreenViewParamType::Date => {
                                    if !is_valid_calendar_date(value) {
                                        return Err(Error::rejected(
                                            "view card action date param is invalid",
                                        ));
                                    }
                                }
                                ScreenViewParamType::String => {}
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
