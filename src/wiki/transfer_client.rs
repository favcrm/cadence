//! `cadence wiki cp` — resumable manifest copy (CAD-914).
//!
//! One operand is a local path and the other is `wiki:<canonical-path>`.
//! Local Unix RPC and a remote org both speak the `wiki_transfer` ops.
//! Remote delivery is the existing wiki `write` (begin/chunk/apply/finish)
//! and `job_status` (status/export) actions; each request mints a fresh
//! envelope through [`crate::remote_cli::call_verb`]. The source tree is
//! walked and the manifest checked before any mutating op.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

mod export;
mod fs_guard;
mod walk;

#[cfg(test)]
use std::fs;
use std::io::Read;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::wiki::transfer::{manifest_digest, Manifest, ManifestEntry};
use crate::wiki::ABSENT;

use export::export_wiki;
pub(super) use export::ExportEntry;
#[cfg(test)]
use export::{check_export_dest, write_export_entry};
use fs_guard::{contained_source_meta, guard_local, open_contained, refused_path};
#[cfg(test)]
use walk::push_file;
pub(super) use walk::{
    canonical_wiki, check_export_bounds, hex_encode, is_absent, is_real_dir, join_wiki,
    optional_sha, parse_kind, plan_digest, required_str,
};
use walk::{
    check_manifest, check_token, discover_read_or_list, entry_failure, entry_id,
    is_directory_range, source_identity, split_wiki, status_entry_failed, walk_local, wiki_operand,
    Walked,
};

pub(super) const MAX_ENTRIES: usize = 256;
pub(super) const MANIFEST_BYTES: usize = 256 * 1024;
pub(super) const FILE_CAP: u64 = 100 * 1024 * 1024;
pub(super) const TOTAL_CAP: u64 = 256 * 1024 * 1024;
pub(super) const TEXT_CAP: u64 = 64 * 1024 * 1024;
pub(super) const CHUNK_BYTES: usize = 16_384;
pub(super) const PATH_CAP: usize = 512;
pub(super) const ID_CAP: usize = 80;
pub(super) const SOURCE_CAP: usize = 128;
const STATUS_PAGE: u64 = 32;

/// A copy the CLI already parsed. `wiki:` is stripped; paths are not yet
/// canonical.
pub struct CopyRequest<'a> {
    pub source: &'a str,
    pub dest: &'a str,
    pub recursive: bool,
    pub update: bool,
    pub resume: Option<&'a str>,
    pub wait_index: bool,
}

pub fn copy_local(state_dir: &Path, request: &CopyRequest<'_>) -> Result<i32> {
    let deadline = Instant::now() + Duration::from_secs(crate::remote_cli::WAKE_TIMEOUT_DEFAULT);
    let mut channel = LocalChannel {
        state_dir,
        deadline,
    };
    execute(request, &mut channel, deadline)
}

pub fn copy_remote(
    target: &crate::remote_cli::RemoteTarget,
    wake_timeout: u64,
    request: &CopyRequest<'_>,
) -> Result<i32> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid wiki copy timeout"))?;
    let mut channel = RemoteChannel {
        target,
        wake_timeout,
        deadline,
    };
    execute(request, &mut channel, deadline)
}

fn remaining_time(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| {
            Error::busy_coded(
                "timeout",
                "wiki cp command deadline elapsed; no transfer write was replayed",
            )
        })
}

fn ensure_deadline(deadline: Instant) -> Result<()> {
    remaining_time(deadline).map(|_| ())
}

pub(super) trait Channel {
    /// `write` selects the mutating wiki action (`write` / local RPC).
    /// Reads use `job_status` remotely and the same RPC locally.
    fn transfer(&mut self, root: &str, op: Value, write: bool) -> Result<Value>;
    /// Bounded ordinary read (`offset` 0, `bytes` 0) for a file, including
    /// a large text page: metadata only, and no parent read scope. A
    /// directory is enumerated. Absence is a new import root. Remote read
    /// and enumerate may wake; transfer `job_status` / `write` must not.
    fn discover(&mut self, path: &str) -> Result<()>;
    /// Current destination revision from an existing read, never a new if_rev guess.
    fn current_rev(&mut self, path: &str) -> Result<String>;
    /// CAD-2271: whether an error this channel's `transfer` returned proves
    /// the request changed nothing. Only the hosted channel can tell (see
    /// [`hosted_stop_is_unchanged`]). A local daemon's code crosses the
    /// socket unchanged and its refusal can follow a publish, so the
    /// default, which the local channel keeps, trusts nothing.
    fn proves_unchanged(&self, _error: &Error) -> bool {
        false
    }
}

struct LocalChannel<'a> {
    state_dir: &'a Path,
    deadline: Instant,
}

impl Channel for LocalChannel<'_> {
    fn transfer(&mut self, root: &str, mut op: Value, _write: bool) -> Result<Value> {
        let target = if op["op"] == "export" {
            op["path"]
                .as_str()
                .ok_or_else(|| Error::rejected("wiki export omitted its target"))?
        } else {
            root
        };
        op["root"] = json!(target);
        crate::client::rpc_timeout(
            self.state_dir,
            "wiki_transfer",
            op,
            remaining_time(self.deadline)?,
        )
    }

    fn discover(&mut self, path: &str) -> Result<()> {
        let read = self.read_page_bounded(path);
        discover_read_or_list(read, || self.list_page(path))
    }

    fn current_rev(&mut self, path: &str) -> Result<String> {
        // Same bounded original read as remote: a whole page can exceed the
        // reply line, and only `rev` is needed to pin an update.
        match self.read_page_bounded(path) {
            Ok(body) => rev_from_read(&body, path),
            Err(error) if is_absent(&error) || is_directory_range(&error) => Ok(ABSENT.to_string()),
            Err(error) => Err(error),
        }
    }
}

