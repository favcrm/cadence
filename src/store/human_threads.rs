//! CAD-1412: human DMs and human/mixed groups over the existing Threads
//! transcript (`topics` / `topic_posts`).
//!
//! A human is identified by the verified `(issuer, organization, subject)`
//! tuple, never by a handle or an agent alias. Each room is one topic of
//! type `human_room`; membership, history cutoffs and read markers live in
//! the tables below. Room membership never starts an agent turn: posts here
//! write transcript rows only, with no queue intent and no provider effect.
//!
//! Every entrypoint takes a [`VerifiedHuman`] that the caller must have
//! built from a server-verified principal. Each one re-checks the actor's
//! organization and active membership inside the same write transaction.
//!
//! Schema v44 DDL lives in [`SCHEMA_V44`], applied by the v44 migration in
//! `store/schema.rs` (v41-v43 are the CAD-1380 assistant migrations).

use rusqlite::params;
use sha2::{Digest, Sha256};

use super::topics::{post_id, TopicPost};
use super::{now, Store, StoreConn};
use crate::error::{Error, Result};

mod notifications;
mod posts;

pub use notifications::{
    quiet_now, NotificationGroup, NotificationPrefs, PushDevice, PushIntent, QuietHours,
    LEASE_SECS_F64, PUSH_BACKOFF_BASE_SECS, PUSH_CONSENT_SECS, PUSH_INTENT_TTL_SECS,
    PUSH_MAX_ATTEMPTS,
};

/// Topic type every human room uses; the room id is the topic source.
pub const ROOM_TOPIC_TYPE: &str = "human_room";

/// Room kinds: a fixed pair, or a purpose group of humans only or of humans
/// plus agents.
pub const KIND_DM: &str = "dm";
pub const KIND_HUMAN_GROUP: &str = "human_group";
pub const KIND_MIXED_GROUP: &str = "mixed_group";

/// The DDL for schema v44. Every object is `IF NOT EXISTS`.
pub const SCHEMA_V44: &str = "CREATE TABLE IF NOT EXISTS human_principals(
        id TEXT PRIMARY KEY,
        org TEXT NOT NULL,
        issuer TEXT NOT NULL,
        subject TEXT NOT NULL,
        name TEXT NOT NULL,
        seen REAL NOT NULL,
        UNIQUE(issuer, org, subject));
     CREATE TABLE IF NOT EXISTS human_rooms(
        id TEXT PRIMARY KEY,
        topic_id TEXT NOT NULL UNIQUE REFERENCES topics(id),
        org TEXT NOT NULL,
        kind TEXT NOT NULL CHECK(kind IN ('dm','human_group','mixed_group')),
        pair TEXT UNIQUE,
        title TEXT NOT NULL,
        creator TEXT NOT NULL REFERENCES human_principals(id),
        created REAL NOT NULL);
     CREATE TABLE IF NOT EXISTS human_room_members(
        room TEXT NOT NULL REFERENCES human_rooms(id),
        kind TEXT NOT NULL CHECK(kind IN ('human','agent')),
        member TEXT NOT NULL,
        cutoff INTEGER NOT NULL,
        added REAL NOT NULL,
        removed REAL,
        PRIMARY KEY(room, member));
     CREATE TABLE IF NOT EXISTS human_read_markers(
        room TEXT NOT NULL REFERENCES human_rooms(id),
        human TEXT NOT NULL REFERENCES human_principals(id),
        seq INTEGER NOT NULL,
        PRIMARY KEY(room, human));";

