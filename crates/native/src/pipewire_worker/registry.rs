//! PipeWire registry bindings and generic property discovery.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::Arc,
};

use pipewire::{self as pw, spa};
use pw::proxy::ProxyT;
use spa::pod::Pod;
use spa::utils::result::AsyncSeq;

use pipewireao_gui::{
    bridge_properties::MAX_PROP_INFO_RECORDS,
    client::{ConnectionGeneration, NodeIdentity, SourceCommand},
};

use super::{
    ClientInfoSnapshot, GraphSnapshots, LinkSnapshot, NativeNotifier, NodeSnapshot,
    PipeWireGraphState, PortSnapshot, publish, sample_observation::SampleObservationState,
};

fn remove_node(model: &mut PipeWireGraphState, id: u32) {
    if let Some(node) = model.nodes.remove(&id)
        && node.property_error.is_some()
        && model.diagnostic == node.property_error
    {
        model.diagnostic = None;
    }
}

const MAX_RETIRING_BINDINGS: usize = 4096;
// Byte budgets for copying property descriptions into the GUI snapshot.
const MAX_PROP_INFO_RECORD_BYTES: usize = 256 * 1024;
const MAX_PROP_INFO_BYTES: usize = 4 * 1024 * 1024;

const PROP_INFO_ENUM_SEQ: i32 = 1;
const PROPS_ENUM_SEQ: i32 = 2;
const PROP_INFO_PARAM: u8 = 1 << 0;
const PROPS_PARAM: u8 = 1 << 1;
const QUEUE_ID_PROPERTY: &str = "pipewireao.queue.id";

struct BoundNode {
    // Listeners must unregister before their proxy is destroyed.
    _listener: pw::node::NodeListener,
    node: pw::node::Node,
    property_params: Rc<Cell<u8>>,
    requested_property_params: Rc<Cell<u8>>,
    object_serial: Rc<Cell<Option<u64>>>,
    prop_info_batch: Rc<RefCell<PropertyParamBatch>>,
    props_batch: Rc<RefCell<PropertyParamBatch>>,
}

type IndexedParams = Vec<(u32, Vec<u8>)>;

#[derive(Clone, Copy, Eq, PartialEq)]
enum PropertyParam {
    PropInfo,
    Props,
}

impl PropertyParam {
    fn revision(self, node: &NodeSnapshot) -> u64 {
        match self {
            Self::PropInfo => node.prop_info_revision,
            Self::Props => node.props_revision,
        }
    }
}

struct PropertyParamBatch {
    param: PropertyParam,
    pending: Option<PropertyParamEnumeration>,
}

struct PropertyParamEnumeration {
    param_sequence: i32,
    sequence: AsyncSeq,
    source: NodeIdentity,
    revision: u64,
    error_revision: u64,
    valid: bool,
    bytes: usize,
    params: IndexedParams,
}

impl PropertyParamBatch {
    fn new(param: PropertyParam) -> Self {
        Self {
            param,
            pending: None,
        }
    }

    fn begin(
        &mut self,
        param_sequence: i32,
        sequence: AsyncSeq,
        generation: u64,
        node: &NodeSnapshot,
    ) {
        debug_assert!(self.pending.is_none());
        self.pending = Some(PropertyParamEnumeration {
            param_sequence,
            sequence,
            source: NodeIdentity::with_object_serial(
                ConnectionGeneration(generation),
                u64::from(node.id),
                node.object_serial,
            ),
            revision: self.param.revision(node),
            error_revision: node.property_error_revision,
            valid: true,
            bytes: 0,
            params: Vec::new(),
        });
    }

    fn accepts(&self, sequence: i32) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|batch| batch.param_sequence == sequence)
    }

    // Report only the transition to an excessive batch; later callbacks are dropped.
    fn append(&mut self, index: u32, bytes: impl AsRef<[u8]>) -> bool {
        let bytes = bytes.as_ref();
        if let Some(pending) = &mut self.pending
            && pending.valid
        {
            let (records, record_bytes, total_bytes) = match self.param {
                PropertyParam::PropInfo => (
                    MAX_PROP_INFO_RECORDS,
                    MAX_PROP_INFO_RECORD_BYTES,
                    MAX_PROP_INFO_BYTES,
                ),
                PropertyParam::Props => (
                    crate::native_property::MAX_PROPS_RECORDS,
                    crate::native_property::MAX_PROPS_BYTES,
                    crate::native_property::MAX_PROPS_BYTES,
                ),
            };
            let total = pending.bytes.checked_add(bytes.len());
            if pending.params.len() >= records
                || bytes.len() > record_bytes
                || total.is_none_or(|total| total > total_bytes)
                || (self.param == PropertyParam::Props
                    && pending.params.iter().any(|(seen, _)| *seen == index))
            {
                pending.valid = false;
                pending.bytes = 0;
                pending.params.clear();
                return true;
            } else {
                pending.bytes = total.expect("bounded batch byte count");
                pending.params.push((index, bytes.to_vec()));
            }
        }
        false
    }

    fn invalidate(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.valid = false;
            pending.bytes = 0;
            pending.params.clear();
        }
    }

    fn finish(
        &mut self,
        sequence: AsyncSeq,
        generation: u64,
        node: Option<&NodeSnapshot>,
    ) -> Option<IndexedParams> {
        if self.pending.as_ref()?.sequence != sequence {
            return None;
        }
        let pending = self.pending.take()?;
        let node = node?;
        let source = NodeIdentity::with_object_serial(
            ConnectionGeneration(generation),
            u64::from(node.id),
            node.object_serial,
        );
        if !pending.valid
            || pending.source != source
            || pending.revision != self.param.revision(node)
            || pending.error_revision != node.property_error_revision
        {
            return None;
        }
        let mut params = pending.params;
        params.sort_by_key(|(index, _)| *index);
        params.dedup_by_key(|(index, _)| *index);
        Some(params)
    }
}

struct BoundClient {
    // Listeners must unregister before their proxy is destroyed.
    _listener: pw::client::ClientListener,
    _client: pw::client::Client,
}

struct PortMetadataEnumeration {
    sequence: Option<AsyncSeq>,
    enum_sequence: i32,
    param_sequence: Option<i32>,
    port_serial: Option<u64>,
    node_id: u32,
    output: bool,
    offers: super::sample_observation::parameters::MetadataOffers,
}

impl PortMetadataEnumeration {
    fn record_result(
        &mut self,
        result: Result<i32, spa::utils::result::Error>,
    ) -> Result<(), spa::utils::result::Error> {
        self.param_sequence = None;
        self.sequence = None;
        self.param_sequence = Some(result?);
        Ok(())
    }

    fn append(&mut self, sequence: i32, id: spa::param::ParamType, index: u32, pod: Option<&Pod>) {
        if id == spa::param::ParamType::Meta && self.param_sequence == Some(sequence) {
            self.offers.push(index, pod);
        }
    }
}

struct BoundPort {
    // Listeners must unregister before their proxy is destroyed.
    _listener: pw::port::PortListener,
    _port: Rc<pw::port::Port>,
    metadata: Rc<RefCell<PortMetadataEnumeration>>,
}

struct BoundLink {
    // Listeners must unregister before their proxy is destroyed.
    _listener: pw::link::LinkListener,
    _link: pw::link::Link,
}

pub(super) struct RegistryBindings {
    // Stop registry callbacks before dropping any bound object.
    _listener: pw::registry::Listener,
    _core_done_listener: pw::core::Listener,
    core: pw::core::CoreRc,
    nodes: Rc<RefCell<HashMap<u32, BoundNode>>>,
    model: Rc<RefCell<PipeWireGraphState>>,
    latest: GraphSnapshots,
    notifier: NativeNotifier,
    _clients: Rc<RefCell<HashMap<u32, BoundClient>>>,
    _ports: Rc<RefCell<HashMap<u32, BoundPort>>>,
    _links: Rc<RefCell<HashMap<u32, BoundLink>>>,
}

impl RegistryBindings {
    pub(super) fn source_node_id(
        &self,
        worker_generation: u64,
        source: NodeIdentity,
        model: &PipeWireGraphState,
    ) -> Result<u32, String> {
        let node_id = source_node_id(worker_generation, source, model)?;
        let nodes = self.nodes.borrow();
        let bound = nodes
            .get(&node_id)
            .ok_or_else(|| "source is no longer bound".to_owned())?;
        bound_source_matches(source, bound.object_serial.get())?;
        Ok(node_id)
    }