impl LocalChannel<'_> {
    fn read_page_bounded(&self, path: &str) -> Result<Value> {
        crate::client::rpc_timeout(
            self.state_dir,
            "wiki_read",
            json!({"path": path, "offset": 0, "bytes": 0}),
            remaining_time(self.deadline)?,
        )
    }

    fn list_page(&self, path: &str) -> Result<Value> {
        crate::client::rpc_timeout(
            self.state_dir,
            "wiki_ls",
            json!({"path": path}),
            remaining_time(self.deadline)?,
        )
    }
}

struct RemoteChannel<'a> {
    target: &'a crate::remote_cli::RemoteTarget,
    wake_timeout: u64,
    deadline: Instant,
}

impl RemoteChannel<'_> {
    /// Existing read/enumerate actions. These may wake. Transfer ops must not.
    fn guarded(&self, verb: &str, args: Map<String, Value>, retry_wake: bool) -> Result<Value> {
        ensure_deadline(self.deadline)?;
        match crate::remote_cli::call_bounded(
            self.target,
            verb,
            args,
            self.deadline,
            self.wake_timeout,
            retry_wake,
            |_| {},
        )? {
            crate::remote_cli::RemoteAnswer::Ok(body)
            | crate::remote_cli::RemoteAnswer::Conflict(body) => Ok(body),
        }
    }
}

impl Channel for RemoteChannel<'_> {
    fn transfer(&mut self, root: &str, op: Value, write: bool) -> Result<Value> {
        let verb = if write { "write" } else { "job_status" };
        let path = match op.get("op").and_then(Value::as_str) {
            Some("export") => op.get("path").and_then(Value::as_str).unwrap_or(root),
            Some("begin") => op
                .get("manifest")
                .and_then(|manifest| manifest.get("root"))
                .and_then(Value::as_str)
                .unwrap_or(root),
            _ => op.get("root").and_then(Value::as_str).unwrap_or(root),
        };
        let mut args = Map::new();
        args.insert("path".into(), json!(path));
        args.insert("transfer".into(), op);
        // A busy or unknown transfer result is not replayed.
        self.guarded(verb, args, false)
    }

    fn discover(&mut self, path: &str) -> Result<()> {
        let mut args = Map::new();
        args.insert("path".into(), json!(path));
        args.insert("offset".into(), json!(0));
        args.insert("bytes".into(), json!(0));
        // Wake only this ordinary read. `job_status` and `write` stay unwoken.
        let read = self.guarded("read", args, true);
        discover_read_or_list(read, || {
            let mut args = Map::new();
            args.insert("path".into(), json!(path));
            self.guarded("enumerate", args, true)
        })
    }

    fn current_rev(&mut self, path: &str) -> Result<String> {
        // A whole-page `read` carries the original text. Remote replies stop
        // at 8 MiB, while admitted text is up to 64 MiB, so pin `rev` from
        // the existing bounded original read (offset 0, zero bytes).
        let mut args = Map::new();
        args.insert("path".into(), json!(path));
        args.insert("offset".into(), json!(0));
        args.insert("bytes".into(), json!(0));
        match self.guarded("read", args, true) {
            Ok(body) => rev_from_read(&body, path),
            // A directory has no original range. Create-only pins use ABSENT;
            // file updates never target a directory entry.
            Err(error) if is_absent(&error) || is_directory_range(&error) => Ok(ABSENT.to_string()),
            Err(error) => Err(error),
        }
    }

    fn proves_unchanged(&self, error: &Error) -> bool {
        hosted_stop_is_unchanged(error)
    }
}

/// CAD-2271: a hosted transfer error that proves the request changed
/// nothing. Either the board refused it with one of its own transfer codes
/// (only [`crate::remote_cli::is_wiki_copy_refusal`] codes, which on the
/// hosted path come only from the board's refusal table), or the board never
/// ran the request: `timeout` at the command deadline or during session
/// renewal, `waking` when the gateway answered that the board was still
/// waking or this copy's wake budget ran out before sending.
fn hosted_stop_is_unchanged(error: &Error) -> bool {
    match (error.kind(), error.code()) {
        ("rejected", Some(code)) => crate::remote_cli::is_wiki_copy_refusal(code),
        ("busy", Some(code)) => matches!(code, "timeout" | "waking"),
        _ => false,
    }
}

fn execute(request: &CopyRequest<'_>, channel: &mut dyn Channel, deadline: Instant) -> Result<i32> {
    let source_wiki = wiki_operand(request.source);
    let dest_wiki = wiki_operand(request.dest);
    match (source_wiki, dest_wiki) {
        (None, Some(dest)) => import_local(request, dest, channel, deadline),
        (Some(source), None) => export_wiki(request, source, channel),
        _ => Err(Error::rejected(
            "wiki cp needs exactly one wiki:<path> operand — the other is a local path",
        )),
    }
}

