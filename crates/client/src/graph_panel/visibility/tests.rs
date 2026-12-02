use std::{collections::BTreeMap, sync::Arc};

use super::super::blocks::blocks;
use super::*;
use crate::client::{ConnectionGeneration, ConnectionStatus, LinkSnapshot, PortSnapshot};

fn node(id: u64, name: &str, media_class: &str) -> NodeSnapshot {
    NodeSnapshot {
        identity: Some(crate::client::NodeIdentity::new(
            ConnectionGeneration(1),
            id,
        )),
        name: name.into(),
        media_class: media_class.into(),
        ..NodeSnapshot::default()
    }
}

fn port(id: u64, node_id: u64, direction: PortDirection) -> PortSnapshot {
    PortSnapshot {
        id,
        object_serial: None,
        node_id,
        name: format!("port-{id}"),
        direction,
    }
}

fn link(id: u64, output_node_id: u64, input_node_id: u64) -> LinkSnapshot {
    LinkSnapshot {
        object_serial: None,
        id,
        output_node_id,
        output_port_id: id * 10,
        input_node_id,
        input_port_id: id * 10 + 1,
        state: "active".into(),
    }
}

fn classify(snapshot: &ClientSnapshot) -> BTreeMap<u64, Category> {
    categories(snapshot, &blocks(snapshot))
}

fn group_nodes() -> (NodeSnapshot, NodeSnapshot) {
    let mut input = node(11, "unrelated-one", "Vendor/Unknown");
    let mut output = node(12, "unrelated-two", "Different/Plugin");
    for node in [&mut input, &mut output] {
        node.info_properties = Arc::new(BTreeMap::from([
            ("pipewireao.graph.group.id".into(), "owner-instance".into()),
            (
                "pipewireao.graph.group.name".into(),
                "Published group".into(),
            ),
            (
                "pipewireao.graph.group.class".into(),
                "Published class".into(),
            ),
            ("media.role".into(), "Analysis".into()),
        ]));
    }
    (input, output)
}

fn snapshot(
    nodes: Vec<NodeSnapshot>,
    ports: Vec<PortSnapshot>,
    links: Vec<LinkSnapshot>,
) -> ClientSnapshot {
    ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(1)),
        connection_status: ConnectionStatus::Connected,
        nodes,
        ports,
        links,
        ..ClientSnapshot::default()
    }
}

#[test]
fn categories_require_topology_and_roles_not_names_or_advertisements_alone() {
    let mut processing = node(1, "Fixture", "Data/Source");
    processing.info_properties = Arc::new(BTreeMap::from([
        ("node.driver".into(), "true".into()),
        (
            "pipewireao.rtc-control.protocol".into(),
            "pipewireao.rtc-control/1".into(),
        ),
    ]));
    let mut analysis_input = node(2, "Auxiliary", "Data/Sink");
    let mut analysis_output = node(3, "Bench", "Data/Source");
    let standalone_control = node(4, "control", "Control");
    let mut support_driver = node(5, "driver", "Data/Source");
    let mut unknown = node(6, "unrecognized", "Vendor/Device");
    unknown.info_properties = Arc::new(BTreeMap::from([(
        "pipewireao.rtc-control.protocol".into(),
        "unknown".into(),
    )]));
    let mut rtc_control = node(7, "session", "");
    rtc_control.info_properties = Arc::new(BTreeMap::from([(
        "pipewireao.rtc-control.protocol".into(),
        "pipewireao.rtc-control/1".into(),
    )]));
    let role = |properties: &[(&str, &str)]| {
        Arc::new(
            properties
                .iter()
                .map(|(key, value)| ((*key).into(), (*value).into()))
                .collect(),
        )
    };
    analysis_input.info_properties = role(&[("media.role", "Analysis")]);
    analysis_output.info_properties = role(&[("media.role", "Analysis")]);
    support_driver.info_properties = role(&[("factory.name", "support.node.driver")]);
    let mut snapshot = snapshot(
        vec![
            processing,
            analysis_input,
            analysis_output,
            standalone_control,
            support_driver,
            unknown,
            rtc_control,
        ],
        vec![
            port(20, 1, PortDirection::Output),
            port(21, 2, PortDirection::Input),
            port(22, 3, PortDirection::Output),
        ],
        vec![],
    );
    assert_eq!(
        classify(&snapshot),
        BTreeMap::from([
            (1, Category::DataFlow),
            (2, Category::Observation),
            (3, Category::DataFlow),
            (4, Category::Infrastructure),
            (5, Category::Infrastructure),
            (6, Category::DataFlow),
            (7, Category::Infrastructure),
        ])
    );

    // Presentation labels from different instruments do not affect categories.
    for labels in [
        ["Fixture", "Auxiliary", "Bench"],
        ["Demo", "unknown-plugin", "other"],
        ["camera", "analysis-output", "scope"],
        ["node-a", "node-b", "node-c"],
    ] {
        for (index, name) in labels.into_iter().enumerate() {
            snapshot.nodes[index].name = name.into();
        }
        let categories = classify(&snapshot);
        assert_eq!(categories[&1], Category::DataFlow);
        assert_eq!(categories[&2], Category::Observation);
        assert_eq!(categories[&3], Category::DataFlow);
    }
}

