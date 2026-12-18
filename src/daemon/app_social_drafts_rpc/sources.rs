use super::Shared;
use crate::{
    error::{Error, Result},
    store::{
        app_records::RecordStore,
        app_social_drafts::{DraftSource, SourceCursor},
    },
};
use serde_json::{json, Value};

/// SOC-55: one page of the retained source library. Count- and byte-bounded
/// so a page is a bounded read of the store, never the whole history; the
/// client accumulates pages until `next_cursor` is null. The byte bound is
/// 60 KiB, leaving room under the 64 KiB screen reply for the cursor and
/// envelope: a valid provider caption is at most 8 KiB UTF-8, and JSON
/// escaping of non-NUL control characters can grow it to ~48 KiB, so a
/// 32 KiB page would wrongly omit a legitimate post. Only an item larger
/// than a whole page — corrupt or historical, never provider-valid — is
/// reported partial and skipped without looping.
const SOURCE_PAGE_ITEMS: usize = 24;
const SOURCE_PAGE_BYTES: usize = 60 * 1024;
/// Receipts examined to fill one page. The cursor advances past every
/// examined row, so a scan that spends its budget on non-source legacy rows
/// still resumes exactly where it stopped instead of truncating the library.
pub(super) const SOURCE_PAGE_SCAN: usize = 64;

/// SOC-55: what one of this context's retained receipt ids resolves to. The
/// page reports an unverifiable row as `partial`, the exact lookup answers
/// `item: null`, and a source-backed draft is refused — none of them invents
/// ownership or a post.
pub(super) enum RetainedSource {
    /// This install's own `social.source.posts` read, retained by this context.
    Read(Value),
    /// A retained row of another kind (an upload, a caption): never a source.
    NotSource,
    /// Retained here, but the receipt is missing, corrupt or another install's.
    Unverifiable,
}

/// Which context link a retained receipt must prove.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceLink {
    Attachment,
    AttachmentOrFreshness,
}

/// The one post-id grammar the page and the exact lookup share: a retained
/// identity is opaque, non-empty and at most 100 bytes. It is never a URL,
/// path, pattern or escaped form, so control characters are legitimate
/// members of the exact identity.
fn source_post_id_valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100
}

pub(super) fn source_lookup_valid(receipt_id: &str, post_id: &str) -> bool {
    crate::store::app_social_drafts::source_receipt_id_valid(receipt_id)
        && source_post_id_valid(post_id)
}
/// The receipt's handle, normalized exactly as the source settings store it.
/// A receipt without an attributable handle cannot name a source item.
pub(super) fn source_handle(receipt: &Value) -> Option<String> {
    let handle = receipt["result"]["handle"]
        .as_str()?
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase();
    (!handle.is_empty()
        && handle.len() <= 30
        && handle.as_bytes()[0].is_ascii_alphanumeric()
        && handle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')))
    .then_some(handle)
}

/// The one post `post_id` names inside a retained receipt. A repeated id is
/// ambiguous, so it fails closed rather than picking a copy.
pub(super) fn source_receipt_post<'a>(receipt: &'a Value, post_id: &str) -> Option<&'a Value> {
    let mut found = receipt["result"]["posts"]
        .as_array()?
        .iter()
        .filter(|post| post["id"].as_str() == Some(post_id));
    let post = found.next()?;
    found.next().is_none().then_some(post)
}

fn https_uri(value: &str, max: usize) -> Option<ureq::http::Uri> {
    if value.is_empty() || value.len() > max {
        return None;
    }
    let uri: ureq::http::Uri = value.parse().ok()?;
    let authority = uri.authority()?;
    if authority.as_str().contains('@') || authority.as_str().contains(':') {
        return None;
    }
    (uri.scheme_str() == Some("https")).then_some(uri)
}

/// A source permalink: https on instagram.com only, as the frame's own link
/// policy admits it.
fn source_permalink(value: &str) -> Option<String> {
    let uri = https_uri(value, 512)?;
    matches!(
        uri.host()?.to_ascii_lowercase().as_str(),
        "instagram.com" | "www.instagram.com"
    )
    .then(|| value.to_owned())
}

/// A source thumbnail: https on the Instagram CDN hosts the frame CSP can
/// admit. It is an optional display hint, never source material.
fn source_thumb(value: &str) -> Option<String> {
    let uri = https_uri(value, 512)?;
    let host = uri.host()?.to_ascii_lowercase();
    (host.ends_with(".cdninstagram.com") || host.ends_with(".fbcdn.net")).then(|| value.to_owned())
}