    pub(super) fn property_node_id(
        &self,
        worker_generation: u64,
        source: NodeIdentity,
        prop_info_revision: u64,
        props_revision: u64,
        model: &PipeWireGraphState,
    ) -> Result<u32, String> {
        let node_id = self.source_node_id(worker_generation, source, model)?;
        property_revisions_match(&model.nodes[&node_id], prop_info_revision, props_revision)?;
        Ok(node_id)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "native registry resources and failure callback preserve explicit worker ownership"
    )]
    pub(super) fn new(
        registry: &pw::registry::RegistryRc,
        core: pw::core::CoreRc,
        node_proxy_ids: Rc<RefCell<HashMap<u32, u32>>>,
        observations: Rc<SampleObservationState>,
        model: Rc<RefCell<PipeWireGraphState>>,
        latest: GraphSnapshots,
        notifier: NativeNotifier,
        on_failure: Rc<dyn Fn(String)>,
    ) -> Self {
        let bound_nodes = Rc::new(RefCell::new(HashMap::<u32, BoundNode>::new()));
        let bound_clients = Rc::new(RefCell::new(HashMap::<u32, BoundClient>::new()));
        let bound_ports = Rc::new(RefCell::new(HashMap::<u32, BoundPort>::new()));
        let bound_links = Rc::new(RefCell::new(HashMap::<u32, BoundLink>::new()));
        // A removed global can precede rejection/RemoveId for an in-flight
        // Registry.Bind. Keep its proxy alive until a subsequent core barrier
        // has delivered that RemoveId; dropping it earlier sends Core.Destroy
        // for an already absent server resource and fails the whole connection.
        let retiring_proxies = Rc::new(RefCell::new(
            Vec::<(Option<AsyncSeq>, pw::proxy::Proxy)>::new(),
        ));
        let retiring_for_remove = Rc::clone(&retiring_proxies);
        let failed = Rc::new(Cell::new(false));
        let failed_for_global = Rc::clone(&failed);
        let registry_weak = registry.downgrade();
        let model_for_global = Rc::clone(&model);
        let bound_for_global = Rc::clone(&bound_nodes);
        let node_proxy_ids_for_global = Rc::clone(&node_proxy_ids);
        let clients_for_global = Rc::clone(&bound_clients);
        let ports_for_global = Rc::clone(&bound_ports);
        let observations_for_global = Rc::clone(&observations);
        let core_for_global = core.clone();
        let links_for_global = Rc::clone(&bound_links);
        let latest_for_global = latest.clone();
        let notifier_for_global = notifier.clone();
        let model_for_remove = Rc::clone(&model);
        let bound_for_remove = Rc::clone(&bound_nodes);
        let node_proxy_ids_for_remove = Rc::clone(&node_proxy_ids);
        let clients_for_remove = Rc::clone(&bound_clients);
        let ports_for_remove = Rc::clone(&bound_ports);
        let links_for_remove = Rc::clone(&bound_links);
        let observations_for_remove = Rc::clone(&observations);
        let core_for_remove = core.clone();
        let latest_for_remove = latest.clone();
        let notifier_for_remove = notifier.clone();
        let listener = registry
            .add_listener_local()
            .global(move |global| {
                if failed_for_global.get() {
                    return;
                }
                let Some(registry) = registry_weak.upgrade() else {
                    return;
                };
                if global.type_ == pw::types::ObjectType::Factory
                    && global.props.as_ref().is_some_and(|props| {
                        props.get("factory.name") == Some(pw::constants::LINK_FACTORY)
                    })
                {
                    observations_for_global.link_factory.set(Some(global.id));
                    return;
                }
                let executable = global
                    .permissions
                    .contains(pw::permissions::PermissionFlags::X);
                if global.type_ == pw::types::ObjectType::Client {
                    let props = global.props.as_ref().map(AsRef::as_ref);
                    let client: pw::client::Client = match registry.bind(global) {
                        Ok(client) => client,
                        Err(error) => {
                            model_for_global.borrow_mut().diagnostic =
                                Some(format!("could not bind client {}: {error}", global.id));
                            publish(&model_for_global, &latest_for_global, &notifier_for_global);
                            return;
                        }
                    };
                    let client_id = global.id;
                    model_for_global.borrow_mut().clients.insert(
                        client_id,
                        ClientInfoSnapshot {
                            id: client_id,
                            object_serial: props
                                .and_then(|props| props.get(&pw::keys::OBJECT_SERIAL))
                                .and_then(|serial| serial.parse().ok()),
                            info_properties: Arc::new(copy_info_properties(props)),
                        },
                    );
                    let model_for_info = Rc::clone(&model_for_global);
                    let latest_for_info = latest_for_global.clone();
                    let notifier_for_info = notifier_for_global.clone();
                    let listener = client
                        .add_listener_local()
                        .info(move |info| {
                            if let Some(snapshot) =
                                model_for_info.borrow_mut().clients.get_mut(&client_id)
                            {
                                update_client_info_properties(
                                    snapshot,
                                    info.change_mask(),
                                    info.props(),
                                );
                            }
                            publish(&model_for_info, &latest_for_info, &notifier_for_info);
                        })
                        .register();
                    clients_for_global.borrow_mut().insert(
                        client_id,
                        BoundClient {
                            _listener: listener,
                            _client: client,
                        },
                    );
                    publish(&model_for_global, &latest_for_global, &notifier_for_global);
                    return;
                }
                if global.type_ == pw::types::ObjectType::Port {
                    let props = global.props.as_ref().map(AsRef::as_ref);
                    let node_id = props
                        .and_then(|props| props.get("node.id"))
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(u32::MAX);
                    let name = props
                        .and_then(|props| props.get(&pw::keys::PORT_NAME))
                        .unwrap_or("unnamed port")
                        .to_owned();
                    let port_serial = Rc::new(Cell::new(
                        props
                            .and_then(|props| props.get(&pw::keys::OBJECT_SERIAL))
                            .and_then(|value| value.parse::<u64>().ok()),
                    ));
                    let port: pw::port::Port = match registry.bind(global) {
                        Ok(port) => port,
                        Err(error) => {
                            model_for_global.borrow_mut().diagnostic =
                                Some(format!("could not bind port {}: {error}", global.id));
                            publish(&model_for_global, &latest_for_global, &notifier_for_global);
                            return;
                        }
                    };
                    let port = Rc::new(port);
                    let metadata = Rc::new(RefCell::new(PortMetadataEnumeration {
                        sequence: None,
                        enum_sequence: 10,
                        param_sequence: None,
                        port_serial: port_serial.get(),
                        node_id,
                        output: false,
                        offers: Default::default(),
                    }));
                    let metadata_for_info = Rc::clone(&metadata);
                    let metadata_for_param = Rc::clone(&metadata);
                    let port_for_info = Rc::clone(&port);
                    let core_for_info = core_for_global.clone();
                    let observations_for_info = Rc::clone(&observations_for_global);
                    let model_for_info = Rc::clone(&model_for_global);
                    let latest_for_info = latest_for_global.clone();
                    let notifier_for_info = notifier_for_global.clone();
                    let port_id = global.id;
                    let port_name = name.clone();
                    let listener = port
                        .add_listener_local()
                        .info(move |info| {
                            if let Some(serial) = info
                                .props()
                                .and_then(|props| props.get(&pw::keys::OBJECT_SERIAL))
                            {
                                port_serial.set(serial.parse().ok());
                            }
                            model_for_info.borrow_mut().ports.insert(
                                port_id,
                                PortSnapshot {
                                    id: port_id,
                                    object_serial: port_serial.get(),
                                    node_id,
                                    name: port_name.clone(),
                                    direction: info.direction(),
                                },
                            );
                            let mut pending = metadata_for_info.borrow_mut();
                            pending.port_serial = port_serial.get();
                            if pending.enum_sequence == 10
                                || info
                                    .change_mask()
                                    .contains(pw::port::PortChangeMask::PARAMS)
                            {
                                pending.output = info.direction() == spa::utils::Direction::Output;
                                pending.enum_sequence = pending.enum_sequence.wrapping_add(1);
                                pending.offers = Default::default();
                                if pending.output && !executable {
                                    // Read-only ports expose info but cannot enumerate Meta.
                                    // Negotiate Header only. Do not infer optional records.
                                    observations_for_info.set_source_metadata(
                                        port_id,
                                        node_id,
                                        pending.port_serial,
                                        Some(std::mem::take(&mut pending.offers).complete()),
                                    );
                                } else if pending.output {
                                    observations_for_info.set_source_metadata(
                                        port_id,
                                        node_id,
                                        pending.port_serial,
                                        None,
                                    );
                                    let result = port_for_info.enum_params(
                                        pending.enum_sequence,
                                        Some(spa::param::ParamType::Meta),
                                        0,
                                        65,
                                        None,
                                    );
                                    if let Err(error) = pending.record_result(result) {
                                        observations_for_info.set_source_metadata(
                                            port_id,
                                            node_id,
                                            pending.port_serial,
                                            Some(Err(format!(
                                                "could not enumerate source metadata: {error}"
                                            ))),
                                        );
                                        return;
                                    }
                                    pending.sequence = match core_for_info.sync(0) {
                                        Ok(sequence) => Some(sequence),
                                        Err(error) => {
                                            pending.param_sequence = None;
                                            observations_for_info.set_source_metadata(
                                                port_id,
                                                node_id,
                                                pending.port_serial,
                                                Some(Err(format!(
                                                    "could not synchronize source metadata: {error}"
                                                ))),
                                            );
                                            None
                                        }
                                    };
                                }
                            }
                            drop(pending);
                            publish(&model_for_info, &latest_for_info, &notifier_for_info);
                        })
                        .param(move |sequence, id, index, _next, pod| {
                            let mut pending = metadata_for_param.borrow_mut();
                            pending.append(sequence, id, index, pod);
                        })
                        .register();
                    ports_for_global.borrow_mut().insert(
                        port_id,
                        BoundPort {
                            _listener: listener,
                            _port: port,
                            metadata,
                        },
                    );
                    return;
                }
                if global.type_ == pw::types::ObjectType::Link {
                    let props = global.props.as_ref().map(AsRef::as_ref);
                    let link_serial = Cell::new(
                        props
                            .and_then(|props| props.get(&pw::keys::OBJECT_SERIAL))
                            .and_then(|serial| serial.parse().ok()),
                    );
                    let link: pw::link::Link = match registry.bind(global) {
                        Ok(link) => link,
                        Err(error) => {
                            model_for_global.borrow_mut().diagnostic =
                                Some(format!("could not bind link {}: {error}", global.id));
                            publish(&model_for_global, &latest_for_global, &notifier_for_global);
                            return;
                        }
                    };
                    let model_for_info = Rc::clone(&model_for_global);
                    let latest_for_info = latest_for_global.clone();
                    let notifier_for_info = notifier_for_global.clone();
                    let link_id = global.id;
                    let listener = link
                        .add_listener_local()
                        .info(move |info| {
                            if let Some(serial) = info
                                .props()
                                .and_then(|props| props.get(&pw::keys::OBJECT_SERIAL))
                            {
                                link_serial.set(serial.parse().ok());
                            }
                            model_for_info.borrow_mut().links.insert(
                                link_id,
                                LinkSnapshot {
                                    id: link_id,
                                    object_serial: link_serial.get(),
                                    output_node_id: info.output_node_id(),
                                    output_port_id: info.output_port_id(),
                                    input_node_id: info.input_node_id(),
                                    input_port_id: info.input_port_id(),
                                    state: link_state_name(info.state()),
                                },
                            );
                            publish(&model_for_info, &latest_for_info, &notifier_for_info);
                        })
                        .register();
                    links_for_global.borrow_mut().insert(
                        link_id,
                        BoundLink {
                            _listener: listener,
                            _link: link,
                        },
                    );
                    return;
                }
                if global.type_ != pw::types::ObjectType::Node {
                    return;
                }
                let props = global.props.as_ref().map(AsRef::as_ref);
                let name = props
                    .and_then(|props| props.get(&pw::keys::NODE_NAME))
                    .unwrap_or("unnamed node")
                    .to_owned();
                let media_class = props
                    .and_then(|props| props.get(&pw::keys::MEDIA_CLASS))
                    .unwrap_or("")
                    .to_owned();
                let device_api = props
                    .and_then(|props| props.get("device.api"))
                    .unwrap_or("")
                    .to_owned();
                let media_name = props
                    .and_then(|props| props.get(&pw::keys::MEDIA_NAME))
                    .unwrap_or("")
                    .to_owned();
                let queue_id = props
                    .and_then(|props| props.get(QUEUE_ID_PROPERTY))
                    .unwrap_or("")
                    .to_owned();
                let link_group = props
                    .and_then(|props| props.get(&pw::keys::NODE_LINK_GROUP))
                    .unwrap_or("")
                    .to_owned();
                let client_id = props
                    .and_then(|props| props.get(&pw::keys::CLIENT_ID))
                    .and_then(|id| id.parse().ok());
                let object_serial = props
                    .and_then(|props| props.get(&pw::keys::OBJECT_SERIAL))
                    .and_then(|serial| serial.parse().ok());
                let info_properties = Arc::new(copy_info_properties(props));
                let node: pw::node::Node = match registry.bind(global) {
                    Ok(node) => node,
                    Err(error) => {
                        model_for_global.borrow_mut().diagnostic =
                            Some(format!("could not bind node {}: {error}", global.id));
                        publish(&model_for_global, &latest_for_global, &notifier_for_global);
                        return;
                    }
                };
                node_proxy_ids_for_global
                    .borrow_mut()
                    .insert(node.upcast_ref().id(), global.id);

                model_for_global.borrow_mut().nodes.insert(
                    global.id,
                    NodeSnapshot {
                        id: global.id,
                        object_serial,
                        client_id,
                        name,
                        media_class,
                        device_api,
                        media_name,
                        queue_id,
                        link_group,
                        state: "creating".into(),
                        info_properties,
                        info_properties_received: false,
                        prop_info: Arc::default(),
                        props: Arc::default(),
                        prop_info_revision: 0,
                        props_revision: 0,
                        property_error_revision: 0,
                        property_error: None,
                    },
                );

                let model_for_info = Rc::clone(&model_for_global);
                let latest_for_info = latest_for_global.clone();
                let notifier_for_info = notifier_for_global.clone();
                let property_params = Rc::new(Cell::new(0));
                let serial_property_params = Rc::new(Cell::new(0));
                let property_params_for_info = Rc::clone(&property_params);
                let serial_property_params_for_info = Rc::clone(&serial_property_params);
                let requested_property_params = Rc::new(Cell::new(0));
                let requested_property_params_for_info = Rc::clone(&requested_property_params);
                let bound_object_serial = Rc::new(Cell::new(object_serial));
                let object_serial_for_info = Rc::clone(&bound_object_serial);
                let prop_info_batch = Rc::new(RefCell::new(PropertyParamBatch::new(
                    PropertyParam::PropInfo,
                )));
                let prop_info_batch_for_info = Rc::clone(&prop_info_batch);
                let prop_info_batch_for_param = Rc::clone(&prop_info_batch);
                let props_batch =
                    Rc::new(RefCell::new(PropertyParamBatch::new(PropertyParam::Props)));
                let props_batch_for_info = Rc::clone(&props_batch);
                let props_batch_for_param = Rc::clone(&props_batch);
                let model_for_param = Rc::clone(&model_for_global);
                let latest_for_param = latest_for_global.clone();
                let notifier_for_param = notifier_for_global.clone();
                let node_id = global.id;
                let listener = node
                    .add_listener_local()
                    .info(move |info| {
                        let mut invalidated = false;
                        let mut props_invalidated = false;
                        if executable
                            && info
                                .change_mask()
                                .contains(pw::node::NodeChangeMask::PARAMS)
                        {
                            let (readable, serial) = property_param_masks(info.params());
                            let changed = serial_property_params_for_info.get() ^ serial;
                            let availability_changed = property_params_for_info.get() ^ readable;
                            props_invalidated = (changed | availability_changed) & PROPS_PARAM != 0;
                            property_params_for_info.set(readable);
                            serial_property_params_for_info.set(serial);
                            let mut requested =
                                requested_property_params_for_info.get() & readable & !changed;
                            invalidated = changed & PROP_INFO_PARAM != 0
                                || availability_changed & (PROP_INFO_PARAM | PROPS_PARAM) != 0;
                            if invalidated {
                                requested &= !PROP_INFO_PARAM;
                            }
                            requested_property_params_for_info.set(requested);
                        }
                        if let Some(snapshot) = model_for_info.borrow_mut().nodes.get_mut(&node_id)
                        {
                            if invalidated {
                                invalidate_prop_info(
                                    snapshot,
                                    &mut prop_info_batch_for_info.borrow_mut(),
                                );
                            }
                            if property_params_for_info.get() & PROP_INFO_PARAM == 0 {
                                snapshot.prop_info = Arc::default();
                            }
                            if props_invalidated {
                                invalidate_props(snapshot, &mut props_batch_for_info.borrow_mut());
                            }
                            snapshot.state = format!("{:?}", info.state()).to_lowercase();
                            let previous_serial = snapshot.object_serial;
                            update_info_properties(
                                snapshot,
                                info.change_mask(),
                                info.props(),
                                &object_serial_for_info,
                            );
                            if snapshot.object_serial != previous_serial {
                                invalidate_prop_info(
                                    snapshot,
                                    &mut prop_info_batch_for_info.borrow_mut(),
                                );
                                invalidate_props(snapshot, &mut props_batch_for_info.borrow_mut());
                                requested_property_params_for_info.set(0);
                            }
                        }
                        publish(&model_for_info, &latest_for_info, &notifier_for_info);
                    })
                    .param(move |seq, id, index, _next, pod| {
                        let batch = if id == spa::param::ParamType::PropInfo {
                            &prop_info_batch_for_param
                        } else if id == spa::param::ParamType::Props {
                            &props_batch_for_param
                        } else {
                            return;
                        };
                        // Subscription updates and superseded enumerations can
                        // arrive before the core fence for this pass.
                        if !batch.borrow().accepts(seq) {
                            return;
                        }
                        if let Some(pod) = pod {
                            let excessive = batch.borrow_mut().append(index, pod.as_bytes());
                            if excessive {
                                let param = batch.borrow().param;
                                let mut model = model_for_param.borrow_mut();
                                if let Some(snapshot) = model.nodes.get_mut(&node_id) {
                                    model.diagnostic = Some(reject_property_batch(snapshot, param));
                                }
                                drop(model);
                                publish(&model_for_param, &latest_for_param, &notifier_for_param);
                            }
                        } else {
                            batch.borrow_mut().invalidate();
                        }
                    })
                    .register();

                bound_for_global.borrow_mut().insert(
                    node_id,
                    BoundNode {
                        _listener: listener,
                        node,
                        property_params,
                        requested_property_params,
                        object_serial: bound_object_serial,
                        prop_info_batch,
                        props_batch,
                    },
                );
                publish(&model_for_global, &latest_for_global, &notifier_for_global);
            })
            .global_remove(move |id| {
                if observations_for_remove.link_factory.get() == Some(id) {
                    observations_for_remove.link_factory.set(None);
                }
                if failed.get() {
                    return;
                }
                let removed_count = usize::from(bound_for_remove.borrow().contains_key(&id))
                    + usize::from(clients_for_remove.borrow().contains_key(&id))
                    + usize::from(ports_for_remove.borrow().contains_key(&id))
                    + usize::from(links_for_remove.borrow().contains_key(&id));
                if retiring_for_remove.borrow().len() + removed_count > MAX_RETIRING_BINDINGS {
                    // Keep this binding owned in its original map until the
                    // stopped native connection tears down; never drop it early.
                    failed.set(true);
                    on_failure("Removed registry bindings exceeded their retirement bound".into());
                    return;
                }
                // Unregister object listeners immediately so late NodeInfo
                // cannot restore a removed object. Move only the proxies into
                // retirement; their native IDs must survive until RemoveId.
                let removed_proxies = [
                    bound_for_remove
                        .borrow_mut()
                        .remove(&id)
                        .map(|bound| bound.node.upcast()),
                    clients_for_remove
                        .borrow_mut()
                        .remove(&id)
                        .map(|bound| bound._client.upcast()),
                    ports_for_remove.borrow_mut().remove(&id).map(|bound| {
                        drop(bound._listener);
                        Rc::try_unwrap(bound._port)
                            .expect("port listener released its reference")
                            .upcast()
                    }),
                    links_for_remove
                        .borrow_mut()
                        .remove(&id)
                        .map(|bound| bound._link.upcast()),
                ];
                if removed_proxies.iter().any(Option::is_some) {
                    let sequence = match core_for_remove.sync(0) {
                        Ok(sequence) => Some(sequence),
                        Err(error) => {
                            // Preserve ownership before failing the connection.
                            // No further globals are bound after this failure.
                            retiring_for_remove.borrow_mut().extend(
                                removed_proxies
                                    .into_iter()
                                    .flatten()
                                    .map(|proxy| (None, proxy)),
                            );
                            failed.set(true);
                            on_failure(format!(
                                "could not synchronize removed registry bindings: {error}"
                            ));
                            return;
                        }
                    };
                    retiring_for_remove.borrow_mut().extend(
                        removed_proxies
                            .into_iter()
                            .flatten()
                            .map(|proxy| (sequence, proxy)),
                    );
                }
                node_proxy_ids_for_remove
                    .borrow_mut()
                    .retain(|_, node_id| *node_id != id);
                if let Some(error) = observations_for_remove.remove_source(&core_for_remove, id) {
                    model_for_remove.borrow_mut().diagnostic = Some(error);
                }
                let mut model = model_for_remove.borrow_mut();
                model.clients.remove(&id);
                remove_node(&mut model, id);
                model.ports.remove(&id);
                observations_for_remove.remove_port_metadata(id);
                model.links.remove(&id);
                drop(model);
                publish(&model_for_remove, &latest_for_remove, &notifier_for_remove);
            })
            .register();

        let nodes_for_done = Rc::clone(&bound_nodes);
        let ports_for_done = Rc::clone(&bound_ports);
        let observations_for_done = Rc::clone(&observations);
        let model_for_done = Rc::clone(&model);
        let latest_for_done = latest.clone();
        let notifier_for_done = notifier.clone();
        let core_done_listener = core
            .add_listener_local()
            .done(move |id, sequence| {
                if id != pw::core::PW_ID_CORE {
                    return;
                }
                retiring_proxies
                    .borrow_mut()
                    .retain(|(expected, _)| *expected != Some(sequence));
                for (port_id, bound) in ports_for_done.borrow().iter() {
                    let mut pending = bound.metadata.borrow_mut();
                    if pending.output && pending.sequence == Some(sequence) {
                        pending.sequence = None;
                        pending.param_sequence = None;
                        let profile = std::mem::take(&mut pending.offers).complete();
                        observations_for_done.set_source_metadata(
                            *port_id,
                            pending.node_id,
                            pending.port_serial,
                            Some(profile),
                        );
                    }
                }
                let nodes = nodes_for_done.borrow();
                let mut model = model_for_done.borrow_mut();
                let generation = model.generation;
                let mut changed = false;
                for (id, bound) in nodes.iter() {
                    for (param, batch) in [
                        (PropertyParam::PropInfo, &bound.prop_info_batch),
                        (PropertyParam::Props, &bound.props_batch),
                    ] {
                        let complete =
                            batch
                                .borrow_mut()
                                .finish(sequence, generation, model.nodes.get(id));
                        if let Some(complete) = complete
                            && let Some(snapshot) = model.nodes.get_mut(id)
                        {
                            match param {
                                PropertyParam::PropInfo => {
                                    snapshot.prop_info = Arc::new(complete);
                                    snapshot.prop_info_revision =
                                        snapshot.prop_info_revision.wrapping_add(1);
                                }
                                PropertyParam::Props => {
                                    snapshot.props = Arc::new(complete);
                                    snapshot.props_revision =
                                        snapshot.props_revision.wrapping_add(1);
                                    snapshot.property_error = None;
                                    let rejected_prefix = format!("PipeWire object {id} rejected ");
                                    if model.diagnostic.as_deref().is_some_and(|message| {
                                        message.starts_with(&rejected_prefix)
                                    }) {
                                        model.diagnostic = None;
                                    }
                                }
                            }
                            changed = true;
                        }
                    }
                }
                drop(model);
                drop(nodes);
                if changed {
                    publish(&model_for_done, &latest_for_done, &notifier_for_done);
                }
            })
            .register();

        Self {
            _listener: listener,
            _core_done_listener: core_done_listener,
            core,
            nodes: bound_nodes,
            model,
            latest,
            notifier,
            _clients: bound_clients,
            _ports: bound_ports,
            _links: bound_links,
        }
    }

    pub(super) fn poll_node_properties(&self) {
        for (node_id, bound) in self.nodes.borrow().iter() {
            let requested = bound.requested_property_params.get();
            let pending = bound.property_params.get() & !requested;
            let mut issued = 0;
            for (bit, param, enum_seq, batch) in [
                (
                    PROP_INFO_PARAM,
                    spa::param::ParamType::PropInfo,
                    PROP_INFO_ENUM_SEQ,
                    &bound.prop_info_batch,
                ),
                (
                    PROPS_PARAM,
                    spa::param::ParamType::Props,
                    PROPS_ENUM_SEQ,
                    &bound.props_batch,
                ),
            ] {
                if pending & bit == 0 || batch.borrow().pending.is_some() {
                    continue;
                }
                let request = || {
                    if bit == PROPS_PARAM {
                        bound
                            .node
                            .subscribe_params(&[spa::param::ParamType::Props])?;
                    }
                    bound
                        .node
                        .enum_params(enum_seq, Some(param), 0, u32::MAX, None)
                };
                let param_sequence = match request() {
                    Ok(sequence) => sequence,
                    Err(error) => {
                        self.model.borrow_mut().diagnostic =
                            Some(format!("could not request {param:?} enumeration: {error}"));
                        publish(&self.model, &self.latest, &self.notifier);
                        continue;
                    }
                };
                // `next` is pagination, not an enumeration terminator. A core
                // barrier drains the complete indexed pass, including an empty one.
                match self.core.sync(0) {
                    Ok(sequence) => {
                        let model = self.model.borrow();
                        if let Some(snapshot) = model.nodes.get(node_id) {
                            batch.borrow_mut().begin(
                                param_sequence,
                                sequence,
                                model.generation,
                                snapshot,
                            );
                            issued |= bit;
                        }
                    }
                    Err(error) => {
                        self.model.borrow_mut().diagnostic = Some(format!(
                            "could not synchronize {param:?} enumeration: {error}"
                        ));
                        publish(&self.model, &self.latest, &self.notifier);
                    }
                }
            }
            bound.requested_property_params.set(requested | issued);
        }
    }

    pub(super) fn set_property(&self, node_id: u32, bytes: Vec<u8>) -> Result<(), String> {
        let nodes = self.nodes.borrow();
        let bound = nodes
            .get(&node_id)
            .ok_or_else(|| format!("node {node_id} is no longer available"))?;
        let pod =
            Pod::from_bytes(&bytes).ok_or_else(|| "serialized Props is not a POD".to_owned())?;
        bound
            .node
            .set_param(spa::param::ParamType::Props, 0, pod)
            .map_err(|error| format!("could not submit Props: {error}"))?;
        if bound.property_params.get() & PROPS_PARAM != 0 {
            request_props_refresh(
                &bound.requested_property_params,
                &mut bound.props_batch.borrow_mut(),
            );
        }
        Ok(())
    }

    pub(super) fn invoke_source_command(
        &self,
        controls_node_id: u32,
        command: SourceCommand,
    ) -> Result<(), String> {
        let nodes = self.nodes.borrow();
        let bound = nodes
            .get(&controls_node_id)
            .ok_or_else(|| format!("controls node {controls_node_id} is no longer available"))?;
        let command = match command {
            SourceCommand::StartAcquisition => spa::node::command::NodeCommandId::START,
            SourceCommand::PauseAcquisition => spa::node::command::NodeCommandId::PAUSE,
        };
        bound
            .node
            .send_command(&spa::node::command::NodeCommand::new(command))
            .map_err(|error| format!("could not submit source command: {error}"))?;
        Ok(())
    }
}