/// The DDL for schema v47 (CAD-1423): per-human notification preferences,
/// device push consents, and private opaque notification intents. Every
/// object is `IF NOT EXISTS`. Intents carry opaque ids only, never message
/// text, and are written in the same transaction as the post they describe.
pub const SCHEMA_V45: &str = "CREATE TABLE IF NOT EXISTS human_notification_prefs(
        human TEXT PRIMARY KEY REFERENCES human_principals(id),
        dm INTEGER NOT NULL DEFAULT 1,
        mention INTEGER NOT NULL DEFAULT 1,
        sound INTEGER NOT NULL DEFAULT 0,
        preview INTEGER NOT NULL DEFAULT 0,
        quiet TEXT NOT NULL DEFAULT 'off' CHECK(quiet IN ('off','22-08')),
        zone TEXT NOT NULL DEFAULT 'UTC',
        updated REAL NOT NULL);
     CREATE TABLE IF NOT EXISTS human_notification_reads(
        room TEXT NOT NULL REFERENCES human_rooms(id),
        human TEXT NOT NULL REFERENCES human_principals(id),
        seq INTEGER NOT NULL,
        PRIMARY KEY(room, human));
     CREATE TABLE IF NOT EXISTS human_room_mutes(
        room TEXT NOT NULL REFERENCES human_rooms(id),
        human TEXT NOT NULL REFERENCES human_principals(id),
        muted REAL NOT NULL,
        PRIMARY KEY(room, human));
     CREATE TABLE IF NOT EXISTS human_push_devices(
        id TEXT PRIMARY KEY,
        org TEXT NOT NULL,
        issuer TEXT NOT NULL,
        subject TEXT NOT NULL,
        human TEXT NOT NULL REFERENCES human_principals(id),
        endpoint TEXT NOT NULL UNIQUE,
        p256dh TEXT NOT NULL,
        auth TEXT NOT NULL,
        session TEXT NOT NULL,
        enrolled REAL NOT NULL,
        expires REAL NOT NULL,
        revoked REAL);
     CREATE TABLE IF NOT EXISTS human_push_deliveries(
        intent INTEGER NOT NULL REFERENCES human_notification_intents(id),
        device TEXT NOT NULL REFERENCES human_push_devices(id),
        state TEXT NOT NULL CHECK(state IN ('pending','accepted','failed','suppressed')),
        attempts INTEGER NOT NULL DEFAULT 0,
        next_at REAL NOT NULL DEFAULT 0,
        lease TEXT,
        lease_until REAL NOT NULL DEFAULT 0,
        PRIMARY KEY(intent, device));
     CREATE TABLE IF NOT EXISTS human_push_presence(
        device TEXT NOT NULL REFERENCES human_push_devices(id),
        tab TEXT NOT NULL,
        room TEXT NOT NULL,
        expires REAL NOT NULL,
        PRIMARY KEY(device, tab));
     CREATE TABLE IF NOT EXISTS human_notification_intents(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        room TEXT NOT NULL REFERENCES human_rooms(id),
        post TEXT NOT NULL,
        seq INTEGER NOT NULL,
        recipient TEXT NOT NULL REFERENCES human_principals(id),
        reason TEXT NOT NULL CHECK(reason IN ('dm','mention','group')),
        attempts INTEGER NOT NULL DEFAULT 0,
        created REAL NOT NULL,
        UNIQUE(post, recipient));";

/// Schema v71 (CAD-2711): channel Human-Turn Brake state, multi-agent
/// `@mention` request bindings, post mention outcomes/silent metadata, and
/// membership audit events.
pub const SCHEMA_V71: &str = "CREATE TABLE IF NOT EXISTS human_room_state(
        room TEXT PRIMARY KEY REFERENCES human_rooms(id),
        agent_chain_count INTEGER NOT NULL DEFAULT 0,
        agent_chain_limit INTEGER NOT NULL DEFAULT 2,
        updated REAL NOT NULL);
     CREATE TABLE IF NOT EXISTS human_room_post_requests(
        post_id TEXT NOT NULL,
        agent_uid TEXT NOT NULL,
        message_id TEXT NOT NULL UNIQUE,
        origin_actor TEXT NOT NULL,
        authority_mode TEXT NOT NULL,
        created REAL NOT NULL,
        PRIMARY KEY(post_id, agent_uid));
     CREATE TABLE IF NOT EXISTS human_room_post_meta(
        post_id TEXT PRIMARY KEY,
        silent INTEGER NOT NULL DEFAULT 0,
        outcomes_json TEXT NOT NULL DEFAULT '[]');
     CREATE TABLE IF NOT EXISTS human_room_events(
        id TEXT PRIMARY KEY,
        room TEXT NOT NULL REFERENCES human_rooms(id),
        after_seq INTEGER NOT NULL,
        text TEXT NOT NULL,
        created REAL NOT NULL);
     CREATE INDEX IF NOT EXISTS idx_human_room_events_room
        ON human_room_events(room, after_seq, created);";

/// One cutoff-bounded channel membership/moderation audit event.
#[derive(Debug, Clone, PartialEq)]
pub struct HumanRoomAuditEvent {
    pub id: String,
    pub text: String,
    pub created: f64,
}

/// Provenance and originating channel topic binding for a running `@mention` agent turn.
#[derive(Debug, Clone, PartialEq)]
pub struct RunningChannelTurn {
    pub origin_actor: String,
    pub authority_mode: String,
    pub topic_id: Option<String>,
}

/// Server-derived channel/ticket `@mention` provenance bound atomically inside the enqueue tx.
#[derive(Debug, Clone, Copy)]
pub struct ChannelPostRequestBinding<'a> {
    pub post_id: &'a str,
    pub agent_uid: &'a str,
    pub origin_actor: &'a str,
    pub authority_mode: &'a str,
    pub bind_primary_topic_post: bool,
}

/// Stored mention outcomes and silent mode for a channel post.
#[derive(Debug, Clone, Default)]
pub struct HumanPostMeta {
    pub silent: bool,
    pub outcomes: Vec<super::mentions::MentionOutcome>,
}