/// One `{handle, post}` item in the screen's source shape. `None` means the
/// retained post cannot be attributed (no id, permalink or publish time), so
/// the page reports the material as partial instead of inventing a row.
pub(super) fn source_post_item(
    handle: &str,
    receipt_id: &str,
    run_id: Option<&str>,
    post: &Value,
) -> Option<Value> {
    let id = post["id"].as_str().filter(|id| source_post_id_valid(id))?;
    let published = post["published_at_unix"]
        .as_i64()
        .filter(|time| *time >= 0)
        .or_else(|| {
            post["published_at"]
                .as_str()
                .and_then(crate::issue::time::parse_iso)
                .filter(|time| *time >= 0)
        })?;
    let permalink = source_permalink(post["permalink"].as_str()?)?;
    let media_kind = match post.get("media_kind") {
        None => "unknown",
        Some(Value::String(kind)) if !kind.is_empty() && kind.len() <= 32 => kind.as_str(),
        Some(_) => return None,
    };
    let caption = match post.get("caption") {
        None => "",
        Some(Value::String(caption)) => caption.as_str(),
        Some(_) => return None,
    };
    let thumb = post["preview_url"].as_str().and_then(source_thumb);
    let mut row = json!({
        "id": id,
        "caption": caption,
        "published_at": published,
        "permalink": permalink,
        "media_kind": media_kind,
        "receipt_id": receipt_id,
    });
    if let Some(url) = thumb {
        row["thumb_url"] = json!(url);
    }
    let mut item = json!({ "handle": handle, "post": row });
    if let Some(run_id) = run_id {
        item["run_id"] = json!(run_id);
    }
    Some(item)
}

/// The wire reply of one source page. `next_cursor` is the opaque position of
/// the next item (null at the end of the retained scan); `availability` is
/// `partial` only when retained material was found but could not be verified
/// or delivered — never merely because another page follows.
fn source_page(
    install: &str,
    context: &str,
    items: Vec<Value>,
    next: Option<SourceCursor>,
    partial: bool,
) -> Value {
    json!({
        "items": items,
        "next_cursor": next.map(|at| {
            crate::store::app_social_drafts::source_cursor_encode(install, context, &at)
        }),
        "availability": if partial { "partial" } else { "available" },
    })
}

/// Serialize one page only if the standalone snapshot is still the fence the
/// scan began with. The recheck closes the check/read gap: a concurrent source
/// attachment or freshness write bumps the revision and the page is refused as
/// stale instead of being returned under an old fence. The run watermark is a
/// separate immutable rowid bound and is not re-read.
pub(super) fn source_page_checked(
    records: &RecordStore,
    install: &str,
    context: &str,
    fence: u64,
    items: Vec<Value>,
    next: Option<SourceCursor>,
    partial: bool,
) -> Result<Value> {
    if records.app_social_source_revision(context)? != fence {
        return Err(Error::invalid(
            "stale_cursor",
            "the retained source library changed during the scan — restart it",
        ));
    }
    Ok(source_page(install, context, items, next, partial))
}

/// Append one retained read's posts from `start` under the page bounds.
/// `Full` names the index the next page resumes at; `partial` records a post
/// that cannot be attributed or delivered under the bound.
pub(super) enum Emit {
    Complete,
    Full(usize),
}

#[derive(Default)]
struct JsonByteCount(usize);

impl std::io::Write for JsonByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_source_posts(
    items: &mut Vec<Value>,
    bytes: &mut usize,
    partial: &mut bool,
    handle: &str,
    receipt_id: &str,
    run_id: Option<&str>,
    posts: &[Value],
    start: usize,
) -> Result<Emit> {
    for (index, post) in posts.iter().enumerate().skip(start) {
        let item = source_post_item(handle, receipt_id, run_id, post);
        let Some(item) = item else {
            *partial = true;
            continue;
        };
        let mut encoded = JsonByteCount::default();
        serde_json::to_writer(&mut encoded, &item).map_err(|e| Error::internal(e.to_string()))?;
        let size = encoded.0;
        if size + 3 > SOURCE_PAGE_BYTES {
            // Larger than a whole page: it cannot be delivered under the
            // bound, so it is reported partial rather than shipped unbounded
            // or dropped silently.
            *partial = true;
            continue;
        }
        if items.len() == SOURCE_PAGE_ITEMS || *bytes + size + 1 > SOURCE_PAGE_BYTES {
            return Ok(Emit::Full(index));
        }
        *bytes += size + 1;
        items.push(item);
    }
    Ok(Emit::Complete)
}

