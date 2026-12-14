//! Bounded native RTC peer fixtures for host regression tests.
#![allow(dead_code)]
use super::*;

pub(super) struct FakeSession {
    entered: mpsc::SyncSender<Instant>,
    release: mpsc::Receiver<()>,
    commands: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
    reply: Option<Result<Reply, ClientError>>,
}
impl FakeSession {
    pub(super) fn poll_health(&mut self) -> Result<(), String> {
        if self.lost.load(Ordering::Acquire) {
            Err("bound node removed".into())
        } else {
            Ok(())
        }
    }

    pub(super) fn request(
        &mut self,
        _command: &Command,
        deadline: Instant,
    ) -> Result<Reply, ClientError> {
        self.commands.fetch_add(1, Ordering::AcqRel);
        self.entered.send(deadline).unwrap();
        let _ = self
            .release
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        if let Some(reply) = self.reply.take() {
            return reply;
        }
        Err(ClientError::UnknownOutcome(
            "fake accepted request ended".into(),
        ))
    }
}
pub(super) fn selected() -> RtcSelectedSession {
    RtcSelectedSession {
        record: RtcSessionRecord {
            label: "duplicate".into(),
            session_id: "12345678-1234-1234-1234-123456789abc".into(),
            owner_pid: 1,
            incarnation: 1,
            remote: "/tmp/private/core".into(),
            node_name: "pipewireao.rtc.session".into(),
        },
        global_id: 7,
        object_serial: u64::MAX,
        query_token: 4,
        lifecycle: RtcSessionLifecycle::Configuring,
    }
}
pub(super) fn fake_adapter() -> (
    RtcAdapter,
    mpsc::Receiver<Instant>,
    mpsc::SyncSender<()>,
    Arc<AtomicUsize>,
) {
    let (adapter, arrivals, release, commands, _) = fake_adapter_with_health(None);
    (adapter, arrivals, release, commands)
}
pub(super) fn fake_adapter_with_health(
    reply: Option<Result<Reply, ClientError>>,
) -> (
    RtcAdapter,
    mpsc::Receiver<Instant>,
    mpsc::SyncSender<()>,
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
) {
    fake_adapter_with_permit(reply, WorkerPermit::reserve().unwrap())
}

pub(super) fn fake_adapter_with_permit(
    reply: Option<Result<Reply, ClientError>>,
    permit: WorkerPermit,
) -> (
    RtcAdapter,
    mpsc::Receiver<Instant>,
    mpsc::SyncSender<()>,
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
) {
    let (entered, arrivals) = mpsc::sync_channel(1);
    let (release, permits) = mpsc::sync_channel(1);
    let commands = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&commands);
    let lost = Arc::new(AtomicBool::new(false));
    let observed_lost = Arc::clone(&lost);
    let adapter = RtcAdapter::spawn_with_permit(7, permit, None, move |_| {
        Ok((
            Session::Fake(FakeSession {
                entered,
                release: permits,
                commands: observed,
                lost: observed_lost,
                reply,
            }),
            selected(),
        ))
    })
    .unwrap();
    (adapter, arrivals, release, commands, lost)
}
