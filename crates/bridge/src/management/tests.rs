use pipewireao_gui::artifact::ArtifactPreview;

use super::*;
use pipewireao_gui::rtc::{RtcSessionLifecycle, RtcSessionRecord};
use std::time::{Duration, Instant};
pub(crate) fn document() -> OperatorViewDocument {
    pipewireao_gui::operator_view::parse_and_validate("schema_version: 11\nsession: {label: configured, graphs: [graph]}\nparameter: [{title: Matrix, graph: graph, parameter: 'node:matrix', shape: [1], layout: row-major, schema: test/matrix/1}]\nview: []\n",pipewireao_gui::operator_view::ConfigLimits {max_views:std::num::NonZeroUsize::new(64).unwrap(),max_identifier_bytes:std::num::NonZeroUsize::new(96).unwrap(),max_title_bytes:std::num::NonZeroUsize::new(160).unwrap()}).unwrap()
}
fn selected() -> RtcSelectedSession {
    RtcSelectedSession {
        record: RtcSessionRecord {
            label: "configured".into(),
            session_id: "uuid".into(),
            owner_pid: 1,
            incarnation: 2,
            remote: "private".into(),
            node_name: "owner".into(),
        },
        global_id: 3,
        object_serial: 4,
        query_token: 5,
        lifecycle: RtcSessionLifecycle::Running,
    }
}
fn setup() -> (Arc<PreparedRegistry>, OperatorViewDocument, SessionFence) {
    let registry = Arc::new(PreparedRegistry::new());
    let document = document();
    registry
        .update(
            7,
            &selected(),
            &document,
            &BTreeMap::from([("graph".into(), 50)]),
        )
        .unwrap();
    (
        registry,
        document,
        SessionFence {
            generation: 7,
            session_id: "uuid".into(),
        },
    )
}
pub(crate) fn command(binding: &ParameterBinding) -> RtcCommand {
    RtcCommand::Parameter {
        graph: binding.graph.clone(),
        parameter: binding.parameter.clone(),
        element_type: "F32_LE".into(),
        dimensions: binding.shape.clone(),
        schema: binding.schema.clone(),
        path: String::new(),
    }
}
pub(crate) fn insert(
    registry: &PreparedRegistry,
    fence: &SessionFence,
    binding: ParameterBinding,
) -> PreparedToken {
    let context = registry.context(fence, Some(&binding)).unwrap();
    let selection = CatalogSelection {
        id: "artifact".into(),
        binding: binding.clone(),
    };
    let artifact = PreparedArtifact {
        binding: binding.clone(),
        preview: ArtifactPreview {
            file: "Matrix".into(),
            dataset: "Stored".into(),
            source_type: "Float32".into(),
            shape: binding.shape.clone(),
            units: None,
            attributes: BTreeMap::new(),
        },
        file: StagedFile::test_file(),
    };
    registry.insert(&context, selection, artifact).unwrap()
}
#[test]
fn prepared_tokens_are_bound_to_exact_session_declaration_and_graph_serial() {
    let (registry, document, fence) = setup();
    let binding = document.parameters()[0].clone();
    let token = insert(&registry, &fence, binding.clone());
    let original = command(&binding);
    assert!(
        registry
            .resolve(
                token,
                &SessionFence {
                    generation: 8,
                    ..fence.clone()
                },
                50,
                &original
            )
            .is_err()
    );
    assert!(
        registry
            .resolve(
                token,
                &SessionFence {
                    session_id: "other".into(),
                    ..fence.clone()
                },
                50,
                &original
            )
            .is_err()
    );
    assert!(registry.resolve(token, &fence, 51, &original).is_err());
    let mut path = original.clone();
    if let RtcCommand::Parameter { path, .. } = &mut path {
        *path = "/browser/path".into();
    }
    assert!(registry.resolve(token, &fence, 50, &path).is_err());
    let (native, lease) = registry.resolve(token, &fence, 50, &original).unwrap();
    assert!(
        matches!(native,RtcCommand::Parameter {path,..} if path==lease.path().to_string_lossy())
    );
    registry
        .update(
            7,
            &selected(),
            &document,
            &BTreeMap::from([("graph".into(), 51)]),
        )
        .unwrap();
    assert!(registry.resolve(token, &fence, 51, &original).is_err());
}
#[test]
fn retired_context_cannot_register_a_late_preparation() {
    let (registry, document, fence) = setup();
    let binding = document.parameters()[0].clone();
    let context = registry.context(&fence, Some(&binding)).unwrap();
    registry.retire(7);
    assert!(registry.context(&context.fence, Some(&binding)).is_err());
}
#[test]
fn owner_reply_materializes_only_exact_manifest_and_never_serializes_path() {
    let (registry, document, fence) = setup();
    let binding = document.parameters()[0].clone();
    let selection = CatalogSelection {
        id: "artifact".into(),
        binding: binding.clone(),
    };
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), 1.0f32.to_le_bytes()).unwrap();
    let mut perms = file.as_file().metadata().unwrap().permissions();
    perms.set_readonly(true);
    file.as_file().set_permissions(perms).unwrap();
    let record = json!({"id":"artifact","content_oid":"content","commit_oid":"commit","object_format":"sha256","sequence":1,"manifest":{"label":"Matrix","scope":{"session_label":"configured","graph":"graph","parameter":"node:matrix"},"schema":binding.schema,"preparation":{"target_type":"Float32","target_shape":[1]}},"target_type":"Float32","shape":[1],"schema":binding.schema,"storage_order":"row-major","prepared_path":file.path()});
    let mut session = ManagementSession::new(document, Arc::clone(&registry)).unwrap();
    let (_, capability) = registry.capability(fence.generation).unwrap();
    session
        .request(Request {
            generation: session.generation(),
            id: 1,
            action: Action::BindRtc {
                fence: fence.clone(),
                capability,
            },
        })
        .unwrap();
    assert!(matches!(
        session.poll().unwrap().event,
        Event::RtcBound { .. }
    ));

    let script = format!(
        "import sys,json\nrecord=json.loads({:?})\nfor line in sys.stdin:\n request=json.loads(line)\n assert request['op']=='get' and request['arguments']['id']=='artifact' and request['arguments']['layout']=='row-major'\n print(json.dumps({{'ok':True,'result':record}}),flush=True)",
        serde_json::to_string(&record).unwrap()
    );
    session.configuration = Some(owner(&script, "pipewireao.configuration/1"));
    let next_poll = Instant::now() + Duration::from_millis(5);
    assert_eq!(session.wake_at(next_poll), None);
    session
        .request(Request {
            generation: session.generation(),
            id: 2,
            action: Action::Prepare { selection, fence },
        })
        .unwrap();
    assert_eq!(session.wake_at(next_poll), Some(next_poll));
    let until = Instant::now() + Duration::from_secs(5);
    let response = loop {
        if let Some(response) = session.poll() {
            break response;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    };
    assert!(matches!(response.event, Event::Prepared { .. }));
    assert_eq!(session.wake_at(next_poll), None);
    let bytes = management::encode_response(&response).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(file.path().to_str().unwrap()));
}

