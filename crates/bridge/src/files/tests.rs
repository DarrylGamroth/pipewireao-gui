use super::*;
use pipewireao_gui::file_transfer::{MAX_CHUNK_BYTES, MAX_VALUE_COUNT};
use std::sync::Mutex;

// Resource-limit tests reserve the process-wide budget deliberately.
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn begin(service: &mut FileService, bytes: u64) -> FileId {
    let FileResponse::Begun { file_id } = service
        .process(FileRequest::Begin {
            display_name: "array.fits".into(),
            bytes,
        })
        .unwrap()
    else {
        panic!("expected upload identity")
    };
    file_id
}

fn upload(service: &mut FileService, bytes: &[u8]) -> FileId {
    let file_id = begin(service, bytes.len() as u64);
    for (index, payload) in bytes.chunks(MAX_CHUNK_BYTES).enumerate() {
        service
            .process(FileRequest::Chunk {
                file_id,
                offset: (index * MAX_CHUNK_BYTES) as u64,
                payload: payload.to_vec(),
            })
            .unwrap();
    }
    service.process(FileRequest::Finish { file_id }).unwrap();
    file_id
}

fn fits(include_cube: bool) -> Vec<u8> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.fits");
    let description = fitsio::images::ImageDescription {
        data_type: fitsio::images::ImageType::Double,
        dimensions: &[2, 3],
    };
    let mut file = fitsio::FitsFile::create(&path)
        .with_custom_primary(&description)
        .open()
        .unwrap();
    let hdu = file.primary_hdu().unwrap();
    hdu.write_key(&mut file, "BUNIT", "adu").unwrap();
    for card in [c"HISTORY first entry", c"HISTORY second entry"] {
        let mut status = 0;
        // SAFETY: The current HDU is open and card is a terminated string.
        unsafe { fitsio::sys::ffprec(file.as_raw(), card.as_ptr(), &mut status) };
        fitsio::errors::check_status(status).unwrap();
    }
    hdu.write_image(
        &mut file,
        &[
            1.0f64,
            -0.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            6.0,
        ],
    )
    .unwrap();
    if include_cube {
        let cube = file
            .create_image(
                "CUBE",
                &fitsio::images::ImageDescription {
                    data_type: fitsio::images::ImageType::Double,
                    dimensions: &[4, 3, 2],
                },
            )
            .unwrap();
        cube.write_key(&mut file, "OBJECT", "Cube target").unwrap();
        cube.write_image(&mut file, &(0..24).map(f64::from).collect::<Vec<_>>())
            .unwrap();
    }
    drop(file);
    std::fs::read(path).unwrap()
}

#[test]
fn stalled_transfers_release_global_quota_to_another_connection() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut stalled = FileService::new();
    let mut other = FileService::new();
    assert_eq!(stalled.next_deadline(), None);
    let upload_id = begin(&mut stalled, MAX_FILE_BYTES);
    let request = FileRequest::Begin {
        display_name: "next.fits".into(),
        bytes: 1,
    };
    assert!(other.process(request.clone()).is_err());
    let deadline = stalled.next_deadline().unwrap();
    assert_eq!(deadline, stalled.files[&upload_id].upload_deadline);
    stalled.expire_stalled(deadline - Duration::from_millis(1));
    assert!(other.process(request.clone()).is_err());
    stalled.expire_stalled(deadline);
    assert_eq!(stalled.next_deadline(), None);
    let FileResponse::Begun { file_id } = other.process(request).unwrap() else {
        panic!("expected new upload");
    };
    other.process(FileRequest::Close { file_id }).unwrap();

    let bytes = fits(false);
    let stalled_id = upload(&mut stalled, &bytes);
    assert_eq!(stalled.next_deadline(), None);
    let other_id = upload(&mut other, &bytes);
    let _rest = Reservation::acquire(
        &RESERVED_DECODED,
        MAX_DECODED_BYTES as u64 - 6 * 8,
        MAX_DECODED_BYTES as u64,
    )
    .unwrap();
    stalled
        .process(FileRequest::ReadDataset {
            file_id: stalled_id,
            dataset: 0,
        })
        .unwrap();
    stalled
        .process(FileRequest::ReadValues {
            file_id: stalled_id,
            offset: 0,
            count: 1,
        })
        .unwrap();
    let read = FileRequest::ReadDataset {
        file_id: other_id,
        dataset: 0,
    };
    assert!(other.process(read.clone()).is_err());
    let deadline = stalled.decoded.as_ref().unwrap().deadline;
    assert_eq!(stalled.next_deadline(), Some(deadline));
    stalled.expire_stalled(deadline - Duration::from_millis(1));
    assert!(other.process(read.clone()).is_err());
    stalled.expire_stalled(deadline);
    assert_eq!(stalled.next_deadline(), None);
    assert!(other.process(read).is_ok());
    assert!(stalled.completed_path(stalled_id).is_ok());
}

