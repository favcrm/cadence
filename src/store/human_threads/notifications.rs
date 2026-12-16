//! Notification preferences, push devices, and delivery state for `human_threads`.

use rusqlite::params;

use super::{
    human_room_cursor_scope_in, max_seq, presentation_title, readable_room, upsert_principal,
    HumanRoomCursorScope, VerifiedHuman,
};
use crate::error::{Error, Result};
use crate::store::{now, Store, StoreConn};

impl Store {
    /// Current notification preferences for the actor. Defaults: DM and
    /// mention alerts on; sound, content preview and quiet hours off.
    pub fn notification_prefs(&self, actor: &VerifiedHuman) -> Result<NotificationPrefs> {
        self.read_tx(|conn| prefs_in(conn, &actor.id))
    }

    /// Replace the actor's preferences. Identity comes from the verified actor
    /// only; a missing row is created with the defaults first.
    pub fn notification_prefs_set(
        &self,
        actor: &VerifiedHuman,
        prefs: &NotificationPrefs,
    ) -> Result<()> {
        self.write_tx(|conn| {
            upsert_principal(conn, actor)?;
            conn.execute(
                "INSERT INTO human_notification_prefs(human,dm,mention,sound,preview,quiet,zone,updated)
                 VALUES(?,?,?,?,?,?,?,?)
                 ON CONFLICT(human) DO UPDATE SET dm=excluded.dm, mention=excluded.mention,
                   sound=excluded.sound, preview=excluded.preview, quiet=excluded.quiet,
                   zone=excluded.zone, updated=excluded.updated",
                params![
                    actor.id,
                    prefs.dm,
                    prefs.mention,
                    prefs.sound,
                    prefs.preview,
                    prefs.quiet.as_str(),
                    prefs.zone,
                    now()
                ],
            )?;
            Ok(())
        })
    }

