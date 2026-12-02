//! Explicit integration against the separately built RTC-owned companion.

use fitsio::{
    FitsFile,
    images::{ImageDescription, ImageType},
};
use pipewireao_gui_native::configuration_service::{ConfigurationService, ServiceError};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Owner(Child);
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0.id() as i32, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.0.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.0.try_wait().unwrap().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
fn wait(client: &mut ConfigurationService) -> Result<Value, ServiceError> {
    let deadline = Instant::now() + Duration::from_secs(125);
    loop {
        if let Some(reply) = client.poll() {
            return reply;
        }
        assert!(Instant::now() < deadline, "real owner response deadline");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn children(pid: u32) -> Vec<u32> {
    let mut result = Vec::new();
    for thread in fs::read_dir(format!("/proc/{pid}/task")).unwrap() {
        if let Ok(text) = fs::read_to_string(thread.unwrap().path().join("children")) {
            result.extend(
                text.split_whitespace()
                    .map(|value| value.parse::<u32>().unwrap()),
            );
        }
    }
    result.sort_unstable();
    result.dedup();
    result
}
fn pss(pid: u32) -> u64 {
    fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
        .unwrap()
        .lines()
        .find_map(|line| {
            line.strip_prefix("Pss:").map(|value| {
                value
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    * 1024
            })
        })
        .unwrap()
}

#[test]
#[ignore = "requires PIPEWIREAO_MANAGEMENT_BINARY and PIPEWIREAO_MANAGEMENT_PROJECT; starts only a test-owned service"]
fn two_clients_share_real_owner_registration_and_retained_materializations() {
    let binary = PathBuf::from(std::env::var_os("PIPEWIREAO_MANAGEMENT_BINARY").unwrap());
    let project = PathBuf::from(std::env::var_os("PIPEWIREAO_MANAGEMENT_PROJECT").unwrap());
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let socket = directory.path().join("management.sock");
    let state = directory.path().join("receipts");
    let catalog = directory.path().join("catalog");
    let worker = json!([
        std::env::var("JULIA").unwrap_or_else(|_| "julia".into()),
        "--startup-file=no",
        format!("--project={}", project.display()),
        "-e",
        "using PipeWireAORTC; PipeWireAORTC.ManagementCLI.serve()"
    ]);
    let start = || {
        let child = Command::new(&binary)
            .arg("--socket")
            .arg(&socket)
            .arg("--state-root")
            .arg(&state)
            .arg("--configuration-root")
            .arg(&catalog)
            .arg("--worker-argv")
            .arg(worker.to_string())
            .arg("--idle-timeout")
            .arg("1")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut owner = Owner(child);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !socket.exists() {
            assert!(
                owner.0.try_wait().unwrap().is_none(),
                "test owner exited during startup"
            );
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        owner
    };
    let owner = start();
    let pid = owner.0.id();
    let baseline = pss(pid);
    let mut first =
        ConfigurationService::connect(socket.clone(), "pipewireao.configuration/1").unwrap();
    let mut second =
        ConfigurationService::connect(socket.clone(), "pipewireao.configuration/1").unwrap();
    assert!(
        children(pid).is_empty(),
        "constructing clients started scientific tooling"
    );
    first.request("list", json!({"limit":10})).unwrap();
    assert!(
        wait(&mut first).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let shared = children(pid);
    assert_eq!(shared.len(), 1, "owner must cache one shared worker");
    second.request("history", json!({"limit":10})).unwrap();
    wait(&mut second).unwrap();
    assert_eq!(
        children(pid),
        shared,
        "second client started a private runtime"
    );

    let input = directory.path().join("selected.fits");
    let image = ImageDescription {
        data_type: ImageType::Float,
        dimensions: &[2, 2],
    };
    let mut fits = FitsFile::create(&input)
        .with_custom_primary(&image)
        .open()
        .unwrap();
    fits.primary_hdu()
        .unwrap()
        .write_image(&mut fits, &[1.0f32, 2.0, 3.0, 4.0])
        .unwrap();
    drop(fits);
    first.request("register", json!({"path":input,"type":"Float32","shape":[2,2],"axes":[1,2],"label":"Owner IPC","scope":"test-science"})).unwrap();
    // Client opens and passes an inode, not an owner-readable host pathname.
    fs::remove_file(&input).unwrap();
    let record = wait(&mut first).unwrap();
    let id = record["id"].as_str().unwrap();
    second
        .request("get", json!({"id":id,"layout":"row-major"}))
        .unwrap();
    let prepared = wait(&mut second).unwrap();
    let payload = PathBuf::from(prepared["prepared_path"].as_str().unwrap());
    assert!(payload.starts_with(&catalog));
    let bytes = fs::read(&payload).unwrap();
    assert_eq!(bytes.len(), 16);
    let mut values: Vec<_> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    values.sort_by(f32::total_cmp);
    assert_eq!(values, [1.0, 2.0, 3.0, 4.0]);
    let warm = pss(pid) + children(pid).into_iter().map(pss).sum::<u64>();
    let accepted = fs::read_dir(&state)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension().is_some_and(|ext| ext == "json")).then_some(path)
        })
        .collect::<Vec<_>>();
    assert_eq!(accepted.len(), 2);
    let original: Value = serde_json::from_slice(&fs::read(&accepted[0]).unwrap()).unwrap();
    let mut receipts =
        ConfigurationService::connect(socket.clone(), "pipewireao.management/1").unwrap();
    receipts
        .request("receipt", json!({"id":original["id"]}))
        .unwrap();
    assert_eq!(wait(&mut receipts).unwrap()["state"], "complete");
    drop(first);
    drop(second);
    drop(receipts);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !children(pid).is_empty() {
        assert!(
            Instant::now() < deadline,
            "owner cached worker survived idle grace"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fs::read(&payload).unwrap(), bytes);
    eprintln!(
        "real owner PSS: startup={}KiB, shared warm={}KiB, post-idle={}KiB",
        baseline / 1024,
        warm / 1024,
        pss(pid) / 1024
    );
    drop(owner);
    // Direct-bind test services remove only their own socket on clean exit.
    assert!(!socket.exists());
    let restarted = start();
    let mut client = ConfigurationService::connect(socket, "pipewireao.configuration/1").unwrap();
    client
        .request("get", json!({"id":id,"layout":"row-major"}))
        .unwrap();
    assert_eq!(
        wait(&mut client).unwrap()["prepared_path"],
        prepared["prepared_path"]
    );
    assert_eq!(fs::read(&payload).unwrap(), bytes);
    drop(client);
    drop(restarted);
}