struct TestOwner {
    child: std::process::Child,
    _directory: tempfile::TempDir,
}
impl Drop for TestOwner {
    fn drop(&mut self) {
        // The fixture and its stdio responder share this test-owned group.
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.wait();
    }
}
thread_local! {
    static OWNERS: std::cell::RefCell<Vec<TestOwner>> = const { std::cell::RefCell::new(Vec::new()) };
}
fn owner(script: &str, protocol: &'static str) -> ConfigurationService {
    use std::os::unix::process::CommandExt;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("owner.sock");
    // Adapt existing small stdio responders behind the actual owner framing.
    // Production code never launches a process; test-owned fixtures are reaped
    // at the end of their Rust test thread, including unwinding failures.
    let fixture = r#"
import array,json,os,socket,subprocess,sys
server=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
server.bind(sys.argv[1]);os.chmod(sys.argv[1],0o600);server.listen(4)
worker=subprocess.Popen([sys.executable,'-u','-c',sys.argv[2]],stdin=subprocess.PIPE,stdout=subprocess.PIPE)
while True:
 connection,_=server.accept();descriptors=[]
 try:
  data,ancillary,flags,_=connection.recvmsg(65536,socket.CMSG_SPACE(4))
  for level,kind,value in ancillary:
   if level==socket.SOL_SOCKET and kind==socket.SCM_RIGHTS:
    fds=array.array('i');fds.frombytes(value[:len(value)//4*4]);descriptors.extend(fds)
  while b'\n' not in data:
   chunk=connection.recv(65536)
   if not chunk:raise EOFError('incomplete test request')
   data+=chunk
  envelope=json.loads(data);request=envelope['request']
  if descriptors:request['arguments']['path']=f'/proc/{os.getpid()}/fd/{descriptors[0]}'
  worker.stdin.write(json.dumps(request).encode()+b'\n');worker.stdin.flush()
  response=worker.stdout.readline()
  if response:
   value=json.loads(response);value.update(protocol='pipewireao.management/1',id=envelope['id'])
   connection.sendall(json.dumps(value).encode()+b'\n')
 finally:
  for descriptor in descriptors:os.close(descriptor)
  connection.close()
"#;
    let child = std::process::Command::new("python3")
        .args(["-u", "-c", fixture])
        .arg(&path)
        .arg(script)
        .process_group(0)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    OWNERS.with(|owners| {
        owners.borrow_mut().push(TestOwner {
            child,
            _directory: directory,
        })
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(Instant::now() < until, "test owner socket startup");
        std::thread::sleep(Duration::from_millis(2));
    }
    ConfigurationService::connect(path, protocol).unwrap()
}
fn wait(session: &mut ManagementSession) -> Response {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(response) = session.poll() {
            return response;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn full_deployment_receipts_reject_rebuild_before_helper_and_keep_owned_job_reads() {
    let (registry, _, fence) = setup();
    let document = pipewireao_gui::operator_view::parse_and_validate(
        "schema_version: 11\nsession: {label: configured, graphs: [graph]}\nview: [{id: settings, kind: node_properties, title: Settings, source: {node_name: source, media_name: image}, properties: [{name: sequence, title: Sequence}], simulator_settings: true}]\n",
        pipewireao_gui::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    ).unwrap();
    let (_, capability) = registry.capability(fence.generation).unwrap();
    let mut session = ManagementSession::new(document, registry).unwrap();
    session.bound_rtc = Some((fence.clone(), capability));
    let job = simulator_settings::Job {
        id: "job-0".into(),
        state: simulator_settings::JobState::Complete,
        error: None,
        locator: Some("/owner/replacement.pod".into()),
        session_id: Some("replacement-uuid".into()),
        stage: None,
    };
    for index in 0..MAX_DEPLOYMENT_JOBS {
        let mut receipt = job.clone();
        receipt.id = format!("job-{index}");
        session
            .jobs
            .insert(receipt.id.clone(), (fence.clone(), receipt));
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    let reply = serde_json::to_string(&json!({"ok":true,"result":job})).unwrap();
    let script = format!(
        "import sys,json\nfor line in sys.stdin:\n request=json.loads(line)\n with open({},'a') as log: log.write(request['op']+'\\n')\n print({},flush=True)",
        serde_json::to_string(log.path().to_str().unwrap()).unwrap(),
        serde_json::to_string(&reply).unwrap(),
    );
    session.simulator = Some(owner(&script, "pipewireao.simulator-settings/1"));
    let rejected = session
        .request(Request {
            generation: session.generation(),
            id: 1,
            action: Action::Simulator {
                request: simulator_settings::Request::Rebuild {
                    fence: fence.clone(),
                    configuration_sha256: "unchanged".into(),
                    settings: json!({}),
                },
            },
        })
        .unwrap_err();
    assert_eq!(rejected, "Deployment receipt limit reached");
    assert!(session.pending.is_none());
    // This admitted read drains the same helper queue; the spy must see no rebuild.
    session
        .request(Request {
            generation: session.generation(),
            id: 2,
            action: Action::Simulator {
                request: simulator_settings::Request::Job(job.id.clone()),
            },
        })
        .unwrap();
    assert!(
        matches!(wait(&mut session).event, Event::SimulatorJob { job: observed } if observed.id == job.id)
    );
    assert_eq!(std::fs::read_to_string(log.path()).unwrap(), "job\n");
    assert_eq!(session.jobs.len(), MAX_DEPLOYMENT_JOBS);
    assert_eq!(
        session
            .lookup_reconnect("management-job:job-0", &fence)
            .unwrap(),
        ("/owner/replacement.pod".into(), "replacement-uuid".into())
    );
}

#[test]
fn catalog_uses_owner_endpoint_and_reports_mutating_lost_reply_as_unknown() {
    let (registry, document, _) = setup();
    let mut session = ManagementSession::new(document, registry).unwrap();
    session.configuration = Some(owner(
        "import sys,json\nfor line in sys.stdin:\n print(json.dumps({'ok':True,'result':{'items':[],'next_after_sequence':None}}),flush=True)",
        "pipewireao.configuration/1",
    ));
    session
        .request(Request {
            generation: session.generation(),
            id: 1,
            action: Action::Catalog { after: None },
        })
        .unwrap();
    assert!(matches!(wait(&mut session).event,Event::Catalog {page} if page.items.is_empty()));
    session.configuration = Some(owner(
        "import sys\nsys.stdin.readline()\nsys.exit(0)",
        "pipewireao.configuration/1",
    ));
    let input = tempfile::NamedTempFile::new().unwrap();
    session
        .configuration
        .as_mut()
        .unwrap()
        .request("register", json!({"path":input.path()}))
        .unwrap();
    session.pending = Some(Pending::Register { id: 2 });
    assert!(matches!(
        wait(&mut session).event,
        Event::Error {
            kind: ErrorKind::Unknown,
            ..
        }
    ));
    assert!(session.poll().is_none());
}

#[test]
fn native_unknown_lease_survives_prepared_token_retirement() {
    let (registry, document, fence) = setup();
    let binding = document.parameters()[0].clone();
    let token = insert(&registry, &fence, binding.clone());
    let (_, lease) = registry
        .resolve(token, &fence, 50, &command(&binding))
        .unwrap();
    let path = lease.path().to_owned();
    registry.consume(token);
    registry.retire(7);
    assert!(path.exists());
    lease.retain_on_drop(true);
    drop(lease);
    assert!(path.exists());
    std::fs::remove_file(path).unwrap();
}
#[test]
fn missing_configuration_helper_is_explicitly_unavailable() {
    let (registry, document, _) = setup();
    let mut session = ManagementSession::new(document, registry).unwrap();
    session.configuration = None;
    session
        .request(Request {
            generation: session.generation(),
            id: 1,
            action: Action::Catalog { after: None },
        })
        .unwrap();
    assert!(matches!(
        session.poll().unwrap().event,
        Event::Error {
            kind: ErrorKind::Unavailable,
            ..
        }
    ));
}

#[test]
fn management_cannot_borrow_another_live_rtc_proof_by_guessing_fence() {
    let (registry, document, fence) = setup();
    let (_, owner_capability) = registry.capability(fence.generation).unwrap();
    registry
        .update(
            8,
            &selected(),
            &document,
            &BTreeMap::from([("graph".into(), 50)]),
        )
        .unwrap();
    let (_, other_capability) = registry.capability(8).unwrap();
    assert_ne!(owner_capability, other_capability);
    let mut session = ManagementSession::new(document, Arc::clone(&registry)).unwrap();
    assert!(session.bound_context(&fence, None).is_err());
    assert!(
        session
            .request(Request {
                generation: session.generation(),
                id: 1,
                action: Action::BindRtc {
                    fence: fence.clone(),
                    capability: other_capability
                }
            })
            .is_err()
    );
    assert!(session.bound_context(&fence, None).is_err());
    session
        .request(Request {
            generation: session.generation(),
            id: 2,
            action: Action::BindRtc {
                fence: fence.clone(),
                capability: owner_capability,
            },
        })
        .unwrap();
    assert!(matches!(session.poll().unwrap().event,Event::RtcBound {fence:bound} if bound==fence));
    assert!(session.bound_context(&fence, None).is_ok());
    assert!(
        session
            .bound_context(
                &SessionFence {
                    generation: 8,
                    ..fence.clone()
                },
                None
            )
            .is_err()
    );
    registry.retire(fence.generation);
    assert!(session.bound_context(&fence, None).is_err());
}
#[test]
fn retired_management_capability_does_not_rebind_to_recreated_context() {
    let (registry, document, fence) = setup();
    let binding = document.parameters()[0].clone();
    let old = registry.context(&fence, Some(&binding)).unwrap();
    registry.retire(fence.generation);
    registry
        .update(
            fence.generation,
            &selected(),
            &document,
            &BTreeMap::from([("graph".into(), 50)]),
        )
        .unwrap();
    let (_, capability) = registry.capability(fence.generation).unwrap();
    assert_ne!(old.capability, capability);
    assert!(
        registry
            .context_bound(&fence, None, &old.capability)
            .is_err()
    );
    let artifact = PreparedArtifact {
        binding: binding.clone(),
        preview: ArtifactPreview {
            file: "Matrix".into(),
            dataset: "Stored".into(),
            source_type: "Float32".into(),
            shape: binding.shape.clone(),
            units: None,
            attributes: BTreeMap::new(),
        },
        file: StagedFile::test_file(),
    };
    assert!(
        registry
            .insert(
                &old,
                CatalogSelection {
                    id: "artifact".into(),
                    binding
                },
                artifact
            )
            .is_err()
    );
}

#[test]
fn management_binding_is_consistent_with_host_document_and_remote() {
    let (registry, document, fence) = setup();
    let (_, capability) = registry.capability(fence.generation).unwrap();
    let context = registry.context_bound(&fence, None, &capability).unwrap();
    let mut session = ManagementSession::new(document, registry).unwrap();
    assert!(session.validate_target(&context).is_ok());
    let mut wrong = context.clone();
    wrong.label = "another-label".into();
    assert!(session.validate_target(&wrong).is_err());
    session.target_remote = Some("another-remote".into());
    assert!(session.validate_target(&context).is_err());
    session.target_remote = Some(context.remote.clone());
    assert!(session.validate_target(&context).is_ok());
}