    /// Enroll one browser push endpoint for the actor and mint its opaque
    /// device id. The endpoint is unique across all humans: a different human
    /// cannot take it over. A same-human retry refreshes its keys and returns
    /// the same id. Another human's endpoint is refused as a conflict.
    pub fn push_device_enroll(
        &self,
        actor: &VerifiedHuman,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        session: &str,
    ) -> Result<String> {
        self.write_tx(|conn| {
            upsert_principal(conn, actor)?;
            let owner: Option<(String, String)> = conn.query_opt(
                "SELECT id,human FROM human_push_devices WHERE endpoint=? AND revoked IS NULL",
                [endpoint],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if let Some((id, human)) = owner {
                if human != actor.id {
                    return Err(Error::rejected(
                        "push endpoint is already enrolled for another account",
                    ));
                }
                conn.execute(
                    "UPDATE human_push_devices SET p256dh=?, auth=?, session=?, expires=? WHERE id=?",
                    params![p256dh, auth, session, now() + PUSH_CONSENT_SECS, id],
                )?;
                return Ok(id);
            }
            // A fresh consent replaces only a revoked endpoint. Retire its
            // device-local children before rotating the referenced device id.
            let revoked: Option<String> = conn.query_opt(
                "SELECT id FROM human_push_devices WHERE endpoint=? AND revoked IS NOT NULL",
                [endpoint],
                |r| r.get(0),
            )?;
            if let Some(revoked) = revoked {
                conn.execute(
                    "DELETE FROM human_push_presence WHERE device=?",
                    [&revoked],
                )?;
                conn.execute(
                    "DELETE FROM human_push_deliveries WHERE device=?",
                    [&revoked],
                )?;
            }
            let id = format!("device-{}", uuid::Uuid::new_v4().simple());
            conn.execute(
                "INSERT INTO human_push_devices(id,org,issuer,subject,human,endpoint,p256dh,auth,session,enrolled,expires)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(endpoint) DO UPDATE SET
                   id=excluded.id, org=excluded.org, issuer=excluded.issuer,
                   subject=excluded.subject, human=excluded.human,
                   p256dh=excluded.p256dh, auth=excluded.auth, session=excluded.session,
                   enrolled=excluded.enrolled, expires=excluded.expires, revoked=NULL
                 WHERE human_push_devices.revoked IS NOT NULL",
                params![
                    id,
                    actor.org,
                    actor.issuer,
                    actor.subject,
                    actor.id,
                    endpoint,
                    p256dh,
                    auth,
                    session,
                    now(),
                    now() + PUSH_CONSENT_SECS
                ],
            )?;
            Ok(id)
        })
    }

    /// Rebind one existing, live browser consent to the actor's current
    /// session. Endpoint is only a locator; the verified identity tuple must
    /// still own the exact unexpired, unrevoked row. No consent fields change.
    pub fn push_device_rebind(
        &self,
        actor: &VerifiedHuman,
        endpoint: &str,
        session: &str,
    ) -> Result<Option<String>> {
        self.write_tx(|conn| {
            let at = now();
            let device: Option<String> = conn.query_opt(
                "SELECT id FROM human_push_devices
                 WHERE endpoint=? AND human=? AND org=? AND issuer=? AND subject=?
                   AND revoked IS NULL AND expires>?",
                params![
                    endpoint,
                    actor.id,
                    actor.org,
                    actor.issuer,
                    actor.subject,
                    at
                ],
                |r| r.get(0),
            )?;
            let Some(device) = device else {
                return Ok(None);
            };
            let changed = conn.execute(
                "UPDATE human_push_devices SET session=?
                 WHERE id=? AND endpoint=? AND human=? AND org=? AND issuer=? AND subject=?
                   AND revoked IS NULL AND expires>?",
                params![
                    session,
                    device,
                    endpoint,
                    actor.id,
                    actor.org,
                    actor.issuer,
                    actor.subject,
                    at
                ],
            )?;
            Ok((changed == 1).then_some(device))
        })
    }

    /// Revoke one of the actor's own push devices. Returns whether a live
    /// device was removed. Another human's device is concealed the same as a
    /// missing one: `false`, nothing changed.
    pub fn push_device_revoke(&self, actor: &VerifiedHuman, device: &str) -> Result<bool> {
        self.write_tx(|conn| {
            let changed = conn.execute(
                "UPDATE human_push_devices SET revoked=?
                  WHERE id=? AND human=? AND revoked IS NULL",
                params![now(), device, actor.id],
            )?;
            Ok(changed > 0)
        })
    }

    /// Mute or unmute one room for the actor. Requires current active
    /// membership (the same guard as reading the room). A mute only stops
    /// interruptions: unread counts and transcript are unchanged.
    pub fn human_room_set_mute(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        muted: bool,
    ) -> Result<()> {
        self.write_tx(|conn| {
            readable_room(conn, actor, room)?;
            if muted {
                conn.execute(
                    "INSERT INTO human_room_mutes(room,human,muted) VALUES(?,?,?)
                     ON CONFLICT(room,human) DO UPDATE SET muted=excluded.muted",
                    params![room, actor.id, now()],
                )?;
            } else {
                conn.execute(
                    "DELETE FROM human_room_mutes WHERE room=? AND human=?",
                    params![room, actor.id],
                )?;
            }
            Ok(())
        })
    }

    /// The actor's notification history: one group per room with received
    /// messages, most unread first. A message counts as unread when it is after
    /// the actor's history cutoff and the notification cursor, and not sent by
    /// the actor. The notification cursor is separate from the thread read
    /// marker, so inbox dismissal never marks a transcript read.
    pub fn notification_groups(&self, actor: &VerifiedHuman) -> Result<Vec<NotificationGroup>> {
        self.read_tx(|conn| {
            let rows: Vec<(String, String, String, i64, i64, bool)> = conn.query_vec(
                "SELECT r.id, r.kind, r.title,
                        (SELECT COUNT(*) FROM topic_posts t
                          WHERE t.topic_id=r.topic_id AND t.seq>m.cutoff
                            AND t.seq>COALESCE(n.seq,0)
                            AND t.seq>COALESCE(k.seq,0)
                            AND (t.sender_uid IS NULL OR t.sender_uid<>?)),
                        COALESCE((SELECT MAX(i.seq) FROM human_notification_intents i
                          WHERE i.room=r.id AND i.recipient=m.member
                            AND i.reason IN ('dm','mention') AND i.seq>m.cutoff
                            AND i.seq>COALESCE(n.seq,0) AND i.seq>COALESCE(k.seq,0)),0),
                        EXISTS(SELECT 1 FROM human_notification_intents i
                          WHERE i.room=r.id AND i.recipient=m.member AND i.reason='mention'
                            AND i.seq>m.cutoff AND i.seq>COALESCE(n.seq,0)
                            AND i.seq>COALESCE(k.seq,0))
                   FROM human_rooms r
                   JOIN human_room_members m
                     ON m.room=r.id AND m.kind='human' AND m.member=? AND m.removed IS NULL
                   LEFT JOIN human_read_markers k ON k.room=r.id AND k.human=?
                   LEFT JOIN human_notification_reads n ON n.room=r.id AND n.human=?
                  WHERE r.org=? AND EXISTS(SELECT 1 FROM topic_posts t
                    WHERE t.topic_id=r.topic_id AND t.seq>m.cutoff
                      AND (t.sender_uid IS NULL OR t.sender_uid<>?))",
                params![actor.id, actor.id, actor.id, actor.id, actor.org, actor.id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?;
            let mut groups = Vec::with_capacity(rows.len());
            for (room, kind, title, unread, alert_seq, mention) in rows {
                let muted: bool = conn
                    .query_opt(
                        "SELECT 1 FROM human_room_mutes WHERE room=? AND human=?",
                        params![room, actor.id],
                        |r| r.get::<_, i64>(0),
                    )?
                    .is_some();
                let title = if title.is_empty() {
                    presentation_title(conn, &room, &kind, &actor.id)?
                } else {
                    title
                };
                groups.push(NotificationGroup {
                    room,
                    kind,
                    title,
                    unread,
                    muted,
                    mention,
                    alert_seq,
                });
            }
            groups.sort_by(|a, b| b.unread.cmp(&a.unread).then(a.room.cmp(&b.room)));
            Ok(groups)
        })
    }

    /// Dismiss the actor's notification inbox up to each room's current
    /// newest post. This is NOT a thread read: it never moves the room read
    /// marker, so transcripts keep their own unread state. Returns the groups
    /// left unread (none, unless new posts arrive during the call).
    pub fn notification_mark_all_read(&self, actor: &VerifiedHuman) -> Result<()> {
        self.write_tx(|conn| {
            let rooms: Vec<(String, String)> = conn.query_vec(
                "SELECT r.id, r.topic_id FROM human_rooms r
                   JOIN human_room_members m
                     ON m.room=r.id AND m.kind='human' AND m.member=? AND m.removed IS NULL
                  WHERE r.org=?",
                params![actor.id, actor.org],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            for (room, topic) in rooms {
                let top = max_seq(conn, &topic)?;
                conn.execute(
                    "INSERT INTO human_notification_reads(room,human,seq) VALUES(?,?,?)
                     ON CONFLICT(room,human) DO UPDATE SET seq=MAX(seq,excluded.seq)",
                    params![room, actor.id, top],
                )?;
            }
            Ok(())
        })
    }

    /// Read-only candidates for the background initiator: `(intent, device)`
    /// pairs whose device consent is live (not revoked, not expired), whose
    /// recipient is a current human member after the cutoff, whose intent is
    /// within its TTL, and whose delivery row (if any) is pending, past its
    /// backoff and not under a live lease. Eligibility, presence and mutes are
    /// rechecked by the platform's prepare, so this only narrows the candidates.
    pub fn push_due_refs(&self, limit: i64) -> Result<Vec<(i64, String)>> {
        self.read_tx(|conn| {
            let at = now();
            let rows = conn.query_vec(
                "SELECT i.id,d.id FROM human_notification_intents i
                   JOIN human_push_devices d ON d.human=i.recipient
                   JOIN human_room_members m ON m.room=i.room AND m.member=i.recipient
                   LEFT JOIN human_push_deliveries v ON v.intent=i.id AND v.device=d.id
                  WHERE i.created>? AND d.revoked IS NULL AND d.expires>?
                    AND m.kind='human' AND m.removed IS NULL AND m.cutoff<i.seq
                    AND (v.intent IS NULL OR (v.state='pending' AND v.next_at<=?
                         AND v.attempts<? AND v.lease_until<=?))
                  ORDER BY i.id,d.id LIMIT ?",
                params![
                    at - PUSH_INTENT_TTL_SECS,
                    at,
                    at,
                    PUSH_MAX_ATTEMPTS,
                    at,
                    limit.clamp(1, 100)
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(rows)
        })
    }

    /// The stored preferences for one recipient, or the defaults.
    pub fn notification_prefs_for(&self, human: &str) -> Result<NotificationPrefs> {
        self.read_tx(|conn| prefs_in(conn, human))
    }

    /// Whether an intent still names an interruption its recipient may get:
    /// an active member after the cutoff, the preference on for this reason,
    /// and the room not muted for them.
    pub fn push_recipient_eligible(&self, intent: &PushIntent) -> Result<bool> {
        self.read_tx(|conn| {
            let member: Option<i64> = conn.query_opt(
                "SELECT 1 FROM human_room_members m JOIN human_rooms r ON r.id=m.room
                  WHERE m.room=? AND m.kind='human' AND m.member=? AND m.removed IS NULL
                    AND m.cutoff<? AND r.id=?",
                params![intent.room, intent.recipient, intent.seq, intent.room],
                |r| r.get(0),
            )?;
            if member.is_none() {
                return Ok(false);
            }
            let prefs = prefs_in(conn, &intent.recipient)?;
            let allowed = match intent.reason.as_str() {
                "dm" => prefs.dm,
                "mention" => prefs.mention,
                _ => false,
            };
            if !allowed || quiet_now(prefs.quiet, &prefs.zone, now_secs()) {
                return Ok(false);
            }
            let muted: Option<i64> = conn.query_opt(
                "SELECT 1 FROM human_room_mutes WHERE room=? AND human=?",
                params![intent.room, intent.recipient],
                |r| r.get(0),
            )?;
            Ok(muted.is_none())
        })
    }

    /// One intent by its id, for a platform prepare. `None` when it is gone.
    pub fn push_intent_for_prepare(&self, intent: i64) -> Result<Option<PushIntent>> {
        self.read_tx(|conn| {
            Ok(conn.query_opt(
                "SELECT id,room,post,seq,recipient,reason,attempts FROM human_notification_intents WHERE id=?",
                [intent],
                |r| {
                    Ok(PushIntent {
                        id: r.get(0)?,
                        room: r.get(1)?,
                        post: r.get(2)?,
                        seq: r.get(3)?,
                        recipient: r.get(4)?,
                        reason: r.get(5)?,
                        attempts: r.get(6)?,
                    })
                },
            )?)
        })
    }

    /// Claim one device's delivery for at most `lease_secs`. The claim is
    /// atomic: a live lease, a settled device, or a device still backing off
    /// is refused as `None`, so a replay or a concurrent claim cannot send.
    pub fn push_delivery_claim(
        &self,
        intent: i64,
        device: &str,
        lease: &str,
        lease_secs: f64,
    ) -> Result<Option<PushDevice>> {
        self.write_tx(|conn| {
            let at = now();
            let changed = conn.execute(
                "INSERT INTO human_push_deliveries(intent,device,state,attempts,next_at,lease,lease_until)
                 SELECT ?,d.id,'pending',0,0,?,?
                   FROM human_push_devices d
                  WHERE d.id=? AND d.revoked IS NULL AND d.expires>?
                 ON CONFLICT(intent,device) DO UPDATE SET lease=excluded.lease,
                   lease_until=excluded.lease_until
                 WHERE human_push_deliveries.state='pending'
                   AND human_push_deliveries.next_at<=?
                   AND human_push_deliveries.attempts<?
                   AND human_push_deliveries.lease_until<=?",
                params![
                    intent,
                    lease,
                    at + lease_secs,
                    device,
                    at,
                    at,
                    PUSH_MAX_ATTEMPTS,
                    at
                ],
            )?;
            // A refused claim (live lease, settled or backing-off device, or
            // an ineligible device) changes no row. A replay of the same jti
            // therefore cannot re-read the device it already claimed.
            if changed == 0 {
                return Ok(None);
            }
            Ok(conn.query_opt(
                "SELECT id,endpoint,p256dh,auth,session,subject,issuer,org FROM human_push_devices WHERE id=?",
                [device],
                |r| {
                    Ok(PushDevice {
                        id: r.get(0)?,
                        endpoint: r.get(1)?,
                        p256dh: r.get(2)?,
                        auth: r.get(3)?,
                        session: r.get(4)?,
                        subject: r.get(5)?,
                        issuer: r.get(6)?,
                        org: r.get(7)?,
                    })
                },
            )?)
        })
    }

    /// Finish a claimed delivery under its live lease. Only the lease holder
    /// may finish; a stale or wrong lease changes nothing and returns false.
    /// `accepted` and `suppressed` are terminal; `gone` revokes the endpoint;
    /// `retry` uses the bounded backoff.
    pub fn push_delivery_finish(
        &self,
        intent: i64,
        device: &str,
        lease: &str,
        outcome: &str,
    ) -> Result<bool> {
        self.write_tx(|conn| {
            let at = now();
            let owned: Option<i64> = conn.query_opt(
                "SELECT 1 FROM human_push_deliveries WHERE intent=? AND device=? AND lease=? AND lease_until>?",
                params![intent, device, lease, at],
                |r| r.get(0),
            )?;
            if owned.is_none() {
                return Ok(false);
            }
            match outcome {
                "accepted" | "suppressed" => {
                    conn.execute(
                        "UPDATE human_push_deliveries SET state=?, lease=NULL, lease_until=0
                          WHERE intent=? AND device=?",
                        params![outcome, intent, device],
                    )?;
                }
                "gone" => {
                    conn.execute(
                        "UPDATE human_push_devices SET revoked=? WHERE id=? AND revoked IS NULL",
                        params![at, device],
                    )?;
                    conn.execute(
                        "UPDATE human_push_deliveries SET state='failed', lease=NULL, lease_until=0
                          WHERE intent=? AND device=?",
                        params![intent, device],
                    )?;
                }
                _ => {
                    let attempts: i64 = conn
                        .query_opt(
                            "SELECT attempts FROM human_push_deliveries WHERE intent=? AND device=?",
                            params![intent, device],
                            |r| r.get(0),
                        )?
                        .unwrap_or(0)
                        + 1;
                    let backoff = PUSH_BACKOFF_BASE_SECS * (1u64 << attempts.min(10)) as f64;
                    let state = if attempts >= PUSH_MAX_ATTEMPTS {
                        "failed"
                    } else {
                        "pending"
                    };
                    conn.execute(
                        "UPDATE human_push_deliveries SET state=?, attempts=?, next_at=?, lease=NULL, lease_until=0
                          WHERE intent=? AND device=?",
                        params![state, attempts, at + backoff, intent, device],
                    )?;
                }
            }
            Ok(true)
        })
    }

    /// Record a terminal `suppressed` row for one
    /// intent and device after the platform's prepare proof was verified. Only
    /// the intent's own recipient device in `org` matches. A pending row with no
    /// live lease is settled; a live lease or an already settled row is left
    /// untouched. Wrong or missing refs insert nothing.
    pub fn push_suppress_device(&self, intent: i64, device: &str, org: &str) -> Result<()> {
        self.write_tx(|conn| {
            conn.execute(
                "INSERT INTO human_push_deliveries(intent,device,state,attempts,next_at,lease,lease_until)
                 SELECT i.id,d.id,'suppressed',0,0,NULL,0
                   FROM human_notification_intents i JOIN human_push_devices d ON d.human=i.recipient
                  WHERE i.id=? AND d.id=? AND d.org=? AND d.revoked IS NULL
                 ON CONFLICT(intent,device) DO UPDATE SET state='suppressed', lease=NULL, lease_until=0
                 WHERE human_push_deliveries.state='pending' AND human_push_deliveries.lease_until<=?",
                params![intent, device, org, now()],
            )?;
            Ok(())
        })
    }

    /// Report one owned device tab's visible room (or clear only that tab).
    /// Reports expire after 30 seconds and only suppress that device's
    /// interruption. Another tab cannot clear this tab's visible room.
    pub fn push_presence_set(
        &self,
        actor: &VerifiedHuman,
        device: &str,
        tab: &str,
        room: Option<&str>,
    ) -> Result<bool> {
        self.write_tx(|conn| {
            let owned: Option<i64> = conn.query_opt(
                "SELECT 1 FROM human_push_devices WHERE id=? AND human=? AND revoked IS NULL",
                params![device, actor.id],
                |r| r.get(0),
            )?;
            if owned.is_none() {
                return Ok(false);
            }
            conn.execute(
                "DELETE FROM human_push_presence WHERE device=? AND (tab=? OR expires<=?)",
                params![device, tab, now()],
            )?;
            if let Some(room) = room {
                conn.execute(
                    "INSERT INTO human_push_presence(device,tab,room,expires) VALUES(?,?,?,?)",
                    params![device, tab, room, now() + 30.0],
                )?;
            }
            Ok(true)
        })
    }

    /// The authoritative human that owns one live push device, or `None` when
    /// the device is absent or revoked. Prepare refuses a device not owned by the intent's recipient.
    pub fn push_device_owner(&self, device: &str) -> Result<Option<String>> {
        self.read_tx(|conn| {
            let owner: Option<String> = conn.query_opt(
                "SELECT human FROM human_push_devices WHERE id=? AND revoked IS NULL",
                [device],
                |r| r.get(0),
            )?;
            Ok(owner)
        })
    }

    /// Whether a live delivery lease is held for this intent and device.
    pub fn push_delivery_lease_live(&self, intent: i64, device: &str) -> Result<bool> {
        self.read_tx(|conn| {
            let row: Option<i64> = conn.query_opt(
                "SELECT 1 FROM human_push_deliveries WHERE intent=? AND device=? AND lease IS NOT NULL AND lease_until>?",
                params![intent, device, now()],
                |r| r.get(0),
            )?;
            Ok(row.is_some())
        })
    }

    /// Whether this one device is visibly showing `room` for `human`, from its
    /// own live presence report. Other devices of the same human are unaffected.
    pub fn push_device_visible(&self, device: &str, human: &str, room: &str) -> Result<bool> {
        self.read_tx(|conn| {
            let row: Option<i64> = conn.query_opt(
                "SELECT 1 FROM human_push_presence p JOIN human_push_devices d ON d.id=p.device
                  WHERE p.device=? AND d.human=? AND p.room=? AND p.expires>? LIMIT 1",
                params![device, human, room, now()],
                |r| r.get(0),
            )?;
            Ok(row.is_some())
        })
    }

    /// Revoke every consent bound to one session digest. Called on logout and on
    /// an account or realm change, before the public-session row is pruned, so
    /// an expired row can never leave a live consent behind.
    pub fn push_consents_revoke_session(&self, session: &str) -> Result<usize> {
        self.write_tx(|conn| {
            Ok(conn.execute(
                "UPDATE human_push_devices SET revoked=? WHERE session=? AND revoked IS NULL",
                params![now(), session],
            )?)
        })
    }

    /// Mark the room read up to `seq`. Monotonic: a lower seq never moves the
    /// marker back. Returns the unread count after the update, counting posts
    /// from others that the actor may see.
    #[doc(hidden)]
    pub fn human_room_mark_read(
        &self,
        actor: &VerifiedHuman,
        room: &str,
        seq: i64,
        expected: &HumanRoomCursorScope,
    ) -> Result<i64> {
        self.write_tx(|conn| {
            let current = human_room_cursor_scope_in(conn, actor, room)?;
            if &current != expected {
                return Err(Error::rejected(
                    "human room mark refused: membership changed",
                ));
            }
            let visible = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM topic_posts WHERE topic_id=? AND seq=? AND seq>?)",
                params![current.topic, seq, current.cutoff],
                |r| r.get::<_, bool>(0),
            )?;
            if !visible {
                return Err(Error::rejected("human room read cursor is unavailable"));
            }
            conn.execute(
                "INSERT INTO human_read_markers(room,human,seq) VALUES(?,?,?)
                 ON CONFLICT(room,human) DO UPDATE SET seq=MAX(seq,excluded.seq)",
                params![room, actor.id, seq],
            )?;
            let cutoff = current.cutoff;
            let marker: i64 = conn.query_row(
                "SELECT seq FROM human_read_markers WHERE room=? AND human=?",
                params![room, actor.id],
                |r| r.get(0),
            )?;
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM topic_posts
                  WHERE topic_id=? AND seq>? AND seq>? AND (sender_uid IS NULL OR sender_uid<>?)",
                params![current.topic, cutoff, marker, actor.id],
                |r| r.get(0),
            )?)
        })
    }
}

/// One human's notification preferences. Presentation and interruption policy
/// only: none of these grants room access, Ask, or agent authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationPrefs {
    pub dm: bool,
    pub mention: bool,
    pub sound: bool,
    pub preview: bool,
    /// `off` or `22-08`: quiet from 22:00 to 08:00 in `zone`.
    pub quiet: QuietHours,
    /// The user's IANA time zone, validated by the caller. Defaults to UTC.
    pub zone: String,
}

/// The quiet-hours preset. One simple choice, evaluated in the user's own
/// IANA time zone at send time. No custom schedule, no per-day rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietHours {
    Off,
    NightTwentyTwoToEight,
}