#[test]
fn real_fits_inspection_matches_native_metadata_and_value_bits() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut service = FileService::new();
    let file_id = upload(&mut service, &fits(true));
    let path = service.completed_path(file_id).unwrap();
    let native = reader_for(&path)
        .unwrap()
        .read_for_inspection(&path, 0)
        .unwrap();
    let FileResponse::Inspected {
        datasets,
        display_name,
        ..
    } = service.process(FileRequest::Inspect { file_id }).unwrap()
    else {
        panic!("expected inspection")
    };
    assert_eq!(display_name, "array.fits");
    assert_eq!(
        datasets[0],
        native.dataset.clone().into_inspection(Vec::new())
    );
    assert_eq!(datasets[1].shape, [2, 3, 4]);
    assert!(datasets[1].header.is_empty());
    let FileResponse::Dataset {
        dataset: metadata,
        count,
        ..
    } = service
        .process(FileRequest::ReadDataset {
            file_id,
            dataset: 0,
        })
        .unwrap()
    else {
        panic!("expected dataset")
    };
    assert_eq!(
        metadata,
        native
            .dataset
            .clone()
            .into_inspection(native.header.clone())
    );
    let history: Vec<_> = metadata
        .header
        .iter()
        .filter(|card| card.starts_with("HISTORY"))
        .map(String::as_str)
        .collect();
    assert_eq!(history, ["HISTORY first entry", "HISTORY second entry"]);
    let response = FileResponse::Dataset {
        file_id,
        dataset: metadata.clone(),
        count,
    };
    assert_eq!(
        file_transfer::decode_response(&file_transfer::encode_response(&response).unwrap())
            .unwrap(),
        response
    );
    assert_eq!(metadata.shape, [3, 2]);
    assert_eq!(metadata.units.as_deref(), Some("adu"));
    assert_eq!(count, 6);
    assert!(
        service
            .process(FileRequest::ReadValues {
                file_id,
                offset: 3,
                count: 3,
            })
            .is_err()
    );
    let mut returned = Vec::new();
    for offset in [0, 3] {
        let response = service
            .process(FileRequest::ReadValues {
                file_id,
                offset,
                count: 3,
            })
            .unwrap();
        assert_eq!(service.decoded.is_some(), offset == 0);
        let encoded = file_transfer::encode_response(&response).unwrap();
        let FileResponse::Values { payload, .. } =
            file_transfer::decode_response(&encoded).unwrap()
        else {
            panic!("expected values")
        };
        returned.extend(
            payload
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| u64::from_le_bytes(*b)),
        );
    }
    assert_eq!(
        returned,
        native
            .values
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>()
    );
    assert!(path.exists());
    assert_eq!(RESERVED_DECODED.load(Ordering::Acquire), 0);
    assert!(
        service
            .process(FileRequest::ReadValues {
                file_id,
                offset: 0,
                count: 1,
            })
            .is_err()
    );
    assert!(native.values[2].is_nan());
    assert!(!native.values[3].is_finite());
    assert!(!native.values[4].is_finite());
    let FileResponse::Dataset {
        dataset: cube,
        count,
        ..
    } = service
        .process(FileRequest::ReadDataset {
            file_id,
            dataset: 1,
        })
        .unwrap()
    else {
        panic!("expected cube");
    };
    assert_eq!(cube.shape, [2, 3, 4]);
    assert_eq!(count, 24);
    assert!(
        cube.header
            .iter()
            .any(|card| card.starts_with("OBJECT") && card.contains("Cube target"))
    );
    assert!(!cube.header.iter().any(|card| card.starts_with("HISTORY")));
    service.process(FileRequest::Close { file_id }).unwrap();
    assert!(!path.exists());
    assert!(service.completed_path(file_id).is_err());
    assert!(service.decoded.is_none());
}

