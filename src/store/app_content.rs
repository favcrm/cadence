//! Versioned campaign email content, safe renderer and assistant proposals (CAD-782).
//!
//! A typed content document per installation/context/campaign lives in
//! the installation's record file: subject, preheader and a bounded
//! list of heading, paragraph and button blocks. The host validates
//! every byte — block counts/sizes, the single approved first-name
//! personalization token (with fallback), safe button URL
//! scheme/host, and subject/preheader controls — and refuses browser
//! HTML, script, unsafe paste and malformed data without mutation.
//!
//! The same exact revision renders deterministic sanitized
//! email-compatible HTML and a plain-text alternative. Sender
//! identity and unsubscribe material travel as typed sender bindings
//! bound into the payload digest — never editable blocks. Every
//! binding in this ticket is operator-typed preview-only material:
//! no host verification exists yet, so renders and test
//! preparations carry explicitly labelled preview-only sender bytes
//! and final-send preparation always refuses until CAD-785 supplies
//! a host-custodied verified connection/sender and CAD-786 supplies
//! unsubscribe authority with per-recipient tokens. Revisions are
//! CAS (expected-revision) with immutable attribution; content
//! revision stays independent of sender/audience material (actual
//! SMTP submission is CAD-785/786, which consume the binding seam).
//! Approval pins content only; a rotated binding changes the test
//! digest while content approval stands, and must be re-prepared.
//!
//! Drafts reach the proposal flow through operator submission and
//! are recorded `actor='operator'` with `origin='operator-direct'`:
//! the operator connection proves the operator was present, never
//! that an assistant produced the text. `assistant` attribution
//! arrives only through `app_content_assistant_propose` (CAD-813),
//! which the daemon gates on a live assigned chat turn carrying a
//! server-verified App binding; receipt-shaped fields
//! (`assistant_receipt`, `turn_id`, `nonce`) stay refused on the
//! operator path. A proposal is bounded, bound to its
//! source revision, and inert until the operator explicitly applies
//! it (new revision, approval invalidated) or discards it (no
//! change). There is no agent-origin edit/approve/send path: every
//! mutating RPC in `daemon::app_content_rpc` except the
//! turn-bound assistant propose requires the operator
//! connection, so an agent caller or detached child is refused
//! before any file opens.

use super::app_records::{email_shape_valid, RecordStore};
use super::app_runs::material_digest;
use super::StoreConn;
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod bindings;
mod proposals;
mod records;
mod send;

/// Subject is required, preheader optional; both are plain text.
pub const SUBJECT_BYTES: usize = 150;
pub const PREHEADER_BYTES: usize = 200;
/// CAD-1058: bound on the optional human campaign name.
pub const NAME_CHARS: usize = 80;
pub const NAME_BYTES: usize = 240;
/// Bounded visual blocks per draft/proposal.
pub const BLOCKS_MAX: usize = 12;
pub const HEADING_BYTES: usize = 120;
pub const PARAGRAPH_BYTES: usize = 2000;
pub const BUTTON_LABEL_BYTES: usize = 60;
pub const BUTTON_URL_BYTES: usize = 500;
/// Personalization fallback and sample-name bound.
pub const FALLBACK_BYTES: usize = 40;
/// Total `{{first_name|Fallback}}` tokens allowed per document.
pub const TOKENS_MAX: usize = 10;
pub const SAMPLE_NAME_BYTES: usize = 40;
/// Campaign/proposal listing ceiling.
pub const CONTENT_LIST_MAX: usize = 100;

/// Preview-only sender identity and unsubscribe/footer material. These
/// `.invalid` bytes are render placeholders so previews never look
/// send-ready: they are labelled `preview_only` everywhere they
/// appear, and final-send preparation refuses until CAD-785/786
/// supply host-verified material. Saved bindings are operator-typed
/// preview-only material too — operator text and domain syntax are
/// never verification — so every render and test preparation in this
/// ticket is labelled preview-only. Preview material is never editable
/// blocks, never agent input.
pub const SENDER_NAME: &str = "Cadence CRM";
pub const SENDER_ADDRESS: &str = "noreply@cadence.invalid";
pub const UNSUBSCRIBE_BASE: &str = "https://cadence.invalid/unsubscribe";
pub const FOOTER_NOTE: &str = "You received this because you subscribed via Cadence CRM.";
/// Reserved binding ID for the built-in preview binding. Saved
/// bindings can never take this ID; final-send preparation never
/// accepts it.
pub const PREVIEW_BINDING_ID: &str = "preview";
/// Sender binding field bounds.
pub const BINDING_NAME_BYTES: usize = 80;
pub const UNSUBSCRIBE_BASE_BYTES: usize = 500;
pub const CONNECTION_ID_BYTES: usize = 128;
/// Sender binding listing ceiling.
pub const BINDING_LIST_MAX: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    Heading { text: String },
    Paragraph { text: String },
    Button { label: String, url: String },
}