/// Receipt returned when an agent publishes a reply into a channel.
#[derive(Debug, Clone)]
pub struct HumanAgentPostReceipt {
    pub post: TopicPost,
    pub fresh: bool,
    pub room: String,
    pub chain_count: i64,
    pub chain_limit: i64,
}

/// A human principal the caller has already verified. Only server-side
/// verification may construct it; raw request fields are not a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedHuman {
    pub id: String,
    pub org: String,
    issuer: String,
    subject: String,
    /// Presentation label only; never an authority input. Falls back to the
    /// verified subject when the directory has no name.
    pub name: String,
}

impl VerifiedHuman {
    /// Derive the stable principal id from the verified tuple. Refuses an
    /// empty field or one containing a newline (the tuple's separator).
    pub fn verified(issuer: &str, org: &str, subject: &str) -> Result<Self> {
        Self::with_name(issuer, org, subject, subject)
    }

    /// As [`Self::verified`], with a trusted presentation name.
    pub fn with_name(issuer: &str, org: &str, subject: &str, name: &str) -> Result<Self> {
        for field in [issuer, org, subject] {
            if field.is_empty() || field.contains('\n') {
                return Err(Error::rejected("human identity fields must be non-empty"));
            }
        }
        let digest = Sha256::digest(format!("{issuer}\n{org}\n{subject}").as_bytes());
        let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            id: format!("human-{hex}"),
            org: org.to_string(),
            issuer: issuer.to_string(),
            subject: subject.to_string(),
            name: if name.trim().is_empty() {
                subject.to_string()
            } else {
                name.to_string()
            },
        })
    }
}

/// Read-only room summary for the room list (authorized rooms only).
#[derive(Debug, Clone, PartialEq)]
pub struct HumanRoomSummary {
    pub id: String,
    pub topic: String,
    pub kind: String,
    pub title: String,
    pub creator: String,
    pub created: f64,
    pub unread: i64,
}

/// Row shape of the room list query (internal).
struct RoomListRow {
    id: String,
    topic: String,
    kind: String,
    title: String,
    creator: String,
    created: f64,
    cutoff: i64,
    marker: i64,
}

/// One active room member. `kind` is `human` or `agent`; `id` is the verified
/// human id or the agent's durable uid; `label` is presentation only.
#[derive(Debug, Clone, PartialEq)]
pub struct HumanRoomMember {
    pub kind: String,
    pub id: String,
    pub label: Option<String>,
}

/// One initial member of a new group: a verified human id, or an agent alias
/// that resolves to the agent's current durable uid at write time.
#[derive(Debug, Clone)]
pub enum RoomMember {
    Human(String),
    Agent(String),
}

/// The stable room id for a topic-scoped room, keyed by the creation
/// request so a retry names the same room.
fn room_id(org: &str, key: &str) -> String {
    let digest = Sha256::digest(format!("room|{org}|{key}").as_bytes());
    let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!("room-{hex}")
}

/// Room row needed by every guard.
struct Room {
    org: String,
    kind: String,
    creator: String,
    topic: String,
    created: u64,
}

fn room_in(conn: &impl StoreConn, room: &str) -> Result<Option<Room>> {
    Ok(conn.query_opt(
        "SELECT org,kind,creator,topic_id,created FROM human_rooms WHERE id=?",
        [room],
        |r| {
            Ok(Room {
                org: r.get(0)?,
                kind: r.get(1)?,
                creator: r.get(2)?,
                topic: r.get(3)?,
                created: r.get::<_, f64>(4)?.to_bits(),
            })
        },
    )?)
}

/// The room row for an actor who may read it: same organization, active
/// membership. Anything else is refused with one message, so a caller
/// cannot tell an outsider from a removed member.
fn readable_room(conn: &impl StoreConn, actor: &VerifiedHuman, room: &str) -> Result<Room> {
    let row = room_in(conn, room)?
        .filter(|r| r.org == actor.org)
        .ok_or_else(|| Error::rejected("Room not found"))?;
    let active: Option<i64> = conn.query_opt(
        "SELECT 1 FROM human_room_members
          WHERE room=? AND kind='human' AND member=? AND removed IS NULL",
        params![room, actor.id],
        |r| r.get(0),
    )?;
    if active.is_none() {
        return Err(Error::rejected("Room not found"));
    }
    Ok(row)
}

/// The room incarnation and the member's current join boundary. Both are
/// checked in the same transaction as a scoped history read or marker write.
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct HumanRoomCursorScope {
    pub(crate) topic: String,
    pub(crate) created: u64,
    pub(crate) cutoff: i64,
}

impl HumanRoomCursorScope {
    pub fn topic(&self) -> &str {
        &self.topic
    }
    pub fn created(&self) -> u64 {
        self.created
    }
    pub fn cutoff(&self) -> i64 {
        self.cutoff
    }
}

