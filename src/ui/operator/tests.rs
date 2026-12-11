/// A board session's display actor is not the policy key: the named
/// handle is. Using `Caller::actor()` here made every project
/// unreadable for a real board session (cad1452).
#[test]
fn a_board_session_maps_to_the_user_spelling_not_the_display_actor() {
    let named = Caller::Named(Named {
        actor: "Fable Chen <fable@example.com> (board)".into(),
        author: "usr_fable".into(),
        sub: "sub_fable".into(),
        operator: false,
    });
    assert_eq!(caller_spelling(&named), "users/usr_fable");
    assert_eq!(
        caller_spelling(&Caller::Operator("operator (ui)".into())),
        "operator"
    );
    assert_eq!(
        caller_spelling(&Caller::Agent("pane-3".into())),
        "agents/pane-3"
    );
}
use super::*;

fn dedicated_fixture() -> ServeOpts {
    ServeOpts {
        board_public_only: true,
        public: Some(super::super::PublicBoard {
            host: "board.example.test".into(),
            issuer: "https://api.example.test".into(),
            company: "workspace".into(),
            authorize_url: "https://app.example.test/v2/board/authorize".into(),
        }),
        ..ServeOpts::default()
    }
}

#[test]
fn dedicated_login_uses_portal_and_intent_cookie() {
    let opts = dedicated_fixture();
    let mut not_public_only = opts.clone();
    not_public_only.board_public_only = false;
    assert!(validate_dedicated_config(&not_public_only, "fixture-board".into()).is_err());
    assert_eq!(
        validate_dedicated_config(&opts, "fixture-board".into())
            .unwrap()
            .as_deref(),
        Some("fixture-board")
    );
    let response = platform_login(
        &opts,
        "to=https%3A%2F%2Fboard.example.test%2Fprojects",
        Some("fixture-board"),
    );
    assert_eq!(response.status_code().0, 302);
    let header = |name: &'static str| {
        response
            .headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .unwrap()
            .value
            .as_str()
            .to_owned()
    };
    let location = header("Location");
    let cookie = header("Set-Cookie");
    assert!(location
        .starts_with("https://app.example.test/v2/board/authorize?deployment=fixture-board&to="));
    let state = location.split("&state=").nth(1).unwrap();
    assert_eq!(state.len(), 64);
    assert!(cookie.starts_with(&format!("{INTENT_COOKIE}={state};")));
    assert!(cookie.contains("Secure; HttpOnly; SameSite=Lax; Max-Age=300"));
    assert_eq!(
        platform_read("/__platform/callback", Some("fixture-board"))
            .status_code()
            .0,
        200
    );
    assert_eq!(
        platform_read("/__platform/callback", None).status_code().0,
        302
    );
    assert!(safe_dedicated_to("https://board.example.test/%5cevil", &opts).is_none());
}