impl QuietHours {
    pub fn parse(preset: &str) -> Option<Self> {
        match preset {
            "off" => Some(Self::Off),
            "22-08" => Some(Self::NightTwentyTwoToEight),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NightTwentyTwoToEight => "22-08",
        }
    }
    /// Whether `hour` (0-23, local to the user's zone) is inside the quiet window.
    pub fn covers(self, hour: u32) -> bool {
        match self {
            Self::Off => false,
            Self::NightTwentyTwoToEight => !(8..22).contains(&hour),
        }
    }
}

/// Is `at` (unix seconds) inside the user's quiet window? An unknown or
/// unparseable zone fails closed to quiet: the user chose quiet hours, so an
/// interruption is suppressed rather than guessed. Unread counts are unaffected.
pub fn quiet_now(quiet: QuietHours, zone: &str, at: i64) -> bool {
    if quiet == QuietHours::Off {
        return false;
    }
    use chrono::{TimeZone, Timelike};
    let Ok(tz) = zone.parse::<chrono_tz::Tz>() else {
        return true;
    };
    match tz.timestamp_opt(at, 0).single() {
        Some(local) => quiet.covers(local.hour()),
        None => true,
    }
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        Self {
            dm: true,
            mention: true,
            sound: false,
            preview: false,
            quiet: QuietHours::Off,
            zone: "UTC".to_string(),
        }
    }
}