fn import_local(
    request: &CopyRequest<'_>,
    wiki_dest: &str,
    channel: &mut dyn Channel,
    deadline: Instant,
) -> Result<i32> {
    if let Some(job) = request.resume {
        check_token(job, "job id")?;
    }
    let local = guard_local(Path::new(request.source), false)?;
    // Refuse a symlinked ancestor before metadata, hashing, or discovery.
    // `guard_local` is lexical; leaf `O_NOFOLLOW` does not confine `./link/child`.
    let meta = contained_source_meta(&local)?;
    let (root, file_name) = if meta.is_dir() {
        if !request.recursive {
            return Err(Error::rejected(
                "wiki cp of a directory needs --recursive — nothing was sent",
            ));
        }
        (canonical_wiki(wiki_dest)?, None)
    } else if meta.is_file() {
        let dest = canonical_wiki(wiki_dest)?;
        let (parent, name) = split_wiki(&dest)?;
        (parent, Some(name))
    } else {
        return Err(refused_path(&local, "not a regular file or directory"));
    };

    let walked = walk_local(&local, file_name.as_deref())?;
    // An empty directory is a valid manifest. Finish materializes `root`.
    channel.discover(&root)?;
    let source_id = source_identity("local", &local)?;
    let manifest = if let Some(job) = request.resume {
        let admitted = admitted_manifest(channel, &root, job)?;
        if admitted.source_id != source_id || admitted.root != root {
            return Err(Error::rejected(
                "wiki cp --resume refused: the local source or destination does not match                  the admitted manifest — revisions were not recomputed",
            ));
        }
        ensure_source_matches(&admitted, &walked)?;
        admitted
    } else {
        let mut entries = Vec::with_capacity(walked.len());
        for item in &walked {
            let full = join_wiki(&root, &item.rel);
            canonical_wiki(&full)?;
            let if_rev = if request.update && item.kind != "dir" {
                channel.current_rev(&full)?
            } else {
                ABSENT.to_string()
            };
            entries.push(ManifestEntry {
                id: entry_id(&item.rel),
                path: item.rel.clone(),
                kind: item.kind.clone(),
                size: item.size,
                sha256: item.sha256.clone(),
                if_rev,
            });
        }
        Manifest {
            version: 1,
            source_id,
            root: root.clone(),
            entries,
        }
    };
    check_manifest(&manifest)?;
    // `transfer.rs::receipt` carries this admitted manifest's canonical
    // digest; computing it here is what makes a foreign or stale receipt
    // fail instead of passing as this manifest's.
    let expected_digest = manifest_digest(&manifest)?;

    // `begin` mints a UUID when the request omits one, and an id the server
    // minted is the one thing a lost answer cannot recover — replaying would
    // admit a second job. Send an explicit id instead: `--resume` its
    // supplied one, a fresh copy a locally minted UUID. The server dedupes an
    // explicit id against the same owner, root, digest and manifest, so the
    // requested id is the reconciliation key either way.
    let requested_job = match request.resume {
        Some(job) => job.to_string(),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let begin = json!({"op": "begin", "job_id": &requested_job, "manifest": manifest});
    let receipt = match channel.transfer(&root, begin, true) {
        Ok(receipt) => receipt,
        // A lost answer may still have admitted the job under the id this
        // request named: keep `unknown` and name that id. A definite
        // refusal recorded nothing and keeps its own verdict.
        Err(error) if error.kind() == "unknown" => {
            return Err(begin_unproved(
                &requested_job,
                format!("the begin answer was lost: {error}"),
            ))
        }
        Err(error) => return Err(error),
    };
    // The answer is read only after the request was dispatched: begin admits
    // the manifest and publishes no entry. The receipt must name the id this
    // request asked for — anything else is a foreign body — and the advice
    // below names that requested id, never one the receipt invented.
    if identity(&receipt, "job_id") != Some(requested_job.as_str()) {
        return Err(begin_unproved(
            &requested_job,
            "the begin answer omitted or named a different job",
        ));
    }
    // `receipt()` echoes the admitted root and canonical digest. Their
    // absence or a different value is a foreign body.
    if identity(&receipt, "root") != Some(root.as_str()) {
        return Err(begin_unproved(
            &requested_job,
            "the begin answer omitted or changed its root",
        ));
    }
    if identity(&receipt, "digest") != Some(expected_digest.as_str()) {
        return Err(begin_unproved(
            &requested_job,
            "the begin answer named another manifest digest",
        ));
    }
    let job_id = requested_job.as_str();
    let receipt_line =
        serde_json::to_string(&json!({"job_id": job_id, "digest": &expected_digest, "root": root}))
            .map_err(|e| Error::rejected(format!("wiki cp receipt: {e}")))?;
    // The receipt precedes the entry sends: a closed stdout must not
    // panic the transfer into a half-sent, successful-looking exit.
    crate::output::print_line(&receipt_line);

    // Nothing is published yet — begin admits the manifest and publishes no
    // entry — so a progress read this client cannot trust is a definite
    // stop, not a possible write.
    let progress = status_received(channel, &root, job_id)?;
    let mut failures: Vec<String> = Vec::new();
    for item in &walked {
        let id = entry_id(&item.rel);
        let entry_progress = progress
            .get(&id)
            .ok_or_else(|| Error::rejected("wiki cp job status omitted an admitted entry"))?;
        if !entry_progress.decided {
            // The board's record of this entry disagrees with the manifest it
            // admitted. A resume reads the same record, so only a new job helps.
            // The `dir` and empty-file cases match `send_entry`'s early returns.
            if item.kind != "dir" && item.size != 0 && entry_progress.received > item.size {
                return Err(Error::rejected(format!(
                    "wiki cp job {job_id}: the board holds {} staged bytes for '{}', more than \
                     its pinned size {}; resuming this job cannot fix that — copy again without \
                     `--resume`",
                    entry_progress.received, item.rel, item.size
                )));
            }
            if let Err(stop) = send_entry(
                channel,
                &root,
                job_id,
                item,
                &local,
                entry_progress.received,
                deadline,
            ) {
                // A dropped chunk is ambiguous: do not finish and do not
                // retry. An unchanged stop (the board's own refusal, the
                // deadline before sending, or `waking`) or a local source
                // problem reads as stopped; a channel error or a chunk answer
                // this client could not read is reconciled by the same job.
                return Err(chunk_stopped(job_id, &item.rel, stop));
            }
        }
        match send_step(
            channel,
            &root,
            json!({"op": "apply", "job_id": job_id, "root": root, "entry_id": id}),
            deadline,
        ) {
            Ok(body) => {
                // One apply. The answer must be this entry's — `entry_id`
                // is always emitted, and a body naming another job or
                // entry proves nothing about this one. Do not loop apply
                // or recompute the admitted `if_rev` here.
                if identity(&body, "entry_id") != Some(id.as_str())
                    || !optional_job_id(&body, job_id)
                {
                    return Err(unproved(
                        job_id,
                        format!("apply '{}' answered for another job or entry", item.rel),
                    ));
                }
                match body["outcome"].as_str() {
                    // The server decided this entry: applied/skipped are
                    // done, `conflict`/`failed` are its proven refusals.
                    Some("applied" | "skipped" | "conflict" | "failed") => {
                        if let Some(why) = entry_failure(&body, &item.rel) {
                            failures.push(why);
                        }
                    }
                    // `unresolved` is written before `write`, `mkdir` or
                    // `put_blob`: the publication was attempted and may
                    // have landed. The stage stays, finish would refuse
                    // the job, and only the same job can reconcile it.
                    Some("unresolved") => {
                        let detail = body["error"]
                            .as_str()
                            .filter(|text| !text.is_empty())
                            .unwrap_or("publication could not be verified; staged bytes were kept");
                        let mut notes = vec![detail.to_string()];
                        notes.extend(failures);
                        return Err(unproved(
                            job_id,
                            format!(
                                "apply '{}' is unresolved — {}; finish was not called and \
                                 this attempt was not retried; admitted if_rev was not \
                                 recomputed",
                                item.rel,
                                notes.join("; ")
                            ),
                        ));
                    }
                    // No outcome this contract knows: the reply cannot be
                    // read, and the publication may have happened. The
                    // server's already-decided early return carries its
                    // `outcome` (entry_value), so a body without one is
                    // never that answer.
                    _ => {
                        return Err(unproved(
                            job_id,
                            format!("apply '{}' answered no outcome this build knows", item.rel),
                        ))
                    }
                }
            }
            Err(stop) => {
                // The apply may have committed before the reply was lost:
                // unless the stop proves otherwise, the caller reconciles
                // the same job instead of redoing the write.
                return Err(apply_stopped(job_id, &item.rel, stop));
            }
        }
    }

    let finished = send_step(
        channel,
        &root,
        json!({"op": "finish", "job_id": job_id, "root": root}),
        deadline,
    )
    .map_err(|stop| finish_stopped(job_id, stop))?;
    if identity(&finished, "job_id") != Some(job_id)
        || identity(&finished, "digest") != Some(expected_digest.as_str())
        || identity(&finished, "root") != Some(root.as_str())
    {
        return Err(unproved(
            job_id,
            "finish answered for another job, manifest digest or root",
        ));
    }
    // `complete` is the server closing the job; `failed`/`partial` are its
    // proven terminal outcomes (decided entries, or the root error the
    // receipt carries). Anything else is not this contract's answer, and
    // finish may still have run — root creation included.
    match finished["state"].as_str() {
        Some("complete") => {}
        Some(state) if state == "failed" || state == "partial" => {
            failures.push(format!("job state {state}"));
        }
        Some(other) => {
            return Err(unproved(
                job_id,
                format!("finish answered job state '{other}'"),
            ))
        }
        None => return Err(unproved(job_id, "finish answered no job state")),
    }
    if finished["index"] == "superseded" {
        failures.push("job destination was superseded; no newer content was overwritten".into());
    }
    let receipt = serde_json::to_string(&finished)
        .map_err(|e| Error::rejected(format!("wiki cp finish: {e}")))?;
    // The receipt precedes a possible nonzero status: a closed stdout must
    // not panic the job's own verdict into success.
    crate::output::print_line(&receipt);
    if request.wait_index {
        match wait_index(channel, &root, job_id, deadline) {
            Ok(body) => {
                let receipt = serde_json::to_string(&body)
                    .map_err(|e| Error::rejected(format!("wiki cp index: {e}")))?;
                crate::output::print_line(&receipt);
            }
            Err(error) => {
                failures.push(error.to_string());
            }
        }
    }
    if failures.is_empty() {
        Ok(0)
    } else {
        // The failure report precedes the nonzero status: a closed stderr
        // must not panic it into success.
        let report = serde_json::to_string(&json!({
            "job_id": job_id,
            "failures": failures,
        }))
        .unwrap_or_else(|_| format!("wiki cp job {job_id} completed with entry failures"));
        crate::output::eprint_line(&report);
        Ok(1)
    }
}

/// CAD-2271: how a chunk, apply or finish ended without completing. Where
/// the error came from decides what it proves, not its kind: a local daemon
/// can publish a page and then answer `busy` or `rejected` when it fails to
/// record the outcome, and a lost local reply is `internal`.
enum Stop {
    /// Nothing changed: the command deadline passed before this client sent
    /// the request, or the channel proved the refusal
    /// ([`Channel::proves_unchanged`]). Read as stopped, with one next step.
    Unchanged(Error),
    /// The channel answered with an error it cannot prove changed nothing,
    /// so the step may have landed: `unknown`, reconciled by the same job.
    Unconfirmed(Error),
    /// This client stopped while preparing or checking a chunk, before this
    /// run applied the file: a local source problem (`rejected`, exit 3), or
    /// a chunk answer it could not read (`unknown`, exit 1). Not the local
    /// daemon: its refusals are [`Stop::Unconfirmed`]. There is no `From`
    /// into `Stop`: each site names its class, so a channel error cannot
    /// become `Client` through `?`.
    Client(Error),
}

/// A [`Stop::Client`] from anything this client raises itself, I/O included.
fn client_stop(error: impl Into<Error>) -> Stop {
    Stop::Client(error.into())
}

/// Send one chunk, apply or finish. A command deadline that has already
/// passed stops it before anything is sent; an error the channel returns
/// counts as [`Stop::Unchanged`] only when the channel proves it.
fn send_step(
    channel: &mut dyn Channel,
    root: &str,
    op: Value,
    deadline: Instant,
) -> std::result::Result<Value, Stop> {
    ensure_deadline(deadline).map_err(Stop::Unchanged)?;
    channel.transfer(root, op, true).map_err(|error| {
        if channel.proves_unchanged(&error) {
            Stop::Unchanged(error)
        } else {
            Stop::Unconfirmed(error)
        }
    })
}

/// A chunk that did not complete. An unchanged stop gets the plain next
/// step. A channel error, or a chunk answer this client could not read, may
/// have staged the chunk, and only the same job can tell. A local source
/// problem stopped before this run applied the file, so it makes no staging
/// claim. (A resumed `unresolved` entry may already be published by an
/// earlier run, so the message speaks only for this run.)
fn chunk_stopped(job_id: &str, rel: &str, stop: Stop) -> Error {
    let what = format!("wiki cp job {job_id} stopped on '{rel}'");
    let hedged = |error: &Error| {
        Error::unknown(format!(
            "{what}: {error} — the chunk may or may not have been staged; reconcile the same job \
             with `--resume {job_id}` before repeating anything; this attempt was not retried"
        ))
    };
    match stop {
        Stop::Unchanged(error) => job_refused(job_id, &what, error),
        Stop::Unconfirmed(error) => hedged(&error),
        Stop::Client(error) if error.kind() == "unknown" => hedged(&error),
        Stop::Client(error) => Error::rejected(format!(
            "{what}: {error} — this run did not apply this file and did not finish the job; \
             copy again without `--resume`"
        )),
    }
}

/// An apply that did not complete. It may have committed unless the stop
/// is unchanged, so it is reconciled, never redone.
fn apply_stopped(job_id: &str, rel: &str, stop: Stop) -> Error {
    match stop {
        Stop::Unchanged(error) => job_refused(
            job_id,
            &format!("wiki cp job {job_id} apply '{rel}' stopped"),
            error,
        ),
        Stop::Unconfirmed(error) | Stop::Client(error) => Error::unknown(format!(
            "wiki cp job {job_id} apply '{rel}' was not confirmed: {error} — this attempt was \
             not retried; reconcile that job with `--resume {job_id}` before repeating anything"
        )),
    }
}

/// A finish that did not complete, on the same terms as [`apply_stopped`].
fn finish_stopped(job_id: &str, stop: Stop) -> Error {
    match stop {
        Stop::Unchanged(error) => job_refused(
            job_id,
            &format!("wiki cp job {job_id} finish stopped"),
            error,
        ),
        Stop::Unconfirmed(error) | Stop::Client(error) => Error::unknown(format!(
            "wiki cp job {job_id} finish was not confirmed: {error} — reconcile the same job \
             with `--resume {job_id}` before repeating anything"
        )),
    }
}

/// CAD-2261: a chunk, apply or finish that stopped with nothing changed — a
/// board refusal, or this client stopping first, such as at the command
/// deadline — with its next step. A job the board no longer has cannot be
/// resumed; anything else is resumed with the same job.
///
/// CAD-2271: the stop keeps its kind and code. A board refusal stays
/// `rejected` with the board's code (exit 3). A pre-send stop stays `busy`
/// (exit 75), which `--resume` retries: `timeout` at the command deadline or
/// during session renewal, or `waking`, either because the board's gateway
/// answered that the board was still waking or because this copy's wake
/// budget ran out before sending.
///
/// CAD-2275: a `waking` stop gets this client's own sentence, true in both
/// cases. The wake budget's text says "retry", and a plain rerun would start
/// a new job.
fn job_refused(job_id: &str, what: &str, error: Error) -> Error {
    let message = match error.code() {
        Some("not_found") => {
            format!("{what}: {error} — that job is gone, so copy again without `--resume`")
        }
        Some("waking") => format!(
            "{what}: the board did not run the request — it was still waking, or this copy's \
             `--wake-timeout` ran out first; resume with `--resume {job_id}`, with a larger \
             `--wake-timeout`; this attempt was not retried"
        ),
        _ => format!(
            "{what}: {error} — resume with `--resume {job_id}`; this attempt was not retried"
        ),
    };
    match error.code() {
        Some(code) => Error::Structured(crate::error::Structured {
            kind: error.kind(),
            code: code.to_string(),
            message,
            revision: None,
        }),
        // Not reached: every unchanged stop carries a code. Without one,
        // nothing proves the stop, so it is reconciled.
        None => Error::unknown(message),
    }
}

/// A transfer op that was already dispatched, answered with a body this
/// client cannot trust. `transfer.rs` writes `unresolved` before `write`,
/// `mkdir` or `put_blob`, so a malformed, foreign or unproved answer leaves
/// publication possibly done. Only the same job can reconcile it:
/// `--resume <job_id>` re-reads the durable entries and publishes nothing
/// already decided.
fn unproved(job_id: &str, detail: impl std::fmt::Display) -> Error {
    Error::unknown(format!(
        "wiki cp job {job_id}: {detail} — the publication may or may not have been \
         recorded; reconcile the same job with `--resume {job_id}` before repeating anything"
    ))
}

/// A begin whose answer was lost or cannot be read. The job may or may not
/// have been admitted under the id this request named, but begin records no
/// published entry — `transfer.rs` only inserts the job and pins the
/// manifest. The explicit id is deduped against the same owner, root, digest
/// and manifest, so `--resume <id>` reconciles it; repeating the copy would
/// admit a second job.
fn begin_unproved(job_id: &str, detail: impl std::fmt::Display) -> Error {
    Error::unknown(format!(
        "wiki cp job {job_id}: {detail} — the job may or may not have been admitted, but \
         begin publishes no entry; reconcile the same job with `--resume {job_id}` (the \
         server dedupes that id against the same manifest) instead of repeating the copy"
    ))
}

/// One identity field of a transfer answer. Each proven server shape emits
/// the fields its callers require — `receipt()` the job id, root and
/// digest, `entry_value`/`record_publish` the entry id, chunk both ids, and
/// finish the job id — so an absent or non-string field is a foreign body,
/// never one to read past.
fn identity<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str)
}

