//! Headless test frames inspect geometry without a painter consuming texture updates.

pub(crate) trait HeadlessContext {
    fn run_test_ui(&self, input: egui::RawInput, ui: impl FnMut(&mut egui::Ui))
    -> egui::FullOutput;
}

impl HeadlessContext for egui::Context {
    fn run_test_ui(
        &self,
        input: egui::RawInput,
        ui: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = self.run_ui(input, ui);
        // egui 0.37 requires each texture delta to be consumed explicitly. These
        // tests inspect owned paint shapes; actual rendering uses eframe/kittest.
        output.textures_delta.clear();
        output
    }
}
