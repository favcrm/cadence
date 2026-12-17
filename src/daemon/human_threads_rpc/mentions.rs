use super::*;

impl Shared {
    pub(in crate::daemon) fn dispatch_channel_agent_mention(
        self: &Arc<Self>,
        args: ChannelAgentDispatch<'_>,
    ) -> Result<String> {
        let req_id = crate::store::topic_request_id(
            args.topic,
            &format!("{}:{}", args.client_id, args.agent_uid),
        );
        let bind_primary_topic_post = *args.primary_unbound;
        if bind_primary_topic_post {
            *args.primary_unbound = false;
        }
        let binding = Some(super::super::messages_rpc::SendBinding::ChannelMention(
            crate::store::human_threads::ChannelPostRequestBinding {
                post_id: args.post_id,
                agent_uid: args.agent_uid,
                origin_actor: args.origin_actor,
                authority_mode: args.authority_mode,
                bind_primary_topic_post,
            },
        ));
        let send = json!({
            "alias": args.agent_alias,
            "text": args.queued_text,
            "message": req_id,
            "source": args.source_tag
        });
        let sender = args.sender;
        self.send_with_human_expected(
            &send,
            &|_| Ok(sender.clone()),
            &|verb| {
                Err(Error::rejected(format!(
                    "{verb} refused: this send carries no steering authority"
                )))
            },
            None,
            Some(args.agent_uid),
            binding,
        )?;
        Ok(req_id)
    }

