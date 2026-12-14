#[cfg(test)]
mod read_admit_tests {
    use super::super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Probe {
        Read,
        Write,
    }

    impl ReadRoute for Probe {
        fn is_read_route(&self) -> bool {
            *self == Probe::Read
        }
    }

    fn admit(_: &Request, _: &Path, _: &ServeOpts) -> std::result::Result<(), HttpResp> {
        Ok(())
    }

    fn refuse(_: &Request, _: &Path, _: &ServeOpts) -> std::result::Result<(), HttpResp> {
        Err(err_response(403, "refused"))
    }

    fn request() -> Request {
        tiny_http::TestRequest::new().with_path("/api/probe").into()
    }

    #[test]
    fn no_matched_route_continues_the_chain() {
        let mut request = request();
        let response = read_admit::<Probe>(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            None,
            admit,
            |_, _| panic!("handler must not run without a route"),
        );
        assert!(response.is_none());
    }

    #[test]
    fn a_write_route_is_405_before_any_guard_or_handler() {
        fn must_not_admit(
            _: &Request,
            _: &Path,
            _: &ServeOpts,
        ) -> std::result::Result<(), HttpResp> {
            panic!("admission ran before the 405")
        }

        let mut request = request();
        let response = read_admit(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            Some(Probe::Write),
            must_not_admit,
            |_, _| panic!("handler must not run for a write route"),
        )
        .expect("a matched route answers");
        assert_eq!(response.status_code(), StatusCode(405));
    }

    #[test]
    fn a_refused_read_never_reaches_the_handler() {
        let mut request = request();
        let response = read_admit(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            Some(Probe::Read),
            refuse,
            |_, _| panic!("handler must not run for a refused caller"),
        )
        .expect("a matched route answers");
        assert_eq!(response.status_code(), StatusCode(403));
    }

    #[test]
    fn the_real_operator_read_guard_refuses_an_anonymous_caller() {
        let state = tempfile::tempdir().expect("temporary state directory");
        let mut request = request();
        let response = read_admit(
            &mut request,
            state.path(),
            &ServeOpts::default(),
            Some(Probe::Read),
            operator::admit_operator_read,
            |_, _| panic!("handler must not run for an anonymous caller"),
        )
        .expect("a matched route answers");
        assert_ne!(response.status_code(), StatusCode(200));
        assert_ne!(response.status_code(), StatusCode(405));
    }

    #[test]
    fn an_admitted_read_reaches_its_handler_once() {
        let mut request = request();
        let mut calls = 0;
        let response = read_admit(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            Some(Probe::Read),
            admit,
            |_, route| {
                calls += 1;
                assert_eq!(route, Probe::Read);
                json_response(json!({"ok": true}))
            },
        )
        .expect("a matched route answers");
        assert_eq!(calls, 1);
        assert_eq!(response.status_code(), StatusCode(200));
    }
}

#[cfg(test)]
mod write_lock_tests {
    use super::super::*;
    use std::time::Instant;

