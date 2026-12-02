use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    time::{Duration, Instant},
};

fn binding() -> ParameterBinding {
    ParameterBinding {
        title: "Engineering offset".into(),
        graph: "fixture".into(),
        parameter: "sum-offset:engineering_offset".into(),
        shape: vec![3],
        layout: ArrayLayout::RowMajor,
        schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
        units: Some("µm OPD".into()),
    }
}

#[test]
fn offset_staging_preserves_native_values_permissions_and_file_lifetime() {
    const CHILD: &str = "PIPEWIREAO_OFFSET_STAGING_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let directory = tempfile::tempdir().unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let name = format!(
            "{module}::offset_staging_preserves_native_values_permissions_and_file_lifetime"
        );
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, "1")
            .env("XDG_CACHE_HOME", directory.path())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("owned staging test exceeded deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let binding = binding();
    binding.validate().unwrap();
    assert_eq!(binding.parameter, "sum-offset:engineering_offset");
    let cache =
        PathBuf::from(std::env::var_os("XDG_CACHE_HOME").unwrap()).join("pipewireao-gui-artifacts");
    for values in [
        vec![1.0, 2.0],
        vec![1.0, f32::NAN, 3.0],
        vec![1.0, f32::INFINITY, 3.0],
    ] {
        assert!(stage_parameter_values(&binding, &values).is_err());
        assert!(!cache.exists(), "invalid vector must fail before staging");
    }
    let mut invalid = binding.clone();
    invalid.shape = vec![0];
    assert!(stage_parameter_values(&invalid, &[]).is_err());
    assert!(!cache.exists());
    let values = [-0.0_f32, 0.125, -2.5];
    let staged = stage_parameter_values(&binding, &values).unwrap();
    let path = staged.path().to_owned();
    assert_eq!(path.extension().unwrap(), "f32le");
    assert_eq!(
        fs::read(&path).unwrap(),
        values
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o222, 0);
    let owner = Arc::clone(&staged);
    drop(staged);
    assert!(path.exists(), "owner lease retains immutable pathname");
    drop(owner);
    assert!(
        !path.exists(),
        "resolved owner lifetime releases temporary file"
    );
    let staged = stage_parameter_values(&binding, &values).unwrap();
    let retained = staged.path().to_owned();
    staged.retain_on_drop(true);
    drop(staged);
    assert!(
        retained.exists(),
        "unknown owner outcomes must retain pathname"
    );
    assert_eq!(fs::read(&retained).unwrap().len(), 12);
    fs::remove_file(retained).unwrap(); // Test-owned retained artifact only.
}

#[test]
fn catalog_materialization_is_validated_and_survives_client_lease_drop() {
    // The importer has process-wide capacity; isolate this worker test from
    // concurrently running importer integration tests that include this module.
    const CHILD: &str = "PIPEWIREAO_CATALOG_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module_path!().split_once("::").unwrap();
        let name = format!(
            "{module}::catalog_materialization_is_validated_and_survives_client_lease_drop"
        );
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, "1")
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("catalog validation child exceeded deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload.bin");
    let binding = binding();
    let preview = ArtifactPreview {
        file: "artifact-id".into(),
        dataset: "Stored artifact".into(),
        source_type: "Float32".into(),
        shape: binding.shape.clone(),
        units: binding.units.clone(),
        attributes: Default::default(),
    };
    for (values, valid) in [
        (&[1.0_f32, 2.0, 3.0][..], true),
        (&[1.0_f32, 2.0][..], false),
        (&[1.0_f32, f32::NAN, 3.0][..], false),
    ] {
        if path.exists() {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fs::write(
            &path,
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        let job = ArtifactJob::catalog(path.clone(), binding.clone(), preview.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let result = loop {
            if let Some(result) = job.poll() {
                break result;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(result.is_ok(), valid);
        drop(result);
        assert!(
            path.exists(),
            "owner materialization survives GUI/helper lifetime"
        );
    }
}

#[test]
fn host_owned_catalog_worker_cancels_and_joins_before_drop_returns() {
    // Isolate the process-wide import admission from concurrent importer tests.
    const CHILD: &str = "PIPEWIREAO_JOINED_IMPORT_TEST";
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module_path!().split_once("::").unwrap();
        let name =
            format!("{module}::host_owned_catalog_worker_cancels_and_joins_before_drop_returns");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, "1")
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("import retirement exceeded deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let (started, running) = mpsc::sync_channel(1);
    let exited = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&exited);
    let mut job = ArtifactJob::start(move |stop| {
        started.send(()).unwrap();
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        observed.store(true, Ordering::Release);
        Ok(ImportResult::Cancelled)
    })
    .unwrap();
    job.join_on_drop();
    running.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(job);
    assert!(exited.load(Ordering::Acquire));
    assert!(!IMPORT_ACTIVE.load(Ordering::Acquire));
}