/// An apply answer's job id is optional: the server's already-decided
/// `entry_value` omits it while the publish receipt carries it. A present
/// value must still name this job.
fn optional_job_id(body: &Value, job_id: &str) -> bool {
    match body.get("job_id") {
        None => true,
        Some(value) => value.as_str() == Some(job_id),
    }
}

/// Send one entry's remaining chunks. A chunk request goes through
/// [`send_step`]; anything this client finds itself (the local source, an
/// answer it cannot read) is a [`Stop::Client`].
fn send_entry(
    channel: &mut dyn Channel,
    root: &str,
    job_id: &str,
    item: &Walked,
    local_root: &Path,
    received: u64,
    deadline: Instant,
) -> std::result::Result<(), Stop> {
    if item.kind == "dir" {
        return Ok(());
    }
    if item.size == 0 {
        let body = send_step(
            channel,
            root,
            json!({
                "op": "chunk",
                "job_id": job_id,
                "root": root,
                "entry_id": entry_id(&item.rel),
                "offset": 0,
                "data_base64": "",
            }),
            deadline,
        )?;
        let want_entry = entry_id(&item.rel);
        if identity(&body, "job_id") != Some(job_id)
            || identity(&body, "entry_id") != Some(want_entry.as_str())
        {
            // Dispatched: a body that names another job or entry cannot be
            // read as this chunk's acknowledgment.
            return Err(client_stop(Error::unknown(format!(
                "chunk '{}' answered for another job or entry",
                item.rel
            ))));
        }
        if body["received"].as_u64() != Some(0) {
            // Dispatched: the stage may hold these bytes even though the
            // answer did not confirm an empty file. The caller adds the
            // same-job reconciliation.
            return Err(client_stop(Error::unknown(format!(
                "chunk '{}' did not confirm an empty file",
                item.rel
            ))));
        }
        return Ok(());
    }
    let path = if item.single_file {
        local_root.to_path_buf()
    } else {
        local_root.join(&item.rel)
    };
    // Re-check the ancestor chain, then open only through no-follow fds.
    let mut file = open_contained(&path).map_err(client_stop)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_BYTES];
    let mut hashed = 0u64;
    while hashed < received {
        let want =
            usize::try_from((received - hashed).min(CHUNK_BYTES as u64)).unwrap_or(CHUNK_BYTES);
        let n = file.read(&mut buf[..want]).map_err(client_stop)?;
        if n == 0 {
            return Err(client_stop(Error::rejected(format!(
                "source '{}' shrank during copy",
                item.rel
            ))));
        }
        hasher.update(&buf[..n]);
        hashed += n as u64;
    }
    let mut offset = received;
    while offset < item.size {
        let want =
            usize::try_from((item.size - offset).min(CHUNK_BYTES as u64)).unwrap_or(CHUNK_BYTES);
        let n = file.read(&mut buf[..want]).map_err(client_stop)?;
        if n == 0 {
            return Err(client_stop(Error::rejected(format!(
                "source '{}' shrank during copy",
                item.rel
            ))));
        }
        hasher.update(&buf[..n]);
        let data_base64 = base64::engine::general_purpose::STANDARD.encode(&buf[..n]);
        let body = send_step(
            channel,
            root,
            json!({
                "op": "chunk",
                "job_id": job_id,
                "root": root,
                "entry_id": entry_id(&item.rel),
                "offset": offset,
                "data_base64": data_base64,
            }),
            deadline,
        )?;
        // Dispatched: a reply that names another job or entry, that this
        // client cannot read, or that acknowledges other bytes than were
        // sent leaves the stage possibly ahead. Only the same job can
        // reconcile it (the caller adds that clause); `status` reports the
        // durable `received`.
        let want_entry = entry_id(&item.rel);
        if identity(&body, "job_id") != Some(job_id)
            || identity(&body, "entry_id") != Some(want_entry.as_str())
        {
            return Err(client_stop(Error::unknown(format!(
                "chunk '{}' answered for another job or entry",
                item.rel
            ))));
        }
        let want = offset + n as u64;
        let got = body["received"].as_u64().ok_or_else(|| {
            client_stop(Error::unknown(format!(
                "chunk '{}' did not confirm its received bytes",
                item.rel
            )))
        })?;
        if got != want {
            return Err(client_stop(Error::unknown(format!(
                "chunk '{}' confirmed {got} bytes where {want} were sent",
                item.rel
            ))));
        }
        offset = got;
    }
    let digest = hex_encode(hasher.finalize());
    if item.sha256.as_deref() != Some(digest.as_str()) {
        return Err(client_stop(Error::rejected(format!(
            "source '{}' changed after the manifest was pinned",
            item.rel
        ))));
    }
    Ok(())
}