#[test]
fn explicit_analysis_group_is_observation_only_without_processing_consumers() {
    let (input, output) = group_nodes();
    let mut observer = node(13, "observer", "Data/Sink");
    observer.info_properties = Arc::new(BTreeMap::from([("media.role".into(), "Analysis".into())]));
    let base = snapshot(vec![input.clone(), output.clone()], vec![], vec![]);
    let categories = classify(&base);
    assert_eq!(categories[&11], Category::Observation);
    assert_eq!(categories[&12], Category::Observation);

    let linked_observer = snapshot(
        vec![input.clone(), output.clone(), observer],
        vec![port(31, 13, PortDirection::Input)],
        vec![link(3, 12, 13)],
    );
    let categories = classify(&linked_observer);
    assert_eq!(categories[&11], Category::Observation);
    assert_eq!(categories[&12], Category::Observation);
    assert_eq!(categories[&13], Category::Observation);

    // A group feeding another group stays visible; node enumeration order
    // must not turn a processing chain into a hidden observation branch.
    let (mut second_input, mut second_output) = group_nodes();
    second_input.identity = Some(crate::client::NodeIdentity::new(
        ConnectionGeneration(1),
        21,
    ));
    second_output.identity = Some(crate::client::NodeIdentity::new(
        ConnectionGeneration(1),
        22,
    ));
    for node in [&mut second_input, &mut second_output] {
        Arc::make_mut(&mut node.info_properties)
            .insert("pipewireao.graph.group.id".into(), "second-group".into());
    }
    let mut chained = linked_observer.clone();
    chained.nodes.extend([second_input, second_output]);
    chained.links = vec![link(4, 12, 21), link(5, 22, 13)];
    let expected = classify(&chained);
    assert_eq!(expected[&11], Category::DataFlow);
    assert_eq!(expected[&12], Category::DataFlow);
    assert_eq!(expected[&21], Category::Observation);
    chained.nodes.reverse();
    assert_eq!(classify(&chained), expected);
}

#[test]
fn processing_or_unknown_group_consumer_keeps_both_endpoints_in_data_flow() {
    let (input, output) = group_nodes();
    for consumer in [
        node(13, "processor", "Data/Sink"),
        node(14, "unknown", "Vendor/Sink"),
    ] {
        let consumer_id = consumer.object_id();
        let snapshot = snapshot(
            vec![input.clone(), output.clone(), consumer],
            vec![
                port(40, consumer_id, PortDirection::Input),
                port(41, 11, PortDirection::Input),
            ],
            vec![link(4, 12, consumer_id)],
        );
        let categories = classify(&snapshot);
        assert_eq!(categories[&11], Category::DataFlow);
        assert_eq!(categories[&12], Category::DataFlow);
    }
    let (input, output) = group_nodes();
    let mut analysis = node(15, "analysis", "Data/Sink");
    analysis.info_properties = Arc::new(BTreeMap::from([("media.role".into(), "Analysis".into())]));
    let mixed = snapshot(
        vec![input, output, analysis, node(16, "processor", "Data/Sink")],
        vec![
            port(50, 15, PortDirection::Input),
            port(51, 16, PortDirection::Input),
        ],
        vec![link(5, 12, 15), link(6, 12, 16)],
    );
    let categories = classify(&mixed);
    assert_eq!(categories[&11], Category::DataFlow);
    assert_eq!(categories[&12], Category::DataFlow);
}