    pub(in crate::daemon) fn resolve_and_dispatch_channel_mentions(
        self: &Arc<Self>,
        args: ChannelMentionDispatchArgs<'_>,
    ) -> Result<ChannelMentionResolution> {
        let parsed = crate::store::mentions::parse_mentions(args.body, args.explicit_silent);
        let active_agents = self.store.human_room_active_agents(args.org, args.room)?;
        let active_humans = self.store.human_room_active_humans(args.org, args.room)?;
        let active_human_ids: std::collections::HashSet<&str> =
            active_humans.iter().map(|(id, _)| id.as_str()).collect();
        let shareable_agents = self.store.human_shareable_agents()?;
        let mut primary_unbound = self
            .store
            .human_room_post_has_no_primary_request(args.post_id)?;
        let mut outcomes = Vec::new();
        let mut deliveries = Vec::new();
        let mut queued_hops: i64 = 0;

        let roster_member_id = |issuer: &str, org_id: &str, subject_id: &str| {
            VerifiedHuman::verified(issuer, org_id, subject_id)
                .ok()
                .map(|v| v.id)
        };
        let roster_matches_handle = |m: &crate::daemon::human_current::RosterMember, h: &str| {
            m.name.trim().eq_ignore_ascii_case(h)
                || m.subject_id.trim().eq_ignore_ascii_case(h)
                || crate::store::mentions::human_handle_matches(&m.name, h)
                || crate::store::mentions::human_handle_matches(&m.subject_id, h)
        };
        let principal_matches_handle = |hid: &str, name: &str, h: &str| {
            hid.eq_ignore_ascii_case(h)
                || (!name.is_empty()
                    && (name.trim().eq_ignore_ascii_case(h)
                        || crate::store::mentions::human_handle_matches(name, h)))
        };

        for handle in &parsed.handles {
            if let Some((uid, alias)) = active_agents
                .iter()
                .find(|(_, a)| a.eq_ignore_ascii_case(handle))
            {
                match &args.mode {
                    ChannelMentionMode::AgentHop {
                        sender_agent_uid,
                        sender_alias,
                        hop_member_origin,
                        chain_count,
                        chain_limit,
                        ..
                    } => {
                        if uid == sender_agent_uid {
                            continue;
                        }
                        if parsed.silent {
                            outcomes.push(crate::store::mentions::MentionOutcome {
                                kind: "silent".to_string(),
                                handle: format!("@{alias}"),
                                label: alias.clone(),
                                reason: Some("Silent note (/note)".to_string()),
                            });
                            continue;
                        }
                        if *chain_count + queued_hops >= *chain_limit {
                            outcomes.push(crate::store::mentions::MentionOutcome {
                                kind: "blocked_chain".to_string(),
                                handle: format!("@{alias}"),
                                label: alias.clone(),
                                reason: Some(
                                    "Human-Turn Brake active (waiting_for_person)".to_string(),
                                ),
                            });
                            continue;
                        }
                        let queued_text = format!(
                            "[{ROOM_TOPIC_TYPE}] @{sender_alias} mentioned you in a channel. \
                             Read it: `cadence topic read {topic}`. Reply in the same channel: \
                             `cadence topic publish {topic} \"<your reply>\" --id <unique-id>`. \
                             Source post: {post_id}.",
                            topic = args.topic,
                            post_id = args.post_id,
                        );
                        let (source_tag, origin_actor, authority_mode, sender) =
                            match hop_member_origin {
                                Some(member_origin) => (
                                    "member",
                                    *member_origin,
                                    "member",
                                    crate::store::Sender::Member((*member_origin).to_string()),
                                ),
                                None => (
                                    "agent",
                                    *sender_alias,
                                    "agent_hop",
                                    crate::store::Sender::Agent((*sender_alias).to_string()),
                                ),
                            };
                        let req_id = self.dispatch_channel_agent_mention(ChannelAgentDispatch {
                            topic: args.topic,
                            post_id: args.post_id,
                            client_id: args.client_id,
                            agent_uid: uid,
                            agent_alias: alias,
                            queued_text: &queued_text,
                            source_tag,
                            origin_actor,
                            authority_mode,
                            sender,
                            primary_unbound: &mut primary_unbound,
                        })?;
                        queued_hops += 1;
                        outcomes.push(crate::store::mentions::MentionOutcome {
                            kind: "queued".to_string(),
                            handle: format!("@{alias}"),
                            label: alias.clone(),
                            reason: Some(format!(
                                "Queued agent hop ({}/{})",
                                *chain_count + queued_hops,
                                chain_limit
                            )),
                        });
                        deliveries.push(json!({
                            "uid": uid,
                            "alias": alias,
                            "message": req_id
                        }));
                    }
                    ChannelMentionMode::Human {
                        sender_human_id,
                        use_owner_authority,
                        authority_mode,
                        source_tag,
                        ..
                    } => {
                        if parsed.silent {
                            outcomes.push(crate::store::mentions::MentionOutcome {
                                kind: "silent".to_string(),
                                handle: format!("@{alias}"),
                                label: alias.clone(),
                                reason: Some("Silent note (/note)".to_string()),
                            });
                            continue;
                        }
                        let queued_text = format!(
                            "[{ROOM_TOPIC_TYPE}] Teammate @mentioned you in a channel (origin: {origin}). \
                             Read it: `cadence topic read {topic}`. Reply in the same channel: \
                             `cadence topic publish {topic} \"<your reply>\" --id <unique-id>`. \
                             Source post: {post_id}.",
                            origin = sender_human_id,
                            topic = args.topic,
                            post_id = args.post_id,
                        );
                        let req_id = self.dispatch_channel_agent_mention(ChannelAgentDispatch {
                            topic: args.topic,
                            post_id: args.post_id,
                            client_id: args.client_id,
                            agent_uid: uid,
                            agent_alias: alias,
                            queued_text: &queued_text,
                            source_tag,
                            origin_actor: sender_human_id,
                            authority_mode,
                            sender: if *use_owner_authority {
                                crate::store::Sender::OperatorChat
                            } else {
                                crate::store::Sender::Member((*sender_human_id).to_string())
                            },
                            primary_unbound: &mut primary_unbound,
                        })?;
                        outcomes.push(crate::store::mentions::MentionOutcome {
                            kind: "queued".to_string(),
                            handle: format!("@{alias}"),
                            label: alias.clone(),
                            reason: Some(
                                if *use_owner_authority {
                                    "Queued (owner authority)"
                                } else {
                                    "Queued (member authority)"
                                }
                                .to_string(),
                            ),
                        });
                        deliveries.push(json!({
                            "uid": uid,
                            "alias": alias,
                            "message": req_id
                        }));
                    }
                }
                continue;
            }

            let sender_human = match &args.mode {
                ChannelMentionMode::Human {
                    sender_human_id, ..
                } => Some(*sender_human_id),
                ChannelMentionMode::AgentHop { .. } => None,
            };
            let mut seen_humans = std::collections::HashSet::new();
            let mut matched_humans = Vec::new();
            let mut matched_self = false;
            for (hid, name) in &active_humans {
                if principal_matches_handle(hid, name, handle) {
                    if sender_human == Some(hid.as_str()) {
                        matched_self = true;
                        continue;
                    }
                    if seen_humans.insert(hid.clone()) {
                        let label = if name.trim().is_empty() {
                            hid.clone()
                        } else {
                            name.clone()
                        };
                        matched_humans.push(label);
                    }
                }
            }
            if let ChannelMentionMode::Human {
                roster,
                issuer,
                org_id,
                ..
            } = &args.mode
            {
                for m in &roster.members {
                    if let Some(hid) = roster_member_id(issuer, org_id, &m.subject_id) {
                        if active_human_ids.contains(hid.as_str())
                            && roster_matches_handle(m, handle)
                        {
                            if sender_human == Some(hid.as_str()) {
                                matched_self = true;
                                continue;
                            }
                            if seen_humans.insert(hid) {
                                let label = if m.name.trim().is_empty() {
                                    m.subject_id.clone()
                                } else {
                                    m.name.clone()
                                };
                                matched_humans.push(label);
                            }
                        }
                    }
                }
            }

            if !matched_humans.is_empty() {
                for human_label in matched_humans {
                    outcomes.push(crate::store::mentions::MentionOutcome {
                        kind: if parsed.silent { "silent" } else { "notified" }.to_string(),
                        handle: format!("@{handle}"),
                        label: human_label,
                        reason: Some(if parsed.silent {
                            "Silent note (/note)".to_string()
                        } else {
                            "Notified (bell inbox · assistant stays isolated)".to_string()
                        }),
                    });
                }
            } else if matched_self {
                continue;
            } else if let Some((_, alias)) = shareable_agents
                .iter()
                .find(|(_, a)| a.eq_ignore_ascii_case(handle))
            {
                if args.room_kind == crate::store::human_threads::KIND_DM {
                    outcomes.push(crate::store::mentions::MentionOutcome {
                        kind: "blocked_dm".to_string(),
                        handle: format!("@{alias}"),
                        label: alias.clone(),
                        reason: Some("Shared agents are excluded from 1:1 DMs".to_string()),
                    });
                } else {
                    outcomes.push(crate::store::mentions::MentionOutcome {
                        kind: "blocked_acl".to_string(),
                        handle: format!("@{alias}"),
                        label: alias.clone(),
                        reason: Some("Not added to this channel".to_string()),
                    });
                }
            } else {
                let non_member_label = match &args.mode {
                    ChannelMentionMode::Human {
                        roster,
                        issuer,
                        org_id,
                        ..
                    } => roster
                        .members
                        .iter()
                        .find(|m| {
                            let is_active = roster_member_id(issuer, org_id, &m.subject_id)
                                .is_some_and(|hid| active_human_ids.contains(hid.as_str()));
                            !is_active && roster_matches_handle(m, handle)
                        })
                        .map(|m| m.name.clone()),
                    ChannelMentionMode::AgentHop { org_principals, .. } => org_principals
                        .iter()
                        .find(|(hid, name)| {
                            !active_human_ids.contains(hid.as_str())
                                && principal_matches_handle(hid, name, handle)
                        })
                        .map(|(hid, name)| {
                            if name.trim().is_empty() {
                                hid.clone()
                            } else {
                                name.clone()
                            }
                        }),
                };
                if let Some(label) = non_member_label {
                    outcomes.push(crate::store::mentions::MentionOutcome {
                        kind: "blocked_acl".to_string(),
                        handle: format!("@{handle}"),
                        label,
                        reason: Some("Not a member of this channel".to_string()),
                    });
                }
            }
        }

        self.store
            .human_room_save_post_meta(args.post_id, parsed.silent, &outcomes)?;
        Ok(ChannelMentionResolution {
            meta: crate::store::human_threads::HumanPostMeta {
                silent: parsed.silent,
                outcomes,
            },
            deliveries,
        })
    }