    #[test]
    fn a_held_writer_answers_after_its_budget() {
        let held = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        assert!(acquire_write_lock(Duration::from_millis(50)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(50));
        drop(held);
        assert!(acquire_write_lock(Duration::from_millis(50)).is_some());
    }

    #[test]
    fn a_busy_board_answers_a_retryable_refusal() {
        let response = board_busy_response();
        assert_eq!(response.status_code(), StatusCode(503));
        assert!(
            response
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "a busy board must tell the client when to retry"
        );
    }

    #[test]
    fn every_write_method_is_serialized_including_put() {
        for method in [Method::Post, Method::Patch, Method::Delete, Method::Put] {
            assert!(
                serialized_write(&method, "/api/wiki/items/x/files/y"),
                "{method:?} writes and must take the one writer"
            );
        }
        for method in [Method::Get, Method::Head] {
            assert!(
                !serialized_write(&method, "/api/health"),
                "{method:?} is a read"
            );
        }
        for path in [
            "/api/session/device/code",
            "/api/session/device/poll",
            "/api/app-installations/inst-1/screens/main/mount",
            "/api/app-installations/inst-1/screens/main/m%6funt",
            "/api/app-screen-tools/revoke",
            "/api/app-screen-tools/%72evoke",
            "/api/app-screen-services/call",
            "/api/app-screen-services/%63all",
        ] {
            assert!(
                !serialized_write(&Method::Post, path),
                "{path} stays exempt from the global POST write lock"
            );
            assert!(
                !serialized_write(&Method::Post, &format!("{path}?retry=1")),
                "a query string does not bypass the exemption for {path}"
            );
        }
        assert!(
            serialized_write(&Method::Post, "/api/app-screen-services/%ZZcall"),
            "malformed percent encoding must fail closed under serialized_write"
        );
        for path in [
            "/api/app-screen-services/slot-prepare",
            "/api/app-screen-services/slot-confirm",
            "/api/app-screen-tools/invoke",
            "/api/app-installations/inst-1/upgrade",
        ] {
            assert!(
                serialized_write(&Method::Post, path),
                "{path} remains serialized under the global POST write lock"
            );
        }
        for method in [Method::Put, Method::Patch, Method::Delete] {
            assert!(
                serialized_write(&method, "/api/app-screen-services/call"),
                "non-POST {method:?} cannot claim the POST-only exemption"
            );
        }
        assert!(serialized_write(&Method::Post, "/api/session"));
    }

    #[test]
    fn cad2534_screen_service_write_lock_and_slot_prepare_guard() {
        let state = tempfile::tempdir().expect("state dir");
        let opts = ServeOpts::default();
        let host = operator::board_host(opts.port);
        let cookie = format!("cadence_operator_{}=tok-1", opts.port);
        const WRITE_BODY: &str =
            r#"{"action_token":"act-1","operation":"records.create","args":{}}"#;
        const READ_BODY: &str = r#"{"action_token":"act-1","operation":"records.list","args":{}}"#;
        let service_req = |body: &'static str| -> Request {
            tiny_http::TestRequest::new()
                .with_method(Method::Post)
                .with_path("/api/app-screen-services/call")
                .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
                .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
                .with_body(body)
                .into()
        };
        let _held = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let body_json = |resp: HttpResp| -> Value {
            serde_json::from_reader(resp.into_reader()).expect("JSON response")
        };

        // Write screen service call must contend on WRITE_LOCK and fail closed with 503.
        let mut write_req = service_req(WRITE_BODY);
        let (write_resp, write_mutated) = app_screens::service_with_lock_wait(
            &mut write_req,
            state.path(),
            &opts,
            "app_screen_service_call",
            false,
            Duration::from_millis(30),
        );
        assert_eq!(write_resp.status_code(), StatusCode(503));
        assert!(
            !write_mutated,
            "busy refusal must not invalidate read_model"
        );
        assert!(
            write_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "503 response must include Retry-After"
        );
        assert_eq!(body_json(write_resp)["code"], "resource_busy");

        // Read screen service call bypasses WRITE_LOCK, reaches client::rpc, and does not
        // invalidate read_model.
        let mut read_req = service_req(READ_BODY);
        let (read_resp, read_mutated) = app_screens::service_with_lock_wait(
            &mut read_req,
            state.path(),
            &opts,
            "app_screen_service_call",
            false,
            Duration::from_millis(30),
        );
        assert!(
            !read_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "read-only screen service call must not hit WRITE_LOCK busy refusal"
        );
        assert_eq!(
            body_json(read_resp)["code"],
            "daemon_unavailable",
            "read-only screen service call must bypass WRITE_LOCK and reach client::rpc"
        );
        assert!(
            !read_mutated,
            "read-only screen service call must not invalidate read_model"
        );

        // Slot prepare keeps outer serialized_write WRITE_LOCK and must not re-lock/deadlock.
        let mut slot_req: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_path("/api/app-screen-services/slot-prepare")
            .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
            .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
            .with_body(WRITE_BODY)
            .into();
        let (slot_resp, _) = app_screens::service_with_lock_wait(
            &mut slot_req,
            state.path(),
            &opts,
            "app_screen_service_slot_prepare",
            false,
            Duration::from_millis(30),
        );
        assert!(
            !slot_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "slot-prepare holds outer WRITE_LOCK and must not re-acquire or busy-refuse itself"
        );
        assert_eq!(
            body_json(slot_resp)["code"],
            "daemon_unavailable",
            "slot-prepare must proceed past the lock guard to client::rpc"
        );

        // Screen mount and tool revoke also execute without deadlocking while WRITE_LOCK is held.
        let mut mount_req: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_path("/api/app-installations/inst-1/screens/main/mount")
            .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
            .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
            .with_body(r"{}")
            .into();
        let mount_resp = app_screens::mount(&mut mount_req, state.path(), &opts, "inst-1", "main");
        assert!(
            !mount_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "screen mount must not hit WRITE_LOCK busy refusal"
        );
        assert_eq!(body_json(mount_resp)["code"], "daemon_unavailable");

        let mut revoke_req: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_path("/api/app-screen-tools/revoke")
            .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
            .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
            .with_body(r#"{"action_token":"act-1"}"#)
            .into();
        let revoke_resp = app_screens::tool_revoke(&mut revoke_req, state.path(), &opts);
        assert!(
            !revoke_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "screen tool revoke must not hit WRITE_LOCK busy refusal"
        );
        assert_eq!(body_json(revoke_resp)["code"], "daemon_unavailable");
    }

    #[test]
    fn a_busy_writer_returns_the_request_without_dispatching() {
        let state = tempfile::tempdir().expect("state dir");
        let pm = tempfile::tempdir().expect("pm dir");
        let request = || -> Request {
            tiny_http::TestRequest::new()
                .with_method(Method::Post)
                .with_path("/api/locale")
                .into()
        };

        let held = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let refused = run_serialized_write(
            request(),
            state.path(),
            pm.path(),
            &ServeOpts::default(),
            None,
            Duration::from_millis(50),
        );
        assert!(refused.is_some(), "a held writer must not dispatch");
        drop(held);

        assert!(
            run_serialized_write(
                request(),
                state.path(),
                pm.path(),
                &ServeOpts::default(),
                None,
                Duration::from_millis(50),
            )
            .is_none(),
            "a free writer dispatches and consumes the request"
        );
    }

    #[test]
    fn a_poisoned_lock_is_still_acquired() {
        let poisoned = std::thread::spawn(|| {
            let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            panic!("poison the board's write lock");
        });
        assert!(poisoned.join().is_err());
        let guard = acquire_write_lock(Duration::from_millis(50));
        assert!(guard.is_some(), "a poisoned lock is recovered, as before");
    }
}

#[cfg(test)]
mod protected_entry_host_tests {
    use super::super::*;