fn source_node_id(
    worker_generation: u64,
    source: NodeIdentity,
    model: &PipeWireGraphState,
) -> Result<u32, String> {
    if source.connection_generation != ConnectionGeneration(worker_generation) {
        return Err("discarded a stale source request after reconnect".into());
    }
    let node_id = u32::try_from(source.object_id)
        .map_err(|_| "source object identity is outside the native range".to_owned())?;
    let expected_serial = source
        .object_serial
        .ok_or_else(|| "source object serial is unavailable".to_owned())?;
    let current = model
        .nodes
        .get(&node_id)
        .ok_or_else(|| "source is no longer available".to_owned())?;
    if current.object_serial != Some(expected_serial) {
        return Err("source object was replaced before worker dispatch".into());
    }
    Ok(node_id)
}

fn bound_source_matches(source: NodeIdentity, bound_serial: Option<u64>) -> Result<(), String> {
    if source.object_serial.is_none() {
        return Err("source object serial is unavailable".into());
    }
    if bound_serial != source.object_serial {
        return Err("source object was replaced before worker dispatch".into());
    }
    Ok(())
}

fn property_revisions_match(
    current: &NodeSnapshot,
    prop_info_revision: u64,
    props_revision: u64,
) -> Result<(), String> {
    if current.prop_info_revision != prop_info_revision || current.props_revision != props_revision
    {
        return Err("property draft is based on a stale observation".into());
    }
    Ok(())
}