/// The preferences a human has, or the defaults when none are stored.
fn prefs_in(conn: &impl StoreConn, human: &str) -> Result<NotificationPrefs> {
    let row = conn.query_opt(
        "SELECT dm,mention,sound,preview,quiet,zone FROM human_notification_prefs WHERE human=?",
        [human],
        |r| {
            let quiet: String = r.get(4)?;
            Ok(NotificationPrefs {
                dm: r.get::<_, i64>(0)? != 0,
                mention: r.get::<_, i64>(1)? != 0,
                sound: r.get::<_, i64>(2)? != 0,
                preview: r.get::<_, i64>(3)? != 0,
                quiet: QuietHours::parse(&quiet).unwrap_or(QuietHours::Off),
                zone: r.get(5)?,
            })
        },
    )?;
    Ok(row.unwrap_or_default())
}

/// Delivery tuning: attempts before a device is marked failed, and the base
/// of the exponential backoff in seconds.
pub const PUSH_MAX_ATTEMPTS: i64 = 5;
pub const PUSH_BACKOFF_BASE_SECS: f64 = 30.0;

/// The per-device delivery lease, in seconds.
pub const LEASE_SECS_F64: f64 = 30.0;

/// How long an intent stays deliverable by the background initiator.
pub const PUSH_INTENT_TTL_SECS: f64 = 3600.0;

/// A push consent lives at most this long. It is independent of the public
/// session, which expires in an hour: an expired consent stops sending, and
/// a fresh sign-in plus an explicit re-enable is required to extend it.
pub const PUSH_CONSENT_SECS: f64 = 30.0 * 24.0 * 3600.0;

/// Unix seconds now, for quiet-hours evaluation at send time.
fn now_secs() -> i64 {
    now() as i64
}

/// One inbox group: a room with unread messages for the viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationGroup {
    pub room: String,
    pub kind: String,
    pub title: String,
    pub unread: i64,
    pub muted: bool,
    /// True when an unread mention intent remains for this viewer.
    pub mention: bool,
    /// Latest unread DM/mention intent sequence, or zero when none is eligible.
    pub alert_seq: i64,
}

/// One pending private push intent for a recipient. Opaque ids and a reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushIntent {
    pub id: i64,
    pub room: String,
    pub post: String,
    pub seq: i64,
    pub recipient: String,
    pub reason: String,
    pub attempts: i64,
}

/// One live browser push device of a recipient, with its bound session digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushDevice {
    pub id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub session: String,
    pub subject: String,
    pub issuer: String,
    pub org: String,
}