    #[test]
    fn cad2487_public_only_board_serves_handoff_only_on_pinned_host() {
        let state = tempfile::tempdir().unwrap();
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let board = "board.example.test";
        let entry = "entry.example.test";
        let opts = ServeOpts {
            port,
            allow_hosts: vec![board.into()],
            board_public_only: true,
            public: Some(crate::ui::PublicBoard {
                host: board.into(),
                issuer: "https://identity.example.test".into(),
                company: "co_test".into(),
                authorize_url: "https://identity.example.test/authorize".into(),
            }),
            credential_entry_origin: Some(format!("https://{entry}")),
            ..ServeOpts::default()
        };
        let id = "0b9c53a1-6f0e-4b7a-9a4e-1f4d7f4f1a2b";
        let handoff = format!("/connections/enroll/{id}");
        let scope = state.path();
        let local = format!("127.0.0.1:{port}");
        let cases = [
            (entry, handoff.as_str(), 200),
            (board, handoff.as_str(), 404),
            (entry, "/api/projects", 404),
            (entry, "/api/credential-requests", 404),
            (entry, "/api/session/device/code", 404),
            (local.as_str(), "/api/projects", 421),
        ];
        std::thread::scope(|threads| {
            threads.spawn(|| {
                for _ in 0..cases.len() {
                    let request = server
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap()
                        .unwrap();
                    handle(request, scope, scope, &opts, None);
                }
            });
            for (host, path, status) in cases {
                let (actual, body) =
                    cadence_agent::ui::http_get("127.0.0.1", port, path, host, &[]).unwrap();
                assert_eq!(actual, status, "{host}{path}: {body}");
                if status == 200 {
                    assert!(body.contains(&format!("https://{board}/connections/authorize/{id}")));
                    assert!(!body.contains("<input"), "handoff cannot collect secrets");
                }
            }
        });
    }
}

#[cfg(test)]
mod read_dispatch_tests {
    use super::super::*;

    /// The table's own tests call `bound.invalid()` directly, which is how
    /// CAD-1696's validators stayed declared-but-unenforced until CAD-1718.
    /// This drives the dispatcher, so removing the call there fails here
    /// (mutation-checked: without it the response is 404 from `agent_detail`).
    #[test]
    fn a_failing_validator_answers_before_the_handler() {
        let state = tempfile::tempdir().expect("state dir");
        let mut request: Request = tiny_http::TestRequest::new()
            .with_path("/api/agents/")
            .into();
        let bound =
            endpoints::resolve("GET", "/api/agents/").expect("the row binds an empty alias");
        assert!(
            bound.invalid().is_some(),
            "precondition: the empty alias fails its validator"
        );

        let response = read_dispatch(
            &mut request,
            state.path(),
            state.path(),
            &ServeOpts::default(),
            None,
            bound,
        );

        // The row's own pair, not a generic status, and never `agent_detail`.
        assert_eq!(response.status_code(), StatusCode(400));
    }

    /// The fail-closed arm of the class mapping: a read row declared with a
    /// write-only class is refused, never admitted with no guard.
    #[test]
    fn a_read_row_with_a_write_only_class_is_refused() {
        let state = tempfile::tempdir().expect("state dir");
        let request: Request = tiny_http::TestRequest::new().with_path("/x").into();
        for class in [
            operator::RouteClass::Session,
            operator::RouteClass::RecipientToken,
            operator::RouteClass::Refused,
        ] {
            let response = table_read_guard(class, &request, state.path(), &ServeOpts::default())
                .expect_err("a write-only class cannot guard a read");
            assert_eq!(response.status_code(), StatusCode(500), "{class:?}");
        }
    }
}