#[test]
fn upload_requires_exact_contiguous_chunks_and_explicit_finish() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut service = FileService::new();
    let file_id = begin(&mut service, 3);
    assert!(service.completed_path(file_id).is_err());
    assert!(service.process(FileRequest::Finish { file_id }).is_err());
    assert!(service.process(FileRequest::Inspect { file_id }).is_err());
    assert!(
        service
            .process(FileRequest::ReadDataset {
                file_id,
                dataset: 0
            })
            .is_err()
    );
    assert!(
        service
            .process(FileRequest::Chunk {
                file_id,
                offset: 1,
                payload: vec![0]
            })
            .is_err()
    );
    service
        .process(FileRequest::Chunk {
            file_id,
            offset: 0,
            payload: vec![1, 2],
        })
        .unwrap();
    assert!(
        service
            .process(FileRequest::Chunk {
                file_id,
                offset: 0,
                payload: vec![1, 2]
            })
            .is_err()
    );
    assert!(
        service
            .process(FileRequest::Chunk {
                file_id,
                offset: 2,
                payload: vec![1, 2]
            })
            .is_err()
    );
    service
        .process(FileRequest::Chunk {
            file_id,
            offset: 2,
            payload: vec![3],
        })
        .unwrap();
    assert!(service.completed_path(file_id).is_err());
    service.process(FileRequest::Finish { file_id }).unwrap();
    assert_eq!(
        std::fs::read(service.completed_path(file_id).unwrap()).unwrap(),
        [1, 2, 3]
    );
    assert!(service.process(FileRequest::Finish { file_id }).is_err());
    assert!(
        service
            .process(FileRequest::Chunk {
                file_id,
                offset: 3,
                payload: vec![0]
            })
            .is_err()
    );
}

#[test]
fn identities_are_connection_owned_and_unknown_ids_never_select_paths() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut first = FileService::new();
    let mut second = FileService::new();
    let file_id = upload(&mut first, &fits(false));
    for request in [
        FileRequest::Chunk {
            file_id,
            offset: 0,
            payload: vec![1],
        },
        FileRequest::Finish { file_id },
        FileRequest::Inspect { file_id },
        FileRequest::ReadDataset {
            file_id,
            dataset: 0,
        },
        FileRequest::ReadValues {
            file_id,
            offset: 0,
            count: 1,
        },
    ] {
        assert!(
            second
                .process(request)
                .unwrap_err()
                .contains("Unknown file identity")
        );
    }
    assert!(second.completed_path(file_id).is_err());
    assert!(matches!(
        second.process(FileRequest::Close { file_id }).unwrap(),
        FileResponse::Closed { .. }
    ));
    assert!(first.completed_path(file_id).is_ok());
    assert!(second.process(FileRequest::Inspect { file_id: 0 }).is_err());
    for display_name in ["/tmp/array.fits", "../array.fits", "array.txt"] {
        assert!(
            second
                .process(FileRequest::Begin {
                    display_name: display_name.into(),
                    bytes: 1
                })
                .is_err()
        );
    }
}

#[test]
fn bounds_cover_files_disk_chunks_values_and_decoded_dataset() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut service = FileService::new();
    for bytes in [0, MAX_FILE_BYTES + 1] {
        assert!(
            service
                .process(FileRequest::Begin {
                    display_name: "x.fits".into(),
                    bytes
                })
                .is_err()
        );
    }
    let full = begin(&mut service, MAX_FILE_BYTES);
    assert!(
        service
            .process(FileRequest::Begin {
                display_name: "x.fits".into(),
                bytes: 1
            })
            .is_err()
    );
    let mut other = FileService::new();
    assert!(
        other
            .process(FileRequest::Begin {
                display_name: "x.fits".into(),
                bytes: 1
            })
            .is_err()
    );
    service
        .process(FileRequest::Close { file_id: full })
        .unwrap();
    for _ in 0..MAX_FILES {
        begin(&mut service, 1);
    }
    assert!(
        service
            .process(FileRequest::Begin {
                display_name: "x.fits".into(),
                bytes: 1
            })
            .is_err()
    );
    drop(service);

    let mut service = FileService::new();
    let file_id = upload(&mut service, &fits(false));
    assert!(
        service
            .process(FileRequest::Chunk {
                file_id,
                offset: 0,
                payload: vec![0; MAX_CHUNK_BYTES + 1]
            })
            .is_err()
    );
    assert!(
        service
            .process(FileRequest::ReadValues {
                file_id,
                offset: 0,
                count: 1
            })
            .is_err()
    );
    let memory = Reservation::acquire(
        &RESERVED_DECODED,
        MAX_DECODED_BYTES as u64,
        MAX_DECODED_BYTES as u64,
    )
    .unwrap();
    assert!(
        service
            .process(FileRequest::ReadDataset {
                file_id,
                dataset: 0
            })
            .is_err()
    );
    drop(memory);
    service
        .process(FileRequest::ReadDataset {
            file_id,
            dataset: 0,
        })
        .unwrap();
    for (offset, count) in [(0, 0), (0, MAX_VALUE_COUNT + 1), (6, 1), (u64::MAX, 1)] {
        assert!(
            service
                .process(FileRequest::ReadValues {
                    file_id,
                    offset,
                    count
                })
                .is_err()
        );
    }
    assert!(
        service
            .process(FileRequest::ReadDataset {
                file_id,
                dataset: 1
            })
            .is_err()
    );
}