    /// `issue_comment_mentions {issue_id, comment_key, body, token | local_operator}` —
    /// dispatch `@mentions` from a committed issue comment using verified board caller authority
    /// without waking any teammate's personal assistant.
    pub(in crate::daemon) fn rpc_issue_comment_mentions(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("issue_comment_mentions", params, peer_pid)?;
        strict_fields(
            params,
            &["issue_id", "comment_key", "body", "token", "local_operator"],
        )?;
        let issue_id_raw = required_str(params, "issue_id")?;
        let issue_id = crate::issue::model::check_id(issue_id_raw)?;
        let comment_key = bounded_ref(params, "comment_key")?;
        let body = required_str(params, "body")?;

        let token = optional_str(params, "token");
        let local_operator = match params.get("local_operator") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => {
                return Err(Error::invalid(
                    "invalid_request",
                    "local_operator must be a boolean",
                ))
            }
        };
        if token.is_some() && local_operator {
            return Err(Error::invalid(
                "invalid_request",
                "specify either token or local_operator, not both",
            ));
        }

        enum CommentHumans {
            Roster {
                members: Vec<crate::daemon::human_current::RosterMember>,
                issuer: String,
                org_id: String,
            },
            Principals(Vec<(String, String)>),
        }

        let (use_owner_authority, origin_actor, org, humans) = if let Some(token) = token {
            let current = self.human_current_actor(token, params, peer_pid)?;
            let use_owner = self.ask_authority(token, peer_pid, &current);
            (
                use_owner,
                current.actor.id,
                current.actor.org,
                CommentHumans::Roster {
                    members: current.roster.members,
                    issuer: current.scope.issuer,
                    org_id: current.scope.organization_id,
                },
            )
        } else if local_operator {
            self.operator_chat("issue_comment_mentions", peer_pid)?;
            let org = crate::board_identity::read_config(&self.state_dir)
                .ok()
                .map(|c| c.company)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "local".to_string());
            let principals = self.store.org_human_principals(&org)?;
            (
                true,
                "operator".to_string(),
                org,
                CommentHumans::Principals(principals),
            )
        } else {
            return Err(Error::rejected(
                "issue_comment_mentions requires a verified board session",
            ));
        };

        let authority_mode = if use_owner_authority {
            "owner"
        } else {
            "member"
        };
        let source_tag = if use_owner_authority {
            "operator"
        } else {
            "member"
        };
        let parsed = crate::store::mentions::parse_mentions(body, false);
        let shareable_agents = self.store.human_shareable_agents()?;
        let post_key = format!("issue:{issue_id}:{comment_key}");
        let topic_tag = format!("issue:{issue_id}");
        let mut outcomes = Vec::new();
        let mut primary_unbound = false;

        for handle in &parsed.handles {
            if let Some((uid, alias)) = shareable_agents
                .iter()
                .find(|(_, a)| a.eq_ignore_ascii_case(handle))
            {
                if parsed.silent {
                    outcomes.push(crate::store::mentions::MentionOutcome {
                        kind: "silent".to_string(),
                        handle: format!("@{alias}"),
                        label: alias.clone(),
                        reason: Some("Silent note (/note)".to_string()),
                    });
                } else {
                    let queued_text = format!(
                        "[issue_comment] Teammate @mentioned you on issue {issue_id} \
                         (comment: {comment_key}, origin: {origin_actor}). Read `{issue_id}` with \
                         `cadence show {issue_id}` and reply on the ticket if needed."
                    );
                    self.dispatch_channel_agent_mention(ChannelAgentDispatch {
                        topic: &topic_tag,
                        post_id: &post_key,
                        client_id: comment_key,
                        agent_uid: uid,
                        agent_alias: alias,
                        queued_text: &queued_text,
                        source_tag,
                        origin_actor: &origin_actor,
                        authority_mode,
                        sender: if use_owner_authority {
                            crate::store::Sender::OperatorChat
                        } else {
                            crate::store::Sender::Member(origin_actor.clone())
                        },
                        primary_unbound: &mut primary_unbound,
                    })?;
                    outcomes.push(crate::store::mentions::MentionOutcome {
                        kind: "queued".to_string(),
                        handle: format!("@{alias}"),
                        label: alias.clone(),
                        reason: Some(
                            if use_owner_authority {
                                "Queued (owner authority)"
                            } else {
                                "Queued (member authority)"
                            }
                            .to_string(),
                        ),
                    });
                }
                continue;
            }

            let matched_label = match &humans {
                CommentHumans::Roster {
                    members,
                    issuer,
                    org_id,
                } => members.iter().find_map(|m| {
                    let matches = m.name.trim().eq_ignore_ascii_case(handle)
                        || m.subject_id.trim().eq_ignore_ascii_case(handle)
                        || crate::store::mentions::human_handle_matches(&m.name, handle)
                        || crate::store::mentions::human_handle_matches(&m.subject_id, handle);
                    if !matches {
                        return None;
                    }
                    let hid = VerifiedHuman::verified(issuer, org_id, &m.subject_id)
                        .ok()
                        .map(|v| v.id);
                    if hid.as_deref() == Some(origin_actor.as_str()) {
                        return None;
                    }
                    Some(if m.name.trim().is_empty() {
                        m.subject_id.clone()
                    } else {
                        m.name.clone()
                    })
                }),
                CommentHumans::Principals(principals) => {
                    principals.iter().find_map(|(hid, name)| {
                        if hid == &origin_actor {
                            return None;
                        }
                        let matches = hid.eq_ignore_ascii_case(handle)
                            || (!name.is_empty()
                                && (name.trim().eq_ignore_ascii_case(handle)
                                    || crate::store::mentions::human_handle_matches(name, handle)));
                        matches.then(|| {
                            if name.trim().is_empty() {
                                hid.clone()
                            } else {
                                name.clone()
                            }
                        })
                    })
                }
            };
            if let Some(label) = matched_label {
                outcomes.push(crate::store::mentions::MentionOutcome {
                    kind: if parsed.silent { "silent" } else { "notified" }.to_string(),
                    handle: format!("@{handle}"),
                    label,
                    reason: Some(if parsed.silent {
                        "Silent note (/note)".to_string()
                    } else {
                        "Notified on ticket · personal assistant stays isolated".to_string()
                    }),
                });
            }
        }

        if !outcomes.is_empty() {
            let _ = self.store.event_public(
                &org,
                "issue_comment_mentions",
                json!({
                    "issue": issue_id,
                    "comment": comment_key,
                    "origin_actor": origin_actor,
                    "silent": parsed.silent,
                    "outcomes": outcomes,
                }),
            );
        }

        Ok(json!({
            "silent": parsed.silent,
            "outcomes": outcomes,
        }))
    }
}