/// SOC-55: a retained source read from either provenance. A standalone tool
/// receipt names its own receipt; a run-bound read also names the run, so the
/// app can build the existing `run` draft source. `Unverifiable` is reported
/// as partial by the page and as `item: null` by the exact lookup.
pub(super) enum SourceRead {
    Standalone(Value),
    Run { receipt: Value, run_id: String },
    NotSource,
    Unverifiable,
}

impl Shared {
    /// SOC-55: resolve one retained receipt id for the read verbs. A run-bound
    /// receipt is proven by the same run/context/recoverability checks a
    /// run-backed draft uses; nothing is inferred from an id's shape.
    pub(super) fn retained_source_read(
        &self,
        records: &RecordStore,
        install: &str,
        context: &str,
        receipt_id: &str,
    ) -> Result<SourceRead> {
        match self.retained_source(
            records,
            install,
            context,
            receipt_id,
            SourceLink::AttachmentOrFreshness,
        )? {
            RetainedSource::Read(receipt) => Ok(SourceRead::Standalone(receipt)),
            RetainedSource::NotSource => Ok(SourceRead::NotSource),
            RetainedSource::Unverifiable => Ok(
                match self
                    .store
                    .app_source_run_receipt(install, context, receipt_id)
                {
                    Some((receipt, run_id)) => SourceRead::Run { receipt, run_id },
                    None => SourceRead::Unverifiable,
                },
            ),
        }
    }
}

pub(super) fn source(params: &Value) -> Result<DraftSource> {
    let s = params
        .get("source")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::rejected("social draft source must be an object"))?;
    let kind = s.get("kind").and_then(Value::as_str).unwrap_or("");
    if s.keys()
        .any(|k| !matches!(k.as_str(), "kind" | "receipt_id" | "run_id" | "post_id"))
    {
        return Err(Error::rejected(
            "social draft source has unsupported fields",
        ));
    }
    let post_id = s.get("post_id").and_then(Value::as_str).map(str::to_owned);
    match kind {
        "tool_receipt"
            if s.get("receipt_id").and_then(Value::as_str).is_some()
                && !s.contains_key("run_id") =>
        {
            Ok(DraftSource::ToolReceipt {
                receipt_id: s["receipt_id"].as_str().unwrap().to_owned(),
                post_id,
            })
        }
        "run"
            if s.get("run_id").and_then(Value::as_str).is_some()
                && s.get("receipt_id").and_then(Value::as_str).is_some() =>
        {
            Ok(DraftSource::Run {
                run_id: s["run_id"].as_str().unwrap().to_owned(),
                receipt_id: s["receipt_id"].as_str().unwrap().to_owned(),
                post_id,
            })
        }
        "manual" if s.keys().all(|k| k == "kind") => Ok(DraftSource::Manual),
        _ => Err(Error::rejected(
            "social draft source must name one real receipt or run, or be manual",
        )),
    }
}

#[cfg(test)]
mod manual_source_tests {
    use super::source;
    use serde_json::json;

    #[test]
    fn manual_source_is_closed() {
        assert!(matches!(
            source(&json!({"source": {"kind": "manual"}})).unwrap(),
            crate::store::app_social_drafts::DraftSource::Manual
        ));
        for extra in ["post_id", "receipt_id", "run_id"] {
            let mut fields = serde_json::Map::new();
            fields.insert("kind".into(), json!("manual"));
            fields.insert(extra.into(), json!("x"));
            assert!(source(&json!({"source": fields})).is_err());
        }
        assert!(source(
            &json!({"source": {"kind": "tool_receipt", "receipt_id": "r", "post_id": "p"}})
        )
        .is_ok());
        assert!(source(
            &json!({"source": {"kind": "run", "run_id": "r", "receipt_id": "c", "post_id": "p"}})
        )
        .is_ok());
    }
}

#[cfg(test)]
mod source_page_fence_tests {
    use super::*;

