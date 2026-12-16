//! Room posting, history, and agent read/reply methods for `human_threads`.

use rusqlite::params;

use super::{
    agent_alias_in, agent_cutoff_in, human_room_cursor_scope_in, insert_post, page_rows,
    presentation_title, readable_room, reset_chain_in, write_human_post, HumanAgentPostReceipt,
    HumanPostMeta, HumanRoomAuditEvent, HumanRoomCursorScope, HumanRoomMember, HumanRoomSummary,
    RoomListRow, RunningChannelTurn, VerifiedHuman, KIND_DM,
};
use crate::error::{Error, Result};
use crate::store::topics::{check_post_body, post_id, TopicPost};
use crate::store::{now, Store, StoreConn};

impl Store {
    /// Post to a room as a verified active human. Resets the channel agent
    /// chain counter and writes one transcript row. A retry with the same
    /// `client_id` and body returns the existing post.
    pub fn human_room_post(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        client_id: &str,
        body: &str,
    ) -> Result<(TopicPost, bool)> {
        self.human_room_post_with_silent(actor, room, client_id, body, false)
    }

    /// Post to a room as a verified active human with explicit silent mode.
    /// Silent posts (and `/note ...`) skip notification intents.
    pub fn human_room_post_with_silent(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        client_id: &str,
        body: &str,
        silent: bool,
    ) -> Result<(TopicPost, bool)> {
        check_post_body(body)?;
        self.write_tx(|conn| {
            let row = readable_room(conn, actor, room)?;
            let out = write_human_post(conn, actor, &row.topic, client_id, body, silent)?;
            if out.1 {
                reset_chain_in(conn, room, now())?;
            }
            Ok(out)
        })
    }

    pub(super) fn human_post_in(conn: &impl StoreConn, post: &str) -> Result<Option<TopicPost>> {
        Ok(conn.query_opt(
            "SELECT seq,id,sender_uid,sender,body,created FROM topic_posts WHERE id=?",
            [post],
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
        )?)
    }