impl Block {
    /// Parse one untrusted block. Unknown shapes, unknown fields and
    /// unknown block types are refused; refusals never echo content.
    pub fn parse(body: &Value) -> std::result::Result<Self, BlockRefused> {
        let fields = body.as_object().ok_or(BlockRefused)?;
        match fields.get("type").and_then(Value::as_str) {
            Some("heading") => {
                if fields.len() != 2 {
                    return Err(BlockRefused);
                }
                let text = fields
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(BlockRefused)?;
                let block = Self::Heading {
                    text: text.to_string(),
                };
                block.validate().map_err(|_| BlockRefused)?;
                Ok(block)
            }
            Some("paragraph") => {
                if fields.len() != 2 {
                    return Err(BlockRefused);
                }
                let text = fields
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(BlockRefused)?;
                let block = Self::Paragraph {
                    text: text.to_string(),
                };
                block.validate().map_err(|_| BlockRefused)?;
                Ok(block)
            }
            Some("button") => {
                if fields.len() != 3 {
                    return Err(BlockRefused);
                }
                let label = fields
                    .get("label")
                    .and_then(Value::as_str)
                    .ok_or(BlockRefused)?;
                let url = fields
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or(BlockRefused)?;
                let block = Self::Button {
                    label: label.to_string(),
                    url: url.to_string(),
                };
                block.validate().map_err(|_| BlockRefused)?;
                Ok(block)
            }
            _ => Err(BlockRefused),
        }
    }

    fn validate(&self) -> Result<()> {
        match self {
            Self::Heading { text } => {
                reject_text(text, HEADING_BYTES, false)?;
            }
            Self::Paragraph { text } => {
                reject_text(text, PARAGRAPH_BYTES, true)?;
            }
            Self::Button { label, url } => {
                reject_text(label, BUTTON_LABEL_BYTES, false)?;
                reject_url(url)?;
            }
        }
        Ok(())
    }

    fn canonical(&self) -> Value {
        match self {
            Self::Heading { text } => json!({"type": "heading", "text": text}),
            Self::Paragraph { text } => json!({"type": "paragraph", "text": text}),
            Self::Button { label, url } => {
                json!({"type": "button", "label": label, "url": url})
            }
        }
    }
}

/// Refusal marker for untrusted content shapes. Like
/// `ProfileRefused`, it carries no content — error text stays generic.
#[derive(Debug)]
pub struct BlockRefused;

impl std::fmt::Display for BlockRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "email content exceeds its supported shape or bounds")
    }
}

impl From<BlockRefused> for Error {
    fn from(_: BlockRefused) -> Self {
        Error::rejected("email content exceeds its supported shape or bounds")
    }
}

/// Plain-text hygiene shared by subject, preheader, headings,
/// paragraphs, labels and fallbacks: no markup, no script, no
/// controls (paragraphs may use `\n`), no merge-token smuggling
/// outside the one approved token grammar.
fn reject_text(text: &str, bound: usize, allow_newline: bool) -> Result<()> {
    const REFUSED: &str = "email text exceeds its supported shape or bounds";
    if text.is_empty() || text.len() > bound {
        return Err(Error::rejected(REFUSED));
    }
    for ch in text.chars() {
        if ch == '\n' && allow_newline {
            continue;
        }
        if ch.is_control() {
            return Err(Error::rejected(REFUSED));
        }
    }
    // No HTML/script/paste: angle brackets, backticks and stray
    // braces are never legitimate in plain-text email fields.
    if text.contains(['<', '>', '`']) {
        return Err(Error::rejected(REFUSED));
    }
    if text.contains('{') || text.contains('}') {
        // Braces are allowed only inside well-formed approved tokens.
        validate_tokens(text, 0)?;
    }
    // Scriptable schemes and event-handler paste have no place in
    // text fields, even as substrings.
    let lower = text.to_lowercase();
    for marker in [
        "javascript:",
        "data:",
        "vbscript:",
        "onerror=",
        "onload=",
        "onclick=",
        "<script",
        "expression(",
    ] {
        if lower.contains(marker) {
            return Err(Error::rejected(REFUSED));
        }
    }
    Ok(())
}