fn admitted_manifest(channel: &mut dyn Channel, root: &str, job_id: &str) -> Result<Manifest> {
    let mut entries = Vec::new();
    let mut source_id: Option<String> = None;
    let mut digest: Option<String> = None;
    let mut offset = 0u64;
    loop {
        let page = channel.transfer(
            root,
            json!({
                "op": "status", "job_id": job_id, "root": root,
                "offset": offset, "limit": STATUS_PAGE,
            }),
            false,
        )?;
        if page["root"].as_str() != Some(root) || page["job_id"].as_str() != Some(job_id) {
            return Err(Error::rejected(
                "wiki cp resume status changed its job or root",
            ));
        }
        for (field, pinned) in [("source_id", &mut source_id), ("digest", &mut digest)] {
            let value = page[field]
                .as_str()
                .ok_or_else(|| Error::rejected("wiki cp resume status omitted its identity"))?;
            match pinned {
                Some(original) if original.as_str() != value => {
                    return Err(Error::rejected(
                        "wiki cp resume status changed its identity",
                    ));
                }
                None => *pinned = Some(value.to_string()),
                _ => {}
            }
        }
        let page_entries = page["entries"]
            .as_array()
            .filter(|page| page.len() <= STATUS_PAGE as usize)
            .ok_or_else(|| Error::rejected("wiki cp resume status has an invalid entry page"))?;
        for entry in page_entries {
            let admitted: ManifestEntry = serde::Deserialize::deserialize(&entry["manifest_entry"])
                .map_err(|_| {
                    Error::rejected("wiki cp resume status omitted original manifest fields")
                })?;
            if entry["entry_id"].as_str() != Some(admitted.id.as_str()) {
                return Err(Error::rejected(
                    "wiki cp resume status changed an entry identity",
                ));
            }
            entries.push(admitted);
        }
        if entries.len() > MAX_ENTRIES {
            return Err(Error::rejected(
                "wiki cp resume status exceeds the manifest bound",
            ));
        }
        match page.get("next_offset") {
            Some(Value::Null) => break,
            Some(next)
                if next.as_u64() == Some(offset + page_entries.len() as u64)
                    && !page_entries.is_empty() =>
            {
                offset += page_entries.len() as u64;
            }
            _ => {
                return Err(Error::rejected(
                    "wiki cp resume status has invalid pagination",
                ))
            }
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    let manifest = Manifest {
        version: 1,
        source_id: source_id
            .ok_or_else(|| Error::rejected("wiki cp resume source identity missing"))?,
        root: root.to_string(),
        entries,
    };
    check_manifest(&manifest)?;
    if Some(manifest_digest(&manifest)?) != digest {
        return Err(Error::rejected(
            "wiki cp resume manifest does not match its admitted digest",
        ));
    }
    Ok(manifest)
}

fn ensure_source_matches(manifest: &Manifest, walked: &[Walked]) -> Result<()> {
    if manifest.entries.len() != walked.len() {
        return Err(Error::rejected(
            "wiki cp --resume refused: the local tree does not match the admitted manifest",
        ));
    }
    for (admitted, item) in manifest.entries.iter().zip(walked) {
        if admitted.path != item.rel
            || admitted.kind != item.kind
            || admitted.size != item.size
            || admitted.sha256 != item.sha256
            || admitted.id != entry_id(&item.rel)
        {
            return Err(Error::rejected(format!(
                "wiki cp --resume refused: '{}' does not match the admitted manifest —                  if_rev was not recomputed",
                item.rel
            )));
        }
    }
    Ok(())
}

fn rev_from_read(body: &Value, path: &str) -> Result<String> {
    if body["kind"] == "dir" {
        return Ok(ABSENT.to_string());
    }
    body["rev"]
        .as_str()
        .filter(|rev| !rev.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            Error::rejected(format!(
                "wiki cp --update could not pin the current revision of '{path}'"
            ))
        })
}

fn wait_index(
    channel: &mut dyn Channel,
    root: &str,
    job_id: &str,
    deadline: Instant,
) -> Result<Value> {
    loop {
        if Instant::now() >= deadline {
            return Err(Error::rejected(format!(
                "wiki cp job {job_id} index was not covered before the command deadline"
            )));
        }
        let mut saw_entry_error = false;
        let mut offset = 0u64;
        let mut last = json!({});
        loop {
            let page = channel.transfer(
                root,
                json!({
                    "op": "status",
                    "job_id": job_id,
                    "root": root,
                    "offset": offset,
                    "limit": STATUS_PAGE,
                }),
                false,
            )?;
            if page["job_id"].as_str().is_some_and(|id| id != job_id) {
                return Err(Error::rejected(
                    "wiki cp status returned a different job — not this command's receipt",
                ));
            }
            if let Some(entries) = page["entries"].as_array() {
                for entry in entries {
                    if status_entry_failed(entry) {
                        saw_entry_error = true;
                    }
                }
            }
            last = page;
            match last["next_offset"].as_u64() {
                Some(next) if next != offset => offset = next,
                _ => break,
            }
        }
        match last["index"].as_str().unwrap_or("pending") {
            "covered" if !saw_entry_error => return Ok(last),
            "covered" => {
                return Err(Error::rejected(format!(
                    "wiki cp job {job_id} index is covered but an entry failed"
                )))
            }
            "superseded" => {
                return Err(Error::rejected(format!(
                    "wiki cp job {job_id} index is superseded"
                )))
            }
            "pending" => {}
            other => {
                return Err(Error::rejected(format!(
                    "wiki cp job {job_id} index status '{other}'"
                )))
            }
        }
        if last["state"].as_str() == Some("failed") || saw_entry_error {
            return Err(Error::rejected(format!(
                "wiki cp job {job_id} did not become index-ready"
            )));
        }
        let slice = Duration::from_millis(250);
        if deadline.saturating_duration_since(Instant::now()) <= slice {
            return Err(Error::rejected(format!(
                "wiki cp job {job_id} index was not covered before the command deadline"
            )));
        }
        std::thread::sleep(slice);
    }
}

struct EntryProgress {
    received: u64,
    decided: bool,
}

/// `pending` needs apply. `unresolved` may already have been published;
/// resuming the same job asks the server to reconcile its recorded attempt.
/// Any unrecognized outcome is refused.
fn outcome_is_decided(outcome: Option<&str>) -> Result<bool> {
    match outcome {
        Some("pending" | "unresolved") => Ok(false),
        Some("applied" | "skipped" | "conflict" | "failed") => Ok(true),
        _ => Err(Error::rejected(
            "wiki cp progress has an unknown entry outcome",
        )),
    }
}

fn status_received(
    channel: &mut dyn Channel,
    root: &str,
    job_id: &str,
) -> Result<std::collections::BTreeMap<String, EntryProgress>> {
    let mut out = std::collections::BTreeMap::new();
    let mut offset = 0u64;
    loop {
        let page = channel.transfer(
            root,
            json!({"op": "status", "job_id": job_id, "root": root, "offset": offset, "limit": STATUS_PAGE}),
            false,
        )?;
        if page["root"].as_str() != Some(root) || page["job_id"].as_str() != Some(job_id) {
            return Err(Error::rejected(
                "wiki cp progress belongs to a different job or root",
            ));
        }
        let entries = page["entries"]
            .as_array()
            .filter(|entries| entries.len() <= STATUS_PAGE as usize)
            .ok_or_else(|| Error::rejected("wiki cp progress has an invalid entry page"))?;
        for entry in entries {
            let id = entry["entry_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("wiki cp progress omitted entry identity"))?;
            let received = entry["received"]
                .as_u64()
                .ok_or_else(|| Error::rejected("wiki cp progress omitted acknowledged bytes"))?;
            let decided = outcome_is_decided(entry["outcome"].as_str())?;
            if out
                .insert(id.to_string(), EntryProgress { received, decided })
                .is_some()
                || out.len() > MAX_ENTRIES
            {
                return Err(Error::rejected(
                    "wiki cp progress repeats or exceeds its admitted entries",
                ));
            }
        }
        match page.get("next_offset") {
            Some(Value::Null) => break,
            Some(next)
                if next.as_u64() == Some(offset + entries.len() as u64) && !entries.is_empty() =>
            {
                offset += entries.len() as u64;
            }
            _ => return Err(Error::rejected("wiki cp progress has invalid pagination")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
