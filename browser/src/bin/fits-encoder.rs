use std::io::{self, Write};

use js_sys::Array;
use pipewireao_gui_browser::export_request::ExportWriter;
use wasm_bindgen::prelude::*;
use web_sys::{Blob, BlobPropertyBag};

#[wasm_bindgen(inline_js = "
export function appendPart(parts, bytes) {
    parts.push(new Blob([bytes]));
}
")]
extern "C" {
    // The Blob constructor snapshots this Wasm view before encoding continues.
    #[wasm_bindgen(catch, js_name = appendPart)]
    fn append_part(parts: &Array, bytes: &[u8]) -> Result<(), JsValue>;
}

struct BlobParts(Array);

impl Write for BlobParts {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        append_part(&self.0, bytes).map_err(|error| {
            io::Error::other(
                js_sys::Error::from(error)
                    .message()
                    .as_string()
                    .unwrap_or_default(),
            )
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[wasm_bindgen]
pub struct Encoder(ExportWriter<BlobParts>);

#[wasm_bindgen]
impl Encoder {
    #[wasm_bindgen(constructor)]
    pub fn new(description: &[u8], size: usize) -> Result<Encoder, JsValue> {
        ExportWriter::new(BlobParts(Array::new()), description, size)
            .map(Encoder)
            .map_err(JsValue::from)
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.0.write_source(bytes).map_err(JsValue::from)
    }

    pub fn finish(self) -> Result<Blob, JsValue> {
        let parts = self.0.finish()?;
        let options = BlobPropertyBag::new();
        options.set_type("application/fits");
        Blob::new_with_blob_sequence_and_options(&parts.0, &options)
    }
}

fn main() {}