/// The only approved personalization: `{{first_name|Fallback}}`.
/// Every `{{...}}` span in the text must parse exactly; anything else
/// — `{%`, `{#`, `${`, unknown merge fields, empty fallback,
/// over-long fallback — is refused. Returns the token count so the
/// caller can bound the document total.
fn validate_tokens(text: &str, already: usize) -> Result<usize> {
    const REFUSED: &str = "email personalization token is not the approved first-name token";
    let mut count = already;
    let mut rest = text;
    loop {
        let Some(open) = rest.find("{{") else {
            if rest.contains("}}") || rest.contains("{%") || rest.contains("{#") {
                return Err(Error::rejected(REFUSED));
            }
            return Ok(count);
        };
        let after_open = &rest[open + 2..];
        let Some(close_rel) = after_open.find("}}") else {
            return Err(Error::rejected(REFUSED));
        };
        let token = &after_open[..close_rel];
        let mut parts = token.split('|');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("first_name"), Some(fallback), None) => {
                if !fallback_valid(fallback) {
                    return Err(Error::rejected(REFUSED));
                }
            }
            _ => return Err(Error::rejected(REFUSED)),
        }
        count += 1;
        if count > TOKENS_MAX {
            return Err(Error::rejected(
                "email personalization tokens exceed their bound",
            ));
        }
        rest = &after_open[close_rel + 2..];
    }
}

fn fallback_valid(fallback: &str) -> bool {
    !fallback.is_empty()
        && fallback.len() <= FALLBACK_BYTES
        && fallback
            .chars()
            .all(|ch| ch.is_alphabetic() || matches!(ch, ' ' | '-' | '\'' | '’'))
        && !fallback.chars().any(char::is_control)
        && !fallback.contains(['<', '>', '{', '}', '`'])
}

fn sample_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= SAMPLE_NAME_BYTES
        && name
            .chars()
            .all(|ch| ch.is_alphabetic() || matches!(ch, ' ' | '-' | '\'' | '’'))
}

/// Button URLs are `https` only, with a dotted host, no userinfo, no
/// whitespace/controls, no markup. `http`, `javascript:`, `data:`
/// and protocol-relative URLs are refused outright.
fn reject_url(url: &str) -> Result<()> {
    const REFUSED: &str = "email button URL exceeds its supported shape or bounds";
    if url.is_empty() || url.len() > BUTTON_URL_BYTES {
        return Err(Error::rejected(REFUSED));
    }
    if url.chars().any(char::is_control) || url.chars().any(char::is_whitespace) {
        return Err(Error::rejected(REFUSED));
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| Error::rejected(REFUSED))?;
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    if host.is_empty() || !host.contains('.') || host.contains('@') || host.contains(':') {
        return Err(Error::rejected(REFUSED));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return Err(Error::rejected(REFUSED));
    }
    if url.contains(['<', '>', '"', '\'', '`', '\\', '{', '}']) {
        return Err(Error::rejected(REFUSED));
    }
    let lower = url.to_lowercase();
    for marker in ["javascript:", "data:", "vbscript:"] {
        if lower.contains(marker) {
            return Err(Error::rejected(REFUSED));
        }
    }
    Ok(())
}

fn reject_subject(subject: &str) -> Result<()> {
    if subject.is_empty() || subject.len() > SUBJECT_BYTES || subject.trim() != subject {
        return Err(Error::rejected(
            "email subject exceeds its supported shape or bounds",
        ));
    }
    reject_text(subject, SUBJECT_BYTES, false)
}

fn reject_preheader(preheader: &str) -> Result<()> {
    if preheader.len() > PREHEADER_BYTES {
        return Err(Error::rejected(
            "email preheader exceeds its supported shape or bounds",
        ));
    }
    if preheader.is_empty() {
        return Ok(());
    }
    reject_text(preheader, PREHEADER_BYTES, false)
}

