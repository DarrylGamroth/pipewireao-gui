//! Browser-selected files streamed to connection-owned native FITS readers.

use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};

use pipewireao_gui::{
    artifact::ParameterBinding,
    file_transfer::{
        self, FileId, FileRequest, FileResponse, MAX_CHUNK_BYTES, MAX_FILES, MAX_VALUE_COUNT,
    },
    fits_inspection::{
        FitsInspectionPanel, InspectionAction, InspectionArray, InspectionDataset,
        MAX_DECODED_BYTES,
    },
    management::{Action, Event, Response},
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};

/// Completed uploads remain in the backend until the caller queues Close.
pub enum BrowserFileEvent {
    Ready {
        file_id: FileId,
        display_name: String,
        datasets: Vec<InspectionDataset>,
        binding: ParameterBinding,
    },
    Error(String),
    Cancelled,
}

enum Purpose {
    Inspection,
    Artifact(ParameterBinding),
}

enum LocalResult {
    Choice(Option<web_sys::File>),
    Chunk(Result<Vec<u8>, String>),
}

#[derive(Default)]
struct LocalState {
    epoch: u64,
    result: Option<LocalResult>,
    context: Option<egui::Context>,
    // Keep admission across disconnect: Blob promises cannot be cancelled.
    read_in_flight: bool,
}

fn deliver(state: &Rc<RefCell<LocalState>>, epoch: u64, result: LocalResult) {
    let mut state = state.borrow_mut();
    if state.epoch != epoch || state.result.is_some() {
        return;
    }
    state.result = Some(result);
    if let Some(context) = &state.context {
        context.request_repaint();
    }
}

/// Own listeners explicitly; reopening or disconnecting removes their DOM input.
struct Picker {
    input: web_sys::HtmlInputElement,
    change: Closure<dyn FnMut(web_sys::Event)>,
    cancel: Closure<dyn FnMut(web_sys::Event)>,
}

impl Picker {
    fn open(state: &Rc<RefCell<LocalState>>) -> Result<Self, String> {
        let document = web_sys::window()
            .and_then(|window| window.document())
            .ok_or("Browser document is unavailable")?;
        let input: web_sys::HtmlInputElement = document
            .create_element("input")
            .map_err(js_error)?
            .dyn_into()
            .map_err(|element: web_sys::Element| js_error(element.into()))?;
        input.set_type("file");
        input.set_accept(".fits,.fit,.fts");
        input.set_multiple(false);
        input.set_attribute("hidden", "").map_err(js_error)?;
        input
            .set_attribute("aria-label", "Choose FITS file")
            .map_err(js_error)?;
        input
            .set_attribute("data-pipewireao-file", "fits")
            .map_err(js_error)?;
        document
            .body()
            .ok_or("Browser document has no body")?
            .append_child(&input)
            .map_err(js_error)?;
        let epoch = state.borrow().epoch;
        let changed = Rc::clone(state);
        let selected = input.clone();
        let change = Closure::wrap(Box::new(move |_: web_sys::Event| {
            let file = selected.files().and_then(|files| files.get(0));
            deliver(&changed, epoch, LocalResult::Choice(file));
        }) as Box<dyn FnMut(_)>);
        let cancelled = Rc::clone(state);
        let cancel = Closure::wrap(Box::new(move |_: web_sys::Event| {
            deliver(&cancelled, epoch, LocalResult::Choice(None));
        }) as Box<dyn FnMut(_)>);
        let picker = Self {
            input,
            change,
            cancel,
        };
        picker
            .input
            .add_event_listener_with_callback("change", picker.change.as_ref().unchecked_ref())
            .map_err(js_error)?;
        picker
            .input
            .add_event_listener_with_callback("cancel", picker.cancel.as_ref().unchecked_ref())
            .map_err(js_error)?;
        picker.input.click();
        Ok(picker)
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        let _ = self
            .input
            .remove_event_listener_with_callback("change", self.change.as_ref().unchecked_ref());
        let _ = self
            .input
            .remove_event_listener_with_callback("cancel", self.cancel.as_ref().unchecked_ref());
        self.input.remove();
    }
}

