use super::*;
fn status_reply(_name: &str) -> Vec<u8> {
    use crate::native_rtc::LifecycleState;
    use crate::native_rtc::control::ExecutionResult;
    crate::native_rtc::session::replies::encode_completion(
        &ReplyHeader {
            version: 1,
            endpoint_instance: 7,
            controller: ControllerIdentity {
                global_id: 11,
                serial: 13,
                instance: 17,
            },
            token: 19,
            operation: 3,
            result: 0,
        },
        LifecycleState::Ready,
        &ExecutionResult::Status {
            lifecycle_state: LifecycleState::Ready,
            status: crate::native_rtc::LiveGraphStatus {
                owned_links: 3,
                ..Default::default()
            },
        },
    )
    .unwrap()
}

fn rejected_status(result: i32) -> Reply {
    let completion = session::decode_completion(&status_reply("owner")).unwrap();
    Reply::SessionRejection(session::Rejection {
        header: ReplyHeader {
            result,
            ..completion.header
        },
        lifecycle: completion.lifecycle,
        error: crate::native_rtc::control::ControlError::new("session", "request rejected"),
    })
}

#[test]
fn status_retries_a_busy_rejection_until_a_terminal_result() {
    let completion =
        Reply::SessionCompletion(session::decode_completion(&status_reply("owner")).unwrap());
    let mut replies = [rejected_status(-libc::EBUSY), completion].into_iter();
    let reply = retry_busy_observation(
        &Command::Status,
        Instant::now() + STATUS_RETRY_WINDOW,
        || false,
        |_| Ok(replies.next().unwrap()),
    )
    .unwrap();
    assert!(matches!(reply, Reply::SessionCompletion(_)));
    assert!(replies.next().is_none());
}

#[test]
fn competing_clients_can_refresh_properties_but_never_repeat_mutations() {
    for (command, count) in [
        (Command::Properties("graph".into()), 2),
        (Command::Reset, 1),
    ] {
        let mut calls = 0;
        let _ = retry_busy_observation(
            &command,
            Instant::now() + STATUS_RETRY_WINDOW,
            || false,
            |_| {
                calls += 1;
                Ok(rejected_status(if calls == 1 {
                    -libc::EBUSY
                } else {
                    -libc::ESTALE
                }))
            },
        );
        assert_eq!(calls, count);
    }
}

#[test]
fn status_stops_on_other_rejections_unknown_outcome_deadline_and_cancellation() {
    for (deadline, stopped, response) in [
        (
            Instant::now() + STATUS_RETRY_WINDOW,
            false,
            Ok(rejected_status(-libc::ESTALE)),
        ),
        (
            Instant::now() + STATUS_RETRY_WINDOW,
            false,
            Err(ClientError::UnknownOutcome("timeout".into())),
        ),
        (Instant::now(), false, Ok(rejected_status(-libc::EBUSY))),
        (
            Instant::now() + STATUS_RETRY_WINDOW,
            true,
            Ok(rejected_status(-libc::EBUSY)),
        ),
    ] {
        let mut response = Some(response);
        let _ = retry_busy_observation(
            &Command::Status,
            deadline,
            || stopped,
            |_| response.take().unwrap(),
        );
        assert!(response.is_none());
    }
}

