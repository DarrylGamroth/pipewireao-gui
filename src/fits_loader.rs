//! Bounded native file choice and decoding for read-only FITS inspection.

use crate::artifact_reader::reader_for;
use pipewireao_gui::fits_inspection::{InspectionArray, InspectionDataset};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

static INSPECTION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// One owned result produced outside the GUI thread.
pub enum InspectionResult {
    /// Local file identity and supported image HDUs; no pixels have been decoded.
    Selection {
        path: PathBuf,
        datasets: Vec<InspectionDataset>,
    },
    /// Decoded samples without any RTC parameter staging or authority.
    Read(Box<InspectionArray>),
    /// Native file chooser cancelled by the operator.
    Cancelled,
}

/// One bounded read job, including a detached worker still finishing.
pub struct FitsInspectionJob {
    events: mpsc::Receiver<Result<InspectionResult, String>>,
    cancelled: Arc<AtomicBool>,
}

impl FitsInspectionJob {
    fn start(
        context: egui::Context,
        work: impl FnOnce(&AtomicBool) -> Result<InspectionResult, String> + Send + 'static,
    ) -> Result<Self, String> {
        INSPECTION_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "A FITS inspection job is still finishing".to_owned())?;
        let (sender, events) = mpsc::sync_channel(1);
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                INSPECTION_ACTIVE.store(false, Ordering::Release);
            }
        }
        let permit = Permit;
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        std::thread::Builder::new()
            .name("fits-inspection".into())
            .spawn(move || {
                let result = work(&worker_cancelled);
                drop(permit);
                let _ = sender.try_send(result);
                context.request_repaint();
            })
            .map_err(|error| error.to_string())?;
        Ok(Self { events, cancelled })
    }

    /// Choose and inspect one local file asynchronously.
    pub fn choose(context: egui::Context) -> Result<Self, String> {
        Self::start(context, |cancelled| {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("FITS arrays", &["fits", "fit", "fts"])
                .pick_file()
            else {
                return Ok(InspectionResult::Cancelled);
            };
            if cancelled.load(Ordering::Acquire) {
                return Ok(InspectionResult::Cancelled);
            }
            let datasets = reader_for(&path)?
                .inspect(&path)?
                .into_iter()
                .map(|dataset| dataset.into_inspection(Vec::new()))
                .collect();
            Ok(InspectionResult::Selection { path, datasets })
        })
    }

    /// Decode one physical HDU on a fresh descriptor, preserving NaN/Inf.
    pub fn load(
        context: egui::Context,
        path: PathBuf,
        dataset_index: usize,
    ) -> Result<Self, String> {
        Self::start(context, move |cancelled| {
            let array = reader_for(&path)?.read_for_inspection_until_cancelled(
                &path,
                dataset_index,
                &|| cancelled.load(Ordering::Acquire),
            )?;
            InspectionArray::new(array.dataset.into_inspection(array.header), array.values)
                .map(|array| InspectionResult::Read(Box::new(array)))
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Poll without blocking. Host request identity must reject stale results.
    pub fn poll(&self) -> Option<Result<InspectionResult, String>> {
        match self.events.try_recv() {
            Ok(_) if self.cancelled.load(Ordering::Acquire) => {
                Some(Ok(InspectionResult::Cancelled))
            }
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "FITS inspection worker stopped before completion".into(),
            )),
        }
    }
}

impl Drop for FitsInspectionJob {
    fn drop(&mut self) {
        self.cancel();
    }
}