enum UploadStep {
    Begin,
    ReadChunk,
    AwaitChunk,
    Chunk(Vec<u8>),
    Finish,
    Inspect,
}
struct Upload {
    purpose: Purpose,
    file: web_sys::File,
    display_name: String,
    bytes: u64,
    file_id: Option<FileId>,
    offset: u64,
    step: UploadStep,
}
struct ReadDataset {
    file_id: FileId,
    index: usize,
    metadata: Option<InspectionDataset>,
    count: usize,
    values: Vec<f64>,
}
enum Task {
    Choosing(Purpose),
    Upload(Upload),
    Read(ReadDataset),
}

enum PendingKind {
    Begin,
    Chunk {
        file_id: FileId,
        end: u64,
    },
    Finish {
        file_id: FileId,
    },
    Inspect {
        file_id: FileId,
    },
    Dataset {
        file_id: FileId,
        index: usize,
    },
    Values {
        file_id: FileId,
        offset: u64,
        count: usize,
    },
    ReleaseDataset {
        file_id: FileId,
    },
    Close {
        file_id: FileId,
    },
}

impl PendingKind {
    fn is_cleanup(&self) -> bool {
        matches!(self, Self::Close { .. } | Self::ReleaseDataset { .. })
    }
}

struct Pending {
    id: u64,
    kind: PendingKind,
}

/// Serializes chooser, bounded Blob reads and one correlated file RPC at a time.
#[derive(Default)]
pub struct BrowserFiles {
    generation: Option<u64>,
    local: Rc<RefCell<LocalState>>,
    picker: Option<Picker>,
    task: Option<Task>,
    pending: Option<Pending>,
    inspection_file: Option<FileId>,
    release_dataset: Option<FileId>,
    close: VecDeque<FileId>,
    event: Option<BrowserFileEvent>,
}

impl BrowserFiles {
    /// Bind fresh socket identity. No outstanding operation is replayed.
    pub fn connect(&mut self, generation: u64) {
        self.reset();
        self.generation = Some(generation);
    }

    /// Forget all server identities and reject late File/Blob completions.
    pub fn disconnect(&mut self, panel: &mut FitsInspectionPanel) {
        self.reset();
        panel.set_busy(false);
    }

    fn reset(&mut self) {
        self.generation = None;
        self.local.borrow_mut().epoch += 1;
        self.local.borrow_mut().result = None;
        self.picker = None;
        self.task = None;
        self.pending = None;
        self.inspection_file = None;
        self.release_dataset = None;
        self.close.clear();
        self.event = None;
    }

    pub fn busy(&self) -> bool {
        self.task.is_some()
            || self.pending.is_some()
            || self.release_dataset.is_some()
            || self.event.is_some()
    }

    pub fn process_inspection_actions(
        &mut self,
        actions: impl IntoIterator<Item = InspectionAction>,
        panel: &mut FitsInspectionPanel,
    ) {
        for action in actions {
            if action == InspectionAction::Cancel {
                self.cancel_inspection(panel);
                continue;
            }
            if self.busy() {
                continue;
            }
            let result = match action {
                InspectionAction::OpenFile => self
                    .choose(Purpose::Inspection)
                    .map(|()| panel.set_busy(true)),
                InspectionAction::Cancel => unreachable!(),
                InspectionAction::ReadDataset(index) => {
                    if let Some(file_id) = self.inspection_file {
                        panel.begin_loading(index);
                        self.task = Some(Task::Read(ReadDataset {
                            file_id,
                            index,
                            metadata: None,
                            count: 0,
                            values: Vec::new(),
                        }));
                        Ok(())
                    } else {
                        Err("Choose a FITS file in this connection".into())
                    }
                }
            };
            if let Err(error) = result {
                panel.set_error(error);
            }
        }
    }