fn human_room_cursor_scope_in(
    conn: &impl StoreConn,
    actor: &VerifiedHuman,
    room: &str,
) -> Result<HumanRoomCursorScope> {
    let row = readable_room(conn, actor, room)?;
    let cutoff = conn.query_row(
        "SELECT cutoff FROM human_room_members WHERE room=? AND kind='human' AND member=? AND removed IS NULL",
        params![room, actor.id],
        |r| r.get(0),
    )?;
    Ok(HumanRoomCursorScope {
        topic: row.topic,
        created: row.created,
        cutoff,
    })
}

/// Refuse unless the actor is an active member and either the channel creator
/// or the workspace owner (`self_role == "owner"` from live roster).
fn manager_room(
    conn: &impl StoreConn,
    actor: &VerifiedHuman,
    is_owner: bool,
    room: &str,
) -> Result<Room> {
    let row = readable_room(conn, actor, room)?;
    if row.creator != actor.id && !is_owner {
        return Err(Error::invalid(
            "not_room_manager",
            "Only the channel creator or workspace owner can manage members",
        ));
    }
    Ok(row)
}

fn max_seq(conn: &impl StoreConn, topic: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(seq),0) FROM topic_posts WHERE topic_id=?",
        [topic],
        |r| r.get(0),
    )?)
}

/// Resolve an agent alias to its active durable uid, refusing `master`,
/// personal assistants, reviewers, and inbox rows.
fn shareable_agent_uid_by_alias_in(conn: &impl StoreConn, alias: &str) -> Result<String> {
    if alias.eq_ignore_ascii_case("master") {
        return Err(Error::invalid(
            "personal_assistant_excluded",
            "Personal assistants cannot be added to shared channels",
        ));
    }
    let is_assistant: Option<i64> =
        conn.query_opt("SELECT 1 FROM assistants WHERE alias=?", [alias], |r| {
            r.get(0)
        })?;
    if is_assistant.is_some() {
        return Err(Error::invalid(
            "personal_assistant_excluded",
            "Personal assistants cannot be added to shared channels",
        ));
    }
    struct AgentShareabilityRow {
        uid: String,
        archived_at: Option<f64>,
        role: Option<String>,
        provider: Option<String>,
        endpoint_kind: Option<String>,
    }
    let row = conn.query_opt(
        "SELECT uid, archived_at, role, provider, endpoint_kind FROM agents WHERE alias=?",
        [alias],
        |r| {
            Ok(AgentShareabilityRow {
                uid: r.get(0)?,
                archived_at: r.get(1)?,
                role: r.get(2)?,
                provider: r.get(3)?,
                endpoint_kind: r.get(4)?,
            })
        },
    )?;
    match row {
        Some(AgentShareabilityRow {
            uid,
            archived_at: None,
            role,
            provider,
            endpoint_kind,
        }) => {
            let non_shareable = role
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("reviewer"))
                || provider
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case("inbox"))
                || endpoint_kind
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case("inbox"));
            if non_shareable {
                return Err(Error::invalid(
                    "agent_not_shareable",
                    "This agent cannot be added to shared channels",
                ));
            }
            Ok(uid)
        }
        _ => Err(Error::rejected("Agent not found")),
    }
}

fn record_room_event_in(
    conn: &impl StoreConn,
    room: &str,
    after_seq: i64,
    text: &str,
    at: f64,
) -> Result<()> {
    let id = format!("ev-{}", uuid::Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO human_room_events(id,room,after_seq,text,created) VALUES(?,?,?,?,?)",
        params![id, room, after_seq, text, at],
    )?;
    Ok(())
}

fn reset_chain_in(conn: &impl StoreConn, room: &str, at: f64) -> Result<()> {
    conn.execute(
        "INSERT INTO human_room_state(room,agent_chain_count,agent_chain_limit,updated)
         VALUES(?,0,?,?)
         ON CONFLICT(room) DO UPDATE SET agent_chain_count=0, updated=excluded.updated",
        params![room, super::mentions::AGENT_CHAIN_LIMIT, at],
    )?;
    Ok(())
}

/// The history cutoff of an active agent member of the topic's room in `org`.
/// Anything else (no room, another org, not a member, removed) is one refusal.
fn agent_cutoff_in(conn: &impl StoreConn, org: &str, agent_uid: &str, topic: &str) -> Result<i64> {
    conn.query_opt(
        "SELECT m.cutoff FROM human_room_members m JOIN human_rooms r ON r.id=m.room
          WHERE r.topic_id=? AND r.org=? AND m.kind='agent' AND m.member=? AND m.removed IS NULL",
        params![topic, org, agent_uid],
        |r| r.get(0),
    )?
    .ok_or_else(|| Error::rejected("Room not found"))
}