fn observation(bytes: &[u8]) -> Observation {
    let header = session::decode_completion(bytes).unwrap().header;
    Observation {
        binding: Binding::new(
            "/tmp/private/core".into(),
            "owner".into(),
            1,
            header.endpoint_instance,
        )
        .unwrap(),
        marker_name: "marker".into(),
        marker_instance: 1,
        candidates: BTreeMap::new(),
        owner: None,
        identity: Some(header.controller),
        owner_ready: true,
        instrument_bytes: None,
        instrument: None,
        uuid: Some("11111111-1111-1111-1111-111111111111".into()),
        marker_ready: true,
        capability: None,
        completion_seen: false,
        rejection_seen: false,
        max_token: 0,
        pending: Some(RequestHeader {
            version: envelope::VERSION,
            endpoint_instance: header.endpoint_instance,
            controller: header.controller,
            token: header.token,
            operation: header.operation,
            budget_ns: 1_000_000_000,
        }),
        matched: None,
        last_completion: None,
        failure: None,
        fatal: false,
    }
}
#[test]
fn uuid_is_bounded_canonical_and_nonzero() {
    assert!(validate_uuid("12345678-1234-1234-1234-123456789abc").is_ok());
    for uuid in [
        "00000000-0000-0000-0000-000000000000",
        "12345678-1234-1234-1234-123456789ABC",
        "1234567811234-1234-1234-123456789abc",
        "short",
    ] {
        assert!(validate_uuid(uuid).is_err());
    }
}
#[test]
fn native_pod_locator_uses_the_discovery_record_contract() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.pod");
    let bytes = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/data/native-session/record.pod"
    ));
    fs::write(&path, bytes).unwrap();
    let binding = Binding::from_locator(&path).unwrap();
    assert_eq!(binding.remote, "/tmp/private/core");
    assert_eq!(binding.node, "rtc.supervisor-1");
    assert_eq!(binding.owner_pid, u32::MAX);
    assert_eq!(binding.instance, i64::MAX);
    assert_eq!(
        binding.expected_uuid.as_deref(),
        Some("12345678-1234-1234-1234-123456789abc")
    );
    fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(Binding::from_locator(&path).is_err());
    fs::write(&path, [bytes.as_slice(), &[0; 8]].concat()).unwrap();
    assert!(Binding::from_locator(&path).is_err());
}

#[test]
fn saved_locator_is_bounded_hints_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.json");
    let hints = serde_json::json!({"version":1,"profile":session::PROFILE,"session_uuid":"11111111-1111-1111-1111-111111111111","remote":"/tmp/private/core","node":"owner","owner_pid":42,"instance":5});
    fs::write(&path, hints.to_string()).unwrap();
    let binding = Binding::from_locator(&path).unwrap();
    assert_eq!(binding.owner_pid, 42);
    assert!(binding.expected_uuid.is_some());
    fs::write(&path, format!(" \n\t{hints}")).unwrap();
    assert_eq!(Binding::from_locator(&path).unwrap().owner_pid, 42);
    let symlink = directory.path().join("link");
    std::os::unix::fs::symlink(&path, &symlink).unwrap();
    assert!(Binding::from_locator(&symlink).is_err());
    fs::write(&path, vec![b' '; 4097]).unwrap();
    assert!(Binding::from_locator(&path).is_err());
    let mut extra = hints.clone();
    extra["admitted"] = serde_json::json!(true);
    fs::write(&path, extra.to_string()).unwrap();
    assert!(Binding::from_locator(&path).is_err());
    let mut wrong = hints;
    wrong["profile"] = serde_json::json!(crate::native_rtc::session::requests::PROFILE);
    fs::write(&path, wrong.to_string()).unwrap();
    assert!(Binding::from_locator(&path).is_err());
}
#[test]
fn matching_terminal_precedes_later_retirement() {
    let bytes = status_reply("reply-status-simulator.pod");
    let mut state = observation(&bytes);
    state.observe(&bytes).unwrap();
    let at = state.matched.as_ref().unwrap().at;
    state.fail_at("removed", true, at + Duration::from_millis(1));
    assert!(matches!(
        state.terminal(at + Duration::from_secs(1)),
        Some(Ok(Reply::SessionCompletion(_)))
    ));
    assert!(state.healthy().is_err());
}
#[test]
fn earlier_retirement_fatal_evidence_and_late_terminal_do_not_complete() {
    let bytes = status_reply("reply-status-simulator.pod");
    let mut state = observation(&bytes);
    state.fail("removed", true);
    state.observe(&bytes).unwrap();
    assert!(state.matched.is_none());
    assert!(matches!(
        state.terminal(Instant::now() + Duration::from_secs(1)),
        Some(Err(_))
    ));
    let mut state = observation(&bytes);
    state.observe(&bytes).unwrap();
    state.fail("malformed", false);
    assert!(matches!(
        state.terminal(Instant::now() + Duration::from_secs(1)),
        Some(Err(_))
    ));
    let mut state = observation(&bytes);
    let deadline = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .unwrap();
    state.observe(&bytes).unwrap();
    assert!(state.terminal(deadline).is_none());
}
#[test]
fn malformed_and_conflicting_native_evidence_is_rejected() {
    let bytes = status_reply("reply-status-simulator.pod");
    let mut state = observation(&bytes);
    assert!(
        state
            .observe(&vec![0; envelope::LIFECYCLE_REPLY_BOUND + 1])
            .is_err()
    );
    let mut malformed = bytes.clone();
    malformed[0] = 0;
    assert!(state.observe(&malformed).is_err());
    let mut state = observation(&bytes);
    state.observe(&bytes).unwrap();
    let mut c = session::decode_completion(&bytes).unwrap();
    // Changing a valid bounded result while retaining its token is fatal.
    if let Ok(crate::native_rtc::control::ExecutionResult::Status { status, .. }) = &mut c.result {
        status.owned_links += 1;
    }
    assert!(
        state
            .observe(
                &crate::native_rtc::session::replies::encode_completion(
                    &c.header,
                    c.lifecycle,
                    c.result.as_ref().unwrap()
                )
                .unwrap()
            )
            .is_err()
    );
}
#[test]
fn rendering_reports_the_direct_session_only() {
    let reply =
        Reply::SessionCompletion(session::decode_completion(&status_reply("status")).unwrap());
    let value = reply.render(Some("operator"));
    assert_eq!(value["id"], "operator");
    assert_eq!(value["state"], "Ready");
    assert_eq!(value["profile"], session::PROFILE);
    assert_eq!(value["result"]["owned_links"], 3);
    assert!(value.get("supervisor_phase").is_none());
}

