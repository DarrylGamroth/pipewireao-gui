//! Local file observation is independent of RTC subscriptions and control admission.

use super::{PipeWireAoApp, workspace::PanelTab};
use crate::fits_loader::{FitsInspectionJob, InspectionResult};
use pipewireao_gui::fits_inspection::InspectionAction;

impl PipeWireAoApp {
    pub(super) fn open_fits(&mut self, context: &egui::Context) {
        // A single owned job serializes file choices and HDU reads. The current
        // path cannot change while a completion is outstanding.
        if self.fits_job.is_some() {
            return;
        }
        self.workspace_open = true;
        self.reveal_panel(PanelTab::FitsInspection);
        self.fits_inspection.set_busy(true);
        match FitsInspectionJob::choose(context.clone()) {
            Ok(job) => self.fits_job = Some(job),
            Err(error) => self.fits_inspection.set_error(error),
        }
    }

    pub(super) fn read_fits(&mut self, context: &egui::Context, index: usize) {
        if self.fits_job.is_some() {
            return;
        }
        let Some(path) = self.fits_path.clone() else {
            self.fits_inspection
                .set_error("Choose a local FITS file".into());
            return;
        };
        self.fits_inspection.begin_loading(index);
        match FitsInspectionJob::load(context.clone(), path, index) {
            Ok(job) => self.fits_job = Some(job),
            Err(error) => self.fits_inspection.set_error(error),
        }
    }

    pub(super) fn poll_fits(&mut self, context: &egui::Context) {
        let Some(result) = self.fits_job.as_ref().and_then(FitsInspectionJob::poll) else {
            return;
        };
        self.fits_job = None;
        self.finish_fits(context, result);
    }

    fn finish_fits(&mut self, context: &egui::Context, result: Result<InspectionResult, String>) {
        match result {
            Ok(InspectionResult::Selection { path, datasets }) => {
                let first = datasets.first().map(|dataset| dataset.index);
                self.fits_inspection
                    .set_datasets(path.display().to_string(), datasets);
                self.fits_path = Some(path);
                if let Some(first) = first {
                    self.read_fits(context, first);
                }
            }
            Ok(InspectionResult::Read(array)) => {
                if let Err(error) = self.fits_inspection.adopt_array(*array) {
                    self.fits_inspection.set_error(error);
                }
            }
            Ok(InspectionResult::Cancelled) => self.fits_inspection.set_busy(false),
            Err(error) => self.fits_inspection.set_error(error),
        }
    }

    pub(super) fn process_inspection_actions(&mut self, context: &egui::Context) {
        for action in std::mem::take(&mut self.inspection_actions) {
            match action {
                InspectionAction::OpenFile => self.open_fits(context),
                InspectionAction::ReadDataset(index) => self.read_fits(context, index),
                InspectionAction::Cancel => {
                    if let Some(job) = &self.fits_job {
                        job.cancel();
                    }
                    self.fits_inspection.set_busy(false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;
    use pipewireao_gui::{array_display::RegionStatistic, fits_inspection::InspectionDataset};

    #[test]
    fn disconnected_file_read_routes_and_persists_display_without_restoring_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("matrix.fits");
        let description = fitsio::images::ImageDescription {
            data_type: fitsio::images::ImageType::Double,
            dimensions: &[2, 3],
        };
        let mut file = fitsio::FitsFile::create(&path)
            .with_custom_primary(&description)
            .open()
            .unwrap();
        file.primary_hdu()
            .unwrap()
            .write_image(&mut file, &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0])
            .unwrap();
        drop(file);
        let mut app = PipeWireAoApp::new(super::super::tests::example_config(), None, false);
        app.rtc_auto_select = false;
        app.workspace_open = true;
        app.fits_path = Some(path.clone());
        app.fits_inspection.set_datasets(
            path.display().to_string(),
            vec![InspectionDataset {
                index: 0,
                name: "Primary HDU".into(),
                shape: vec![3, 2],
                units: None,
                source_type: "F64".into(),
                attributes: Default::default(),
                header: Vec::new(),
            }],
        );
        app.reveal_panel(PanelTab::FitsInspection);
        let context = egui::Context::default();
        let wait_for_read = |app: &mut PipeWireAoApp| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while app.fits_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_fits(&context);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(app.fits_job.is_none(), "bounded local read did not retire");
        };
        app.inspection_actions
            .push(InspectionAction::ReadDataset(0));
        app.process_inspection_actions(&context);
        app.inspection_actions.push(InspectionAction::Cancel);
        app.process_inspection_actions(&context);
        wait_for_read(&mut app);
        app.read_fits(&context, 0);
        wait_for_read(&mut app);
        app.fits_inspection.set_busy(true);
        app.finish_fits(&context, Ok(InspectionResult::Cancelled));
        assert_eq!(app.fits_path.as_deref(), Some(path.as_path()));
        let mut texts = Vec::new();
        for _ in 0..2 {
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1500.0, 1100.0),
                    )),
                    ..Default::default()
                },
                |ui| app.show_workspace(ui),
            );
            texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
        }
        assert!(texts.iter().any(|text| text == "Minimum"));
        assert!(
            texts.iter().any(|text| text == "3.5000e0"),
            "decoded matrix mean: {texts:?}"
        );
        assert!(app.adapter.is_none() && app.rtc_adapter.is_none());
        assert!(app.client_model.snapshot().observations.is_empty());
        assert!(app.rtc_model.snapshot().pending.is_none());
        let mut presentation = app.fits_inspection.presentation();
        presentation.measurements.selected = vec![RegionStatistic::Sum];
        app.fits_inspection.restore_presentation(&presentation);
        let mut storage = super::super::tests::TestStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let restored =
            PipeWireAoApp::new(super::super::tests::example_config(), Some(&storage), false);
        assert_eq!(restored.fits_inspection.presentation(), presentation);
        assert!(restored.fits_job.is_none() && restored.fits_path.is_none());
        assert!(
            restored
                .panel_choices()
                .iter()
                .any(|(tab, _)| tab == &PanelTab::FitsInspection)
        );
    }
}
