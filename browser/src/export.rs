//! Browser downloads for the shared workstation exports.

use js_sys::{Function, Promise, Uint8Array};
use pipewireao_gui::export::{self, EVENT_LOG_FILENAME};
use pipewireao_gui_browser::export_request;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[wasm_bindgen(module = "/downloads.js")]
extern "C" {
    #[wasm_bindgen(js_name = downloadFits)]
    fn download_fits(description: &[u8], size: usize, read: &Function, filename: &str) -> Promise;
    #[wasm_bindgen(js_name = downloadText)]
    fn download_text(text: &str, filename: &str) -> Promise;
}

pub(super) fn process(context: &egui::Context, snapshot: &pipewireao_gui::client::ClientSnapshot) {
    if let Some(text) = export::take_event_log(context) {
        let download = download_text(&text, EVENT_LOG_FILENAME);
        let context = context.clone();
        spawn_local(async move { finish(&context, EVENT_LOG_FILENAME, download).await });
        return;
    }
    let Some(mut export) = export::take(context) else {
        return;
    };
    export.attach_source_info(snapshot);
    let (description, pixels) = match export_request::split(export.request) {
        Ok(parts) => parts,
        Err(error) => {
            export::finish(context, format!("Export failed: {error}"));
            return;
        }
    };
    let filename = export.filename;
    // Keep the frozen source in Rust until the worker requests each chunk.
    // A JS typed-array view into the GUI's Wasm memory cannot survive a repaint.
    let size = pixels.len();
    let mut source = Some(pixels);
    let mut offset = 0;
    let read = Closure::wrap(Box::new(move || {
        let Some(pixels) = source.as_ref() else {
            return Uint8Array::new_with_length(0);
        };
        let end = (offset + 4 * 1024 * 1024).min(size);
        let chunk = Uint8Array::from(&pixels[offset..end]);
        offset = end;
        if offset == size {
            source = None;
        }
        chunk
    }) as Box<dyn FnMut() -> Uint8Array>);
    let download = download_fits(&description, size, read.as_ref().unchecked_ref(), &filename);
    let context = context.clone();
    spawn_local(async move {
        finish(&context, &filename, download).await;
        drop(read);
    });
}

async fn finish(context: &egui::Context, filename: &str, download: Promise) {
    let message = match JsFuture::from(download).await {
        Ok(_) => format!("Download requested: {filename}"),
        Err(error) => format!("Export failed: {}", js_sys::Error::from(error).message()),
    };
    export::finish(context, message);
}