pub(in crate::daemon) struct ChannelAgentDispatch<'a> {
    pub topic: &'a str,
    pub post_id: &'a str,
    pub client_id: &'a str,
    pub agent_uid: &'a str,
    pub agent_alias: &'a str,
    pub queued_text: &'a str,
    pub source_tag: &'a str,
    pub origin_actor: &'a str,
    pub authority_mode: &'a str,
    pub sender: crate::store::Sender,
    pub primary_unbound: &'a mut bool,
}

pub(in crate::daemon) enum ChannelMentionMode<'a> {
    Human {
        sender_human_id: &'a str,
        use_owner_authority: bool,
        authority_mode: &'a str,
        source_tag: &'a str,
        roster: &'a crate::daemon::human_current::Roster,
        issuer: &'a str,
        org_id: &'a str,
    },
    AgentHop {
        sender_agent_uid: &'a str,
        sender_alias: &'a str,
        hop_member_origin: Option<&'a str>,
        chain_count: i64,
        chain_limit: i64,
        org_principals: &'a [(String, String)],
    },
}

pub(in crate::daemon) struct ChannelMentionDispatchArgs<'a> {
    pub org: &'a str,
    pub room: &'a str,
    pub room_kind: &'a str,
    pub topic: &'a str,
    pub post_id: &'a str,
    pub client_id: &'a str,
    pub body: &'a str,
    pub explicit_silent: bool,
    pub mode: ChannelMentionMode<'a>,
}

pub(in crate::daemon) struct ChannelMentionResolution {
    pub meta: crate::store::human_threads::HumanPostMeta,
    pub deliveries: Vec<Value>,
}