/// A validated draft: subject, preheader and blocks with the
/// document-wide token bound enforced.
#[derive(Clone, Debug)]
pub struct Draft {
    pub subject: String,
    pub preheader: String,
    pub blocks: Vec<Block>,
    /// CAD-1056: host-sanitised operator HTML body. When set it
    /// replaces `blocks` (kept empty) at render time.
    pub html: Option<String>,
    /// CAD-1056: operator plain-text override; generated when absent.
    pub text: Option<String>,
    /// CAD-1058: optional human campaign name (operator save only).
    /// Plain text; never part of the digest or a revision.
    pub name: Option<String>,
}

impl Draft {
    /// Parse untrusted subject/preheader/blocks. Refusals never echo
    /// content; nothing mutates on refusal.
    pub fn parse(subject: &str, preheader: &str, blocks: &[Value]) -> Result<Self> {
        reject_subject(subject)?;
        reject_preheader(preheader)?;
        if blocks.is_empty() || blocks.len() > BLOCKS_MAX {
            return Err(Error::rejected("email blocks exceed their bound"));
        }
        let mut parsed = Vec::with_capacity(blocks.len());
        let mut tokens = validate_tokens(subject, 0)?;
        tokens = validate_tokens(preheader, tokens)?;
        for item in blocks {
            let block = Block::parse(item).map_err(Error::from)?;
            match &block {
                Block::Heading { text } | Block::Paragraph { text } => {
                    tokens = validate_tokens(text, tokens)?;
                }
                Block::Button { label, .. } => {
                    tokens = validate_tokens(label, tokens)?;
                }
            }
            parsed.push(block);
        }
        Ok(Self {
            subject: subject.to_string(),
            preheader: preheader.to_string(),
            blocks: parsed,
            html: None,
            text: None,
            name: None,
        })
    }

    /// CAD-1056: an operator draft whose body is pasted HTML. The
    /// HTML is sanitised here, so a `Draft` never holds raw markup.
    pub fn parse_html(subject: &str, preheader: &str, html: &str) -> Result<Self> {
        reject_subject(subject)?;
        reject_preheader(preheader)?;
        let clean = super::app_content_html::sanitize_html(html)?;
        let mut tokens = validate_tokens(subject, 0)?;
        tokens = validate_tokens(preheader, tokens)?;
        validate_tokens(&clean, tokens)?;
        Ok(Self {
            subject: subject.to_string(),
            preheader: preheader.to_string(),
            blocks: Vec::new(),
            html: Some(clean),
            text: None,
            name: None,
        })
    }

    /// CAD-1056: attach an optional plain-text override. It is bound,
    /// control-free, token-checked and may not carry the host footer.
    pub fn with_text(mut self, text: Option<&str>) -> Result<Self> {
        let Some(text) = text else {
            return Ok(self);
        };
        const BAD: &str = "email plain text exceeds its supported shape or bounds";
        if text.trim().is_empty()
            || text.len() > super::app_content_html::TEXT_OVERRIDE_BYTES
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            || text
                .to_ascii_lowercase()
                .contains(&FOOTER_NOTE.to_ascii_lowercase())
        {
            return Err(Error::rejected(BAD));
        }
        validate_tokens(text, 0)?;
        self.text = Some(text.to_string());
        Ok(self)
    }

    /// CAD-1058: attach an optional human campaign name. Bounded plain
    /// text: trimmed, one line, no markup and no merge tokens.
    pub fn with_name(mut self, name: Option<&str>) -> Result<Self> {
        let Some(name) = name else {
            return Ok(self);
        };
        if name.trim() != name
            || name.chars().count() > NAME_CHARS
            || name.contains(['{', '}'])
            || reject_text(name, NAME_BYTES, false).is_err()
        {
            return Err(Error::rejected(
                "campaign name exceeds its supported shape or bounds",
            ));
        }
        self.name = Some(name.to_string());
        Ok(self)
    }

    fn canonical_blocks(&self) -> Value {
        Value::Array(self.blocks.iter().map(Block::canonical).collect())
    }
}

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Substitute the approved token with the sample first name, falling
/// back to the declared fallback. Validation guarantees every
/// `{{...}}` span is well-formed, so substitution is total.
fn personalize(text: &str, sample: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some(open) = rest.find("{{") else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        // Validated upstream: the close always exists.
        let Some(close_rel) = after_open.find("}}") else {
            out.push_str(rest);
            return out;
        };
        let token = &after_open[..close_rel];
        let fallback = token.split('|').nth(1).unwrap_or("");
        out.push_str(sample.unwrap_or(fallback));
        rest = &after_open[close_rel + 2..];
    }
}