    /// SOC-55: the page serializes only while the standalone candidate
    /// revision is still the fence the scan began with. A source attachment
    /// committed during materialization must turn the response into an
    /// explicit stale_cursor, including on a terminal page.
    #[test]
    fn soc55_a_page_is_refused_when_the_standalone_fence_moved() {
        let root = tempfile::tempdir().unwrap();
        let records = RecordStore::open(root.path(), "install-page").unwrap();
        let fence = records.app_social_source_revision("ctx-page").unwrap();
        assert!(
            source_page_checked(
                &records,
                "install-page",
                "ctx-page",
                fence,
                Vec::new(),
                None,
                false
            )
            .is_ok(),
            "an unchanged fence serializes the page"
        );
        records
            .app_social_tool_receipt_attach("ctx-page", "app-tool-race", 1.0, "social.source.posts")
            .unwrap();
        let stale = source_page_checked(
            &records,
            "install-page",
            "ctx-page",
            fence,
            Vec::new(),
            None,
            false,
        )
        .expect_err("a moved candidate set must refuse the page");
        assert_eq!(stale.code(), Some("stale_cursor"), "{stale}");
    }
}

#[cfg(test)]
mod source_page_size_tests {
    use super::*;

    /// SOC-55: a provider-valid 8 KiB caption made of non-NUL control
    /// characters escapes to ~48 KiB and must still be returned under the
    /// 60 KiB page bound with its exact receipt. Only an item that cannot fit
    /// a whole page is partial, and it is skipped without looping.
    #[test]
    fn soc55_worst_case_valid_caption_fits_and_only_oversize_is_partial() {
        let caption = "\u{1}".repeat(8 * 1024);
        let post = json!({
            "id": "post-1",
            "caption": caption,
            "published_at_unix": 1_790_467_200i64,
            "permalink": "https://www.instagram.com/p/AbCd123/",
            "media_kind": "image",
        });
        let mut items = Vec::new();
        let mut bytes = 2usize;
        let mut partial = false;
        let outcome = emit_source_posts(
            &mut items,
            &mut bytes,
            &mut partial,
            "brandhk",
            "app-tool-1",
            None,
            &[post],
            0,
        )
        .unwrap();
        assert!(matches!(outcome, Emit::Complete));
        assert!(!partial, "a valid worst-case caption is not partial");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["post"]["caption"], json!(caption));
        assert_eq!(items[0]["post"]["receipt_id"], "app-tool-1");
        assert!(bytes <= SOURCE_PAGE_BYTES, "the page stays under its bound");

        let oversize = json!({
            "id": "post-2",
            "caption": "x".repeat(SOURCE_PAGE_BYTES),
            "published_at_unix": 1_790_467_200i64,
            "permalink": "https://www.instagram.com/p/AbCd123/",
            "media_kind": "image",
        });
        let mut items = Vec::new();
        let mut bytes = 2usize;
        let mut partial = false;
        let outcome = emit_source_posts(
            &mut items,
            &mut bytes,
            &mut partial,
            "brandhk",
            "app-tool-1",
            None,
            &[oversize],
            0,
        )
        .unwrap();
        assert!(matches!(outcome, Emit::Complete));
        assert!(
            partial && items.is_empty(),
            "an unrepresentable item is partial, not emitted"
        );
    }
}

#[cfg(test)]
mod source_post_id_tests {
    use super::*;

    /// SOC-55: the page and the exact lookup share one opaque identity
    /// grammar. A control character is a legitimate member of a retained
    /// provider id, so the page emits it and `sources.get` must accept the
    /// same bounded string for exact membership — never a URL/path rule.
    #[test]
    fn soc55_page_and_get_share_the_exact_post_id_grammar() {
        let id = "post\u{1}id";
        assert!(source_post_id_valid(id));
        assert!(source_lookup_valid("app-tool-1", id));
        assert!(!source_post_id_valid(""));
        assert!(!source_post_id_valid(&"x".repeat(101)));
        assert!(source_post_id_valid(&"x".repeat(100)));
        let receipt = json!({
            "result": {
                "handle": "brandhk",
                "posts": [{
                    "id": id,
                    "caption": "Same",
                    "published_at_unix": 1_790_467_200i64,
                    "permalink": "https://www.instagram.com/p/AbCd123/",
                    "media_kind": "image",
                }],
            },
        });
        let post = source_receipt_post(&receipt, id)
            .expect("exact membership finds the control-character id");
        let item = source_post_item("brandhk", "app-tool-1", None, post)
            .expect("the page emits the same identity");
        assert_eq!(item["post"]["id"], json!(id));
        assert_eq!(item["post"]["receipt_id"], "app-tool-1");
        let mut negative_time = post.clone();
        negative_time["published_at_unix"] = json!(-1);
        assert!(source_post_item("brandhk", "app-tool-1", None, &negative_time).is_none());
    }
}
