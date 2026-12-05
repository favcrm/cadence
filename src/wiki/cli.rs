//! `cadence wiki` — the CLI over the daemon's wiki RPCs (CAD-580).
//! Every call is a daemon RPC: the daemon derives the caller from the
//! connection, so the CLI never passes an identity — a `--by`-style
//! flag cannot exist here. Blob uploads stage the file under
//! `<state>/wiki-uploads/` (the only place `wiki_put_blob` accepts a
//! tmp from); `cat` on a blob reads the verified blob bytes directly
//! once the daemon's ACL check passes.

use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde_json::{json, Value};

use crate::client;
use crate::error::{Error, Result};

#[derive(Subcommand)]
pub enum WikiAction {
    /// List a wiki directory ("" or omitted = the root).
    #[command(visible_alias = "list")]
    Ls {
        /// Path inside the wiki — `global`, `projects/<key>/`,
        /// `agents/<alias>/knowledge`, `users/<u>/`.
        path: Option<String>,
    },
    /// Print a page. A blob page streams its bytes; `--meta` prints
    /// its JSON metadata (including the text page's revision) instead.
    /// `--offset` / `--bytes` / `--rev` read one bounded range as a
    /// single JSON line under the native tool line bound. Text ranges
    /// carry `text`; blob ranges carry `data_base64` of the original
    /// bytes plus the pointer metadata.
    Cat {
        path: String,
        /// Show the blob pointer (sha256/size/mime) rather than bytes.
        #[arg(long)]
        meta: bool,
        /// Byte offset into the original. Text offsets must fall on a
        /// UTF-8 boundary. With `--bytes` or `--rev`, the reply is the
        /// bounded range, not the raw page.
        #[arg(long)]
        offset: Option<u64>,
        /// Maximum original bytes to return. For text, the end is
        /// exclusive and must fall on a UTF-8 character boundary.
        #[arg(long)]
        bytes: Option<u64>,
        /// Original revision (`fnv1a:…` from a prior read). A different
        /// revision is refused and no body is returned.
        #[arg(long)]
        rev: Option<String>,
    },
    /// Write a page: text from `-m`/`--file`/stdin, or a binary blob
    /// with `--blob --file`.
    Put {
        path: String,
        /// Page text.
        #[arg(short = 'm')]
        text: Option<String>,
        /// Read the page (or blob, with --blob) from a file.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Upload the file as a content-addressed blob.
        #[arg(long)]
        blob: bool,
        /// Optimistic-concurrency token from `cat`'s rev — "none"
        /// requires the page to not exist yet.
        #[arg(long)]
        if_rev: Option<String>,
    },
    /// CAD-913: upload a local file as a wiki blob (remote org only). The
    /// file is read and size-checked locally before any request; a symlink
    /// is refused. Create-only by default; older hosts without support refuse
    /// rather than overwrite.
    Upload {
        /// The local file (a regular file, not a symlink).
        file: PathBuf,
        /// The logical wiki path to write, e.g. `sources/report.pdf`.
        path: String,
        /// Explicitly allow replacement at `path` on the legacy upload route.
        #[arg(long)]
        overwrite: bool,
    },
    /// Create a directory.
    Mkdir { path: String },
    /// Rename a page or directory (`from` may be a `.trash/` path the
    /// operator restores).
    Mv { from: String, to: String },
    /// Move a page or directory to `.trash/` — the reply names the
    /// restore path.
    Rm { path: String },
    /// Ranked full-text search over wiki text pages and extracted sources.
    Search {
        /// The query: one or more words, no quotes needed. Separate words
        /// are joined with spaces, so `wiki search acme invoice` is the
        /// same search as `wiki search "acme invoice"` (CAD-1524).
        #[arg(required = true, num_args = 1..)]
        q: Vec<String>,
        /// Limit to a subtree (default: the whole wiki).
        #[arg(long)]
        path: Option<String>,
        /// Return full result metadata (revision, source and score).
        #[arg(long)]
        json: bool,
    },
    /// The git log for a page.
    History {
        path: String,
        /// Max commits (default 50).
        #[arg(long)]
        limit: Option<u64>,
    },
    /// Index health and refresh (operator only) — CAD-719.
    Index {
        #[command(subcommand)]
        action: IndexAction,
    },
    /// Copy between a local path and `wiki:<path>` (CAD-914).
    /// Exactly one operand uses the `wiki:` prefix. A directory source
    /// needs `--recursive`. `--update` pins current revisions and may
    /// replace bytes; the default is create-only. `--resume` continues
    /// one import job. `--wait-index` polls that job until the command
    /// deadline. A local board serves it, and so does a hosted board
    /// released since 2026-11-12; an older hosted board answers
    /// `not_implemented`. On a hosted board every operation is two requests
    /// under one `--wake-timeout`, so a large copy needs a longer timeout or
    /// `--resume <job>`; a hosted board also sets its own size limits.
    Cp {
        source: String,
        dest: String,
        #[arg(long)]
        recursive: bool,
        #[arg(long)]
        update: bool,
        #[arg(long)]
        resume: Option<String>,
        #[arg(long)]
        wait_index: bool,
    },
}

