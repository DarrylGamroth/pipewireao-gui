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

/// Exercise NodeInfo propagation on the same private daemon used for registry tests.
/// An optional RTC export lets the producer and client share a test case across repos.
#[test]
#[ignore = "requires PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE naming a test-owned native daemon"]
fn peer_settings_and_rtc_graph_follow_node_info() {
    use pipewireao_gui::{
        client::ClientSnapshot, dm_control::SHAPE_PROPERTY, filter_graph::GraphExpansion,
        rtc::RtcSnapshot,
    };
    use sha2::{Digest, Sha256};
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
    let observer = PipeWireWorker::start(Arc::new(|| {}), remote.clone()).unwrap();
    let loop_ = pw::main_loop::MainLoopRc::new(None).unwrap();
    let context = pw::context::ContextRc::new(&loop_, None).unwrap();
    let core = context
        .connect_rc(Some(
            pw::properties::properties! {"remote.name"=>remote.as_str()},
        ))
        .unwrap();
    let graph=std::env::var_os("PIPEWIREAO_GUI_TEST_GRAPH_JSON").map(|path|std::fs::read_to_string(path).unwrap())
        .unwrap_or_else(||r#"{"schema_version":1,"graphs":[{"name":"fixture","backend":"Julia","nodes":[{"name":"input","label":"Gain"}],"links":[],"inputs":[],"outputs":[]}]}"#.into());
    let document: serde_json::Value = serde_json::from_str(&graph).unwrap();
    let name = document["graphs"][0]["name"].as_str().unwrap();
    let owner=pw::filter::FilterRc::new(core.clone(),"fixture-owner",pw::properties::properties!{
        "node.name"=>"fixture-owner","media.class"=>"Control",
        "pipewireao.rtc-control.profile"=>"pipewireao.rtc.session/1",
        "pipewireao.rtc.session.session-uuid"=>"fixture-id",
        "pipewireao.rtc.session.graphs"=>graph.as_str(),
        "pipewireao.rtc.session.graphs.sha256"=>format!("{:x}",Sha256::digest(graph.as_bytes())),
    }).unwrap();
    let node = pw::filter::FilterRc::new(
        core.clone(),
        name,
        pw::properties::properties! {"node.name"=>name,"media.class"=>"Control"},
    )
    .unwrap();
    let marker=pw::filter::FilterRc::new(core,"fixture-controller",pw::properties::properties!{
        "node.name"=>"fixture-controller","media.class"=>"Control","pipewireao.rtc-control.profile"=>"pipewireao.rtc.controller/1"
    }).unwrap();
    for filter in [&owner, &node, &marker] {
        filter
            .connect(pw::filter::FilterFlags::INACTIVE, &mut [])
            .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut published = false;
    loop {
        loop_
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(5)));
        let native = observer.snapshot();
        let projected = crate::native_adapter::NativeAdapter::project_graph(&native);
        assert!(
            Instant::now() < deadline,
            "waiting for marker update, published={published}, nodes={:?}",
            projected.nodes.iter().map(|n| &n.name).collect::<Vec<_>>()
        );
        let Some(peer) = projected
            .nodes
            .iter()
            .find(|node| node.name == "fixture-controller")
        else {
            continue;
        };
        if !published {
            let props = pw::properties::properties! {SHAPE_PROPERTY=>"readback"};
            marker.update_properties(props.dict()).unwrap();
            published = true;
        }
        if peer
            .info_properties
            .get(SHAPE_PROPERTY)
            .is_none_or(|v| v != "readback")
        {
            continue;
        }
        let mut snapshot = ClientSnapshot::default();
        snapshot.connection_status = projected.connection_status;
        snapshot.connection_generation = Some(ConnectionGeneration(native.generation));
        snapshot.nodes = projected.nodes;
        let rtc = RtcSnapshot {
            connected: true,
            fresh_status: true,
            session_id: Some("fixture-id".into()),
            ..Default::default()
        };
        let mut graphs = GraphExpansion::default();
        graphs.sync(&snapshot, &rtc, true);
        if let Some(details) = snapshot.nodes.iter().find_map(|n| graphs.view(n)) {
            assert!(details.title.contains(name));
            assert!(details.rows.len() >= document["graphs"][0]["nodes"].as_array().unwrap().len());
            break;
        }
    }
}