    fn cancel_inspection(&mut self, panel: &mut FitsInspectionPanel) {
        let file_id = match &self.task {
            Some(Task::Choosing(Purpose::Inspection)) => None,
            Some(Task::Upload(upload)) if matches!(upload.purpose, Purpose::Inspection) => {
                upload.file_id
            }
            Some(Task::Read(read)) => {
                self.release_dataset = Some(read.file_id);
                None
            }
            _ => return,
        };
        self.task = None;
        self.picker = None;
        self.local.borrow_mut().epoch += 1;
        self.local.borrow_mut().result = None;
        if let Some(file_id) = file_id {
            let _ = self.close(file_id);
        }
        panel.set_busy(false);
    }

    /// Uses exactly the same browser chooser and upload pipeline as inspection.
    pub fn choose_artifact(&mut self, binding: ParameterBinding) -> Result<(), String> {
        binding.validate()?;
        self.choose(Purpose::Artifact(binding))
    }

    fn choose(&mut self, purpose: Purpose) -> Result<(), String> {
        if self.generation.is_none() {
            return Err("Connect to the file service before choosing a FITS file".into());
        }
        if self.busy() {
            return Err("A file operation is still finishing".into());
        }
        self.local.borrow_mut().epoch += 1;
        self.local.borrow_mut().result = None;
        self.picker = Some(Picker::open(&self.local)?);
        self.task = Some(Task::Choosing(purpose));
        Ok(())
    }

    pub fn take_event(&mut self) -> Option<BrowserFileEvent> {
        self.event.take()
    }

    /// Release a completed artifact upload after native import no longer needs it.
    pub fn close(&mut self, file_id: FileId) -> Result<(), String> {
        if self.close.contains(&file_id) || self.pending.as_ref().is_some_and(|pending| {
            matches!(
                pending.kind, PendingKind::Close { file_id: pending_id } if pending_id == file_id
            )
        }) {
            return Ok(());
        }
        if self.close.len() >= MAX_FILES {
            return Err("File close queue is full".into());
        }
        self.close.push_back(file_id);
        Ok(())
    }

    /// Progress outside panel rendering. The caller polls management only once
    /// and routes its shared responses back through on_response.
    pub fn advance(
        &mut self,
        panel: &mut FitsInspectionPanel,
        context: &egui::Context,
        management_busy: bool,
        mut send: impl FnMut(Action) -> Result<u64, String>,
    ) {
        self.local.borrow_mut().context = Some(context.clone());
        let local = self.local.borrow_mut().result.take();
        if let Some(local) = local
            && let Err(error) = self.on_local(local, panel)
        {
            self.fail(error, panel);
        }
        if self.busy() || !self.close.is_empty() {
            context.request_repaint_after(Duration::from_millis(50));
        }
        if let Some(Task::Upload(upload)) = &mut self.task
            && matches!(upload.step, UploadStep::ReadChunk)
            && !self.local.borrow().read_in_flight
        {
            let end = upload
                .offset
                .saturating_add(MAX_CHUNK_BYTES as u64)
                .min(upload.bytes);
            let blob = match upload
                .file
                .slice_with_f64_and_f64(upload.offset as f64, end as f64)
            {
                Ok(blob) => blob,
                Err(error) => {
                    self.fail(js_error(error), panel);
                    return;
                }
            };
            let expected = (end - upload.offset) as usize;
            upload.step = UploadStep::AwaitChunk;
            let state = Rc::clone(&self.local);
            let epoch = state.borrow().epoch;
            state.borrow_mut().read_in_flight = true;
            spawn_local(async move {
                let buffer = JsFuture::from(blob.array_buffer()).await;
                {
                    let mut local = state.borrow_mut();
                    local.read_in_flight = false;
                    if local.epoch != epoch {
                        if let Some(context) = &local.context {
                            context.request_repaint();
                        }
                        return;
                    }
                }
                let result = buffer.map_err(js_error).and_then(|buffer| {
                    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
                    if bytes.len() == expected {
                        Ok(bytes)
                    } else {
                        Err("Browser returned an unexpected file chunk size".into())
                    }
                });
                deliver(&state, epoch, LocalResult::Chunk(result));
            });
        }
        if self.generation.is_none() || management_busy || self.pending.is_some() {
            return;
        }
        let Some((request, kind)) = self.next_request() else {
            return;
        };
        match send(Action::File { request }) {
            Ok(id) => self.pending = Some(Pending { id, kind }),
            Err(error) if matches!(kind, PendingKind::Close { .. }) => {
                self.event = Some(BrowserFileEvent::Error(error))
            }
            Err(error) => self.fail(error, panel),
        }
    }