/// Sender material a render or payload is built with: either the
/// built-in preview placeholders or one saved binding revision.
/// Every view in this ticket is preview-only: the per-recipient token
/// stays the literal `RECIPIENT` marker — a placeholder, never a real
/// token — and CAD-786 substitutes real per-recipient tokens at send
/// time inside its own digest, never by editing frozen bytes here.
#[derive(Clone, Debug)]
pub struct BindingView {
    pub sender_name: String,
    pub sender_address: String,
    pub unsubscribe_base: String,
    /// CAD-786: the exact per-recipient unsubscribe URL when the
    /// sender owns real token authority — `None` keeps the
    /// `?token=RECIPIENT` preview marker.
    pub unsubscribe_url: Option<String>,
}

fn preview_binding_view() -> BindingView {
    BindingView {
        sender_name: SENDER_NAME.to_string(),
        sender_address: SENDER_ADDRESS.to_string(),
        unsubscribe_base: UNSUBSCRIBE_BASE.to_string(),
        unsubscribe_url: None,
    }
}

fn sender_line(binding: &BindingView) -> String {
    format!(
        "Sent by {} <{}>",
        binding.sender_name, binding.sender_address
    )
}

fn unsubscribe_url(binding: &BindingView) -> String {
    binding
        .unsubscribe_url
        .clone()
        .unwrap_or_else(|| format!("{}?token=RECIPIENT", binding.unsubscribe_base))
}

/// Every binding in this ticket is preview-only: no host verification
/// exists yet, so domain syntax is never consulted. CAD-785 will
/// supply host-custodied connection identity plus verified-sender
/// evidence and CAD-786 unsubscribe authority; until then the only
/// honest value is `true`.
fn binding_preview_only() -> bool {
    true
}

fn unsubscribe_host(base: &str) -> Option<&str> {
    let rest = base.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// Strict operator-typed email: the shared shape plus a
/// markup/paste refusal. Shared by test recipients and sender
/// addresses so neither can smuggle HTML.
fn strict_email(address: &str) -> bool {
    email_shape_valid(address)
        && !address.contains(['<', '>', '(', ')', '[', ']', '\\', '"', '\'', ';', ',', '`'])
}

fn reject_sender_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > BINDING_NAME_BYTES || name.trim() != name {
        return Err(Error::rejected(
            "email sender name exceeds its supported shape or bounds",
        ));
    }
    reject_text(name, BINDING_NAME_BYTES, false)
}

fn reject_unsubscribe_base(base: &str) -> Result<()> {
    const REFUSED: &str = "email unsubscribe base exceeds its supported shape or bounds";
    if base.is_empty() || base.len() > UNSUBSCRIBE_BASE_BYTES {
        return Err(Error::rejected(REFUSED));
    }
    if base.chars().any(char::is_control) || base.chars().any(char::is_whitespace) {
        return Err(Error::rejected(REFUSED));
    }
    let rest = base
        .strip_prefix("https://")
        .ok_or_else(|| Error::rejected(REFUSED))?;
    let host = unsubscribe_host(base).ok_or_else(|| Error::rejected(REFUSED))?;
    if host.is_empty() || !host.contains('.') || host.contains('@') || host.contains(':') {
        return Err(Error::rejected(REFUSED));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return Err(Error::rejected(REFUSED));
    }
    let _ = rest;
    if base.contains(['<', '>', '"', '\'', '`', '\\', '{', '}']) {
        return Err(Error::rejected(REFUSED));
    }
    Ok(())
}

fn reject_connection_id(connection: &str) -> Result<()> {
    // Opaque operator note naming the intended CAD-785 connection.
    // This string is never authority: no connection is resolved or
    // verified here, so a present, absent or fictitious value changes
    // nothing about send readiness. Bounded opaque text until CAD-785
    // types the connection. Never markup, never blank.
    if connection.is_empty()
        || connection.len() > CONNECTION_ID_BYTES
        || connection.chars().any(char::is_control)
        || connection.chars().any(char::is_whitespace)
        || connection.contains(['<', '>', '"', '\'', '`', '\\', '{', '}'])
    {
        return Err(Error::rejected(
            "email sender connection exceeds its supported shape or bounds",
        ));
    }
    Ok(())
}