#[test]
fn bound_instrument_missing_malformed_and_replaced_metadata_never_rebinds() {
    let mut state = observation(&status_reply("status"));
    state.observe_instrument(None, None).unwrap();
    assert!(state.instrument.is_none());
    state.observe_instrument(None, None).unwrap();
    assert!(
        state
            .observe_instrument(Some("{}"), Some(&"0".repeat(64)))
            .is_err()
    );
    assert!(state.instrument.is_none());

    let mut state = observation(&status_reply("status"));
    state
        .observe_instrument(Some("{}"), Some(&"0".repeat(64)))
        .unwrap();
    assert!(state.instrument.as_ref().unwrap().is_err());
    assert!(
        state
            .observe_instrument(Some("{} "), Some(&"0".repeat(64)))
            .is_err()
    );
    assert!(state.observe_instrument(None, None).is_err());
    assert!(
        state
            .observe_instrument(Some("{}"), Some(&"1".repeat(64)))
            .is_err()
    );
    assert_eq!(
        state.instrument_bytes.as_ref().unwrap().0.as_deref(),
        Some("{}")
    );

    let mut state = observation(&status_reply("status"));
    state.observe_instrument(Some("{}"), None).unwrap();
    assert!(state.instrument.as_ref().unwrap().is_err());
    assert!(
        state
            .observe_instrument(Some("{}"), Some(&"0".repeat(64)))
            .is_err()
    );
}

#[test]
fn exact_bound_instrument_bytes_are_immutable_even_when_both_definitions_are_valid() {
    use sha2::{Digest, Sha256};
    let json = serde_json::json!({"schema_version":2,"id":"owner","calibration_identity":format!("sha256:{}", "a".repeat(64)),"scientific_identity":format!("sha256:{}", "b".repeat(64)),"deformable_mirrors":{},"wavefront_sensors":{}}).to_string();
    let digest = format!("{:x}", Sha256::digest(json.as_bytes()));
    let mut state = observation(&status_reply("status"));
    state
        .observe_instrument(Some(&json), Some(&digest))
        .unwrap();
    assert!(state.instrument.as_ref().unwrap().is_ok());
    state
        .observe_instrument(Some(&json), Some(&digest))
        .unwrap();
    let replaced = json.replace("owner", "other-owner");
    let replaced_digest = format!("{:x}", Sha256::digest(replaced.as_bytes()));
    let error = state
        .observe_instrument(Some(&replaced), Some(&replaced_digest))
        .unwrap_err();
    // The NodeInfo listener takes exactly this fatal failure path.
    state.fail(error, false);
    assert!(state.healthy().is_err());
    assert_eq!(
        state.instrument_bytes.as_ref().unwrap().0.as_deref(),
        Some(json.as_str())
    );
}