#[test]
fn malformed_or_non_analysis_groups_stay_visible() {
    for case in 0..8 {
        let (input, mut output) = group_nodes();
        match case {
            0 => {
                Arc::make_mut(&mut output.info_properties).remove("pipewireao.graph.group.name");
            }
            1 => {
                Arc::make_mut(&mut output.info_properties)
                    .insert("pipewireao.graph.group.class".into(), "conflicting".into());
            }
            2 => {
                Arc::make_mut(&mut output.info_properties).remove("media.role");
            }
            3 => {
                Arc::make_mut(&mut output.info_properties)
                    .insert("media.role".into(), "Production".into());
            }
            4 => {
                Arc::make_mut(&mut output.info_properties)
                    .insert("pipewireao.graph.group.id".into(), " ".into());
            }
            5 => {
                output.identity = Some(crate::client::NodeIdentity::new(
                    ConnectionGeneration(2),
                    12,
                ));
            }
            6 => {
                output.identity = None;
            }
            7 => {}
            _ => unreachable!(),
        }
        let mut current = snapshot(
            vec![input, output],
            vec![port(60, 11, PortDirection::Input)],
            vec![],
        );
        if matches!(case, 4..=6) {
            // The remaining current complete declaration forms a singleton;
            // make it non-Analysis to check the malformed endpoint in isolation.
            Arc::make_mut(&mut current.nodes[0].info_properties).remove("media.role");
        }
        if case == 7 {
            current.links.push(link(1, 12, 999)); // Unknown external consumer.
        }
        for (id, category) in classify(&current) {
            assert_eq!(category, Category::DataFlow, "case {case}, node {id}");
        }
    }
}

#[test]
fn group_observation_ignores_internal_links_and_requires_all_external_consumers() {
    let (input, output) = group_nodes();
    let mut current = snapshot(vec![input, output], vec![], vec![link(1, 12, 11)]);
    assert!(
        classify(&current)
            .values()
            .all(|category| *category == Category::Observation)
    );
    // A role alone does not make an output-producing consumer an Analysis sink.
    let mut consumer = node(13, "Demo", "Vendor/Unknown");
    consumer.info_properties = Arc::new(BTreeMap::from([("media.role".into(), "Analysis".into())]));
    current.nodes.push(consumer);
    current.ports.extend([
        port(61, 13, PortDirection::Input),
        port(62, 13, PortDirection::Output),
    ]);
    current.links.push(link(2, 12, 13));
    assert!(
        classify(&current)
            .values()
            .all(|category| *category == Category::DataFlow)
    );
}

#[test]
fn visibility_hides_only_optional_categories_until_toggled_or_all_nodes() {
    let visibility = Visibility::default();
    assert!(visibility.includes(Category::DataFlow));
    assert!(!visibility.includes(Category::Observation));
    assert!(!visibility.includes(Category::Infrastructure));

    let mut visibility = visibility;
    visibility.observation = true;
    assert!(visibility.includes(Category::Observation));
    assert!(!visibility.includes(Category::Infrastructure));
    visibility.infrastructure = true;
    assert!(visibility.includes(Category::Infrastructure));

    let all_nodes = Visibility {
        all_nodes: true,
        ..Visibility::default()
    };
    assert!(all_nodes.includes(Category::Observation));
    assert!(all_nodes.includes(Category::Infrastructure));
}