/// The current alias of a live agent uid.
fn agent_alias_in(conn: &impl StoreConn, agent_uid: &str) -> Result<String> {
    conn.query_opt("SELECT alias FROM agents WHERE uid=?", [agent_uid], |r| {
        r.get(0)
    })?
    .ok_or_else(|| Error::rejected("Agent not found"))
}

/// Write one transcript post under `client_id`, or return the stored one when
/// the same id and body come from the same sender. No queue, no turn.
/// Quiet posts (`silent || starts_with_note(body)`) skip `notification_intents`.
fn insert_post(
    conn: &impl StoreConn,
    topic: &str,
    client_id: &str,
    sender_uid: &str,
    sender: &str,
    body: &str,
    silent: bool,
) -> Result<(TopicPost, bool)> {
    let post = post_id(topic, client_id);
    let requested_silent = silent || super::mentions::starts_with_note(body);
    if let Some(existing) = Store::human_post_in(conn, &post)? {
        let meta_silent = conn.query_opt(
            "SELECT silent FROM human_room_post_meta WHERE post_id=?",
            [existing.id.as_str()],
            |r| r.get::<_, i64>(0).map(|v| v != 0),
        )?;
        if existing.body != body
            || existing.sender_uid.as_deref() != Some(sender_uid)
            || meta_silent.is_some_and(|s| s != requested_silent)
        {
            return Err(Error::rejected(
                "Post id was already used with different content",
            ));
        }
        return Ok((existing, false));
    }
    conn.execute(
        "INSERT INTO topic_posts(id,topic_id,sender_uid,sender,body,created)
         VALUES(?,?,?,?,?,?)",
        params![post, topic, sender_uid, sender, body, now()],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO human_room_post_meta(post_id,silent,outcomes_json)
         VALUES(?,?,'')",
        params![post, i64::from(requested_silent)],
    )?;
    let saved =
        Store::human_post_in(conn, &post)?.ok_or_else(|| Error::internal("posted row missing"))?;
    // CAD-1423: the one fresh-commit point for human and agent replies. The
    // intent names the real sender uid, so no caller fabricates a human.
    // CAD-2711: silent notes (`/note` or explicit `silent: true`) record in
    // transcript only without generating bell or push intents.
    if !requested_silent {
        notification_intents(conn, topic, sender_uid, &saved)?;
    }
    Ok((saved, true))
}

/// A human's post in a room the actor may read, under their verified name.
fn write_human_post(
    conn: &impl StoreConn,
    actor: &VerifiedHuman,
    topic: &str,
    client_id: &str,
    body: &str,
    silent: bool,
) -> Result<(TopicPost, bool)> {
    let sender = principal_name(conn, &actor.org, &actor.id)?.unwrap_or_else(|| actor.name.clone());
    insert_post(conn, topic, client_id, &actor.id, &sender, body, silent)
}

/// Queue one private notification intent per current human recipient of a
/// freshly committed post, in the same transaction. Recipients are active
/// humans after their history cutoff, excluding the sender. The intent holds
/// opaque ids and a reason only, never the message text. Agent members get no
/// intent, so a notification never wakes an agent.
fn notification_intents(
    conn: &impl StoreConn,
    topic: &str,
    sender_uid: &str,
    post: &TopicPost,
) -> Result<()> {
    let room = conn.query_opt(
        "SELECT id,kind FROM human_rooms WHERE topic_id=?",
        [topic],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )?;
    let Some((room, kind)) = room else {
        return Ok(());
    };
    let recipients: Vec<(String, String)> = conn.query_vec(
        "SELECT m.member, COALESCE(p.name,'')
           FROM human_room_members m
           JOIN human_principals p ON p.id=m.member
          WHERE m.room=? AND m.kind='human' AND m.removed IS NULL
            AND m.member<>? AND m.cutoff<?",
        params![room, sender_uid, post.seq],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let active_agent_aliases: Vec<String> = conn.query_vec(
        "SELECT a.alias FROM human_room_members m
           JOIN agents a ON a.uid=m.member
          WHERE m.room=? AND m.kind='agent' AND m.removed IS NULL AND a.archived_at IS NULL",
        [&room],
        |r| r.get(0),
    )?;
    let parsed = super::mentions::parse_mentions(&post.body, false);
    let non_agent_handles: Vec<&str> = parsed
        .handles
        .iter()
        .map(String::as_str)
        .filter(|h| {
            !active_agent_aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(h))
        })
        .collect();
    let mentions_by_name = |name: &str| {
        !name.is_empty()
            && ((post.body.contains(&format!("@{name}"))
                && !active_agent_aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(name)))
                || non_agent_handles
                    .iter()
                    .any(|h| super::mentions::human_handle_matches(name, h)))
    };
    for (recipient, name) in recipients {
        let reason = if kind == KIND_DM {
            "dm"
        } else if mentions_by_name(&name) {
            "mention"
        } else {
            "group"
        };
        conn.execute(
            "INSERT OR IGNORE INTO human_notification_intents(room,post,seq,recipient,reason,created)
             VALUES(?,?,?,?,?,?)",
            params![room, post.id, post.seq, recipient, reason, now()],
        )?;
    }
    Ok(())
}