fn invalidate_prop_info(node: &mut NodeSnapshot, batch: &mut PropertyParamBatch) {
    node.prop_info = Arc::default();
    node.prop_info_revision = node.prop_info_revision.wrapping_add(1);
    batch.invalidate();
}

fn reject_property_batch(node: &mut NodeSnapshot, param: PropertyParam) -> String {
    let name = match param {
        PropertyParam::PropInfo => {
            node.prop_info = Arc::default();
            node.prop_info_revision = node.prop_info_revision.wrapping_add(1);
            "PropInfo"
        }
        PropertyParam::Props => {
            node.props = Arc::default();
            node.props_revision = node.props_revision.wrapping_add(1);
            "Props"
        }
    };
    let error = format!(
        "PipeWire object {} {name} inspection budget exceeded",
        node.id
    );
    node.property_error_revision = node.property_error_revision.wrapping_add(1);
    node.property_error = Some(error.clone());
    error
}

fn invalidate_props(node: &mut NodeSnapshot, batch: &mut PropertyParamBatch) {
    node.props = Arc::default();
    node.props_revision = node.props_revision.wrapping_add(1);
    batch.invalidate();
}

fn request_props_refresh(requested: &Cell<u8>, batch: &mut PropertyParamBatch) {
    // Every explicit pass goes through the poll owner's batch and core barrier.
    // Preserve committed observations until readback; submission is not adoption.
    requested.set(requested.get() & !PROPS_PARAM);
    batch.invalidate();
}