/// Deterministic email-compatible HTML from one exact revision.
/// Fixed table layout, inline styles, escaped text, sender/unsubscribe
/// material from the given binding locked at the end.
fn render_html(draft: &Draft, sample: Option<&str>, binding: &BindingView) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>");
    out.push_str(&html_escape(&personalize(&draft.subject, sample)));
    out.push_str("</title></head><body style=\"margin:0;padding:0;background:#f5f5f5;\">");
    if !draft.preheader.is_empty() {
        out.push_str("<div style=\"display:none;max-height:0;overflow:hidden;opacity:0;\">");
        out.push_str(&html_escape(&personalize(&draft.preheader, sample)));
        out.push_str("</div>");
    }
    // CAD-1014: the content column must shrink to the preview iframe —
    // a fixed `width="600"` clips under the narrow-390 CRM preview. Keep
    // the 600px desktop measure but cap it as a style (never a fixed
    // attribute) so the column fills the frame at narrower widths.
    out.push_str("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\"><tr><td align=\"center\"><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"background:#ffffff;max-width:600px;margin:24px auto;\"><tr><td style=\"padding:32px;font-family:Arial,sans-serif;color:#222222;\">");
    if let Some(html) = &draft.html {
        // Sanitised at save time; the sample name and fallbacks are
        // alphabetic by grammar, so substitution cannot add markup.
        out.push_str(&personalize(html, sample));
    }
    for block in &draft.blocks {
        match block {
            Block::Heading { text } => {
                out.push_str("<h1 style=\"margin:0 0 16px;font-size:24px;line-height:1.3;\">");
                out.push_str(&html_escape(&personalize(text, sample)));
                out.push_str("</h1>");
            }
            Block::Paragraph { text } => {
                for para in personalize(text, sample).split('\n') {
                    out.push_str("<p style=\"margin:0 0 12px;font-size:16px;line-height:1.5;\">");
                    out.push_str(&html_escape(para));
                    out.push_str("</p>");
                }
            }
            Block::Button { label, url } => {
                out.push_str("<p style=\"margin:16px 0;\"><a href=\"");
                out.push_str(&html_escape(url));
                out.push_str("\" style=\"display:inline-block;padding:12px 24px;background:#1a73e8;color:#ffffff;text-decoration:none;border-radius:4px;font-size:16px;\">");
                out.push_str(&html_escape(&personalize(label, sample)));
                out.push_str("</a></p>");
            }
        }
    }
    out.push_str("<hr style=\"border:none;border-top:1px solid #dddddd;margin:24px 0;\"><p style=\"margin:0 0 8px;font-size:12px;color:#666666;\">");
    out.push_str(&html_escape(&sender_line(binding)));
    out.push_str("</p><p style=\"margin:0;font-size:12px;color:#666666;\"><a href=\"");
    out.push_str(&html_escape(&unsubscribe_url(binding)));
    out.push_str("\">Unsubscribe</a> &middot; ");
    out.push_str(&html_escape(FOOTER_NOTE));
    out.push_str("</p></td></tr></table></td></tr></table></body></html>");
    out
}

/// Deterministic plain-text alternative from the same revision.
fn render_text(draft: &Draft, sample: Option<&str>, binding: &BindingView) -> String {
    let mut out = String::new();
    out.push_str(&personalize(&draft.subject, sample));
    out.push('\n');
    if !draft.preheader.is_empty() {
        out.push_str(&personalize(&draft.preheader, sample));
        out.push('\n');
    }
    out.push('\n');
    if let Some(text) = &draft.text {
        out.push_str(&personalize(text, sample));
        out.push_str("\n\n");
    } else if let Some(html) = &draft.html {
        out.push_str(&super::app_content_html::html_to_text(&personalize(
            html, sample,
        )));
        out.push_str("\n\n");
    }
    for block in &draft.blocks {
        if draft.text.is_some() {
            break;
        }
        match block {
            Block::Heading { text } => {
                out.push_str(&personalize(text, sample));
                out.push_str("\n\n");
            }
            Block::Paragraph { text } => {
                out.push_str(&personalize(text, sample));
                out.push_str("\n\n");
            }
            Block::Button { label, url } => {
                out.push_str(&personalize(label, sample));
                out.push_str(": ");
                out.push_str(url);
                out.push_str("\n\n");
            }
        }
    }
    out.push_str("---\n");
    out.push_str(&sender_line(binding));
    out.push('\n');
    out.push_str("Unsubscribe: ");
    out.push_str(&unsubscribe_url(binding));
    out.push('\n');
    out.push_str(FOOTER_NOTE);
    out.push('\n');
    out
}