/// The newest `limit` rows of `topic` after `cutoff` and below `upper`, ascending.
fn page_rows(
    conn: &impl StoreConn,
    topic: &str,
    cutoff: i64,
    upper: i64,
    limit: i64,
) -> Result<Vec<TopicPost>> {
    let mut rows: Vec<TopicPost> = conn.query_vec(
        "SELECT seq,id,sender_uid,sender,body,created FROM topic_posts
          WHERE topic_id=? AND seq>? AND seq<? ORDER BY seq DESC LIMIT ?",
        params![topic, cutoff, upper, limit.clamp(1, 200)],
        |r| {
            Ok(TopicPost {
                seq: r.get(0)?,
                id: r.get(1)?,
                sender_uid: r.get(2)?,
                sender: r.get(3)?,
                body: r.get(4)?,
                created: r.get(5)?,
            })
        },
    )?;
    rows.reverse();
    Ok(rows)
}

/// Record the verified principal once. An existing non-empty display name is
/// kept; the actor's own name is only a fallback for a first sight.
fn upsert_principal(conn: &impl StoreConn, actor: &VerifiedHuman) -> Result<()> {
    conn.execute(
        "INSERT INTO human_principals(id,org,issuer,subject,name,seen)
         VALUES(?,?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET seen=excluded.seen",
        params![
            actor.id,
            actor.org,
            actor.issuer,
            actor.subject,
            actor.name,
            now()
        ],
    )?;
    Ok(())
}

/// The display label stored for a principal, if it is in the org.
fn principal_name(conn: &impl StoreConn, org: &str, human: &str) -> Result<Option<String>> {
    Ok(conn.query_opt(
        "SELECT name FROM human_principals WHERE id=? AND org=?",
        params![human, org],
        |r| r.get(0),
    )?)
}

/// Presentation title for a room stored without one: the active members'
/// existing labels (human names, current agent aliases) excluding the viewer.
/// A member without a live label is skipped, never shown by uid.
fn presentation_title(
    conn: &impl StoreConn,
    room: &str,
    kind: &str,
    viewer: &str,
) -> Result<String> {
    let labels: Vec<Option<String>> = conn.query_vec(
        "SELECT COALESCE(p.name, a.alias)
           FROM human_room_members m
           LEFT JOIN human_principals p ON m.kind='human' AND p.id=m.member
           LEFT JOIN agents a ON m.kind='agent' AND a.uid=m.member
          WHERE m.room=? AND m.removed IS NULL AND m.member<>?
          ORDER BY m.added, m.member",
        params![room, viewer],
        |r| r.get(0),
    )?;
    let names: Vec<String> = labels
        .into_iter()
        .flatten()
        .filter(|n| !n.is_empty())
        .collect();
    Ok(match (kind, names.is_empty()) {
        (_, false) => names.join(", "),
        (KIND_DM, true) => "Direct message".into(),
        (_, true) => "Group".into(),
    })
}

impl Store {
    /// Open the durable DM between `actor` and `peer`, or return the
    /// existing one. `(room id, created)`. The pair is keyed by the sorted
    /// principal ids inside one org; a removed or missing member is never
    /// re-added here.
    pub fn human_dm_open(&self, actor: &VerifiedHuman, peer: &str) -> Result<(String, bool)> {
        if peer == actor.id {
            return Err(Error::rejected("A DM needs two different people"));
        }
        self.write_tx(|conn| {
            upsert_principal(conn, actor)?;
            let peer_org: Option<String> =
                conn.query_opt("SELECT org FROM human_principals WHERE id=?", [peer], |r| {
                    r.get(0)
                })?;
            if peer_org.as_deref() != Some(actor.org.as_str()) {
                return Err(Error::rejected("Peer is not a member of this organization"));
            }
            let (a, b) = if actor.id.as_str() <= peer {
                (actor.id.as_str(), peer)
            } else {
                (peer, actor.id.as_str())
            };
            let pair = format!("{}|{a}|{b}", actor.org);
            if let Some(existing) = conn.query_opt(
                "SELECT id FROM human_rooms WHERE pair=?",
                [pair.as_str()],
                |r| r.get::<_, String>(0),
            )? {
                return Ok((existing, false));
            }
            let id = room_id(&actor.org, &pair);
            let topic = super::topics::topic_id(ROOM_TOPIC_TYPE, &id);
            let at = now();
            conn.execute(
                "INSERT INTO topics(id,type,source,created) VALUES(?,?,?,?)",
                params![topic, ROOM_TOPIC_TYPE, id, at],
            )?;
            conn.execute(
                "INSERT INTO human_rooms(id,topic_id,org,kind,pair,title,creator,created)
                 VALUES(?,?,?,?,?,'',?,?)",
                params![id, topic, actor.org, KIND_DM, pair, actor.id, at],
            )?;
            for human in [a, b] {
                conn.execute(
                    "INSERT INTO human_room_members(room,kind,member,cutoff,added)
                     VALUES(?,'human',?,0,?)",
                    params![id, human, at],
                )?;
            }
            // No daemon-stream event: a legacy `topic_changed` would hand
            // room ids and post ids to every legacy subscriber. Clients
            // poll the authorized room list instead (CAD-1412).
            Ok((id, true))
        })
    }

    /// Create a purpose group. `human_group` takes humans only; a
    /// `mixed_group` needs at least one agent. The creator is its first
    /// human member. The group starts with no history: nothing from any
    /// other room is copied in.
    pub fn human_group_create(
        &self,
        actor: &VerifiedHuman,
        kind: &str,
        title: &str,
        key: &str,
        members: &[RoomMember],
    ) -> Result<String> {
        if kind != KIND_HUMAN_GROUP && kind != KIND_MIXED_GROUP {
            return Err(Error::rejected(
                "Group kind must be human_group or mixed_group",
            ));
        }
        let agents = members
            .iter()
            .filter(|m| matches!(m, RoomMember::Agent(_)))
            .count();
        if (kind == KIND_MIXED_GROUP) != (agents > 0) {
            return Err(Error::rejected(
                "Mixed groups need agents; human groups take none",
            ));
        }
        if title.trim().is_empty() || title.len() > 200 {
            return Err(Error::rejected("Group title must be 1-200 bytes"));
        }
        self.write_tx(|conn| {
            upsert_principal(conn, actor)?;
            let id = room_id(&actor.org, &format!("group|{}|{key}", actor.id));
            if room_in(conn, &id)?.is_some() {
                readable_room(conn, actor, &id)?;
                return Ok(id);
            }
            let topic = super::topics::topic_id(ROOM_TOPIC_TYPE, &id);
            let at = now();
            conn.execute(
                "INSERT INTO topics(id,type,source,created) VALUES(?,?,?,?)",
                params![topic, ROOM_TOPIC_TYPE, id, at],
            )?;
            conn.execute(
                "INSERT INTO human_rooms(id,topic_id,org,kind,pair,title,creator,created)
                 VALUES(?,?,?,?,NULL,?,?,?)",
                params![id, topic, actor.org, kind, title, actor.id, at],
            )?;
            conn.execute(
                "INSERT INTO human_room_members(room,kind,member,cutoff,added)
                 VALUES(?,'human',?,0,?)",
                params![id, actor.id, at],
            )?;
            let mut seen_agents = std::collections::HashSet::new();
            for member in members {
                match member {
                    RoomMember::Human(human) => {
                        let _ = Self::human_member_in(conn, &actor.org, &id, human, at)?;
                    }
                    RoomMember::Agent(alias) => {
                        let uid = shareable_agent_uid_by_alias_in(conn, alias)?;
                        if seen_agents.insert(uid.clone()) {
                            conn.execute(
                                "INSERT INTO human_room_members(room,kind,member,cutoff,added)
                                 VALUES(?,'agent',?,0,?)",
                                params![id, uid, at],
                            )?;
                        }
                    }
                }
            }
            Ok(id)
        })
    }

    /// Add a human to a group (creator or workspace owner). A rejoin after
    /// removal gets a new cutoff, so it never reveals history from before the
    /// removal.
    pub fn human_group_add_human(
        &self,
        actor: &VerifiedHuman,
        is_owner: bool,
        room: &str,
        human: &str,
    ) -> Result<()> {
        self.write_tx(|conn| {
            let row = manager_room(conn, actor, is_owner, room)?;
            if row.kind == KIND_DM {
                return Err(Error::rejected("A DM has a fixed pair of members"));
            }
            let at = now();
            let inserted = Self::human_member_in(conn, &actor.org, room, human, at)?;
            if inserted {
                let actor_label = principal_name(conn, &actor.org, &actor.id)?
                    .unwrap_or_else(|| actor.name.clone());
                let member_label =
                    principal_name(conn, &actor.org, human)?.unwrap_or_else(|| human.to_string());
                let cutoff = max_seq(conn, &row.topic)?;
                record_room_event_in(
                    conn,
                    room,
                    cutoff,
                    &format!("{actor_label} added {member_label} to the channel"),
                    at,
                )?;
            }
            Ok(())
        })
    }

    fn human_member_in(
        conn: &impl StoreConn,
        org: &str,
        room: &str,
        human: &str,
        at: f64,
    ) -> Result<bool> {
        let peer_org: Option<String> = conn.query_opt(
            "SELECT org FROM human_principals WHERE id=?",
            [human],
            |r| r.get(0),
        )?;
        if peer_org.as_deref() != Some(org) {
            return Err(Error::rejected("Member is not in this organization"));
        }
        let topic = room_in(conn, room)?
            .map(|r| r.topic)
            .ok_or_else(|| Error::rejected("Room not found"))?;
        let cutoff = max_seq(conn, &topic)?;
        let changed = conn.execute(
            "INSERT INTO human_room_members(room,kind,member,cutoff,added)
             VALUES(?,'human',?,?,?)
             ON CONFLICT(room,member) DO UPDATE
               SET removed=NULL, cutoff=excluded.cutoff, added=excluded.added
               WHERE human_room_members.removed IS NOT NULL",
            params![room, human, cutoff, at],
        )?;
        Ok(changed > 0)
    }

    /// Add a shared agent to a group by alias (creator or workspace owner),
    /// upgrading `human_group` -> `mixed_group` automatically. Personal
    /// assistants and DMs are refused.
    pub fn human_group_add_agent(
        &self,
        actor: &VerifiedHuman,
        is_owner: bool,
        room: &str,
        alias: &str,
    ) -> Result<()> {
        self.write_tx(|conn| {
            let row = manager_room(conn, actor, is_owner, room)?;
            if row.kind == KIND_DM {
                return Err(Error::invalid(
                    "dm_agents_refused",
                    "Shared agents cannot be added to 1:1 direct messages",
                ));
            }
            let uid = shareable_agent_uid_by_alias_in(conn, alias)?;
            if row.kind == KIND_HUMAN_GROUP {
                conn.execute(
                    "UPDATE human_rooms SET kind=? WHERE id=? AND kind=?",
                    params![KIND_MIXED_GROUP, room, KIND_HUMAN_GROUP],
                )?;
            }
            let cutoff = max_seq(conn, &row.topic)?;
            let at = now();
            let changed = conn.execute(
                "INSERT INTO human_room_members(room,kind,member,cutoff,added)
                 VALUES(?,'agent',?,?,?)
                 ON CONFLICT(room,member) DO UPDATE
                   SET removed=NULL, cutoff=excluded.cutoff, added=excluded.added
                   WHERE human_room_members.removed IS NOT NULL",
                params![room, uid, cutoff, at],
            )?;
            if changed > 0 {
                let actor_label = principal_name(conn, &actor.org, &actor.id)?
                    .unwrap_or_else(|| actor.name.clone());
                record_room_event_in(
                    conn,
                    room,
                    cutoff,
                    &format!("{actor_label} added @{alias} to the channel"),
                    at,
                )?;
            }
            Ok(())
        })
    }

    /// Remove a member from a group (creator or workspace owner). The row and
    /// history stay; the removed human is refused everywhere in this room.
    /// The creator cannot remove themselves and a DM has no removals.
    pub fn human_group_remove(
        &self,
        actor: &VerifiedHuman,
        is_owner: bool,
        room: &str,
        kind: &str,
        member: &str,
    ) -> Result<()> {
        self.write_tx(|conn| {
            let row = manager_room(conn, actor, is_owner, room)?;
            if row.kind == KIND_DM {
                return Err(Error::rejected("A DM has a fixed pair of members"));
            }
            if kind == "human" && member == row.creator {
                return Err(Error::rejected("The creator cannot remove themselves"));
            }
            let member_label = match kind {
                "human" => {
                    principal_name(conn, &actor.org, member)?.unwrap_or_else(|| member.to_string())
                }
                "agent" => conn
                    .query_opt("SELECT alias FROM agents WHERE uid=?", [member], |r| {
                        r.get::<_, String>(0)
                    })?
                    .map(|alias| format!("@{alias}"))
                    .unwrap_or_else(|| member.to_string()),
                _ => member.to_string(),
            };
            let at = now();
            let changed = conn.execute(
                "UPDATE human_room_members SET removed=?
                  WHERE room=? AND kind=? AND member=? AND removed IS NULL",
                params![at, room, kind, member],
            )?;
            if changed == 0 {
                return Err(Error::rejected("Member not found"));
            }
            let actor_label =
                principal_name(conn, &actor.org, &actor.id)?.unwrap_or_else(|| actor.name.clone());
            let cutoff = max_seq(conn, &row.topic)?;
            record_room_event_in(
                conn,
                room,
                cutoff,
                &format!("{actor_label} removed {member_label} from the channel"),
                at,
            )?;
            Ok(())
        })
    }
}