fn copy_info_properties(
    properties: Option<&spa::utils::dict::DictRef>,
) -> BTreeMap<String, String> {
    properties
        .into_iter()
        .flat_map(|properties| properties.iter())
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

fn update_client_info_properties(
    snapshot: &mut ClientInfoSnapshot,
    change_mask: pw::client::ClientChangeMask,
    properties: Option<&spa::utils::dict::DictRef>,
) {
    if !change_mask.contains(pw::client::ClientChangeMask::PROPS) {
        return;
    }
    if let Some(serial) = properties.and_then(|props| props.get(&pw::keys::OBJECT_SERIAL)) {
        snapshot.object_serial = serial.parse().ok();
    }
    snapshot.info_properties = Arc::new(copy_info_properties(properties));
}

fn update_info_properties(
    snapshot: &mut NodeSnapshot,
    change_mask: pw::node::NodeChangeMask,
    properties: Option<&spa::utils::dict::DictRef>,
    object_serial: &Cell<Option<u64>>,
) {
    if !change_mask.contains(pw::node::NodeChangeMask::PROPS) {
        return;
    }
    let Some(props) = properties else {
        return;
    };
    snapshot.name = props
        .get(&pw::keys::NODE_NAME)
        .unwrap_or(&snapshot.name)
        .to_owned();
    snapshot.media_class = props
        .get(&pw::keys::MEDIA_CLASS)
        .unwrap_or(&snapshot.media_class)
        .to_owned();
    snapshot.device_api = props
        .get("device.api")
        .unwrap_or(&snapshot.device_api)
        .to_owned();
    snapshot.media_name = props
        .get(&pw::keys::MEDIA_NAME)
        .unwrap_or(&snapshot.media_name)
        .to_owned();
    snapshot.queue_id = props
        .get(QUEUE_ID_PROPERTY)
        .unwrap_or(&snapshot.queue_id)
        .to_owned();
    snapshot.link_group = props
        .get(&pw::keys::NODE_LINK_GROUP)
        .unwrap_or(&snapshot.link_group)
        .to_owned();
    if let Some(client_id) = props
        .get(&pw::keys::CLIENT_ID)
        .and_then(|id| id.parse().ok())
    {
        snapshot.client_id = Some(client_id);
    }
    if let Some(serial) = props.get(&pw::keys::OBJECT_SERIAL) {
        snapshot.object_serial = serial.parse().ok();
        object_serial.set(snapshot.object_serial);
    }
    snapshot.info_properties = Arc::new(copy_info_properties(Some(props)));
    snapshot.info_properties_received = true;
}

fn property_param_masks(params: &[spa::param::ParamInfo]) -> (u8, u8) {
    params.iter().fold((0, 0), |(readable, serial), param| {
        let bit = match param.id() {
            spa::param::ParamType::PropInfo => PROP_INFO_PARAM,
            spa::param::ParamType::Props => PROPS_PARAM,
            _ => 0,
        };
        let flags = param.flags();
        (
            readable
                | if flags.contains(spa::param::ParamInfoFlags::READ) {
                    bit
                } else {
                    0
                },
            serial
                | if flags.contains(spa::param::ParamInfoFlags::SERIAL) {
                    bit
                } else {
                    0
                },
        )
    })
}

fn link_state_name(state: pw::link::LinkState<'_>) -> String {
    match state {
        pw::link::LinkState::Error(error) => format!("error: {error}"),
        pw::link::LinkState::Unlinked => "unlinked".into(),
        pw::link::LinkState::Init => "initializing".into(),
        pw::link::LinkState::Negotiating => "negotiating".into(),
        pw::link::LinkState::Allocating => "allocating".into(),
        pw::link::LinkState::Paused => "paused".into(),
        pw::link::LinkState::Active => "active".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata_enumeration() -> PortMetadataEnumeration {
        PortMetadataEnumeration {
            sequence: None,
            enum_sequence: 11,
            param_sequence: None,
            port_serial: Some(50),
            node_id: 49,
            output: true,
            offers: Default::default(),
        }
    }

    fn acquisition_offer() -> Vec<u8> {
        use spa::pod::{Object, Property, Value, serialize::PodSerializer};
        PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &Value::Object(Object {
                type_: spa::sys::SPA_TYPE_OBJECT_ParamMeta,
                id: spa::sys::SPA_PARAM_Meta,
                properties: vec![
                    Property::new(
                        spa::sys::SPA_PARAM_META_type,
                        Value::Id(spa::utils::Id(spa::sys::SPA_META_AcquisitionIdentity)),
                    ),
                    Property::new(
                        spa::sys::SPA_PARAM_META_size,
                        Value::Int(size_of::<spa::sys::spa_meta_acquisition_identity>() as i32),
                    ),
                ],
            }),
        )
        .unwrap()
        .0
        .into_inner()
    }

    #[test]
    fn source_metadata_uses_returned_async_sequence_before_completing_profile() {
        let mut batch = metadata_enumeration();
        let returned = AsyncSeq::from_seq(4).raw();
        batch.record_result(Ok(returned)).unwrap();
        let bytes = acquisition_offer();
        let pod = Pod::from_bytes(&bytes).unwrap();
        // The requested sequence is not the token returned by this native port.
        batch.append(returned, spa::param::ParamType::Meta, 0, Some(pod));
        let profile = batch.offers.complete().unwrap();
        assert_eq!(
            profile.len(),
            2,
            "Header-only admission loses required source facts"
        );
    }

    #[test]
    fn source_metadata_rejects_superseded_sequences_and_preserves_caller_counter() {
        let mut batch = metadata_enumeration();
        let old = AsyncSeq::from_seq(4).raw();
        batch.record_result(Ok(old)).unwrap();
        assert_eq!(batch.enum_sequence, 11);
        batch.enum_sequence += 1;
        let current = AsyncSeq::from_seq(7).raw();
        batch.record_result(Ok(current)).unwrap();
        assert_eq!(batch.enum_sequence, 12);
        batch.append(old, spa::param::ParamType::Meta, 0, None);
        batch.append(current, spa::param::ParamType::Buffers, 0, None);
        let bytes = acquisition_offer();
        batch.append(
            current,
            spa::param::ParamType::Meta,
            0,
            Pod::from_bytes(&bytes),
        );
        assert_eq!(batch.offers.complete().unwrap().len(), 2);
    }

    #[test]
    fn source_metadata_sync_success_keeps_requested_sequence_and_error_clears_fences() {
        let mut batch = metadata_enumeration();
        batch.record_result(Ok(batch.enum_sequence)).unwrap();
        assert_eq!(batch.param_sequence, Some(11));
        batch.sequence = Some(AsyncSeq::from_seq(99));
        assert!(
            batch
                .record_result(
                    spa::utils::result::SpaResult::from_c(-libc::EIO)
                        .into_result()
                        .map(|_| 0)
                )
                .is_err()
        );
        assert_eq!(batch.param_sequence, None);
        assert_eq!(batch.sequence, None);
        batch.append(11, spa::param::ParamType::Meta, 0, None);
        assert!(batch.offers.complete().is_ok());
    }

    #[test]
    fn client_info_properties_replace_metadata_and_preserve_owned_previous_snapshots() {
        let initial = spa::static_dict! {
            "application.name" => "Published application",
            "application.process.binary" => "published-process",
            "object.serial" => "301",
        };
        let mut snapshot = ClientInfoSnapshot {
            id: 12,
            ..Default::default()
        };
        update_client_info_properties(
            &mut snapshot,
            pw::client::ClientChangeMask::PROPS,
            Some(initial.as_ref()),
        );
        assert_eq!(snapshot.object_serial, Some(301));
        let retained = snapshot.clone();
        let changed = spa::static_dict! { "application.name" => "Updated application" };
        update_client_info_properties(
            &mut snapshot,
            pw::client::ClientChangeMask::empty(),
            Some(changed.as_ref()),
        );
        assert_eq!(snapshot, retained);
        update_client_info_properties(
            &mut snapshot,
            pw::client::ClientChangeMask::PROPS,
            Some(changed.as_ref()),
        );
        assert_eq!(snapshot.info_properties.len(), 1);
        assert_eq!(
            snapshot.info_properties["application.name"],
            "Updated application"
        );
        assert_eq!(snapshot.object_serial, Some(301));
        assert_eq!(
            retained.info_properties["application.name"],
            "Published application"
        );
        assert!(
            retained
                .info_properties
                .contains_key("application.process.binary")
        );
        update_client_info_properties(&mut snapshot, pw::client::ClientChangeMask::PROPS, None);
        assert!(snapshot.info_properties.is_empty());
        assert_eq!(snapshot.object_serial, Some(301));
    }

    #[test]
    fn state_only_node_info_does_not_replace_cached_properties() {
        let initial = spa::static_dict! {
            "node.name" => "simulator-detector-queue-output",
            "media.class" => "Data/Source",
            "device.api" => "pipewireao.queue",
            "media.name" => "detector-image",
            "pipewireao.queue.id" => "detector-queue",
            "node.loop.name" => "observer-loop",
            "node.driver-id" => "capture-57",
            "object.serial" => "57",
        };
        let mut snapshot = NodeSnapshot::default();
        let object_serial = Cell::new(None);
        let empty_raw = spa::sys::spa_dict {
            flags: 0,
            n_items: 0,
            items: std::ptr::null(),
        };
        // SAFETY: the empty dictionary and StaticDict wrapper stay in scope
        // through both helper calls, and its null item pointer matches n_items=0.
        let empty =
            unsafe { spa::utils::dict::StaticDict::from_ptr(std::ptr::NonNull::from(&empty_raw)) };
        update_info_properties(
            &mut snapshot,
            pw::node::NodeChangeMask::STATE,
            Some(&empty),
            &object_serial,
        );
        assert!(!snapshot.info_properties_received);
        assert!(snapshot.info_properties.is_empty());
        assert!(snapshot.name.is_empty());
        assert!(snapshot.queue_id.is_empty());
        assert_eq!(snapshot.object_serial, None);
        assert_eq!(object_serial.get(), None);

        update_info_properties(
            &mut snapshot,
            pw::node::NodeChangeMask::PROPS,
            Some(&initial),
            &object_serial,
        );
        assert!(snapshot.info_properties_received);
        assert_eq!(snapshot.name, "simulator-detector-queue-output");
        assert_eq!(snapshot.media_class, "Data/Source");
        assert_eq!(snapshot.device_api, "pipewireao.queue");
        assert_eq!(snapshot.media_name, "detector-image");
        assert_eq!(snapshot.queue_id, "detector-queue");
        assert_eq!(
            snapshot.info_properties.get("node.loop.name"),
            Some(&"observer-loop".to_owned())
        );
        assert_eq!(
            snapshot.info_properties.get("node.driver-id"),
            Some(&"capture-57".to_owned())
        );
        assert_eq!(snapshot.object_serial, Some(57));
        assert_eq!(object_serial.get(), Some(57));
        let retained_properties = Arc::clone(&snapshot.info_properties);
        update_info_properties(
            &mut snapshot,
            pw::node::NodeChangeMask::STATE,
            Some(&empty),
            &object_serial,
        );
        assert!(snapshot.info_properties_received);
        assert!(Arc::ptr_eq(&snapshot.info_properties, &retained_properties));
        assert_eq!(snapshot.name, "simulator-detector-queue-output");
        assert_eq!(snapshot.media_class, "Data/Source");
        assert_eq!(snapshot.device_api, "pipewireao.queue");
        assert_eq!(snapshot.media_name, "detector-image");
        assert_eq!(snapshot.queue_id, "detector-queue");
        assert_eq!(snapshot.object_serial, Some(57));
        assert_eq!(object_serial.get(), Some(57));
        assert_eq!(
            snapshot.info_properties.get("node.driver-id"),
            Some(&"capture-57".to_owned())
        );

        let replacement = spa::static_dict! {
            "node.name" => "replacement-detector-queue-output",
            "media.class" => "Data/Source",
            "device.api" => "pipewireao.queue",
            "media.name" => "replacement-detector-image",
            "pipewireao.queue.id" => "replacement-queue",
            "node.loop.name" => "replacement-loop",
            "object.serial" => "66",
        };
        update_info_properties(
            &mut snapshot,
            pw::node::NodeChangeMask::PROPS,
            Some(&replacement),
            &object_serial,
        );
        assert!(snapshot.info_properties_received);
        assert_eq!(snapshot.name, "replacement-detector-queue-output");
        assert_eq!(snapshot.media_name, "replacement-detector-image");
        assert_eq!(snapshot.queue_id, "replacement-queue");
        assert_eq!(snapshot.object_serial, Some(66));
        assert_eq!(object_serial.get(), Some(66));
        assert_eq!(
            snapshot.info_properties.get("node.loop.name"),
            Some(&"replacement-loop".to_owned())
        );
        assert_eq!(snapshot.info_properties.len(), 7);
    }

    #[test]
    fn removed_node_clears_only_its_current_diagnostic() {
        for (removed, diagnostic, expected) in [
            (42, "rejected operation", None),
            (41, "rejected operation", Some("rejected operation")),
            (42, "newer error", Some("newer error")),
        ] {
            let mut model = PipeWireGraphState {
                core_cookie: None,
                generation: 1,
                revision: 0,
                connection_status: super::super::ConnectionStatus::Connected,
                clients: HashMap::new(),
                nodes: HashMap::from([(
                    42,
                    NodeSnapshot {
                        id: 42,
                        property_error: Some("rejected operation".into()),
                        ..NodeSnapshot::default()
                    },
                )]),
                ports: HashMap::new(),
                links: HashMap::new(),
                diagnostic: Some(diagnostic.into()),
            };
            remove_node(&mut model, removed);
            assert_eq!(model.diagnostic.as_deref(), expected);
            assert_eq!(model.nodes.contains_key(&42), removed != 42);
        }
    }

    #[test]
    fn queued_source_is_rechecked_against_current_incarnation_before_dispatch() {
        let old = NodeIdentity::with_object_serial(ConnectionGeneration(7), 42, Some(11));
        let mut model = PipeWireGraphState {
            core_cookie: None,
            generation: 7,
            revision: 0,
            connection_status: super::super::ConnectionStatus::Connected,
            clients: HashMap::new(),
            nodes: HashMap::from([(
                42,
                NodeSnapshot {
                    id: 42,
                    object_serial: Some(11),
                    ..NodeSnapshot::default()
                },
            )]),
            ports: HashMap::new(),
            links: HashMap::new(),
            diagnostic: None,
        };
        assert_eq!(source_node_id(7, old, &model), Ok(42));
        assert!(bound_source_matches(old, Some(11)).is_ok());

        model.nodes.get_mut(&42).unwrap().object_serial = Some(12);
        assert!(source_node_id(7, old, &model).is_err());
        assert!(bound_source_matches(old, Some(12)).is_err());
        model.nodes.get_mut(&42).unwrap().object_serial = None;
        assert!(source_node_id(7, old, &model).is_err());
        assert!(bound_source_matches(old, None).is_err());

        let missing_serial = NodeIdentity::new(ConnectionGeneration(7), 42);
        assert!(source_node_id(7, missing_serial, &model).is_err());
        assert!(bound_source_matches(missing_serial, None).is_err());
        assert!(source_node_id(8, old, &model).is_err());
        assert!(
            source_node_id(
                7,
                NodeIdentity::with_object_serial(
                    ConnectionGeneration(7),
                    u64::from(u32::MAX) + 1,
                    Some(11),
                ),
                &model,
            )
            .is_err()
        );
        model.nodes.remove(&42);
        assert!(source_node_id(7, old, &model).is_err());
    }

    #[test]
    fn queued_property_write_rejects_changed_observation_revisions() {
        let mut current = NodeSnapshot {
            prop_info_revision: 2,
            props_revision: 3,
            ..NodeSnapshot::default()
        };
        assert!(property_revisions_match(&current, 2, 3).is_ok());
        current.props_revision = 4;
        assert!(property_revisions_match(&current, 2, 3).is_err());
        current.props_revision = 3;
        current.prop_info_revision = 5;
        assert!(property_revisions_match(&current, 2, 3).is_err());
    }

    #[test]
    fn property_batch_accepts_only_the_returned_enumeration_token() {
        let node = property_node();
        let mut batch = PropertyParamBatch::new(PropertyParam::Props);
        let first = AsyncSeq::from_seq(41).raw();
        let second = AsyncSeq::from_seq(43).raw();
        let fence = AsyncSeq::from_seq(42);
        batch.begin(first, fence, 1, &node);
        assert!(batch.accepts(first));
        assert!(!batch.accepts(1)); // subscription
        assert!(!batch.accepts(PROPS_ENUM_SEQ));
        assert!(!batch.accepts(fence.raw()));
        batch.finish(fence, 1, Some(&node)).unwrap();
        assert!(!batch.accepts(first));
        batch.begin(second, AsyncSeq::from_seq(44), 1, &node);
        assert!(!batch.accepts(first));
        assert!(batch.accepts(second));
    }

    #[test]
    fn prop_info_is_published_only_as_a_complete_ordered_batch() {
        let node = property_node();
        let sequence = AsyncSeq::from_seq(9);
        let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
        batch.begin(41, sequence, 1, &node);
        // Real SPA callbacks use next=index+1, including the last descriptor.
        for index in (0..79).rev() {
            batch.append(index, vec![index as u8]);
        }
        batch.append(0, vec![0]);
        assert_eq!(batch.finish(AsyncSeq::from_seq(8), 1, Some(&node)), None);
        assert!(batch.pending.is_some());
        let complete = batch.finish(sequence, 1, Some(&node)).unwrap();
        assert_eq!(complete.len(), 79);
        assert_eq!(complete.first(), Some(&(0, vec![0])));
        assert_eq!(complete.last(), Some(&(78, vec![78])));
        assert!(batch.pending.is_none());
        assert_eq!(batch.finish(sequence, 1, Some(&node)), None);
    }

    fn property_node() -> NodeSnapshot {
        NodeSnapshot {
            id: 42,
            object_serial: Some(11),
            prop_info_revision: 2,
            property_error_revision: 3,
            ..Default::default()
        }
    }

    #[test]
    fn prop_info_batches_bound_records_and_individual_and_total_bytes_before_copy() {
        let node = property_node();
        let sequence = AsyncSeq::from_seq(9);
        // Exact descriptor count is admitted, including catalogs larger than 79.
        let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
        batch.begin(41, sequence, 1, &node);
        for index in 0..MAX_PROP_INFO_RECORDS as u32 {
            batch.append(index, [0]);
        }
        assert_eq!(
            batch.finish(sequence, 1, Some(&node)).unwrap().len(),
            MAX_PROP_INFO_RECORDS
        );

        let record = vec![0; MAX_PROP_INFO_RECORD_BYTES];
        let count = MAX_PROP_INFO_BYTES / record.len();
        let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
        batch.begin(41, sequence, 1, &node);
        for index in 0..count as u32 {
            batch.append(index, &record);
        }
        assert_eq!(batch.finish(sequence, 1, Some(&node)).unwrap().len(), count);

        for case in 0..4 {
            let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
            batch.begin(41, sequence, 1, &node);
            match case {
                0 => {
                    batch.append(0, vec![0; MAX_PROP_INFO_RECORD_BYTES + 1]);
                }
                1 => {
                    for index in 0..=MAX_PROP_INFO_RECORDS as u32 {
                        batch.append(index, [0]);
                    }
                }
                2 => {
                    for index in 0..count as u32 {
                        batch.append(index, &record);
                    }
                    batch.append(count as u32, [0]);
                }
                3 => {
                    // Deduplication at the barrier must not allow a callback flood.
                    for _ in 0..=MAX_PROP_INFO_RECORDS {
                        batch.append(0, [0]);
                    }
                }
                _ => unreachable!(),
            }
            assert!(
                batch.pending.as_ref().unwrap().params.is_empty(),
                "case {case}"
            );
            batch.append(1, [1]);
            assert!(batch.pending.as_ref().unwrap().params.is_empty());
            assert!(batch.finish(sequence, 1, Some(&node)).is_none());
        }
    }

    #[test]
    fn excessive_prop_info_revokes_previous_descriptors_and_exposes_error() {
        let mut node = property_node();
        node.prop_info = Arc::new(vec![(0, vec![0])]);
        let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
        let sequence = AsyncSeq::from_seq(9);
        batch.begin(41, sequence, 1, &node);
        assert!(batch.append(0, vec![0; MAX_PROP_INFO_RECORD_BYTES + 1]));
        let error = reject_property_batch(&mut node, PropertyParam::PropInfo);
        assert!(node.prop_info.is_empty());
        assert_eq!(node.prop_info_revision, 3);
        assert_eq!(node.property_error_revision, 4);
        assert_eq!(node.property_error.as_deref(), Some(error.as_str()));
        assert!(error.contains("PropInfo inspection budget exceeded"));
        assert!(batch.finish(sequence, 1, Some(&node)).is_none());
        // A fresh, complete pass is still possible after an owner metadata change.
        batch.begin(41, AsyncSeq::from_seq(10), 1, &node);
        batch.append(0, [2]);
        assert_eq!(
            batch.finish(AsyncSeq::from_seq(10), 1, Some(&node)),
            Some(vec![(0, vec![2])])
        );
    }

    #[test]
    fn prop_info_invalidation_keeps_the_old_barrier_until_its_events_drain() {
        let mut node = property_node();
        node.prop_info = Arc::new(vec![(0, vec![0])]);
        let sequence = AsyncSeq::from_seq(9);
        let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
        batch.begin(41, sequence, 1, &node);
        batch.append(0, vec![0]);
        invalidate_prop_info(&mut node, &mut batch);
        assert!(node.prop_info.is_empty());
        assert_eq!(node.prop_info_revision, 3);
        batch.append(1, vec![1]);
        assert!(batch.pending.is_some());
        assert!(batch.pending.as_ref().unwrap().params.is_empty());
        assert_eq!(batch.finish(AsyncSeq::from_seq(8), 1, Some(&node)), None);
        assert!(batch.pending.is_some());
        assert_eq!(batch.finish(sequence, 1, Some(&node)), None);
        assert!(batch.pending.is_none());
        batch.begin(41, AsyncSeq::from_seq(10), 1, &node);
        batch.append(0, vec![2]);
        assert_eq!(
            batch.finish(AsyncSeq::from_seq(10), 1, Some(&node)),
            Some(vec![(0, vec![2])])
        );
    }

    #[test]
    fn prop_info_barriers_reject_changed_node_identity_metadata_or_error_epoch() {
        let node = property_node();
        for changed in [
            NodeSnapshot {
                id: 43,
                ..node.clone()
            },
            NodeSnapshot {
                object_serial: Some(12),
                ..node.clone()
            },
            NodeSnapshot {
                prop_info_revision: 3,
                ..node.clone()
            },
            NodeSnapshot {
                property_error_revision: 4,
                property_error: None,
                ..node.clone()
            },
        ] {
            let sequence = AsyncSeq::from_seq(9);
            let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
            batch.begin(41, sequence, 1, &node);
            batch.append(0, vec![0]);
            assert_eq!(batch.finish(sequence, 1, Some(&changed)), None);
            assert!(batch.pending.is_none());
        }
        for (generation, current) in [(2, Some(&node)), (1, None)] {
            let sequence = AsyncSeq::from_seq(9);
            let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
            batch.begin(41, sequence, 1, &node);
            batch.append(0, vec![0]);
            assert_eq!(batch.finish(sequence, generation, current), None);
            assert!(batch.pending.is_none());
        }
    }

    #[test]
    fn prop_info_empty_enumeration_commits_only_at_its_barrier() {
        let node = property_node();
        let sequence = AsyncSeq::from_seq(9);
        let mut batch = PropertyParamBatch::new(PropertyParam::PropInfo);
        batch.append(0, vec![0]);
        batch.begin(41, sequence, 1, &node);
        assert_eq!(batch.finish(AsyncSeq::from_seq(8), 1, Some(&node)), None);
        assert_eq!(batch.finish(sequence, 1, Some(&node)), Some(Vec::new()));
        assert!(batch.pending.is_none());
    }
}

#[cfg(test)]
mod props_tests {
    use super::*;

    fn node() -> NodeSnapshot {
        NodeSnapshot {
            id: 97,
            object_serial: Some(98),
            props_revision: 4,
            ..Default::default()
        }
    }

    #[test]
    fn props_enumerations_retain_all_indices_and_replace_missing_or_empty_records() {
        let mut node = node();
        let mut batch = PropertyParamBatch::new(PropertyParam::Props);
        let sequence = AsyncSeq::from_seq(9);
        batch.begin(41, sequence, 7, &node);
        for index in (0..4).rev() {
            batch.append(index, [index as u8]);
        }
        assert_eq!(batch.finish(AsyncSeq::from_seq(8), 7, Some(&node)), None);
        let complete = batch.finish(sequence, 7, Some(&node)).unwrap();
        assert_eq!(
            complete,
            vec![(0, vec![0]), (1, vec![1]), (2, vec![2]), (3, vec![3])]
        );
        node.props = Arc::new(complete);
        node.props_revision += 1;
        batch.begin(41, AsyncSeq::from_seq(10), 7, &node);
        batch.append(2, [8]);
        node.props = Arc::new(
            batch
                .finish(AsyncSeq::from_seq(10), 7, Some(&node))
                .unwrap(),
        );
        assert_eq!(*node.props, vec![(2, vec![8])]);
        batch.begin(41, AsyncSeq::from_seq(11), 7, &node);
        assert_eq!(
            batch.finish(AsyncSeq::from_seq(11), 7, Some(&node)),
            Some(Vec::new())
        );
    }

    #[test]
    fn props_batches_reject_invalidation_identity_revision_and_error_changes() {
        let node = node();
        for (generation, current) in [
            (8, Some(node.clone())),
            (7, None),
            (
                7,
                Some(NodeSnapshot {
                    id: 98,
                    ..node.clone()
                }),
            ),
            (
                7,
                Some(NodeSnapshot {
                    object_serial: Some(99),
                    ..node.clone()
                }),
            ),
            (
                7,
                Some(NodeSnapshot {
                    props_revision: 5,
                    ..node.clone()
                }),
            ),
            (
                7,
                Some(NodeSnapshot {
                    property_error_revision: 1,
                    ..node.clone()
                }),
            ),
        ] {
            let mut batch = PropertyParamBatch::new(PropertyParam::Props);
            batch.begin(41, AsyncSeq::from_seq(9), 7, &node);
            batch.append(0, [0]);
            assert_eq!(
                batch.finish(AsyncSeq::from_seq(9), generation, current.as_ref()),
                None
            );
        }
        let mut node = node;
        node.props = Arc::new(vec![(0, vec![0])]);
        let mut batch = PropertyParamBatch::new(PropertyParam::Props);
        batch.begin(41, AsyncSeq::from_seq(9), 7, &node);
        invalidate_props(&mut node, &mut batch);
        assert!(node.props.is_empty());
        assert_eq!(node.props_revision, 5);
        batch.append(1, [1]);
        assert!(batch.pending.as_ref().unwrap().params.is_empty());
        assert_eq!(batch.finish(AsyncSeq::from_seq(9), 7, Some(&node)), None);
    }

    #[test]
    fn props_batches_reject_duplicate_indices_and_bound_retained_bytes_and_records() {
        let node = node();
        for records in [
            vec![(0, vec![0]), (0, vec![1])],
            vec![(0, vec![0; crate::native_property::MAX_PROPS_BYTES + 1])],
            (0..=crate::native_property::MAX_PROPS_RECORDS as u32)
                .map(|index| (index, vec![0]))
                .collect(),
        ] {
            let mut batch = PropertyParamBatch::new(PropertyParam::Props);
            batch.begin(41, AsyncSeq::from_seq(9), 7, &node);
            for (index, bytes) in records {
                batch.append(index, bytes);
            }
            assert!(batch.pending.as_ref().unwrap().params.is_empty());
            assert_eq!(batch.finish(AsyncSeq::from_seq(9), 7, Some(&node)), None);
        }
    }

    #[test]
    fn post_write_refresh_drains_an_old_pass_and_preserves_committed_observations() {
        let node = NodeSnapshot {
            id: 97,
            object_serial: Some(98),
            props: Arc::new(vec![(0, vec![10]), (1, vec![11])]),
            props_revision: 4,
            ..Default::default()
        };
        for pending in [false, true] {
            let mut batch = PropertyParamBatch::new(PropertyParam::Props);
            let requested = Cell::new(PROP_INFO_PARAM | PROPS_PARAM);
            if pending {
                batch.begin(41, AsyncSeq::from_seq(9), 7, &node);
                batch.append(0, [20]);
            }
            request_props_refresh(&requested, &mut batch);
            assert_eq!(requested.get(), PROP_INFO_PARAM);
            assert_eq!(*node.props, vec![(0, vec![10]), (1, vec![11])]);
            assert_eq!(node.props_revision, 4);
            if pending {
                // Polling must wait for the invalidated pass's own barrier.
                assert!(batch.pending.is_some());
                batch.append(1, [21]);
                assert_eq!(batch.finish(AsyncSeq::from_seq(8), 7, Some(&node)), None);
                assert!(batch.pending.is_some());
                assert_eq!(batch.finish(AsyncSeq::from_seq(9), 7, Some(&node)), None);
            }
            assert!(batch.pending.is_none());
            // Only the next complete pass is eligible; disappeared indices stay gone.
            assert_eq!(PROPS_PARAM & !requested.get(), PROPS_PARAM);
            batch.begin(41, AsyncSeq::from_seq(10), 7, &node);
            batch.append(2, [30]);
            assert_eq!(
                batch.finish(AsyncSeq::from_seq(10), 7, Some(&node)),
                Some(vec![(2, vec![30])])
            );
        }
    }
}

#[cfg(test)]
#[path = "registry_live_tests.rs"]
mod live_tests;