#[test]
fn drop_cleans_incomplete_and_complete_uploads_and_releases_reservations() {
    let _guard = TEST_LOCK.lock().unwrap();
    let paths;
    let directory;
    {
        let mut service = FileService::new();
        let complete = upload(&mut service, &fits(false));
        service
            .process(FileRequest::ReadDataset {
                file_id: complete,
                dataset: 0,
            })
            .unwrap();
        begin(&mut service, 10);
        paths = service
            .files
            .values()
            .map(|f| f.file.path().to_path_buf())
            .collect::<Vec<_>>();
        directory = service.directory.as_ref().unwrap().path().to_path_buf();
        assert!(paths.iter().all(|p| p.exists()));
    }
    assert!(paths.iter().all(|p| !p.exists()));
    assert!(!directory.exists());
    assert_eq!(RESERVED_DISK.load(Ordering::Acquire), 0);
    assert_eq!(RESERVED_DECODED.load(Ordering::Acquire), 0);
}

#[test]
fn completed_lease_survives_close_and_disconnect_until_importer_releases_it() {
    let _guard = TEST_LOCK.lock().unwrap();
    for close in [false, true] {
        let mut service = FileService::new();
        let file_id = upload(&mut service, &fits(false));
        let file = service.completed_file(file_id).unwrap();
        let path = file.path().to_path_buf();
        let directory = path.parent().unwrap().to_path_buf();
        let bytes = std::fs::metadata(&path).unwrap().len();
        if close {
            service.process(FileRequest::Close { file_id }).unwrap();
        }
        drop(service);
        assert!(path.exists());
        assert!(directory.exists());
        assert_eq!(RESERVED_DISK.load(Ordering::Acquire), bytes);
        assert_eq!(
            reader_for(file.path())
                .unwrap()
                .inspect(file.path())
                .unwrap()
                .len(),
            1
        );
        drop(file);
        assert!(!path.exists());
        assert!(!directory.exists());
        assert_eq!(RESERVED_DISK.load(Ordering::Acquire), 0);
    }
}

#[test]
fn completed_file_rebinding_symlinks_and_modification_are_rejected() {
    let _guard = TEST_LOCK.lock().unwrap();
    for change in 0..3 {
        let mut service = FileService::new();
        let file_id = upload(&mut service, &fits(false));
        let path = service.completed_path(file_id).unwrap();
        let replacement = path.with_extension("replacement");
        match change {
            0 => {
                std::fs::rename(&path, &replacement).unwrap();
                std::fs::copy(&replacement, &path).unwrap();
            }
            1 => {
                std::fs::rename(&path, &replacement).unwrap();
                std::os::unix::fs::symlink(&replacement, &path).unwrap();
            }
            _ => {
                let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.set_len(1).unwrap();
            }
        }
        assert!(service.completed_path(file_id).is_err());
        assert!(service.process(FileRequest::Inspect { file_id }).is_err());
        assert!(
            service
                .process(FileRequest::ReadDataset {
                    file_id,
                    dataset: 0
                })
                .is_err()
        );
    }
}

#[test]
fn releasing_a_partial_read_keeps_only_a_valid_completed_upload() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut service = FileService::new();
    let file_id = upload(&mut service, &fits(false));
    let other_id = upload(&mut service, &fits(false));
    let read = FileRequest::ReadDataset {
        file_id,
        dataset: 0,
    };
    service.process(read.clone()).unwrap();
    service
        .process(FileRequest::ReadValues {
            file_id,
            offset: 0,
            count: 1,
        })
        .unwrap();
    let reserved = RESERVED_DECODED.load(Ordering::Acquire);
    assert!(reserved > 0);
    assert_eq!(
        service
            .process(FileRequest::ReleaseDataset { file_id: other_id })
            .unwrap(),
        FileResponse::ReleasedDataset {
            file_id: other_id,
            file_available: true
        }
    );
    assert_eq!(RESERVED_DECODED.load(Ordering::Acquire), reserved);

    let release = FileRequest::ReleaseDataset { file_id };
    for _ in 0..2 {
        assert_eq!(
            service.process(release.clone()).unwrap(),
            FileResponse::ReleasedDataset {
                file_id,
                file_available: true
            }
        );
        assert_eq!(RESERVED_DECODED.load(Ordering::Acquire), 0);
    }
    assert!(service.process(FileRequest::Inspect { file_id }).is_ok());
    service.process(read).unwrap();

    let path = service.completed_path(file_id).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(1)
        .unwrap();
    assert_eq!(
        service.process(release).unwrap(),
        FileResponse::ReleasedDataset {
            file_id,
            file_available: false
        }
    );
    assert_eq!(RESERVED_DECODED.load(Ordering::Acquire), 0);
    assert!(!path.exists());
    assert!(service.completed_path(other_id).is_ok());
}