/// `cadence wiki index …` — the operator's index health and repair.
#[derive(Subcommand)]
pub enum IndexAction {
    /// Show index health: schema, committed vs indexed tree, freshness
    /// reason, page/chunk counts and the last refresh outcome.
    Status,
    /// Rebuild the index now from the committed wiki tree.
    Refresh,
}

fn rpc(state_dir: &Path, method: &str, params: Value) -> Result<Value> {
    client::rpc(state_dir, method, params)
}

pub fn entries(out: &Value) {
    let path = out["path"].as_str().unwrap_or("");
    println!("{path}:");
    for e in out["entries"].as_array().cloned().unwrap_or_default() {
        let kind = e["kind"].as_str().unwrap_or("");
        let name = e["name"].as_str().unwrap_or("");
        let size = e["size"].as_u64();
        let mime = e["mime"].as_str().unwrap_or("");
        let suffix = match (kind, size, mime) {
            ("dir", _, _) => "/".to_string(),
            (_, Some(n), "") => format!("  ({n} B)"),
            (_, Some(n), m) => format!("  ({n} B, {m})"),
            _ => String::new(),
        };
        println!("  {name}{suffix}");
    }
}

/// `cadence wiki …` — returns the process exit code.
pub fn run(action: &WikiAction, state_dir: &Path) -> Result<i32> {
    match action {
        WikiAction::Ls { path } => {
            let out = rpc(
                state_dir,
                "wiki_ls",
                json!({"path": path.clone().unwrap_or_default()}),
            )?;
            entries(&out);
            Ok(0)
        }
        WikiAction::Cat {
            path,
            meta,
            offset,
            bytes,
            rev,
        } => {
            if offset.is_some() || bytes.is_some() || rev.is_some() {
                let mut params = json!({"path": path});
                if let Some(offset) = offset {
                    params["offset"] = json!(offset);
                }
                if let Some(bytes) = bytes {
                    params["bytes"] = json!(bytes);
                }
                if let Some(rev) = rev {
                    params["rev"] = json!(rev);
                }
                let out = rpc(state_dir, "wiki_read", params)?;
                let line = serde_json::to_string(&out)
                    .map_err(|e| Error::rejected(format!("wiki cat '{path}' range: {e}")))?;
                if line.len() + 1 >= super::NATIVE_TOOL_LINE_BOUND {
                    return Err(Error::rejected(format!(
                        "wiki cat '{path}' refused: the range exceeds the \
                         {}-byte native tool line bound",
                        super::NATIVE_TOOL_LINE_BOUND
                    )));
                }
                println!("{line}");
                return Ok(0);
            }
            let out = rpc(state_dir, "wiki_read", json!({"path": path}))?;
            match out["kind"].as_str() {
                Some("text") if *meta => {
                    crate::issue::cli::print_json(&out);
                    Ok(0)
                }
                Some("text") => {
                    crate::output::print_text(out["text"].as_str().unwrap_or(""));
                    Ok(0)
                }
                Some("blob") if *meta => {
                    crate::issue::cli::print_json(&out);
                    Ok(0)
                }
                Some("blob") => {
                    let sha = out["sha256"].as_str().unwrap_or_default();
                    let blob = crate::issue::Pm::open_default().and_then(|pm| {
                        crate::wiki::vault_dir(&pm).map(|v| crate::wiki::blobs_dir(&v).join(sha))
                    })?;
                    let bytes = std::fs::read(&blob).map_err(|e| {
                        Error::rejected(format!("cannot read blob {}: {e}", blob.display()))
                    })?;
                    // Raw blob bytes: a reader that stopped early already
                    // has what it asked for, so it is not a failed read.
                    crate::output::write_stdout(&bytes)?;
                    Ok(0)
                }
                Some("dir") => Err(Error::rejected(format!(
                    "wiki cat '{path}' refused: a directory — use `wiki ls`"
                ))),
                _ => Err(Error::rejected(format!("wiki cat '{path}': no such page"))),
            }
        }
        WikiAction::Put {
            path,
            text,
            file,
            blob,
            if_rev,
        } => {
            if *blob {
                let file = file
                    .as_ref()
                    .ok_or_else(|| Error::rejected("wiki put --blob needs --file <path>"))?;
                if text.is_some() {
                    return Err(Error::rejected("wiki put --blob takes --file, not -m"));
                }
                let uploads = state_dir.join(crate::wiki::UPLOAD_DIR);
                std::fs::create_dir_all(&uploads)?;
                let tmp = uploads.join(format!("upload-{}", uuid::Uuid::new_v4().simple()));
                let mut src = crate::master::open_command_file(state_dir, file)?;
                let mut dst = std::fs::File::create(&tmp)?;
                std::io::copy(&mut src, &mut dst).map_err(|e| {
                    Error::rejected(format!("wiki put: cannot stage {}: {e}", file.display()))
                })?;
                let out = rpc(
                    state_dir,
                    "wiki_put_blob",
                    json!({"path": path, "tmp": tmp, "if_rev": if_rev}),
                );
                let out = match out {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        return Err(e);
                    }
                };
                if out.get("conflict").is_some() {
                    crate::issue::cli::print_json(&out);
                    return Err(Error::rejected(format!(
                        "wiki put '{path}': if_rev conflict — re-read and retry"
                    )));
                }
                crate::issue::cli::print_json(&out);
                return Ok(0);
            }
            // The master does not pass `-m`. That channel is unbounded
            // and sits beside `--file`; content is a file inside
            // `<state>/master/tmp`. Other callers keep `-m` and stdin.
            if crate::master::caller_is_master() && text.is_some() {
                return Err(Error::rejected(
                    "the master does not pass -m — use the write tool into master/tmp, then --file <that path>",
                ));
            }
            if crate::master::caller_is_master()
                && file
                    .as_ref()
                    .is_none_or(|f| f.as_os_str() == "-" || f.as_os_str().is_empty())
            {
                return Err(Error::rejected(crate::master::NO_STDIN));
            }
            let text = match (text, file) {
                (Some(t), _) => t.clone(),
                (None, Some(f)) => crate::master::read_command_file(state_dir, f, u64::MAX)
                    .map_err(|e| {
                        Error::rejected(format!("wiki put: cannot read {}: {e}", f.display()))
                    })?,
                (None, None) => {
                    let mut buf = String::new();
                    std::io::stdin().read_to_string(&mut buf)?;
                    buf
                }
            };
            let out = rpc(
                state_dir,
                "wiki_write",
                json!({"path": path, "text": text, "if_rev": if_rev}),
            )?;
            if out.get("conflict").is_some() {
                crate::issue::cli::print_json(&out);
                return Err(Error::rejected(format!(
                    "wiki put '{path}': if_rev conflict — re-read and retry"
                )));
            }
            crate::issue::cli::print_json(&out);
            Ok(0)
        }
        WikiAction::Upload { .. } => Err(Error::rejected(
            "`wiki upload` sends a file to a remote org; select one with `--org <slug>` \
             (the local daemon uses `wiki put --blob --file`)",
        )),
        WikiAction::Mkdir { path } => {
            let out = rpc(state_dir, "wiki_mkdir", json!({"path": path}))?;
            crate::issue::cli::print_json(&out);
            Ok(0)
        }
        WikiAction::Mv { from, to } => {
            let out = rpc(state_dir, "wiki_mv", json!({"from": from, "to": to}))?;
            crate::issue::cli::print_json(&out);
            Ok(0)
        }
        WikiAction::Rm { path } => {
            let out = rpc(state_dir, "wiki_rm", json!({"path": path}))?;
            crate::issue::cli::print_json(&out);
            Ok(0)
        }
        WikiAction::Search { q, path, json } => {
            let out = rpc(
                state_dir,
                "wiki_search",
                json!({"q": q.join(" "), "path": path.clone().unwrap_or_default()}),
            )?;
            if *json {
                crate::issue::cli::print_json(&out);
                return Ok(0);
            }
            for m in out["matches"].as_array().cloned().unwrap_or_default() {
                println!(
                    "{}:{}: {}",
                    m["path"].as_str().unwrap_or(""),
                    m["line"].as_u64().unwrap_or(0),
                    m["text"].as_str().unwrap_or("")
                );
            }
            Ok(0)
        }
        WikiAction::History { path, limit } => {
            let mut params = json!({"path": path});
            if let Some(n) = limit {
                params["limit"] = json!(n);
            }
            let out = rpc(state_dir, "wiki_history", params)?;
            for c in out["commits"].as_array().cloned().unwrap_or_default() {
                let actor = c["actor"].as_str().unwrap_or("");
                let at = c["at"].as_u64().unwrap_or(0);
                println!(
                    "{} {} {}",
                    &c["sha"].as_str().unwrap_or("")
                        [..7.min(c["sha"].as_str().map(str::len).unwrap_or(0))],
                    actor,
                    c["subject"].as_str().unwrap_or(""),
                );
                let _ = at;
            }
            Ok(0)
        }
        WikiAction::Index { action } => {
            let method = match action {
                IndexAction::Status => "wiki_index_status",
                IndexAction::Refresh => "wiki_index_refresh",
            };
            let out = rpc(state_dir, method, json!({}))?;
            crate::issue::cli::print_json(&out);
            Ok(0)
        }
        WikiAction::Cp {
            source,
            dest,
            recursive,
            update,
            resume,
            wait_index,
        } => super::transfer_client::copy_local(
            state_dir,
            &super::transfer_client::CopyRequest {
                source,
                dest,
                recursive: *recursive,
                update: *update,
                resume: resume.as_deref(),
                wait_index: *wait_index,
            },
        ),
    }
}