fn content_digest(
    install: &str,
    context: &str,
    campaign: &str,
    revision: i64,
    draft: &Draft,
) -> String {
    let mut doc = json!({
        "domain": "cadence-app-content-v1",
        "install_id": install,
        "context_id": context,
        "campaign_id": campaign,
        "revision": revision,
        "subject": draft.subject,
        "preheader": draft.preheader,
        "blocks": draft.canonical_blocks(),
    });
    // CAD-1056: present only when set, so every earlier digest is
    // unchanged and a body or text change always changes the digest.
    if let Some(html) = &draft.html {
        doc["html"] = json!(html);
    }
    if let Some(text) = &draft.text {
        doc["text_override"] = json!(text);
    }
    material_digest(&doc)
}

fn proposal_digest(
    install: &str,
    context: &str,
    campaign: &str,
    proposal: &str,
    draft: &Draft,
) -> String {
    material_digest(&json!({
        "domain": "cadence-app-content-proposal-v1",
        "install_id": install,
        "context_id": context,
        "campaign_id": campaign,
        "proposal_id": proposal,
        "subject": draft.subject,
        "preheader": draft.preheader,
        "blocks": draft.canonical_blocks(),
    }))
}

/// Daemon-resolved provenance for a verified assistant proposal
/// (CAD-813): the assigned agent, the chat message and the
/// operator-minted, host-stamped proposal request the daemon proved
/// against its own turn rows, server-verified App binding and live
/// installation/context. Never caller authority — the RPC layer
/// derives every field; campaign and source revision come from the
/// stamped request, never agent text.
pub struct AssistantClaim<'a> {
    pub agent: &'a str,
    pub message: &'a str,
    pub request: &'a str,
}

struct ContentRow {
    name: Option<String>,
    draft_segment_id: Option<String>,
    revision: i64,
    subject: String,
    preheader: String,
    blocks: Value,
    digest: String,
    approval_revision: Option<i64>,
    approval_digest: Option<String>,
    html: Option<String>,
    text: Option<String>,
}

struct ProposalRow {
    campaign: String,
    source_revision: i64,
    subject: String,
    preheader: String,
    blocks: String,
    digest: String,
    actor: String,
    origin: String,
    receipt_message: Option<String>,
    receipt_agent: Option<String>,
    receipt_request: Option<String>,
    state: String,
    created: f64,
    decided: Option<f64>,
}

/// One operator-minted proposal request row (CAD-813): the
/// host-stamped campaign and content source revision a chat message
/// may redeem exactly once.
struct ProposalRequestRow {
    campaign: String,
    source_revision: i64,
    message: String,
    state: String,
    used_by: Option<String>,
    created: f64,
    decided: Option<f64>,
}

/// A SQLite constraint violation is a lost claim race, never a
/// crash: the proposal id, the per-message claim or the request
/// spent under a concurrent writer. Callers map it to the bounded
/// already-used/already-claimed refusal.
fn is_claim_conflict(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(error, _)
            if error.code == rusqlite::ffi::ErrorCode::ConstraintViolation
    )
}

/// Validated sender material for a binding save. The store
/// validates every field; the RPC layer only parses transport types.
pub struct BindingDraft<'a> {
    pub sender_name: &'a str,
    pub sender_address: &'a str,
    pub unsubscribe_base: &'a str,
    pub connection_id: Option<&'a str>,
}

/// Validated clone selection inputs; authority remains in the URL scope.
#[derive(Clone, Copy)]
pub struct CloneOptions<'a> {
    pub expected_revision: i64,
    pub name: &'a str,
    pub copy_audience: bool,
    pub source_freeze_id: Option<&'a str>,
    pub copy_sender: bool,
    pub source_binding_id: Option<&'a str>,
}

/// One saved binding row.
struct BindingRecord {
    binding_id: String,
    revision: i64,
    sender_name: String,
    sender_address: String,
    unsubscribe_base: String,
    connection_id: Option<String>,
    digest: String,
}

