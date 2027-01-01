use super::test_support::*;
use super::*;

fn request() -> RtcRequest {
    RtcRequest {
        id: "test".into(),
        generation: 7,
        session_id: None,
        command: RtcCommand::Status,
    }
}
fn wait_for<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn selecting_a_session_with_a_missing_socket_preserves_the_candidate_without_enabling_controls() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let directory = tempfile::tempdir().unwrap();
    let mut record = selected().record;
    record.remote = directory
        .path()
        .join("missing-socket")
        .to_str()
        .unwrap()
        .into();

    let adapter = RtcAdapter::select(record.clone(), 7).unwrap();
    let failure = wait_for(|| adapter.poll_session()).unwrap_err();
    assert_eq!(failure.verification, RtcSessionVerification::Inaccessible);
    assert_eq!(failure.record, Some(record));
    assert!(!failure.detail.is_empty());
    assert!(adapter.submit(request()).is_err());
    drop(adapter);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

#[test]
fn prompt_detach_bounds_retired_workers_discards_queued_work_and_eventually_cleans_up() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (first, arrival, release, commands) = fake_adapter();
    assert!(first.submit(request()).is_err());
    assert_eq!(
        wait_for(|| first.poll_session()).unwrap().object_serial,
        u64::MAX
    );
    first.submit(request()).unwrap();
    assert!(first.submit(request()).is_err());
    let accepted_deadline = arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        accepted_deadline > Instant::now() && accepted_deadline <= Instant::now() + REQUEST_TIMEOUT
    );
    // Force an internal queued item to establish discard, beyond the public single slot.
    first
        .requests
        .try_send(QueuedRequest {
            request: request(),
            artifact: None,
            admission: None,
        })
        .unwrap();
    let started = Instant::now();
    drop(first);
    assert!(started.elapsed() < Duration::from_millis(50));
    let (second, _, _, _) = fake_adapter();
    assert!(RtcAdapter::spawn(7, |_| unreachable!()).is_err());
    release.send(()).unwrap();
    drop(second);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    assert_eq!(commands.load(Ordering::Acquire), 1);
    let (third, _, _, _) = fake_adapter();
    drop(third);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

#[test]
fn unknown_retires_connection_without_retry_or_rebind() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (adapter, arrival, release, commands) = fake_adapter();
    wait_for(|| adapter.poll_session()).unwrap();
    adapter.submit(request()).unwrap();
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    release.send(()).unwrap();
    assert!(matches!(
        wait_for(|| adapter.poll()),
        RtcEvent::Unknown { generation: 7, .. }
    ));
    assert!(adapter.submit(request()).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 1);
    drop(adapter);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