#[test]
fn native_instrument_snapshot_uses_the_shared_one_mib_bound() {
    use pipewireao_gui::operator_view::instrument::MAX_INSTRUMENT_BYTES;
    use sha2::{Digest, Sha256};
    assert_eq!(MAX_INSTRUMENT_BYTES, 1024 * 1024);
    let json = serde_json::json!({"schema_version":2,"id":"owner","calibration_identity":format!("sha256:{}", "a".repeat(64)),"scientific_identity":format!("sha256:{}", "b".repeat(64)),"deformable_mirrors":{},"wavefront_sensors":{}}).to_string();
    let json = format!("{json}{}", " ".repeat(MAX_INSTRUMENT_BYTES - json.len()));
    let digest = format!("{:x}", Sha256::digest(json.as_bytes()));
    let mut state = observation(&status_reply("status"));
    state
        .observe_instrument(Some(&json), Some(&digest))
        .unwrap();
    assert!(state.instrument.as_ref().unwrap().is_ok());
    let mut other = observation(&status_reply("status"));
    let oversized = format!("{json} ");
    let digest = format!("{:x}", Sha256::digest(oversized.as_bytes()));
    assert!(
        other
            .observe_instrument(Some(&oversized), Some(&digest))
            .unwrap_err()
            .contains("finite bound")
    );
    assert!(other.instrument_bytes.is_none());
}

#[test]
fn rtc_session_observer() {
    let records = super::super::fixtures::cases();
    let status = records.iter().find(|c| c.id == "own-status").unwrap().bytes;
    for case in records.iter().filter(|c| c.kind != "request") {
        let id = case.id;
        for pending in [false, true] {
            let mut state = observation(status);
            if !pending {
                state.pending = None;
            }
            if case.action == "conflict" {
                state.observe(status).unwrap();
            }
            let result = state.observe(case.bytes);
            if matches!(case.action, "invalid" | "conflict") {
                assert!(result.is_err(), "{id}: invalid record accepted");
                continue;
            }
            result.unwrap_or_else(|err| panic!("{id}: {err}"));
            let kind = match case.kind {
                "completion" => ReplyKind::Completion,
                "rejection" => ReplyKind::Rejection,
                _ => panic!("{id}: invalid reply kind"),
            };
            let reply = envelope::decode_reply(case.bytes, kind, ReplyBound::Lifecycle).unwrap();
            assert_eq!(reply.header.operation, case.operation, "{id}");
            assert_eq!(
                reply.header.result < 0,
                case.action == "error" || kind == ReplyKind::Rejection,
                "{id}"
            );
            assert_eq!(
                state.matched.is_some(),
                pending && matches!(case.action, "match" | "reject"),
                "{id}"
            );
            if case.action == "sentinel" {
                assert_eq!(state.max_token, 0, "{id}");
            }
            if pending
                && matches!(case.action, "observe" | "active" | "error" | "sentinel")
                && id != "other-status"
            {
                let high_water = state.max_token;
                state.observe(status).unwrap();
                assert!(state.max_token >= high_water, "{id}");
                assert_eq!(state.matched.unwrap().bytes, status, "{id}");
            }
        }
    }
}

// Capture callback order only on the live test thread. Inspecting last_completion
// after selection would lose all evidence overwritten by the Status reply.
#[derive(Debug)]
struct Delivery {
    reply: ReplyHeader,
    pending: Option<RequestHeader>,
    matched: bool,
}

thread_local! {
    static DELIVERIES: RefCell<Option<Vec<Delivery>>> = const { RefCell::new(None) };
}

