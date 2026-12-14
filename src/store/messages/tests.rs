#[cfg(test)]
mod index_tests {
    use super::super::*;
    use crate::store::agents::NewAgent;
    use crate::store::{Sender, Store};

    fn open() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("cadence.sqlite3")).unwrap();
        (dir, store)
    }

    fn register(store: &Store, alias: &str, dir: &std::path::Path) {
        store
            .register_agent(&NewAgent {
                alias,
                provider: "fake",
                endpoint_kind: "managed",
                role: "worker",
                cwd: dir.to_str().unwrap(),
                sandbox: "read-only",
                instructions: None,
                params: None,
                team_role: None,
                model_policy: None,
            })
            .unwrap();
    }

    fn index<'a>(
        store: &Store,
        alias: &str,
        states: &'a [String],
        from: Option<&'a str>,
    ) -> MessageIndexPage {
        store
            .message_index(
                alias,
                &MessageIndexQuery {
                    states,
                    from,
                    source: None,
                    since: None,
                    limit: 20,
                    include_app: false,
                    allowed_issues: None,
                    denied_tasks: None,
                    denied_issues: None,
                    exclude_cloud: false,
                },
            )
            .unwrap()
    }

    #[test]
    fn index_omits_body_result_and_turn_token() {
        let (dir, store) = open();
        register(&store, "worker", dir.path());
        register(&store, "pm", dir.path());
        let secret = "turn-token-secret-body";
        store
            .enqueue("worker", secret, None, "m-run", "user")
            .unwrap();
        store.mark_running("m-run", "pty-secret-token").unwrap();
        store
            .enqueue_sent(
                "worker",
                "from-pm-body",
                None,
                "m-pm",
                "user",
                None,
                &Sender::Agent("pm".into()),
            )
            .unwrap();
        let page = index(&store, "worker", &[], None);
        assert_eq!(page.rows.len(), 2);
        let running = page.rows.iter().find(|row| row.id == "m-run").unwrap();
        assert!(running.awaiting_report || running.state == "running");
        assert_eq!(running.body_chars, secret.chars().count() as i64);
        let encoded = serde_json::to_string(&running.to_json()).unwrap();
        for leaked in [secret, "pty-secret-token", "from-pm-body"] {
            assert!(!encoded.contains(leaked), "{encoded}");
        }
        for key in ["body", "turn_id", "result", "error", "sender_uid"] {
            assert!(running.to_json().get(key).is_none(), "{key}");
        }
        let from_pm = index(&store, "worker", &[], Some("pm"));
        assert_eq!(from_pm.rows.len(), 1);
        assert_eq!(from_pm.rows[0].id, "m-pm");
        assert_eq!(from_pm.rows[0].to_json()["from"], "pm");
        let queued_states = ["queued".to_string()];
        let queued = index(&store, "worker", &queued_states, None);
        assert_eq!(queued.rows.len(), 1);
        assert_eq!(queued.rows[0].id, "m-pm");
    }
}

/// CAD-1700: the master push stamp and the ordered queue it reports.
#[cfg(test)]
mod master_stamp_tests {
    use serde_json::json;

    use crate::store::agents::NewAgent;
    use crate::store::{NewEntry, Store, KIND_MESSAGE, ROLE_SYSTEM};

    fn open() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("cadence.sqlite3")).unwrap();
        store
            .register_agent(&NewAgent {
                alias: "master",
                provider: "fake",
                endpoint_kind: "managed",
                role: "worker",
                cwd: dir.path().to_str().unwrap(),
                sandbox: "read-only",
                instructions: None,
                params: None,
                team_role: None,
                model_policy: None,
            })
            .unwrap();
        (dir, store)
    }

    #[test]
    fn master_stamp_moves_on_enqueue_run_finish_and_thread_entry() {
        let (_dir, store) = open();
        let quiet = store.master_stamp("master").unwrap();
        assert_eq!(
            store.master_stamp("master").unwrap(),
            quiet,
            "an idle master is stable"
        );

        store
            .enqueue("master", "one", None, "m-1", "operator")
            .unwrap();
        let queued = store.master_stamp("master").unwrap();
        assert_ne!(queued, quiet, "enqueue moves the stamp");
        assert_eq!(queued.2, 1, "one queued message is counted");

        store.mark_running("m-1", "tok").unwrap();
        let running = store.master_stamp("master").unwrap();
        assert_ne!(running, queued, "starting the turn moves the stamp");
        assert_eq!((running.1, running.2), (1, 0), "one running, none queued");

        store.ensure_thread("master").unwrap();
        store
            .thread_append(
                "master",
                NewEntry {
                    role: ROLE_SYSTEM,
                    kind: KIND_MESSAGE,
                    text: "a step",
                    payload: None,
                    message_id: Some("m-1"),
                },
            )
            .unwrap();
        let entry = store.master_stamp("master").unwrap();
        assert!(
            entry.3 > running.3,
            "a thread entry moves the newest entry seq"
        );

        store
            .finish_running("m-1", "completed", &json!({"text": "done"}), None)
            .unwrap()
            .unwrap();
        assert_ne!(
            store.master_stamp("master").unwrap(),
            entry,
            "finishing the turn moves the stamp"
        );
    }

    /// CAD-1700: the pane's queue projection is complete rather than a
    /// 20-row page, in delivery order, and carries each message's
    /// conversation from the one narrow join. An enqueue writes the
    /// message's operator note when the alias has a home thread, so every
    /// master row resolves home; an alias with no home thread drops the
    /// note (the documented CLI/unattributed path), so its row is NULL.
    #[test]
    fn queued_metadata_is_complete_and_carries_conversations() {
        let (_dir, store) = open();
        let home = store.ensure_thread("master").unwrap().id;
        for i in 1..=25 {
            let id = format!("m{i}");
            store.enqueue("master", &id, None, &id, "operator").unwrap();
        }
        let queued = store.queued_metadata("master").unwrap();
        assert_eq!(
            queued.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            (1..=25).map(|i| format!("m{i}")).collect::<Vec<_>>(),
            "the projection is complete and in delivery order"
        );
        assert_eq!(queued[19].0, "m20", "the predecessor is represented");
        assert_eq!(queued[20].0, "m21", "the 21st message is represented");
        assert!(
            queued
                .iter()
                .all(|(_, conversation)| conversation.as_deref() == Some(home.as_str())),
            "every enqueued master message resolves its home conversation"
        );
        // A canonical message whose note was dropped: w1 has an agent but
        // no home thread, so its enqueue note lands nowhere.
        store
            .register_agent(&NewAgent {
                alias: "w1",
                provider: "fake",
                endpoint_kind: "managed",
                role: "worker",
                cwd: _dir.path().to_str().unwrap(),
                sandbox: "read-only",
                instructions: None,
                params: None,
                team_role: None,
                model_policy: None,
            })
            .unwrap();
        store
            .enqueue("w1", "unthreaded", None, "w-note", "operator")
            .unwrap();
        assert_eq!(
            store.queued_metadata("w1").unwrap(),
            vec![("w-note".to_string(), None::<String>)],
            "a queued message with no thread note has no conversation"
        );
    }
}