#[test]
fn typed_commands_keep_names_scalars_shape_and_path_without_argv_or_json() {
    assert_eq!(
        command_native(&RtcCommand::SessionStart).unwrap(),
        Command::SessionStart
    );
    assert_eq!(
        command_native(&RtcCommand::StopGroup { group: "g".into() }).unwrap(),
        Command::StopGroup("g".into())
    );
    let values = BTreeMap::from([
        ("n:gain".into(), RtcScalar::Float(-0.0)),
        ("n:serial".into(), RtcScalar::Id(u32::MAX)),
    ]);
    let Command::PropertiesSet(graph, native, None) = command_native(&RtcCommand::PropertiesSet {
        guard: None,
        graph: "graph".into(),
        values,
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(graph, "graph");
    assert_eq!(native["n:gain"], ScalarValue::Float((-0.0_f32).to_bits()));
    assert_eq!(native["n:serial"], ScalarValue::Id(u32::MAX));
    assert!(scalar_native(&RtcScalar::Float(f32::NAN)).is_err());
    let command = RtcCommand::Parameter {
        graph: "graph".into(),
        parameter: "n:matrix".into(),
        element_type: "F32_LE".into(),
        dimensions: vec![2, 3],
        schema: "matrix/v1".into(),
        path: "/tmp/native matrix.bin".into(),
    };
    let Command::Parameter {
        graph,
        parameter,
        shape,
        path,
        ..
    } = command_native(&command).unwrap()
    else {
        panic!()
    };
    assert_eq!((graph.as_str(), parameter.as_str()), ("graph", "n:matrix"));
    assert_eq!(shape, [2, 3]);
    assert_eq!(path, PathBuf::from("/tmp/native matrix.bin"));
}

#[test]
fn idle_transport_loss_without_request_revokes_admission_and_reports_generation() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (adapter, _, _, commands, lost) = fake_adapter_with_health(None);
    wait_for(|| adapter.poll_session()).unwrap();
    lost.store(true, Ordering::Release);
    assert!(
        matches!(wait_for(|| adapter.poll()), RtcEvent::ConnectionLost { generation: 7, detail } if detail == "bound node removed")
    );
    assert!(adapter.submit(request()).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 0);
    drop(adapter);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

fn status_completion() -> Reply {
    use crate::native_rtc::control::envelope::{ControllerIdentity, ReplyHeader};
    use crate::native_rtc::session::replies::Completion;
    Reply::SessionCompletion(Completion {
        header: ReplyHeader {
            version: 1,
            endpoint_instance: 1,
            controller: ControllerIdentity {
                global_id: 1,
                serial: 1,
                instance: 1,
            },
            token: 1,
            operation: 3,
            result: 0,
        },
        lifecycle: LifecycleState::Ready,
        result: Ok(ExecutionResult::Status {
            lifecycle_state: LifecycleState::Ready,
            status: Default::default(),
        }),
    })
}

#[test]
fn guarded_completion_is_published_only_after_admission_is_released() {
    let _lock = WORKER_TEST.lock().unwrap();
    for reply in [Some(status_completion()), None] {
        let success = reply.is_some();
        let (mut adapter, arrival, release, commands, _) = fake_adapter_with_health(reply.map(Ok));
        adapter.join_on_drop();
        wait_for(|| adapter.poll_session()).unwrap();
        let busy = Arc::new(AtomicBool::new(false));
        let mut permit = OperationPermit::reserve(busy.clone()).unwrap();
        // Stop precisely at the release boundary rather than racing the worker.
        let (arrived, at_release) = mpsc::sync_channel(1);
        let (resume, gate) = mpsc::sync_channel(1);
        permit.before_release = Some((arrived, gate));
        adapter
            .submit_guarded(request(), None, Some(permit))
            .unwrap();
        arrival.recv_timeout(Duration::from_secs(2)).unwrap();
        release.send(()).unwrap();
        at_release.recv_timeout(Duration::from_secs(2)).unwrap();
        let early = adapter.poll();
        let blocked = OperationPermit::reserve(busy.clone()).is_err();
        resume.send(()).unwrap();
        assert!(blocked);
        assert!(
            early.is_none(),
            "received a completion while admission was held"
        );
        let event = wait_for(|| adapter.poll());
        let next = OperationPermit::reserve(busy).unwrap();
        if success {
            assert!(matches!(event, RtcEvent::Reply { .. }));
            adapter.submit_guarded(request(), None, Some(next)).unwrap();
            arrival.recv_timeout(Duration::from_secs(2)).unwrap();
            release.send(()).unwrap();
            assert!(matches!(
                wait_for(|| adapter.poll()),
                RtcEvent::Unknown { .. }
            ));
            assert_eq!(commands.load(Ordering::Acquire), 2);
        } else {
            assert!(matches!(event, RtcEvent::Unknown { .. }));
            assert!(adapter.submit_guarded(request(), None, Some(next)).is_err());
            assert_eq!(commands.load(Ordering::Acquire), 1);
        }
    }
}

#[test]
fn idle_transport_loss_waits_behind_reply_and_detach_cancels_full_event_slot() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    for (detach, joined) in [(false, false), (true, false), (true, true)] {
        let reply = status_completion();
        let (mut adapter, arrival, release, commands, lost) =
            fake_adapter_with_health(Some(Ok(reply)));
        if joined {
            adapter.join_on_drop();
        }
        wait_for(|| adapter.poll_session()).unwrap();
        adapter.submit(request()).unwrap();
        arrival.recv_timeout(Duration::from_secs(2)).unwrap();
        lost.store(true, Ordering::Release);
        release.send(()).unwrap();
        // Loss has been detected while the completed reply still occupies the slot.
        wait_for(|| adapter.stop.load(Ordering::Acquire).then_some(()));
        assert!(adapter.submit(request()).is_err());
        if !detach {
            assert!(matches!(
                adapter.poll(),
                Some(RtcEvent::Reply { generation: 7, .. })
            ));
            assert!(matches!(
                wait_for(|| adapter.poll()),
                RtcEvent::ConnectionLost { generation: 7, .. }
            ));
        }
        let before = Instant::now();
        drop(adapter);
        assert!(before.elapsed() < Duration::from_millis(50));
        wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
        assert_eq!(commands.load(Ordering::Acquire), 1);
    }
}

#[test]
fn detached_native_operation_keeps_global_admission_until_worker_finishes() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (adapter, arrival, release, commands) = fake_adapter();
    wait_for(|| adapter.poll_session()).unwrap();
    let busy = Arc::new(AtomicBool::new(false));
    let permit = OperationPermit::reserve(Arc::clone(&busy)).unwrap();
    adapter
        .submit_guarded(request(), None, Some(permit))
        .unwrap();
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(adapter);
    assert!(
        OperationPermit::reserve(Arc::clone(&busy)).is_err(),
        "detach cannot free executing native admission"
    );
    assert_eq!(commands.load(Ordering::Acquire), 1);
    release.send(()).unwrap();
    wait_for(|| (!busy.load(Ordering::Acquire)).then_some(()));
    drop(OperationPermit::reserve(busy).unwrap());
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

fn parameter_request(path: &std::path::Path) -> RtcRequest {
    let mut parameter = request();
    parameter.command = RtcCommand::Parameter {
        graph: "graph".into(),
        parameter: "sum:offset".into(),
        element_type: "F32_LE".into(),
        dimensions: vec![1],
        schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
        path: path.to_string_lossy().into_owned(),
    };
    parameter
}

#[test]
fn failed_parameter_transport_retires_once_and_preserves_only_uncertain_payloads() {
    use crate::native_rtc::session::protocol::AdministrativeCompletion;
    let _lock = WORKER_TEST.lock().unwrap();
    let wrong_reply = Reply::SessionAdministrativeCompletion(AdministrativeCompletion {
        header: status_completion().header(),
        lifecycle: LifecycleState::Ready,
        warmed: Some(true),
        error: None,
    });
    for outcome in [
        Err(ClientError::BeforeSend("controller absent".into())),
        Ok(wrong_reply),
    ] {
        let before_send = outcome.is_err();
        let (mut adapter, arrival, release, commands, _) = fake_adapter_with_health(Some(outcome));
        adapter.join_on_drop();
        wait_for(|| adapter.poll_session()).unwrap();
        let staged = crate::artifact_loader::StagedFile::test_file();
        let path = staged.path().to_owned();
        let busy = Arc::new(AtomicBool::new(false));
        adapter
            .submit_guarded(
                parameter_request(&path),
                Some(staged),
                Some(OperationPermit::reserve(busy.clone()).unwrap()),
            )
            .unwrap();
        arrival.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(busy.load(Ordering::Acquire) && path.exists());
        release.send(()).unwrap();
        match wait_for(|| adapter.poll()) {
            RtcEvent::NotSent {
                generation: 7,
                id,
                detail,
            } if before_send => {
                assert_eq!(id, "test");
                assert_eq!(detail, "controller absent");
            }
            RtcEvent::Unknown {
                generation: 7,
                id,
                detail,
            } if !before_send => {
                assert_eq!(id, "test");
                assert!(detail.contains("administrative reply"));
            }
            event => panic!("wrong transport disposition {event:?}"),
        }
        assert!(!busy.load(Ordering::Acquire));
        assert!(!adapter.is_verified());
        assert!(adapter.submit_guarded(request(), None, None).is_err());
        drop(adapter);
        assert_eq!(commands.load(Ordering::Acquire), 1);
        assert_eq!(path.exists(), !before_send);
        if !before_send {
            std::fs::remove_file(path).unwrap();
        }
    }
}

#[test]
fn detached_parameter_keeps_immutable_file_until_unknown_native_work_finishes() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (adapter, arrival, release, commands) = fake_adapter();
    wait_for(|| adapter.poll_session()).unwrap();
    let staged = crate::artifact_loader::StagedFile::test_file();
    let path = staged.path().to_owned();
    let parameter = parameter_request(&path);
    let busy = Arc::new(AtomicBool::new(false));
    adapter
        .submit_guarded(
            parameter,
            Some(staged),
            Some(OperationPermit::reserve(Arc::clone(&busy)).unwrap()),
        )
        .unwrap();
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(adapter);
    assert!(path.exists());
    assert!(busy.load(Ordering::Acquire));
    release.send(()).unwrap();
    wait_for(|| (!busy.load(Ordering::Acquire)).then_some(()));
    assert_eq!(commands.load(Ordering::Acquire), 1);
    assert!(
        path.exists(),
        "unknown native outcome retains its pathname after detach"
    );
    std::fs::remove_file(path).unwrap(); // This test owns the retained unknown artifact.
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

#[test]
fn shared_adapter_selection_generation_busy_and_unknown_are_preserved() {
    use pipewireao_gui::rtc::RtcAdapter as Contract;
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (mut adapter, arrival, release, commands) = fake_adapter();
    assert!(Contract::busy(&adapter));
    let events = wait_for(|| {
        let events = Contract::poll(&mut adapter).unwrap();
        (!events.is_empty()).then_some(events)
    });
    assert_eq!(
        events,
        vec![RtcAdapterEvent::Selected {
            generation: 7,
            session: selected()
        }]
    );
    assert!(!Contract::busy(&adapter));
    let mut stale = request();
    stale.generation = 6;
    assert!(Contract::submit(&mut adapter, RtcAdapterRequest::Command(stale), None).is_err());
    assert!(Contract::submit(&mut adapter, RtcAdapterRequest::Enable(true), None).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 0);
    Contract::submit(&mut adapter, RtcAdapterRequest::Command(request()), None).unwrap();
    assert!(Contract::busy(&adapter));
    assert!(Contract::submit(&mut adapter, RtcAdapterRequest::Command(request()), None).is_err());
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    release.send(()).unwrap();
    let events = wait_for(|| {
        let events = Contract::poll(&mut adapter).unwrap();
        (!events.is_empty()).then_some(events)
    });
    assert!(matches!(
        events.as_slice(),
        [RtcAdapterEvent::Rtc(RtcEvent::Unknown {
            generation: 7,
            ..
        })]
    ));
    assert!(Contract::submit(&mut adapter, RtcAdapterRequest::Command(request()), None).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 1);
    drop(adapter);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

#[test]
fn shared_adapter_reports_failed_selection_with_its_generation() {
    use pipewireao_gui::rtc::RtcAdapter as Contract;
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let expected = RtcSessionEntry {
        record: None,
        verification: RtcSessionVerification::Inaccessible,
        detail: "test owner unavailable".into(),
    };
    let failure = expected.clone();
    let mut adapter = RtcAdapter::spawn(19, move |_| Err(Box::new(failure))).unwrap();
    let events = wait_for(|| {
        let events = Contract::poll(&mut adapter).unwrap();
        (!events.is_empty()).then_some(events)
    });
    assert_eq!(
        events,
        vec![RtcAdapterEvent::SelectionFailed {
            generation: 19,
            entry: expected
        }]
    );
    assert!(Contract::submit(&mut adapter, RtcAdapterRequest::Command(request()), None).is_err());
    drop(adapter);
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
}

#[test]
fn host_owned_drop_waits_for_sent_request_without_replay() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let (mut adapter, arrived, release, commands) = fake_adapter();
    adapter.join_on_drop();
    wait_for(|| adapter.poll_session()).unwrap();
    adapter.submit(request()).unwrap();
    arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    let stopped = Arc::clone(&adapter.stop);
    let (done, finished) = mpsc::sync_channel(1);
    let dropper = thread::spawn(move || {
        drop(adapter);
        done.send(()).unwrap();
    });
    wait_for(|| stopped.load(Ordering::Acquire).then_some(()));
    assert!(matches!(
        finished.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    release.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(2)).unwrap();
    dropper.join().unwrap();
    assert_eq!(ACTIVE_WORKERS.load(Ordering::Acquire), 0);
    assert_eq!(commands.load(Ordering::Acquire), 1);
}

#[test]
fn host_worker_budget_is_independent_and_retiring_work_keeps_its_slot() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    let native = [
        WorkerPermit::reserve().unwrap(),
        WorkerPermit::reserve().unwrap(),
    ];
    assert!(WorkerPermit::reserve().is_err());
    let budget = WorkerBudget::new(3);
    let mut clients = Vec::new();
    for _ in 0..3 {
        let client = fake_adapter_with_permit(None, budget.reserve().unwrap());
        wait_for(|| client.0.poll_session()).unwrap();
        clients.push(client);
    }
    assert_eq!(ACTIVE_WORKERS.load(Ordering::Acquire), 2);
    assert_eq!(budget.active.load(Ordering::Acquire), 3);
    assert!(budget.reserve().is_err());
    let (first, arrived, release, commands, _) = clients.remove(0);
    first.submit(request()).unwrap();
    arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(first);
    // A detached client cannot free admission while its native operation is pending.
    assert!(budget.reserve().is_err());
    assert_eq!(budget.active.load(Ordering::Acquire), 3);
    release.send(()).unwrap();
    wait_for(|| (budget.active.load(Ordering::Acquire) == 2).then_some(()));
    assert_eq!(commands.load(Ordering::Acquire), 1);
    let replacement = fake_adapter_with_permit(None, budget.reserve().unwrap());
    wait_for(|| replacement.0.poll_session()).unwrap();
    assert_eq!(budget.active.load(Ordering::Acquire), 3);
    drop(replacement);
    drop(clients);
    wait_for(|| (budget.active.load(Ordering::Acquire) == 0).then_some(()));
    drop(native);
    assert_eq!(ACTIVE_WORKERS.load(Ordering::Acquire), 0);
}

#[test]
fn read_only_selection_waits_for_shared_admission_and_cancels_without_sending() {
    let budget = WorkerBudget::new(1);
    let busy = Arc::new(AtomicBool::new(false));
    let held = OperationPermit::reserve(Arc::clone(&busy)).unwrap();
    let sent = Arc::new(AtomicBool::new(false));
    let connected = Arc::clone(&sent);
    let mut adapter = RtcAdapter::spawn_with_permit(
        3,
        budget.reserve().unwrap(),
        Some(Arc::clone(&busy)),
        move |_| {
            connected.store(true, Ordering::Release);
            unreachable!("Canceled queued selection must not connect")
        },
    )
    .unwrap();
    adapter.join_on_drop();
    assert!(
        budget.reserve().is_err(),
        "Queued selection must retain its worker slot"
    );
    let before = Instant::now();
    drop(adapter);
    assert!(before.elapsed() < Duration::from_secs(1));
    assert!(!sent.load(Ordering::Acquire));
    assert_eq!(budget.active.load(Ordering::Acquire), 0);
    assert!(
        OperationPermit::reserve(Arc::clone(&busy)).is_err(),
        "Cancellation must not release another client's operation"
    );
    drop(held);
    let (entered, waiting) = mpsc::channel();
    let guard = OperationPermit::reserve(Arc::clone(&busy)).unwrap();
    let owner = Arc::clone(&busy);
    let worker = thread::spawn(move || {
        let permit =
            OperationPermit::wait(owner, Instant::now() + Duration::from_secs(2), || false)
                .unwrap();
        entered.send(()).unwrap();
        drop(permit);
    });
    assert!(matches!(
        waiting.recv_timeout(Duration::from_millis(40)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(guard);
    waiting.recv_timeout(Duration::from_secs(1)).unwrap();
    worker.join().unwrap();
    assert!(!busy.load(Ordering::Acquire));
    let held = OperationPermit::reserve(Arc::clone(&busy)).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let observed_stop = Arc::clone(&stop);
    let admission = Arc::clone(&busy);
    let (entered, waiting) = mpsc::channel();
    let worker = thread::spawn(move || {
        let announce = AtomicBool::new(true);
        OperationPermit::wait(admission, Instant::now() + Duration::from_secs(2), || {
            let canceled = observed_stop.load(Ordering::Acquire);
            // Announce only after capturing false: the caller cancels during
            // admission waiting, not before the helper's initial stop check.
            if announce.swap(false, Ordering::AcqRel) {
                entered.send(()).unwrap();
            }
            canceled
        })
    });
    waiting.recv_timeout(Duration::from_secs(1)).unwrap();
    stop.store(true, Ordering::Release);
    let before = Instant::now();
    assert!(worker.join().unwrap().is_err());
    assert!(before.elapsed() < Duration::from_secs(1));
    assert!(busy.load(Ordering::Acquire));
    drop(held);
    assert!(OperationPermit::wait(Arc::clone(&busy), Instant::now(), || false).is_err());
    assert!(
        !busy.load(Ordering::Acquire),
        "Expired selection must never acquire admission"
    );
}

#[test]
fn initial_status_waiting_is_bounded_cancelable_and_read_only() {
    let _lock = WORKER_TEST.lock().unwrap();
    wait_for(|| (ACTIVE_WORKERS.load(Ordering::Acquire) == 0).then_some(()));
    for cancel in [false, true] {
        let (mut adapter, arrival, release, commands) = fake_adapter();
        wait_for(|| adapter.poll_session()).unwrap();
        adapter.join_on_drop();
        let busy = Arc::new(AtomicBool::new(false));
        let occupied = OperationPermit::reserve(Arc::clone(&busy)).unwrap();
        let mut mutation = request();
        mutation.command = RtcCommand::SessionStart;
        assert!(
            adapter
                .submit_initial_status(mutation, Arc::clone(&busy))
                .is_err()
        );
        let before = Instant::now();
        adapter
            .submit_initial_status(request(), Arc::clone(&busy))
            .unwrap();
        let after = Instant::now();
        assert!(arrival.recv_timeout(Duration::from_millis(40)).is_err());
        assert_eq!(commands.load(Ordering::Acquire), 0);
        if cancel {
            let start = Instant::now();
            drop(adapter);
            assert!(start.elapsed() < Duration::from_secs(1));
            assert!(
                busy.load(Ordering::Acquire),
                "detach must not release a peer's permit"
            );
            assert_eq!(commands.load(Ordering::Acquire), 0);
        } else {
            drop(occupied);
            let deadline = arrival.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(
                deadline >= before + REQUEST_TIMEOUT && deadline <= after + REQUEST_TIMEOUT,
                "admission waiting must consume the original native deadline"
            );
            release.send(()).unwrap();
            assert!(matches!(
                wait_for(|| adapter.poll()),
                RtcEvent::Unknown { .. }
            ));
            assert_eq!(commands.load(Ordering::Acquire), 1);
            drop(adapter);
        }
    }
    let (mut adapter, arrival, _, commands) = fake_adapter();
    wait_for(|| adapter.poll_session()).unwrap();
    adapter.join_on_drop();
    let busy = Arc::new(AtomicBool::new(false));
    let occupied = OperationPermit::reserve(Arc::clone(&busy)).unwrap();
    adapter
        .enqueue(QueuedRequest {
            request: request(),
            artifact: None,
            admission: Some(Admission::Waiting {
                busy: Arc::clone(&busy),
                deadline: Instant::now(),
            }),
        })
        .unwrap();
    assert!(matches!(
        wait_for(|| adapter.poll()),
        RtcEvent::NotSent { .. }
    ));
    assert!(arrival.try_recv().is_err());
    assert_eq!(commands.load(Ordering::Acquire), 0);
    assert!(busy.load(Ordering::Acquire));
    drop(adapter);
    drop(occupied);
}

#[test]
#[ignore = "writes native commands for the pinned RTC admission fixture"]
fn emit_recovery_close_requests() {
    use crate::native_rtc::control::envelope::{ControllerIdentity, RequestHeader};
    use crate::native_rtc::session::requests::encode_request;
    let dir = PathBuf::from(std::env::var_os("RTC_CLOSE_DIR").unwrap());
    let header = RequestHeader {
        version: 1,
        endpoint_instance: 24,
        controller: ControllerIdentity {
            global_id: 42,
            serial: u64::MAX,
            instance: 13,
        },
        token: 11,
        operation: 13,
        budget_ns: 1_000_000_000,
    };
    let emit = |case: &str, target: &str, closed: bool, scope: &[(&str, i64)]| {
        let command = RtcCommand::PropertiesSet {
            graph: "g".into(),
            values: [(format!("{target}:closed"), RtcScalar::Bool(closed))].into(),
            guard: (!scope.is_empty()).then(|| {
                Box::new(RecoveryClose {
                    owner_instance: 17,
                    request_token: 7,
                    recovery_generation: 3,
                    release_generation: 5,
                    controllers: scope
                        .iter()
                        .map(|&(name, generation)| (name.into(), generation))
                        .collect(),
                })
            }),
        };
        let bytes = encode_request(&header, &command_native(&command).unwrap()).unwrap();
        std::fs::write(dir.join(case), bytes).unwrap();
    };
    emit("open", "loop1", false, &[]);
    emit("plain", "loop1", true, &[]);
    emit("guarded", "loop1", true, &[("loop1", 6)]);
    emit("first", "loop1", true, &[("loop1", 6), ("loop2", 4)]);
    emit("second", "loop2", true, &[("loop1", 7), ("loop2", 4)]);
    emit("reordered", "loop1", true, &[("loop2", 4), ("loop1", 6)]);
}