pub(super) fn trace_completion(state: &Observation, bytes: &[u8]) {
    DELIVERIES.with_borrow_mut(|trace| {
        if let Some(trace) = trace
            && let Ok(reply) =
                envelope::decode_reply(bytes, ReplyKind::Completion, ReplyBound::Lifecycle)
        {
            trace.push(Delivery {
                reply: reply.header,
                pending: state.pending,
                matched: state.matched.is_some(),
            });
        }
    });
}

#[test]
#[ignore = "scripts/check-native-session.sh provides a private core and a Julia controller"]
fn live_multi_controller_selection() {
    use crate::native_rtc::session::{client, discovery};
    let runtime = std::env::var_os("GUI_CONTROLLER_FIXTURE").unwrap();
    let dir = Path::new(&runtime);
    let [entry] = discovery::list_sessions(dir)
        .unwrap()
        .try_into()
        .unwrap_or_else(|_| panic!("expected one private session"));
    let record = entry.record.unwrap();
    assert_eq!(Path::new(&record.remote), dir.join("pipewire-ao-0"));
    let deadline = || Instant::now() + Duration::from_secs(45);
    let binding = Binding::new(
        record.remote.clone(),
        record.node_name.clone(),
        record.owner_pid,
        record.incarnation,
    )
    .unwrap()
    .for_session(record.session_id.clone())
    .unwrap();
    let mut idle = Client::connect(binding, deadline()).unwrap();
    let mut previous = 0;
    let mut peer = None;
    for operation in [14, 17, 18, 19] {
        for result in [0, -5] {
            let case = format!("{operation}-{result}");
            println!("checking foreign operation {operation} with result {result}");
            fs::write(dir.join(format!("start-{case}")), []).unwrap();
            idle.poll_until(deadline(), |s| {
                s.last_completion
                    .as_ref()
                    .is_some_and(|(t, _)| *t > previous)
            })
            .unwrap();
            let retained = {
                let state = idle.observation.borrow();
                assert!(state.pending.is_none() && state.matched.is_none());
                let bytes = &state.last_completion.as_ref().unwrap().1;
                let h = envelope::decode_reply(bytes, ReplyKind::Completion, ReplyBound::Lifecycle)
                    .unwrap()
                    .header;
                assert_eq!(
                    (h.operation, h.result, h.token),
                    (operation, result, previous + 1)
                );
                assert_ne!(Some(h.controller), state.identity);
                assert_eq!(h.controller, *peer.get_or_insert(h.controller));
                h
            };
            // The owner advertises a second accepted update, keeping the first
            // completion until the selecting client's Status is on the wire.
            idle.poll_until(deadline(), |s| s.max_token == retained.token + 1)
                .unwrap();
            DELIVERIES.set(Some(Vec::new()));
            let mut connection = client::select_direct_session(&record, deadline()).unwrap();
            let trace = DELIVERIES.take().unwrap();
            let client::InitialStatus::Session(status) = &connection.initial_status;
            let own = status.header;
            assert_eq!(own.token, retained.token + 2);
            assert_ne!(own.controller, retained.controller);
            assert_eq!(connection.selected.status.query_token, own.token);
            assert!(
                trace
                    .iter()
                    .any(|d| d.reply == retained && d.pending.is_none() && !d.matched),
                "{case}: {trace:?}"
            );
            for token in [retained.token, retained.token + 1] {
                let expected = ReplyHeader { token, ..retained };
                assert!(
                    trace.iter().any(|d| d.reply == expected
                        && !d.matched
                        && d.pending.is_some_and(|p| same_request(own, p))),
                    "{case}: {trace:?}"
                );
            }
            assert!(
                trace.iter().any(|d| d.reply == own
                    && d.matched
                    && d.pending.is_some_and(|p| same_request(own, p))),
                "{case}: {trace:?}"
            );
            let next = connection.request(&Command::Status, deadline()).unwrap();
            assert!(matches!(next, Reply::SessionCompletion(_)));
            assert_eq!(
                next.header(),
                ReplyHeader {
                    token: own.token + 1,
                    ..own
                }
            );
            previous = next.header().token;
            idle.poll_until(deadline(), |s| s.max_token == previous)
                .unwrap();
            idle.poll_health().unwrap();
        }
    }
}