    fn on_local(
        &mut self,
        result: LocalResult,
        panel: &mut FitsInspectionPanel,
    ) -> Result<(), String> {
        match result {
            LocalResult::Choice(file) => {
                self.picker = None;
                let Some(Task::Choosing(purpose)) = self.task.take() else {
                    return Ok(());
                };
                let Some(file) = file else {
                    match purpose {
                        Purpose::Inspection => panel.set_busy(false),
                        Purpose::Artifact(_) => self.event = Some(BrowserFileEvent::Cancelled),
                    }
                    return Ok(());
                };
                let display_name = file.name();
                let bytes = file.size();
                // Preserve purpose while validation can fail, so errors reach
                // the correct inspection or artifact panel.
                self.task = Some(Task::Choosing(purpose));
                if !bytes.is_finite()
                    || bytes.fract() != 0.0
                    || bytes < 1.0
                    || bytes > file_transfer::MAX_FILE_BYTES as f64
                {
                    return Err("File size must be between 1 byte and 512 MiB".into());
                }
                file_transfer::validate_display_name(&display_name)?;
                let Some(Task::Choosing(purpose)) = self.task.take() else {
                    unreachable!()
                };
                if matches!(purpose, Purpose::Inspection) {
                    if let Some(file_id) = self.inspection_file.take() {
                        self.close(file_id)?;
                    }
                    panel.begin_open();
                }
                self.task = Some(Task::Upload(Upload {
                    purpose,
                    file,
                    display_name,
                    bytes: bytes as u64,
                    file_id: None,
                    offset: 0,
                    step: UploadStep::Begin,
                }));
            }
            LocalResult::Chunk(result) => {
                let Some(Task::Upload(upload)) = &mut self.task else {
                    return Ok(());
                };
                if !matches!(upload.step, UploadStep::AwaitChunk) {
                    return Err("Unexpected browser file chunk completion".into());
                }
                upload.step = UploadStep::Chunk(result?);
            }
        }
        Ok(())
    }

    fn next_request(&mut self) -> Option<(FileRequest, PendingKind)> {
        if let Some(file_id) = self.release_dataset.take() {
            return Some((
                FileRequest::ReleaseDataset { file_id },
                PendingKind::ReleaseDataset { file_id },
            ));
        }
        if let Some(file_id) = self.close.pop_front() {
            return Some((
                FileRequest::Close { file_id },
                PendingKind::Close { file_id },
            ));
        }
        match self.task.as_mut()? {
            Task::Choosing(_) => None,
            Task::Upload(upload) => match &mut upload.step {
                UploadStep::Begin => Some((
                    FileRequest::Begin {
                        display_name: upload.display_name.clone(),
                        bytes: upload.bytes,
                    },
                    PendingKind::Begin,
                )),
                UploadStep::Chunk(payload) => {
                    let file_id = upload.file_id?;
                    let end = upload.offset + payload.len() as u64;
                    Some((
                        FileRequest::Chunk {
                            file_id,
                            offset: upload.offset,
                            payload: std::mem::take(payload),
                        },
                        PendingKind::Chunk { file_id, end },
                    ))
                }
                UploadStep::Finish => {
                    let file_id = upload.file_id?;
                    Some((
                        FileRequest::Finish { file_id },
                        PendingKind::Finish { file_id },
                    ))
                }
                UploadStep::Inspect => {
                    let file_id = upload.file_id?;
                    Some((
                        FileRequest::Inspect { file_id },
                        PendingKind::Inspect { file_id },
                    ))
                }
                UploadStep::ReadChunk | UploadStep::AwaitChunk => None,
            },
            Task::Read(read) => {
                if read.metadata.is_none() {
                    Some((
                        FileRequest::ReadDataset {
                            file_id: read.file_id,
                            dataset: read.index,
                        },
                        PendingKind::Dataset {
                            file_id: read.file_id,
                            index: read.index,
                        },
                    ))
                } else {
                    let offset = read.values.len() as u64;
                    let count = (read.count - read.values.len()).min(MAX_VALUE_COUNT);
                    Some((
                        FileRequest::ReadValues {
                            file_id: read.file_id,
                            offset,
                            count,
                        },
                        PendingKind::Values {
                            file_id: read.file_id,
                            offset,
                            count,
                        },
                    ))
                }
            }
        }
    }

