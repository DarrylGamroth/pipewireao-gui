//! Explicit workspace and Arrange saves use the same host storage as autosave.
use super::PipeWireAoApp;
use eframe::egui;

impl PipeWireAoApp {
    pub(super) fn save_if_requested(
        &mut self,
        ctx: &egui::Context,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        let manual = self.navigation.take_save_request();
        let arrange = self.arrange_ui.take_save_request();
        if !arrange && !manual {
            return;
        }
        let result = if let Some(storage) = storage {
            let result = self.save_workspace(storage);
            storage.flush();
            result
        } else {
            Err("Workspace storage is unavailable".into())
        };
        if arrange && let Err(error) = &result {
            self.arrange_ui.storage_failed(error.clone());
            self.workspace_notice = Some(error.clone());
        }
        if manual {
            self.navigation.save_finished(ctx, result);
        }
    }
}