    /// A page of the room's history the actor may see: rows after their own
    /// join cutoff, newest-first from `before` (or the tail), returned
    /// ascending. Read-only.
    pub fn human_room_history(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<TopicPost>> {
        self.read_tx(|conn| {
            let row = readable_room(conn, actor, room)?;
            let cutoff: i64 = conn.query_row(
                "SELECT cutoff FROM human_room_members WHERE room=? AND kind='human' AND member=?",
                params![room, actor.id],
                |r| r.get(0),
            )?;
            page_rows(conn, &row.topic, cutoff, before.unwrap_or(i64::MAX), limit)
        })
    }

    /// Resolve the current room incarnation and join boundary for cursor
    /// binding. This is an authorization check, not a caller-provided scope.
    #[doc(hidden)]
    pub fn human_room_cursor_scope(
        &self,
        actor: &VerifiedHuman,
        room: &str,
    ) -> Result<HumanRoomCursorScope> {
        self.read_tx(|conn| human_room_cursor_scope_in(conn, actor, room))
    }

    /// Read under the same membership and cutoff used to open the cursor.
    #[doc(hidden)]
    pub fn human_room_history_scoped(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        expected: &HumanRoomCursorScope,
        before: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<TopicPost>, bool)> {
        self.read_tx(|conn| {
            let current = human_room_cursor_scope_in(conn, actor, room)?;
            if &current != expected {
                return Err(Error::rejected(
                    "human room read refused: membership changed",
                ));
            }
            let rows = page_rows(
                conn,
                &current.topic,
                current.cutoff,
                before.unwrap_or(i64::MAX),
                limit,
            )?;
            let more = match rows.first() {
                Some(oldest) => conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM topic_posts WHERE topic_id=? AND seq>? AND seq<?)",
                    params![current.topic, current.cutoff, oldest.seq],
                    |r| r.get::<_, bool>(0),
                )?,
                None => false,
            };
            Ok((rows, more))
        })
    }

    /// Server-side directory of verified principals for one org. Records a
    /// presentation name for an id; it grants no room access. Existing
    /// non-empty names are kept. Callers must derive the tuples from a
    /// trusted roster, never a raw request body.
    pub fn human_directory_upsert(
        &self,
        org: &str,
        people: &[(VerifiedHuman, String)],
    ) -> Result<()> {
        self.write_tx(|conn| {
            for (human, name) in people {
                if human.org != org {
                    return Err(Error::rejected(
                        "Directory entry is outside this organization",
                    ));
                }
                let label = if name.trim().is_empty() {
                    &human.name
                } else {
                    name
                };
                conn.execute(
                    "INSERT INTO human_principals(id,org,issuer,subject,name,seen)
                     VALUES(?,?,?,?,?,?)
                     ON CONFLICT(id) DO UPDATE SET
                       name=CASE WHEN human_principals.name='' THEN excluded.name
                                 ELSE human_principals.name END,
                       seen=excluded.seen",
                    params![human.id, org, human.issuer, human.subject, label, now()],
                )?;
            }
            Ok(())
        })
    }

    /// Rooms the actor is an active member of in their org, newest first.
    /// `unread` counts visible posts from others after the marker and cutoff.
    pub fn human_rooms_for(&self, actor: &VerifiedHuman) -> Result<Vec<HumanRoomSummary>> {
        self.read_tx(|conn| {
            let rows: Vec<RoomListRow> = conn.query_vec(
                "SELECT r.id, r.topic_id, r.kind, r.title, r.creator, r.created,
                        m.cutoff, COALESCE(k.seq,0)
                   FROM human_rooms r
                   JOIN human_room_members m
                     ON m.room=r.id AND m.kind='human' AND m.member=? AND m.removed IS NULL
                   LEFT JOIN human_read_markers k ON k.room=r.id AND k.human=?
                  WHERE r.org=?
                  ORDER BY r.created DESC, r.id",
                params![actor.id, actor.id, actor.org],
                |r| {
                    Ok(RoomListRow {
                        id: r.get(0)?,
                        topic: r.get(1)?,
                        kind: r.get(2)?,
                        title: r.get(3)?,
                        creator: r.get(4)?,
                        created: r.get(5)?,
                        cutoff: r.get(6)?,
                        marker: r.get(7)?,
                    })
                },
            )?;
            let mut out = Vec::with_capacity(rows.len());
            for RoomListRow {
                id,
                topic,
                kind,
                title,
                creator,
                created,
                cutoff,
                marker,
            } in rows
            {
                let unread: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM topic_posts
                      WHERE topic_id=? AND seq>? AND seq>? AND (sender_uid IS NULL OR sender_uid<>?)",
                    params![topic, cutoff, marker, actor.id],
                    |r| r.get(0),
                )?;
                let title = if title.is_empty() {
                    presentation_title(conn, &id, &kind, &actor.id)?
                } else {
                    title
                };
                out.push(HumanRoomSummary {
                    id,
                    topic,
                    kind,
                    title,
                    creator,
                    created,
                    unread,
                });
            }
            Ok(out)
        })
    }

    /// Active members of a room the actor may read. Agent rows carry the
    /// durable uid; `alias` is the current presentation label, `None` when the
    /// uid no longer resolves to a live agent.
    pub fn human_room_members(
        &self,
        actor: &VerifiedHuman,
        room: &str,
    ) -> Result<Vec<HumanRoomMember>> {
        self.read_tx(|conn| {
            readable_room(conn, actor, room)?;
            let rows: Vec<(String, String, Option<String>)> = conn.query_vec(
                "SELECT m.kind, m.member, COALESCE(p.name, a.alias)
                   FROM human_room_members m
                   LEFT JOIN human_principals p ON m.kind='human' AND p.id=m.member
                   LEFT JOIN agents a ON m.kind='agent' AND a.uid=m.member
                  WHERE m.room=? AND m.removed IS NULL
                  ORDER BY m.added, m.member",
                [room],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            Ok(rows
                .into_iter()
                .map(|(kind, id, label)| HumanRoomMember { kind, id, label })
                .collect())
        })
    }

    /// The topic and current alias of an Ask target: an active agent member of
    /// a room the actor may read. Read-only, checked before any write.
    pub fn human_room_ask_target(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        agent_uid: &str,
    ) -> Result<(String, String)> {
        self.read_tx(|conn| {
            let row = readable_room(conn, actor, room)?;
            agent_cutoff_in(conn, &actor.org, agent_uid, &row.topic)?;
            Ok((row.topic, agent_alias_in(conn, agent_uid)?))
        })
    }

    /// The human's Ask post, written in one transaction that rechecks the
    /// actor's membership and the target's. Transcript only: the request is
    /// queued by the caller.
    pub fn human_room_ask_post(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        agent_uid: &str,
        client_id: &str,
        body: &str,
    ) -> Result<(TopicPost, bool)> {
        check_post_body(body)?;
        self.write_tx(|conn| {
            let row = readable_room(conn, actor, room)?;
            agent_cutoff_in(conn, &actor.org, agent_uid, &row.topic)?;
            let out = write_human_post(conn, actor, &row.topic, client_id, body, false)?;
            if out.1 {
                reset_chain_in(conn, room, now())?;
            }
            Ok(out)
        })
    }

    /// The private human room whose Ask or `@mention` produced this queued
    /// request message, resolved through `topic_posts.request_message` or
    /// `human_room_post_requests`. Read-only; `None` when unbound.
    pub fn human_room_for_request(&self, message_id: &str) -> Result<Option<String>> {
        self.read_tx(|conn| {
            Ok(conn.query_opt(
                "SELECT r.id FROM human_rooms r
                   JOIN topic_posts p ON p.topic_id=r.topic_id
                  WHERE p.request_message=?1
                 UNION
                 SELECT r.id FROM human_room_post_requests pr
                   JOIN topic_posts p ON p.id=pr.post_id
                   JOIN human_rooms r ON r.topic_id=p.topic_id
                  WHERE pr.message_id=?1
                  LIMIT 1",
                [message_id],
                |r| r.get::<_, String>(0),
            )?)
        })
    }

    /// Current membership cutoff for a native agent's private room. A
    /// changed cutoff invalidates cursors from the earlier visible history.
    #[doc(hidden)]
    pub fn human_agent_cutoff(&self, org: &str, agent_uid: &str, topic: &str) -> Result<i64> {
        self.read_tx(|conn| agent_cutoff_in(conn, org, agent_uid, topic))
    }

    /// A page of a room's history for an active agent member: rows after the
    /// agent's cutoff, newest-first from `before`, returned ascending, with
    /// whether older rows remain. Read-only.
    pub fn human_agent_read(
        &self,
        org: &str,
        agent_uid: &str,
        topic: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<TopicPost>, bool)> {
        self.read_tx(|conn| {
            let cutoff = agent_cutoff_in(conn, org, agent_uid, topic)?;
            let rows = page_rows(conn, topic, cutoff, before.unwrap_or(i64::MAX), limit)?;
            let more = match rows.first() {
                Some(oldest) => {
                    let older: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM topic_posts WHERE topic_id=? AND seq>? AND seq<?",
                        params![topic, cutoff, oldest.seq],
                        |r| r.get(0),
                    )?;
                    older > 0
                }
                None => false,
            };
            Ok((rows, more))
        })
    }

    /// An agent's transcript post in a channel it is an active member of.
    /// Enforces `human_room_state` Human-Turn Brake (`waiting_for_person` when
    /// `agent_chain_count >= agent_chain_limit`) and increments `agent_chain_count`
    /// atomically on fresh commit.
    pub fn human_agent_post(
        &self,
        org: &str,
        agent_uid: &str,
        topic: &str,
        client_id: &str,
        body: &str,
    ) -> Result<HumanAgentPostReceipt> {
        check_post_body(body)?;
        self.write_tx(|conn| {
            agent_cutoff_in(conn, org, agent_uid, topic)?;
            let alias = agent_alias_in(conn, agent_uid)?;
            let (room, kind): (String, String) = conn
                .query_opt(
                    "SELECT id,kind FROM human_rooms WHERE topic_id=? AND org=?",
                    params![topic, org],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
                .ok_or_else(|| Error::rejected("Room not found"))?;
            if kind == KIND_DM {
                return Err(Error::invalid(
                    "dm_agents_refused",
                    "Shared agents cannot post to 1:1 direct messages",
                ));
            }
            let (cur_count, limit) = conn
                .query_opt(
                    "SELECT agent_chain_count, agent_chain_limit FROM human_room_state WHERE room=?",
                    [room.as_str()],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                )?
                .unwrap_or((0, crate::store::mentions::AGENT_CHAIN_LIMIT));
            let post_key = post_id(topic, client_id);
            if let Some(existing) = Store::human_post_in(conn, &post_key)? {
                if existing.body != body || existing.sender_uid.as_deref() != Some(agent_uid) {
                    return Err(Error::rejected(
                        "Post id was already used with different content",
                    ));
                }
                return Ok(HumanAgentPostReceipt {
                    post: existing,
                    fresh: false,
                    room,
                    chain_count: cur_count,
                    chain_limit: limit,
                });
            }
            if cur_count >= limit {
                return Err(Error::invalid(
                    "waiting_for_person",
                    "Channel paused after consecutive agent turns; a human message is required to resume",
                ));
            }
            let (post, fresh) = insert_post(
                conn,
                topic,
                client_id,
                agent_uid,
                &alias,
                body,
                crate::store::mentions::starts_with_note(body),
            )?;
            let next_count = cur_count + 1;
            conn.execute(
                "INSERT INTO human_room_state(room,agent_chain_count,agent_chain_limit,updated)
                 VALUES(?,?,?,?)
                 ON CONFLICT(room) DO UPDATE
                   SET agent_chain_count=excluded.agent_chain_count,
                       agent_chain_limit=excluded.agent_chain_limit,
                       updated=excluded.updated",
                params![room, next_count, limit, now()],
            )?;
            Ok(HumanAgentPostReceipt {
                post,
                fresh,
                room,
                chain_count: next_count,
                chain_limit: limit,
            })
        })
    }

    /// Active agents eligible for shared channels: excludes archived agents,
    /// `master`, `reviewer`/`inbox` rows, and any personal assistant in `assistants`.
    pub fn human_shareable_agents(&self) -> Result<Vec<(String, String)>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT uid, alias FROM agents
                  WHERE archived_at IS NULL
                    AND lower(alias) <> 'master'
                    AND lower(COALESCE(role,'')) <> 'reviewer'
                    AND lower(COALESCE(provider,'')) <> 'inbox'
                    AND lower(COALESCE(endpoint_kind,'')) <> 'inbox'
                    AND NOT EXISTS (SELECT 1 FROM assistants a WHERE a.alias=agents.alias)
                  ORDER BY alias",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    /// Active shared agent members `(uid, alias)` of a room in `org`
    /// (defense-in-depth: also excludes `master`, `reviewer`/`inbox`, and `assistants`).
    pub fn human_room_active_agents(&self, org: &str, room: &str) -> Result<Vec<(String, String)>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT a.uid, a.alias
                   FROM human_room_members m
                   JOIN human_rooms r ON r.id=m.room
                   JOIN agents a ON a.uid=m.member
                  WHERE m.room=? AND r.org=? AND m.kind='agent'
                    AND m.removed IS NULL AND a.archived_at IS NULL
                    AND lower(a.alias) <> 'master'
                    AND lower(COALESCE(a.role,'')) <> 'reviewer'
                    AND lower(COALESCE(a.provider,'')) <> 'inbox'
                    AND lower(COALESCE(a.endpoint_kind,'')) <> 'inbox'
                    AND NOT EXISTS (SELECT 1 FROM assistants asst WHERE asst.alias=a.alias)
                  ORDER BY m.added, a.alias",
                params![room, org],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    /// Active human members `(id, name)` of a room in `org`.
    pub fn human_room_active_humans(&self, org: &str, room: &str) -> Result<Vec<(String, String)>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT p.id, COALESCE(p.name,'')
                   FROM human_room_members m
                   JOIN human_rooms r ON r.id=m.room
                   JOIN human_principals p ON p.id=m.member
                  WHERE m.room=? AND r.org=? AND m.kind='human' AND m.removed IS NULL
                  ORDER BY m.added, m.member",
                params![room, org],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    /// `(kind, creator)` for an active human reader of `room`.
    pub fn human_room_meta(&self, actor: &VerifiedHuman, room: &str) -> Result<(String, String)> {
        self.read_tx(|conn| {
            let row = readable_room(conn, actor, room)?;
            Ok((row.kind, row.creator))
        })
    }

    /// If `alias` is currently running or submitting a turn triggered by a channel or ticket
    /// `@mention` (or channel hop), return its provenance and originating channel `topic_id`.
    /// Fails closed whenever any active message has `source='member'` even if
    /// `human_room_post_requests` is absent, and prioritizes active `"member"` turns over
    /// concurrent `"owner"` turns.
    pub fn running_channel_authority(&self, alias: &str) -> Result<Option<RunningChannelTurn>> {
        self.read_tx(|conn| {
            Ok(conn.query_opt(
                "SELECT COALESCE(pr.origin_actor, m.sender, ''),
                        CASE WHEN m.source='member' OR pr.authority_mode='member' THEN 'member' ELSE pr.authority_mode END,
                        tp.topic_id
                   FROM messages m
                   LEFT JOIN human_room_post_requests pr ON pr.message_id=m.id
                   LEFT JOIN topic_posts tp ON tp.id=pr.post_id
                  WHERE m.alias=? AND m.state IN ('submitting', 'running')
                    AND (pr.message_id IS NOT NULL OR m.source='member')
                  ORDER BY (CASE WHEN m.source='member' OR pr.authority_mode='member' THEN 1 ELSE 0 END) DESC, m.seq DESC
                  LIMIT 1",
                [alias],
                |r| {
                    Ok(RunningChannelTurn {
                        origin_actor: r.get(0)?,
                        authority_mode: r.get(1)?,
                        topic_id: r.get(2)?,
                    })
                },
            )?)
        })
    }

    /// True if `human_id` is currently an active member of the channel owning `topic_id` in `org`.
    pub fn human_is_active_member_of_topic(
        &self,
        org: &str,
        human_id: &str,
        topic_id: &str,
    ) -> Result<bool> {
        self.read_tx(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(
                   SELECT 1
                     FROM human_room_members m
                     JOIN human_rooms r ON r.id=m.room
                    WHERE r.org=? AND r.topic_id=?
                      AND m.kind='human' AND m.member=? AND m.removed IS NULL
                 )",
                params![org, topic_id, human_id],
                |r| r.get(0),
            )?)
        })
    }

    /// Known human principals `(id, name)` recorded for `org`.
    pub fn org_human_principals(&self, org: &str) -> Result<Vec<(String, String)>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT id, COALESCE(name,'') FROM human_principals WHERE org=? ORDER BY id",
                [org],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    /// Read stored mention metadata for one post id once outcomes are finalized.
    /// Rows pre-seeded by `insert_post` with an empty `outcomes_json` remain
    /// pending (`None`) so partial-dispatch retries still recover cleanly.
    pub fn human_room_post_meta(&self, post_id: &str) -> Result<Option<HumanPostMeta>> {
        self.read_tx(|conn| {
            let row = conn.query_opt(
                "SELECT silent, outcomes_json FROM human_room_post_meta WHERE post_id=?",
                [post_id],
                |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, String>(1)?)),
            )?;
            Ok(row.and_then(|(silent, raw)| {
                if raw.is_empty() {
                    return None;
                }
                Some(HumanPostMeta {
                    silent,
                    outcomes: serde_json::from_str(&raw).unwrap_or_default(),
                })
            }))
        })
    }

    /// Current `(agent_chain_count, agent_chain_limit)` for `room`. Returns `(0, 0)`
    /// for 1:1 DMs or rooms with no active agents and zero count.
    pub fn human_room_chain_state(&self, actor: &VerifiedHuman, room: &str) -> Result<(i64, i64)> {
        self.read_tx(|conn| {
            let row = readable_room(conn, actor, room)?;
            if row.kind == KIND_DM {
                return Ok((0, 0));
            }
            let has_agents: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM human_room_members WHERE room=? AND kind='agent' AND removed IS NULL)",
                [room],
                |r| r.get(0),
            )?;
            let stored = conn.query_opt(
                "SELECT agent_chain_count, agent_chain_limit FROM human_room_state WHERE room=?",
                [room],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?;
            let (count, limit) = stored.unwrap_or((0, crate::store::mentions::AGENT_CHAIN_LIMIT));
            if !has_agents && count == 0 {
                Ok((0, 0))
            } else {
                Ok((count, limit))
            }
        })
    }

    /// Cutoff-bounded membership audit events visible to `actor` in `room`.
    pub fn human_room_events_for(
        &self,
        actor: &VerifiedHuman,
        room: &str,
    ) -> Result<Vec<HumanRoomAuditEvent>> {
        self.read_tx(|conn| {
            let _ = readable_room(conn, actor, room)?;
            let (cutoff, added): (i64, f64) = conn.query_row(
                "SELECT cutoff, added FROM human_room_members
                  WHERE room=? AND kind='human' AND member=? AND removed IS NULL",
                params![room, actor.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(conn.query_vec(
                "SELECT id, text, created FROM human_room_events
                  WHERE room=? AND after_seq>=? AND created>=?
                  ORDER BY after_seq ASC, created ASC, id ASC",
                params![room, cutoff, added],
                |r| {
                    Ok(HumanRoomAuditEvent {
                        id: r.get(0)?,
                        text: r.get(1)?,
                        created: r.get(2)?,
                    })
                },
            )?)
        })
    }

    /// Persist silent flag and resolved `@mention` outcomes for a channel post.
    pub fn human_room_save_post_meta(
        &self,
        post_id: &str,
        silent: bool,
        outcomes: &[crate::store::mentions::MentionOutcome],
    ) -> Result<()> {
        let json = serde_json::to_string(outcomes)
            .map_err(|e| Error::internal(format!("serialize mention outcomes: {e}")))?;
        self.write_tx(|conn| {
            conn.execute(
                "INSERT INTO human_room_post_meta(post_id,silent,outcomes_json)
                 VALUES(?,?,?)
                 ON CONFLICT(post_id) DO UPDATE
                   SET silent=excluded.silent, outcomes_json=excluded.outcomes_json",
                params![post_id, i64::from(silent), json],
            )?;
            Ok(())
        })
    }

    /// Read stored mention metadata for a slice of post ids.
    pub fn human_room_post_meta_for(
        &self,
        post_ids: &[String],
    ) -> Result<std::collections::HashMap<String, HumanPostMeta>> {
        self.read_tx(|conn| {
            let mut out = std::collections::HashMap::new();
            for post_id in post_ids {
                if let Some((silent, raw)) = conn.query_opt(
                    "SELECT silent, outcomes_json FROM human_room_post_meta WHERE post_id=?",
                    [post_id.as_str()],
                    |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, String>(1)?)),
                )? {
                    let outcomes = serde_json::from_str(&raw).unwrap_or_default();
                    out.insert(post_id.clone(), HumanPostMeta { silent, outcomes });
                }
            }
            Ok(out)
        })
    }

    /// Record a request message dispatched for an agent `@mention` on `post_id` inside an active write tx.
    pub(in crate::store) fn human_room_bind_post_request_in(
        conn: &impl crate::store::StoreConn,
        post_id: &str,
        agent_uid: &str,
        message_id: &str,
        origin_actor: &str,
        authority_mode: &str,
    ) -> Result<()> {
        conn.execute(
            "INSERT OR IGNORE INTO human_room_post_requests
             (post_id,agent_uid,message_id,origin_actor,authority_mode,created)
             VALUES(?,?,?,?,?,?)",
            params![
                post_id,
                agent_uid,
                message_id,
                origin_actor,
                authority_mode,
                now()
            ],
        )?;
        Ok(())
    }

    /// True if `topic_posts.request_message` is currently unset for `post_id`.
    pub fn human_room_post_has_no_primary_request(&self, post_id: &str) -> Result<bool> {
        self.read_tx(|conn| {
            let bound: Option<Option<String>> = conn.query_opt(
                "SELECT request_message FROM topic_posts WHERE id=?",
                [post_id],
                |r| r.get(0),
            )?;
            Ok(matches!(bound, Some(None)))
        })
    }
}