    /// Consume only this file task's exact connection generation and request id.
    pub fn on_response(&mut self, response: &Response, panel: &mut FitsInspectionPanel) -> bool {
        if self.generation != Some(response.generation)
            || self
                .pending
                .as_ref()
                .is_none_or(|pending| pending.id != response.id)
        {
            return false;
        }
        let pending = self.pending.take().unwrap();
        // Cancellation stops local work immediately. Drain the exact outstanding
        // reply before cleanup, including a Begin that only now exposes its identity.
        if self.task.is_none() && !pending.kind.is_cleanup() {
            if let (
                PendingKind::Begin,
                Event::File {
                    response: FileResponse::Begun { file_id },
                },
            ) = (pending.kind, &response.event)
            {
                let _ = self.close(*file_id);
            }
            return true;
        }
        let result = match &response.event {
            Event::File { response } => self.file_response(pending.kind, response, panel),
            Event::Error { detail, .. } if matches!(pending.kind, PendingKind::Close { .. }) => {
                self.event = Some(BrowserFileEvent::Error(detail.clone()));
                Ok(())
            }
            Event::Error { detail, .. } => Err(detail.clone()),
            _ => Err("Unexpected response to a file request".into()),
        };
        if let Err(error) = result {
            self.fail(error, panel);
        }
        true
    }