/// Send-preparation scope: content selection plus frozen attachments.
struct SendPrep<'a> {
    context: &'a str,
    campaign: &'a str,
    kind: &'a str,
    to_email: Option<&'a str>,
    audience_freeze_id: Option<&'a str>,
    binding: &'a ResolvedBinding,
}

fn binding_digest(
    install: &str,
    context: &str,
    binding: &str,
    revision: i64,
    draft: &BindingDraft,
) -> String {
    material_digest(&json!({
        "domain": "cadence-app-sender-binding-v1",
        "install_id": install,
        "context_id": context,
        "binding_id": binding,
        "revision": revision,
        "sender_name": draft.sender_name,
        "sender_address": draft.sender_address,
        "unsubscribe_base": draft.unsubscribe_base,
        "connection_id": draft.connection_id,
    }))
}

/// A resolved sender binding: saved revision material plus its
/// derived preview state. The built-in preview binding resolves
/// without a row; every other ID must name a saved row in this
/// installation and context.
struct ResolvedBinding {
    binding_id: String,
    revision: i64,
    digest: String,
    connection_id: Option<String>,
    preview_only: bool,
    view: BindingView,
}

/// A stored assistant-draft proposal row read back for idempotent
/// replay — campaign, source revision, content digest and the
/// message/agent receipt it was claimed under (CAD-1014).
struct PriorDraft {
    campaign_id: String,
    source_revision: i64,
    content_digest: String,
    receipt_message: Option<String>,
    receipt_agent: Option<String>,
}

impl Store {
    /// Best-effort audit event for a content write that already
    /// committed inside its installation file. Advisory like
    /// `note_app_audience`: digests only, never content.
    pub fn note_app_content(&self, install: &str, context: &str, action: &str, digest: &str) {
        self.note_app_content_by(install, context, action, digest, "operator");
    }

    /// CAD-813: the same advisory event with an explicit actor — the
    /// assistant turn's agent alias for verified proposals. Digests
    /// only, never content.
    pub fn note_app_content_by(
        &self,
        install: &str,
        context: &str,
        action: &str,
        digest: &str,
        actor: &str,
    ) {
        if let Err(e) = self.write_tx(|tx| Self::event(&*tx, Self::DAEMON_STREAM,
            "app_content_changed",
            json!({"install_id": install, "context_id": context, "action": action, "digest": digest, "actor": actor}),)) {
            eprintln!("store: best-effort app content audit failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_draft() -> Draft {
        Draft::parse(
            "Welcome {{first_name|friend}}",
            "A note",
            &[
                json!({"type": "heading", "text": "Hello {{first_name|friend}}"}),
                json!({"type": "paragraph", "text": "First line.\nSecond line."}),
                json!({"type": "button", "label": "Open", "url": "https://example.com/x"}),
            ],
        )
        .unwrap()
    }

    /// CAD-1014: the email content column is responsive — `width="100%"`
    /// with a `max-width:600px` style cap — so the narrow-390 CRM preview
    /// frame shows the whole message instead of clipping a fixed 600px
    /// table. No `width="600"` attribute ever returns.
    #[test]
    fn render_html_content_column_is_responsive() {
        let html = render_html(&test_draft(), Some("Amina"), &preview_binding_view());
        assert!(
            !html.contains("width=\"600\""),
            "fixed 600px content table clipped the narrow preview: {html}"
        );
        assert!(
            html.contains("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"background:#ffffff;max-width:600px;margin:24px auto;\">"),
            "responsive content column missing: {html}"
        );
        // Content still renders through the new table shape.
        assert!(html.contains("Hello Amina"), "{html}");
        assert!(html.contains("https://example.com/x"), "{html}");
    }

    /// CAD-1056: the digest binds the HTML body and the text override,
    /// so approval can never carry across a changed body.
    #[test]
    fn digest_binds_html_and_text_override() {
        let digest = |draft: &Draft| content_digest("i", "c", "k", 1, draft);
        let a = Draft::parse_html("Hi", "", "<p>one</p>").unwrap();
        let b = Draft::parse_html("Hi", "", "<p>two</p>").unwrap();
        assert_ne!(digest(&a), digest(&b));
        let with_text = a.clone().with_text(Some("plain")).unwrap();
        assert_ne!(digest(&a), digest(&with_text));
        assert_ne!(
            digest(&with_text),
            digest(&a.clone().with_text(Some("other")).unwrap())
        );
    }
}