#[test]
fn dedicated_session_refuses_missing_and_mismatched_intent() {
    let opts = dedicated_fixture();
    let state_dir = tempfile::tempdir().unwrap();
    for (body, cookie) in [
            (r#"{"assertion":"x"}"#, "__Host-aos-board-intent=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            (r#"{"assertion":"x","state":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#, "__Host-aos-board-intent=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            (r#"{"assertion":"x","state":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, ""),
        ] {
            let mut request: Request = tiny_http::TestRequest::new()
                .with_method(tiny_http::Method::Post)
                .with_body(body)
                .with_header(Header::from_bytes("Host", "board.example.test").unwrap())
                .with_header(Header::from_bytes("Origin", "https://board.example.test").unwrap())
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
                .with_header(Header::from_bytes("Cookie", cookie).unwrap())
                .into();
            let response = platform_session(&mut request, state_dir.path(), &opts, Some("fixture-board"));
            assert_eq!(response.status_code().0, 403);
            assert!(response.headers().iter().any(|h| h.field.equiv("Set-Cookie") && h.value.as_str() == CLEAR_INTENT));
        }
    let mut request: Request = tiny_http::TestRequest::new()
            .with_method(tiny_http::Method::Post)
            .with_body(r#"{"assertion":"x","state":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#)
            .with_header(Header::from_bytes("Host", "board.example.test").unwrap())
            .with_header(Header::from_bytes("Origin", "https://board.example.test").unwrap())
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            .with_header(Header::from_bytes("Cookie", "__Host-aos-board-intent=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap())
            .into();
    // A matching intent reaches the existing daemon RPC; this fixture has no daemon.
    let response = platform_session(&mut request, state_dir.path(), &opts, Some("fixture-board"));
    assert_ne!(response.status_code().0, 403);
    assert!(response
        .headers()
        .iter()
        .any(|h| h.field.equiv("Set-Cookie") && h.value.as_str() == CLEAR_INTENT));
}

#[test]
fn agent_uid_socket_never_becomes_operator_on_either_fallback_arm() {
    for fallback in [
        Attribution::NoAgent,
        Attribution::Foreign("other uid".into()),
    ] {
        let attribution = agent_uid_attribution(Some(2000), Some(2000), fallback);
        assert_eq!(attribution, Attribution::AgentUid);
        assert_eq!(
            decide(
                Some(Held::Operator),
                attribution.clone(),
                ("session", "required"),
            ),
            Verdict::Stolen(crate::agent_uid::AGENT_USER.to_string())
        );
        assert!(matches!(
            decide(None, attribution, ("session", "required")),
            Verdict::Refuse("caller_identity", _)
        ));
    }
    assert_eq!(
        agent_uid_attribution(Some(3000), Some(2000), Attribution::NoAgent),
        Attribution::NoAgent,
    );
    let missing = agent_uid_attribution(None, Some(2000), Attribution::NoAgent);
    assert!(matches!(missing, Attribution::Unknown(_)));
    assert!(matches!(
        decide(Some(Held::Operator), missing, ("session", "required")),
        Verdict::Refuse("caller_identity", _)
    ));
}

#[test]
fn configured_uid_guard_refuses_record_drift_and_unbound_server() {
    assert_eq!(pinned_agent_uid(None, None).unwrap(), None);
    assert_eq!(
        pinned_agent_uid(Some(2000), Some(2000)).unwrap(),
        Some(2000)
    );
    assert!(pinned_agent_uid(None, Some(2000)).is_err());
    assert!(pinned_agent_uid(Some(3000), Some(2000)).is_err());
    for host in ["0.0.0.0", "::", "localhost"] {
        let opts = ServeOpts {
            host: host.into(),
            port: 3115,
            ..ServeOpts::default()
        };
        assert!(concrete_board_server(&opts).is_err(), "{host}");
    }
    let opts = ServeOpts {
        host: "127.0.0.1".into(),
        port: 3115,
        ..ServeOpts::default()
    };
    assert_eq!(
        concrete_board_server(&opts).unwrap(),
        "127.0.0.1:3115".parse().unwrap()
    );
}

/// CAD-1129 / CAD-1194 acceptance (reviewer-written, cc13-sonnet-spec794).
/// In production the board relays every write over ITS OWN daemon
/// connection, which proves operator and carries no agent identity, so
/// this table is the only thing that keeps an agent off the install,
/// check, git-check, remove and restore routes. The class of every
/// explorer route is pinned here: only the three member verbs are
/// `AgentAllowed`; everything else is `OperatorOnly`.
#[test]
fn explorer_routes_are_operator_only_except_the_member_verbs() {
    for path in [
        "/api/app-installations/check",
        "/api/app-installations",
        "/api/app-installations/upload",
        "/api/app-catalog/install",
        "/api/app-catalog/git-check",
        "/api/app-favorites/default",
        "/api/app-requests/dismiss",
        "/api/app-installations/inst-1/update-check",
        "/api/app-installations/inst-1/automatic-updates",
        "/api/app-installations/inst-1/remove-preview",
        "/api/app-installations/inst-1/remove",
        "/api/app-installations/inst-1/restore",
        "/api/app-catalog/unlisted-future-route",
    ] {
        assert_eq!(
            route_class("POST", path),
            RouteClass::OperatorOnly,
            "{path} must be operator-only"
        );
    }
    for path in [
        "/api/app-catalog/request",
        "/api/app-favorites",
        "/api/app-favorites/opened",
    ] {
        assert_eq!(
            route_class("POST", path),
            RouteClass::AgentAllowed,
            "{path} is a member verb"
        );
    }
    // no explorer write may be read as a GET-class or session route.
    for path in [
        "/api/app-installations/check",
        "/api/app-catalog/install",
        "/api/app-installations/inst-1/remove",
    ] {
        for method in ["PUT", "PATCH", "DELETE"] {
            assert_eq!(
                route_class(method, path),
                RouteClass::OperatorOnly,
                "{method} {path}"
            );
        }
    }
}

#[test]
fn route_table_classifies_and_fails_closed() {
    let operator_only = WRITE_ROUTES
        .iter()
        .filter(|r| r.class == RouteClass::OperatorOnly)
        .count();
    assert!(operator_only >= 7, "the table lost operator-only routes");
    assert_eq!(
        route_class("POST", "/api/plans/CAD-1/approve"),
        RouteClass::OperatorOnly
    );
    // CAD-810 / CAD-821: every topic write is the operator's.
    for path in [
        "/api/topics",
        "/api/topics/topic-abc/subscribers",
        "/api/topics/topic-abc/posts",
        "/api/topics/topic-abc/requests",
    ] {
        assert_eq!(
            route_class("POST", path),
            RouteClass::OperatorOnly,
            "{path}"
        );
    }
    assert_eq!(
        route_class("POST", "/api/ideas/CAD-1/decide"),
        RouteClass::OperatorOnly
    );
    // Setup: creating an agent is the operator's, never an agent's.
    assert_eq!(route_class("POST", "/api/agents"), RouteClass::OperatorOnly);
    assert_eq!(
        route_class("POST", "/api/issues/CAD-1/answers"),
        RouteClass::OperatorOnly
    );
    assert_eq!(
        route_class("POST", "/api/issues/CAD-1/kickoff"),
        RouteClass::OperatorOnly
    );
    assert_eq!(
        route_class("POST", "/api/social-publishes/spub-1/send-now"),
        RouteClass::OperatorOnly
    );
    for path in [
        "/api/social-publish-starts",
        "/api/social-publishes/spub-1/reschedule",
    ] {
        assert_eq!(
            route_class("POST", path),
            RouteClass::OperatorOnly,
            "{path}"
        );
    }
    assert_eq!(
        route_class("POST", "/api/issues/CAD-1/comments"),
        RouteClass::AgentAllowed
    );
    assert_eq!(
        route_class("PATCH", "/api/issues/CAD-1"),
        RouteClass::AgentAllowed
    );
    assert_eq!(route_class("POST", "/api/issues"), RouteClass::AgentAllowed);
    // CAD-140: filing a report is creating an issue, same class.
    assert_eq!(
        route_class("POST", "/api/reports"),
        RouteClass::AgentAllowed
    );
    assert_eq!(route_class("POST", "/api/session"), RouteClass::Session);
    // CAD-777: the device exchange is a login credential like the link.
    assert_eq!(
        route_class("POST", "/api/session/device/code"),
        RouteClass::Session
    );
    assert_eq!(
        route_class("POST", "/api/session/device/poll"),
        RouteClass::Session
    );
    // CAD-1098: making a conversation is the operator's chat, on
    // either path; the board is never less strict than the RPC.
    for path in [
        "/api/threads/master/conversations",
        "/api/app-installations/install-1/conversations",
    ] {
        assert_eq!(
            route_class("POST", path),
            RouteClass::OperatorOnly,
            "{path}"
        );
        // Listed in one of the two declarations: the endpoint table for
        // migrated paths (CAD-1682), otherwise `WRITE_ROUTES`.
        assert!(
            WRITE_ROUTES.iter().any(|r| r.method == "POST"
                && r.class == RouteClass::OperatorOnly
                && matches(r.pattern, path))
                || crate::ui::endpoints::class_of("POST", path) == Some(RouteClass::OperatorOnly),
            "{path} must be listed, not left to the fail-closed default"
        );
    }
    // Unlisted writes are operator-only.
    assert_eq!(route_class("POST", "/api/launch"), RouteClass::OperatorOnly);
    assert_eq!(
        route_class("POST", "/api/epics/E-1/stage"),
        RouteClass::OperatorOnly
    );
    // An app approval is the operator's, like the plan's.
    assert_eq!(
        route_class("POST", "/api/apps/demo/studio/approve"),
        RouteClass::OperatorOnly
    );
    // The app's default team and "Add worker" are the operator's too
    // (CAD-577).
    assert_eq!(
        route_class("POST", "/api/apps/demo/studio/team"),
        RouteClass::OperatorOnly
    );
    assert_eq!(
        route_class("POST", "/api/apps/demo/studio/worker"),
        RouteClass::OperatorOnly
    );
    // CAD-577 revoke and CAD-580 wiki both sit after approve.
    assert_eq!(
        route_class("POST", "/api/apps/demo/studio/revoke"),
        RouteClass::OperatorOnly
    );
    assert_eq!(
        route_class("PUT", "/api/wiki/file"),
        RouteClass::AgentAllowed
    );
    assert_eq!(
        route_class("POST", "/api/wiki/rm"),
        RouteClass::AgentAllowed
    );
    assert_eq!(
        route_class("DELETE", "/api/issues/CAD-1"),
        RouteClass::OperatorOnly
    );
    assert_eq!(
        route_class("POST", "/api/issues//comments"),
        RouteClass::OperatorOnly
    );
}

/// Every row of the caller table, including the proven-proxy rows no
/// integration test can reach.
#[test]
fn the_caller_table() {
    let agent = || Attribution::Agent("pane-a".into());
    let proxy = |l: &str| Attribution::Proxy(Ok(format!("{l} (tailscale)")));
    let op = || Some(Held::Operator);
    let required = ("operator_session_required", "sign in");
    let member = || {
        Some(Held::Named(Named {
            actor: "Fable <f@e.co> (board)".into(),
            author: "fable".into(),
            sub: "sub_fable".into(),
            operator: false,
        }))
    };
    // With a session.
    assert_eq!(
        decide(op(), agent(), required),
        Verdict::Stolen("pane-a".into())
    );
    assert_eq!(
        decide(op(), proxy("fable@example.com"), required),
        Verdict::Operator("fable@example.com (tailscale)".into())
    );
    assert!(matches!(
        decide(op(), Attribution::Proxy(Err("no login".into())), required),
        Verdict::Refuse("caller_identity", _)
    ));
    assert_eq!(
        decide(op(), Attribution::NoAgent, required),
        Verdict::Operator(UI_ACTOR.into())
    );
    // Another uid's live socket (sshd, tailscaled) is excused; a
    // socket that is gone (an early-closed replay) is not.
    assert_eq!(
        decide(op(), Attribution::Foreign("sshd".into()), required),
        Verdict::Operator(UI_ACTOR.into())
    );
    assert!(matches!(
        decide(op(), Attribution::Unknown("socket gone".into()), required),
        Verdict::Refuse("caller_identity", _)
    ));
    // A named public session carries its own actor (CAD-526) and is
    // subject to the same agent/attribution rules.
    assert_eq!(
        decide(member(), Attribution::NoAgent, required),
        Verdict::Named(Named {
            actor: "Fable <f@e.co> (board)".into(),
            author: "fable".into(),
            sub: "sub_fable".into(),
            operator: false,
        })
    );
    assert_eq!(
        decide(member(), agent(), required),
        Verdict::Stolen("pane-a".into())
    );
    assert!(matches!(
        decide(member(), Attribution::Unknown("x".into()), required),
        Verdict::Refuse("caller_identity", _)
    ));
    assert!(matches!(
        decide(None, Attribution::Foreign("sshd".into()), required),
        Verdict::Refuse("caller_identity", _)
    ));
    // Without one: never the operator, whatever the peer.
    assert_eq!(
        decide(None, agent(), required),
        Verdict::Agent("pane-a".into())
    );
    assert!(matches!(
        decide(None, Attribution::NoAgent, required),
        Verdict::Refuse("operator_session_required", _)
    ));
    assert!(matches!(
        decide(None, proxy("fable@example.com"), required),
        Verdict::Refuse("operator_session_required", _)
    ));
    assert!(matches!(
        decide(None, Attribution::Unknown("x".into()), required),
        Verdict::Refuse("caller_identity", _)
    ));
    // The public surface's sessionless refusal carries its own code.
    assert!(matches!(
        decide(
            None,
            Attribution::NoAgent,
            ("board_session_required", "sign in through your workspace"),
        ),
        Verdict::Refuse("board_session_required", _)
    ));
}

#[test]
fn cookie_attributes() {
    let opts = ServeOpts {
        port: 3123,
        ..Default::default()
    };
    assert_eq!(
        cookie_name(&opts, Origin::Loopback),
        "cadence_operator_3123"
    );
    assert_eq!(
        cookie_name(&opts, Origin::Tailnet),
        "__Host-cadence_operator_3123"
    );
    assert_eq!(cookie_name(&opts, Origin::Public), PUBLIC_COOKIE);
    let l = cookie_attrs(Origin::Loopback, 60);
    assert!(l.contains("HttpOnly") && l.contains("SameSite=Strict") && l.contains("Path=/"));
    assert!(!l.contains("Secure") && !l.contains("Domain"));
    assert!(cookie_attrs(Origin::Tailnet, 60).contains("Secure"));
    // The contract's public-cookie set (§7): `__Host-` name, Secure,
    // Path=/, no Domain, HttpOnly, SameSite=Lax, 60-minute ceiling.
    let p = cookie_attrs(Origin::Public, 99999);
    assert!(p.contains("Secure") && p.contains("Path=/") && p.contains("HttpOnly"));
    assert!(p.contains("SameSite=Lax") && !p.contains("Domain"));
    assert!(p.contains("Max-Age=3600"), "{p}");
}

/// CAD-1950 acceptance.
///
/// Changing a project's policy is the board owner's decision. The route is
/// declared operator-only in the endpoint table, and the rule `admit` runs
/// for that class refuses a signed-in `member` — while the owner's own role
/// passes the same call, so the refusal is the member rule and not a rule
/// that refuses everyone.
///
/// Authored independently of the implementation: a separate agent was given
/// the requirement and the production seam (`admit_operator_class`), not the
/// diff. It was shown to bite by flipping the endpoint row's class to
/// `AgentAllowed`, observing this test fail on the class assertion, then
/// restoring it. That is not the merge verdict — reviews and the operator's
/// approval still decide this PR.
#[test]
fn a_member_cannot_change_a_project_policy() {
    use crate::ui::endpoints;
    use std::io::Read;

    const METHOD: &str = "POST";
    const PATH: &str = "/api/projects/pay/policy";
    let what = format!("{METHOD} {PATH}");

    // 1. The table declares the route operator-only — the class whose
    //    rule the second half of this test drives.
    assert_eq!(
        endpoints::class_of(METHOD, PATH),
        Some(RouteClass::OperatorOnly),
        "{what} must be declared OperatorOnly: a member must not decide a project's policy"
    );

    // A member refusal returns before the request or the state dir are
    // read, so an empty request and any path stand in for a real one.
    let request: Request = tiny_http::TestRequest::new().into();
    let state_dir = std::path::Path::new("/nonexistent/cad-1950");
    let opts = ServeOpts::default();
    let signed_in = |operator: bool| {
        Caller::Named(Named {
            actor: "Fable Chen <fable@example.com> (board)".into(),
            author: "usr_fable".into(),
            sub: "sub_fable".into(),
            operator,
        })
    };

    // 2. A signed-in member is refused on the member-role rule.
    let refused = admit_operator_class(&request, state_dir, &opts, &signed_in(false), &what)
        .expect_err("a member must not be admitted to an operator-only route");
    assert_eq!(
        refused.status_code().0,
        403,
        "{what} must refuse a member with 403"
    );
    let mut body = String::new();
    refused
        .into_reader()
        .read_to_string(&mut body)
        .expect("the refusal carries a readable body");
    let refusal: Value = serde_json::from_str(&body).expect("the refusal is JSON");
    assert_eq!(
        refusal["check"], "member_role",
        "{what} must refuse a member on the member-role rule, got {body}"
    );

    // 3. Control: the owner's role passes the same call.
    match admit_operator_class(&request, state_dir, &opts, &signed_in(true), &what) {
        Ok(()) => {}
        Err(refusal) => panic!(
            "{what} must admit the board owner's role, refused {}",
            refusal.status_code().0
        ),
    }
}

/// CAD-2092 independent HTTP peer acceptance. Authored from the ticket, not
/// the implementation (AGENTS.md "Gates and security work"): the HTTP peer
/// must be at least as strict as the daemon RPCs (`agent_skills_set` and
/// `agent_tools_set`). Both routes are explicitly declared `OperatorOnly`
/// alongside `/api/agents/*/instructions`, refuse an agent caller and a
/// non-operator member at `admit_operator_class`, admit the owner positive
/// control, and reject extra/malformed body fields before relaying to the
/// daemon.
#[test]
fn agent_skills_and_tools_routes_are_operator_only_and_reject_extra_fields() {
    use std::io::Read;

    let read_json = |resp: HttpResp| -> (u16, Value) {
        let status = resp.status_code().0;
        let mut body = String::new();
        resp.into_reader()
            .read_to_string(&mut body)
            .expect("HTTP response carries a readable body");
        let parsed: Value = serde_json::from_str(&body)
            .unwrap_or_else(|e| panic!("expected JSON response, got {body:?}: {e}"));
        (status, parsed)
    };

    let request: Request = tiny_http::TestRequest::new().into();
    let state_dir = std::path::Path::new("/nonexistent/cad-2092");
    let opts = ServeOpts::default();
    let signed_in = |operator: bool| {
        Caller::Named(Named {
            actor: "Fable Chen <fable@example.com> (board)".into(),
            author: "usr_fable".into(),
            sub: "sub_fable".into(),
            operator,
        })
    };

    // 1. Explicit OperatorOnly classification matching `/instructions`, and
    //    admission refuses agent and non-operator member callers while
    //    admitting the owner positive control.
    for path in [
        "/api/agents/worker/instructions",
        "/api/agents/worker/skills",
        "/api/agents/worker/tools",
    ] {
        assert_eq!(
            route_class("POST", path),
            RouteClass::OperatorOnly,
            "POST {path} must be OperatorOnly"
        );
        assert!(
            WRITE_ROUTES.iter().any(|r| r.method == "POST"
                && r.class == RouteClass::OperatorOnly
                && matches(r.pattern, path)),
            "POST {path} must be explicitly listed in WRITE_ROUTES as OperatorOnly"
        );
        for method in ["PUT", "PATCH", "DELETE"] {
            assert_eq!(
                route_class(method, path),
                RouteClass::OperatorOnly,
                "{method} {path} must stay OperatorOnly"
            );
        }

        let what = format!("POST {path}");

        let agent_refused = admit_operator_class(
            &request,
            state_dir,
            &opts,
            &Caller::Agent("worker".into()),
            &what,
        )
        .expect_err("an agent caller must be refused on operator-only agent config routes");
        let (status, body) = read_json(agent_refused);
        assert_eq!(status, 403, "{what} must refuse an agent caller with 403");
        assert_eq!(
            body["check"], "operator_only",
            "{what} must refuse an agent caller on operator_only, got {body}"
        );

        let member_refused =
            admit_operator_class(&request, state_dir, &opts, &signed_in(false), &what)
                .expect_err("a non-operator member must be refused on agent config routes");
        let (status, body) = read_json(member_refused);
        assert_eq!(status, 403, "{what} must refuse a member caller with 403");
        assert_eq!(
            body["check"], "member_role",
            "{what} must refuse a member caller on member_role, got {body}"
        );

        // Positive control: the board owner passes the same gate.
        match admit_operator_class(&request, state_dir, &opts, &signed_in(true), &what) {
            Ok(()) => {}
            Err(refusal) => panic!(
                "{what} must admit the board owner's role, refused {}",
                refusal.status_code().0
            ),
        }
    }

    // 2. Route matching and strict body rejection before the daemon relay:
    //    unknown/forged extra fields and non-string/missing arrays return
    //    400 directly from `agent_action`.
    assert_eq!(
        crate::ui::home::agent_action_route("/api/agents/worker/skills"),
        Some(("worker", "skills"))
    );
    assert_eq!(
        crate::ui::home::agent_action_route("/api/agents/worker/tools"),
        Some(("worker", "tools"))
    );

    let post_action = |path: &'static str, verb: &str, raw: &'static str| -> (u16, Value) {
        let mut req: Request = tiny_http::TestRequest::new()
            .with_method(tiny_http::Method::Post)
            .with_path(path)
            .with_body(raw)
            .into();
        read_json(crate::ui::home::agent_action(
            &mut req, state_dir, "worker", verb,
        ))
    };

    for (raw, expected_fragment) in [
        (r#"{"skills":["cadence"],"by":"operator"}"#, "by"),
        (r#"{"skills":["cadence"],"extra":true}"#, "extra"),
        (r#"{}"#, "skills"),
        (r#"{"skills":["cadence",42]}"#, "strings"),
    ] {
        let (status, body) = post_action("/api/agents/worker/skills", "skills", raw);
        assert_eq!(
            status, 400,
            "skills body {raw} must be rejected with 400, got {status} {body}"
        );
        let err = body["error"].as_str().unwrap_or_default();
        assert!(
            err.contains(expected_fragment),
            "skills error for {raw} should mention {expected_fragment:?}, got {err:?}"
        );
    }

    for (raw, expected_fragment) in [
        (r#"{"disabled_tools":["bash"],"actor":"operator"}"#, "actor"),
        (r#"{"disabled_tools":["bash"],"extra":1}"#, "extra"),
        (r#"{}"#, "tools"),
        (r#"{"disabled_tools":["bash",1]}"#, "strings"),
    ] {
        let (status, body) = post_action("/api/agents/worker/tools", "tools", raw);
        assert_eq!(
            status, 400,
            "tools body {raw} must be rejected with 400, got {status} {body}"
        );
        let err = body["error"].as_str().unwrap_or_default();
        assert!(
            err.contains(expected_fragment),
            "tools error for {raw} should mention {expected_fragment:?}, got {err:?}"
        );
    }
}

#[test]
fn lane_snapshot_undo_route_is_operator_only_and_refuses_agents_and_members() {
    use std::io::Read;

    let read_json = |resp: HttpResp| -> (u16, Value) {
        let status = resp.status_code().0;
        let mut body = String::new();
        resp.into_reader()
            .read_to_string(&mut body)
            .expect("HTTP response carries a readable body");
        let parsed: Value = serde_json::from_str(&body)
            .unwrap_or_else(|e| panic!("expected JSON response, got {body:?}: {e}"));
        (status, parsed)
    };

    let path = "/api/issues/CAD-1/lane/snapshot-undo";
    assert_eq!(route_class("POST", path), RouteClass::OperatorOnly);
    assert!(WRITE_ROUTES.iter().any(|r| r.method == "POST"
        && r.class == RouteClass::OperatorOnly
        && matches(r.pattern, path)));
    assert_eq!(
        crate::ui::lane::write_target("CAD-1/lane/snapshot-undo"),
        Some(("CAD-1", "snapshot-undo"))
    );

    let request: Request = tiny_http::TestRequest::new().into();
    let state_dir = std::path::Path::new("/nonexistent/cad-3086");
    let opts = ServeOpts::default();
    let what = format!("POST {path}");

    let agent_refused = admit_operator_class(
        &request,
        state_dir,
        &opts,
        &Caller::Agent("worker".into()),
        &what,
    )
    .expect_err("agent caller must be refused on lane snapshot-undo");
    let (status, body) = read_json(agent_refused);
    assert_eq!(status, 403);
    assert_eq!(body["check"], "operator_only");

    let non_operator = Caller::Named(Named {
        actor: "Fable Chen <fable@example.com> (board)".into(),
        author: "usr_fable".into(),
        sub: "sub_fable".into(),
        operator: false,
    });
    let member_refused = admit_operator_class(&request, state_dir, &opts, &non_operator, &what)
        .expect_err("non-operator member must be refused on lane snapshot-undo");
    let (status, body) = read_json(member_refused);
    assert_eq!(status, 403);
    assert_eq!(body["check"], "member_role");

    let operator = Caller::Named(Named {
        actor: "Fable Chen <fable@example.com> (board)".into(),
        author: "usr_fable".into(),
        sub: "sub_fable".into(),
        operator: true,
    });
    if let Err(refusal) = admit_operator_class(&request, state_dir, &opts, &operator, &what) {
        panic!(
            "board operator must pass admission, refused {}",
            refusal.status_code().0
        );
    }
}