    fn file_response(
        &mut self,
        pending: PendingKind,
        response: &FileResponse,
        panel: &mut FitsInspectionPanel,
    ) -> Result<(), String> {
        match (pending, response) {
            (PendingKind::Begin, FileResponse::Begun { file_id }) if *file_id != 0 => {
                let Some(Task::Upload(upload)) = &mut self.task else {
                    return Err("Upload completion has no matching file choice".into());
                };
                upload.file_id = Some(*file_id);
                upload.step = UploadStep::ReadChunk;
            }
            (
                PendingKind::Chunk { file_id, end },
                FileResponse::Uploaded {
                    file_id: actual,
                    bytes,
                },
            ) if file_id == *actual && end == *bytes => {
                let Some(Task::Upload(upload)) = &mut self.task else {
                    return Err("Chunk completion has no matching upload".into());
                };
                upload.offset = end;
                upload.step = if end == upload.bytes {
                    UploadStep::Finish
                } else {
                    UploadStep::ReadChunk
                };
            }
            (PendingKind::Finish { file_id }, FileResponse::Finished { file_id: actual })
                if file_id == *actual =>
            {
                let Some(Task::Upload(upload)) = &mut self.task else {
                    return Err("Upload completion has no matching file choice".into());
                };
                upload.step = UploadStep::Inspect;
            }
            (
                PendingKind::Inspect { file_id },
                FileResponse::Inspected {
                    file_id: actual,
                    display_name,
                    datasets,
                },
            ) if file_id == *actual => {
                if datasets.is_empty() || datasets.len() > 1024 {
                    return Err("FITS inspection returned an invalid dataset catalog".into());
                }
                let Some(Task::Upload(upload)) = self.task.take() else {
                    return Err("Inspection has no matching upload".into());
                };
                match upload.purpose {
                    Purpose::Inspection => {
                        self.inspection_file = Some(file_id);
                        let index = datasets[0].index;
                        panel.set_datasets(display_name.clone(), datasets.clone());
                        panel.begin_loading(index);
                        self.task = Some(Task::Read(ReadDataset {
                            file_id,
                            index,
                            metadata: None,
                            count: 0,
                            values: Vec::new(),
                        }));
                    }
                    Purpose::Artifact(binding) => {
                        self.event = Some(BrowserFileEvent::Ready {
                            file_id,
                            display_name: display_name.clone(),
                            datasets: datasets.clone(),
                            binding,
                        })
                    }
                }
            }
            (
                PendingKind::Dataset { file_id, index },
                FileResponse::Dataset {
                    file_id: actual,
                    dataset,
                    count,
                },
            ) if file_id == *actual && index == dataset.index => {
                let expected = dataset
                    .shape
                    .iter()
                    .try_fold(1usize, |n, &extent| {
                        if extent > 0 {
                            n.checked_mul(extent)
                        } else {
                            None
                        }
                    })
                    .filter(|count| *count <= MAX_DECODED_BYTES / size_of::<f64>())
                    .ok_or("FITS array exceeds the 256 MiB decoded inspection limit")?;
                if !(1..=8).contains(&dataset.shape.len()) || *count != expected as u64 {
                    return Err("FITS array metadata and sample count disagree".into());
                }
                let Some(Task::Read(read)) = &mut self.task else {
                    return Err("Dataset completion has no matching inspection".into());
                };
                read.values
                    .try_reserve_exact(expected)
                    .map_err(|e| format!("Cannot allocate FITS inspection array: {e}"))?;
                read.metadata = Some(dataset.clone());
                read.count = expected;
            }
            (
                PendingKind::Values {
                    file_id,
                    offset,
                    count,
                },
                FileResponse::Values {
                    file_id: actual,
                    offset: actual_offset,
                    payload,
                },
            ) if file_id == *actual && offset == *actual_offset && payload.len() == count * 8 => {
                let Some(Task::Read(read)) = &mut self.task else {
                    return Err("Value completion has no matching inspection".into());
                };
                if read.values.len() as u64 != offset || read.values.len() + count > read.count {
                    return Err("FITS value chunks are out of order".into());
                }
                read.values.extend(
                    payload
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|bytes| f64::from_le_bytes(*bytes)),
                );
                if read.values.len() == read.count {
                    panel.adopt_array(InspectionArray::new(
                        read.metadata
                            .take()
                            .ok_or("FITS values have no dataset metadata")?,
                        std::mem::take(&mut read.values),
                    )?)?;
                    self.task = None;
                }
            }
            (PendingKind::Close { file_id }, FileResponse::Closed { file_id: actual })
                if file_id == *actual => {}
            (
                PendingKind::ReleaseDataset { file_id },
                FileResponse::ReleasedDataset {
                    file_id: actual,
                    file_available,
                },
            ) if file_id == *actual => {
                if !file_available && self.inspection_file == Some(file_id) {
                    self.inspection_file = None;
                    panel.begin_open();
                    panel.set_error(
                        "FITS upload is no longer available; choose the file again".into(),
                    );
                }
            }
            _ => return Err("File response does not match its outstanding request".into()),
        }
        Ok(())
    }

    fn fail(&mut self, error: String, panel: &mut FitsInspectionPanel) {
        self.picker = None;
        self.local.borrow_mut().epoch += 1;
        self.local.borrow_mut().result = None;
        match self.task.take() {
            Some(Task::Choosing(Purpose::Artifact(_))) => {
                self.event = Some(BrowserFileEvent::Error(error))
            }
            Some(Task::Upload(upload)) => {
                if let Some(file_id) = upload.file_id {
                    let _ = self.close(file_id);
                }
                match upload.purpose {
                    Purpose::Inspection => panel.set_error(error),
                    Purpose::Artifact(_) => self.event = Some(BrowserFileEvent::Error(error)),
                }
            }
            Some(Task::Read(read)) => {
                // An interrupted download may still own a decoded cube on the bridge.
                self.release_dataset = Some(read.file_id);
                panel.set_error(error);
            }
            _ => panel.set_error(error),
        }
    }
}

fn js_error(error: JsValue) -> String {
    error
        .as_string()
        .unwrap_or_else(|| "Browser file access failed".into())
}
