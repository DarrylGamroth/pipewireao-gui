//! Opt-in native lifecycle regression on a test-owned daemon.
use super::*;
use crate::pipewire_worker::{ConnectionStatus, PipeWireWorker};
use std::{
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE naming a test-owned native daemon"]
fn observer_survives_transient_client_globals() {
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE")
        .expect("explicit test-owned daemon required");
    let observer = PipeWireWorker::start(Arc::new(|| {}), remote.clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while observer.snapshot().clients.is_empty() {
        assert!(
            Instant::now() < deadline,
            "observer did not connect: {:?}",
            observer.snapshot()
        );
        thread::sleep(Duration::from_millis(1));
    }
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let remote = remote.clone();
            thread::spawn(move || {
                for _ in 0..100 {
                    let loop_ = pw::main_loop::MainLoopRc::new(None).unwrap();
                    let context = pw::context::ContextRc::new(&loop_, None).unwrap();
                    let core = context
                        .connect_rc(Some(pw::properties::properties! {
                            "remote.name" => remote.as_str(),
                            "application.name" => "GUI registry churn test",
                        }))
                        .unwrap();
                    let done = Rc::new(Cell::new(false));
                    let flag = Rc::clone(&done);
                    let sequence = core.sync(0).unwrap();
                    let _listener = core
                        .add_listener_local()
                        .done(move |id, seq| {
                            if id == pw::core::PW_ID_CORE && seq == sequence {
                                flag.set(true);
                            }
                        })
                        .register();
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !done.get() {
                        assert!(
                            Instant::now() < deadline,
                            "transient client did not connect"
                        );
                        loop_
                            .loop_()
                            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(5)));
                    }
                    // Disconnect only this test-owned client. Its global may disappear
                    // while the observer's Registry.Bind is still in flight.
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    thread::sleep(Duration::from_millis(250));
    let snapshot = observer.snapshot();
    assert_eq!(
        snapshot.connection_status,
        ConnectionStatus::Connected,
        "{snapshot:?}"
    );
    assert!(
        !snapshot
            .diagnostic
            .as_deref()
            .is_some_and(|message| message.contains("unknown resource")),
        "{snapshot:?}"
    );
}
