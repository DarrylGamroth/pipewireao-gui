//! Local browser operator-view configuration and explicitly selected colormap files.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use pipewireao_gui::operator_view::{
    ConfigLimits, OperatorViewDocument, parse_and_validate_with_colormaps,
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_COMPANIONS: usize = 16;

/// A complete validated candidate; installing it remains an application action.
pub struct LoadedViewConfig {
    pub document: OperatorViewDocument,
    /// Browser display name, never a host filesystem path.
    pub label: String,
    /// Original bounded YAML, for admission by the selected native configuration owner.
    pub source: String,
    /// Explicitly selected bounded catalogs in YAML declaration order.
    pub catalogs: Vec<String>,
}

struct Candidate {
    label: String,
    source: String,
    companions: Vec<String>,
}

impl Candidate {
    fn new(label: String, source: String) -> Result<Self, String> {
        if source.len() > MAX_BYTES {
            return Err("View configuration exceeds 1 MiB".into());
        }
        let document: OperatorViewDocument =
            serde_yaml_ng::from_str(&source).map_err(|error| error.to_string())?;
        if document.colormap_files().len() > MAX_COMPANIONS {
            return Err("At most 16 colormap files may be selected".into());
        }
        let mut names = BTreeMap::new();
        for declaration in document.colormap_files() {
            let name = companion_name(declaration)?;
            if names.insert(name.to_owned(), ()).is_some() {
                return Err(format!(
                    "Colormap declarations have the same filename {name:?}; give companion files unique names"
                ));
            }
        }
        Ok(Self {
            label,
            companions: document.colormap_files().to_vec(),
            source,
        })
    }

    fn finish(
        self,
        files: Vec<(String, String)>,
        limits: ConfigLimits,
    ) -> Result<LoadedViewConfig, String> {
        if files.len() != self.companions.len() {
            return Err("Select exactly the declared colormap files".into());
        }
        let mut selected = BTreeMap::new();
        for (name, contents) in files {
            if contents.len() > MAX_BYTES {
                return Err(format!("Colormap file {name:?} exceeds 1 MiB"));
            }
            if selected.insert(name.clone(), contents).is_some() {
                return Err(format!(
                    "More than one selected colormap has filename {name:?}"
                ));
            }
        }
        let mut catalogs = Vec::with_capacity(self.companions.len());
        for declaration in &self.companions {
            let name = companion_name(declaration)?;
            catalogs.push(
                selected
                    .remove(name)
                    .ok_or_else(|| format!("Select declared colormap file {declaration:?}"))?,
            );
        }
        let document = parse_and_validate_with_colormaps(&self.source, &catalogs, limits)
            .map_err(|error| error.to_string())?;
        Ok(LoadedViewConfig {
            document,
            label: self.label,
            source: self.source,
            catalogs,
        })
    }
}

// A declaration labels an explicitly chosen browser File; it is never opened as a path.
fn companion_name(declaration: &str) -> Result<&str, String> {
    if declaration.is_empty() || declaration.len() > 4096 || declaration.contains('\0') {
        return Err("Invalid colormap file declaration".into());
    }
    declaration
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .ok_or_else(|| "Invalid colormap filename".into())
}

enum LocalResult {
    Selected(Result<Vec<web_sys::File>, String>),
    Read(Result<Vec<(String, String)>, String>),
    Cancelled,
}

#[derive(Default)]
struct LocalState {
    epoch: u64,
    result: Option<LocalResult>,
    read_in_flight: bool,
    context: Option<egui::Context>,
}

fn deliver(state: &Rc<RefCell<LocalState>>, epoch: u64, result: LocalResult) {
    let mut state = state.borrow_mut();
    if state.epoch == epoch && state.result.is_none() {
        state.result = Some(result);
    }
    if let Some(context) = &state.context {
        context.request_repaint();
    }
}

struct Picker {
    input: web_sys::HtmlInputElement,
    change: Closure<dyn FnMut(web_sys::Event)>,
    cancel: Closure<dyn FnMut(web_sys::Event)>,
}

impl Picker {
    fn open(state: &Rc<RefCell<LocalState>>, companions: bool) -> Result<Self, String> {
        let document = web_sys::window()
            .and_then(|window| window.document())
            .ok_or("Browser document is unavailable")?;
        let input: web_sys::HtmlInputElement = document
            .create_element("input")
            .map_err(js_error)?
            .dyn_into()
            .map_err(|_| "Could not create browser file chooser")?;
        input.set_type("file");
        input.set_accept(".yaml,.yml");
        input.set_multiple(companions);
        input.set_attribute("hidden", "").map_err(js_error)?;
        input
            .set_attribute(
                "aria-label",
                if companions {
                    "Choose declared colormap files"
                } else {
                    "Open operator views"
                },
            )
            .map_err(js_error)?;
        input
            .set_attribute(
                "data-pipewireao-file",
                if companions {
                    "view-colormaps"
                } else {
                    "view-config"
                },
            )
            .map_err(js_error)?;
        let selected = input.clone();
        let state_change = Rc::clone(state);
        let epoch = state.borrow().epoch;
        let change = Closure::wrap(Box::new(move |_: web_sys::Event| {
            let files = selected.files();
            let count = files.as_ref().map_or(0, web_sys::FileList::length);
            let maximum = if companions { MAX_COMPANIONS } else { 1 };
            if count == 0 {
                deliver(&state_change, epoch, LocalResult::Cancelled);
            } else if count as usize > maximum {
                deliver(
                    &state_change,
                    epoch,
                    LocalResult::Selected(Err(format!("Select at most {maximum} YAML files"))),
                );
            } else {
                let files = files.unwrap();
                let selected = (0..count)
                    .map(|index| {
                        files
                            .get(index)
                            .ok_or_else(|| "Selected browser file is unavailable".into())
                    })
                    .collect();
                deliver(&state_change, epoch, LocalResult::Selected(selected));
            }
        }) as Box<dyn FnMut(_)>);
        let state_cancel = Rc::clone(state);
        let cancel = Closure::wrap(Box::new(move |_: web_sys::Event| {
            deliver(&state_cancel, epoch, LocalResult::Cancelled);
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
        document
            .body()
            .ok_or("Browser document has no body")?
            .append_child(&picker.input)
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

/// Two user gestures: choose a configuration, then its declared companion files.
#[derive(Default)]
pub struct BrowserViewConfig {
    local: Rc<RefCell<LocalState>>,
    picker: Option<Picker>,
    candidate: Option<Candidate>,
    companions: bool,
}

impl BrowserViewConfig {
    pub fn busy(&self) -> bool {
        self.picker.is_some()
            || self.local.borrow().read_in_flight
            || self.local.borrow().result.is_some()
    }

    /// Call directly from File > Open operator views so the chooser has a user gesture.
    pub fn open(&mut self, context: &egui::Context) -> Result<(), String> {
        if self.busy() {
            return Err("A view configuration file operation is still finishing".into());
        }
        self.candidate = None;
        self.companions = false;
        self.choose(context)
    }

    /// Show these declarations beside a "Choose colormap files…" button.
    pub fn required_companions(&self) -> &[String] {
        self.candidate
            .as_ref()
            .map_or(&[], |candidate| candidate.companions.as_slice())
    }

    /// Call directly from the companion button to retain browser user activation.
    pub fn choose_companions(&mut self, context: &egui::Context) -> Result<(), String> {
        if self.busy() {
            return Err("A view configuration file operation is still finishing".into());
        }
        if self.required_companions().is_empty() {
            return Err("No colormap files are awaiting selection".into());
        }
        self.companions = true;
        self.choose(context)
    }

    fn choose(&mut self, context: &egui::Context) -> Result<(), String> {
        self.local.borrow_mut().context = Some(context.clone());
        self.local.borrow_mut().epoch += 1;
        self.picker = Some(Picker::open(&self.local, self.companions)?);
        Ok(())
    }

    /// Retire callbacks; an already bounded Blob read finishes before another can start.
    pub fn cancel(&mut self) {
        self.picker = None;
        self.candidate = None;
        let mut local = self.local.borrow_mut();
        local.epoch += 1;
        local.result = None;
    }

    /// Poll each GUI frame. Only complete shared-validated candidates are returned.
    pub fn poll(&mut self) -> Option<Result<LoadedViewConfig, String>> {
        let result = self.local.borrow_mut().result.take()?;
        match result {
            LocalResult::Cancelled => {
                self.picker = None;
                None
            }
            LocalResult::Selected(files) => {
                self.picker = None;
                let files = match files {
                    Ok(files) => files,
                    Err(error) => return Some(Err(error)),
                };
                let state = Rc::clone(&self.local);
                let epoch = state.borrow().epoch;
                state.borrow_mut().read_in_flight = true;
                spawn_local(async move {
                    let result = read_files(files).await;
                    state.borrow_mut().read_in_flight = false;
                    deliver(&state, epoch, LocalResult::Read(result));
                });
                None
            }
            LocalResult::Read(files) => (|| {
                let files = files?;
                if self.companions {
                    self.candidate
                        .take()
                        .ok_or("View configuration is no longer selected")?
                        .finish(files, ConfigLimits::DEFAULT)
                } else {
                    let (label, source) = files
                        .into_iter()
                        .next()
                        .ok_or("No view configuration selected")?;
                    let candidate = Candidate::new(label, source)?;
                    if candidate.companions.is_empty() {
                        candidate.finish(Vec::new(), ConfigLimits::DEFAULT)
                    } else {
                        self.candidate = Some(candidate);
                        return Ok(None);
                    }
                }
                .map(Some)
            })()
            .transpose(),
        }
    }
}

async fn read_files(files: Vec<web_sys::File>) -> Result<Vec<(String, String)>, String> {
    // Check all metadata before reading any bytes; total admitted bytes are at most 16 MiB.
    for file in &files {
        let size = file.size();
        if !size.is_finite() || size.fract() != 0.0 || size < 1.0 || size > MAX_BYTES as f64 {
            return Err(format!(
                "YAML file {:?} must contain between 1 byte and 1 MiB",
                file.name()
            ));
        }
    }
    let mut contents = Vec::with_capacity(files.len());
    for file in files {
        let buffer = JsFuture::from(file.array_buffer())
            .await
            .map_err(js_error)?;
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        if bytes.len() != file.size() as usize || bytes.len() > MAX_BYTES {
            return Err("Browser returned an unexpected YAML file size".into());
        }
        let text = String::from_utf8(bytes).map_err(|_| "YAML files must use UTF-8")?;
        contents.push((file.name(), text));
    }
    Ok(contents)
}

fn js_error(error: JsValue) -> String {
    error
        .as_string()
        .unwrap_or_else(|| "Browser configuration file access failed".into())
}

#[cfg(test)]
#[path = "../../tests/fixtures/operator_view_limits.rs"]
mod limit_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    const CONFIG: &str =
        "schema_version: 11\ncolormap_files: [palettes/a.yaml, palettes/b.yaml]\nview: []\n";
    const A: &str =
        "schema_version: 1\ncolormap: [{id: first, name: First, colors: [[0,0,0], [255,0,0]]}]\n";
    const B: &str =
        "schema_version: 1\ncolormap: [{id: second, name: Second, colors: [[0,0,0], [0,255,0]]}]\n";

    #[test]
    fn local_companions_are_named_and_validated_independent_of_picker_order() {
        let candidate = Candidate::new("views.yaml".into(), CONFIG.into()).unwrap();
        let loaded = candidate
            .finish(
                vec![("b.yaml".into(), B.into()), ("a.yaml".into(), A.into())],
                ConfigLimits::DEFAULT,
            )
            .unwrap();
        assert_eq!(loaded.label, "views.yaml");
        assert_eq!(loaded.source, CONFIG);
        assert_eq!(loaded.catalogs, vec![A.to_owned(), B.to_owned()]);
        assert!(loaded.document.colormaps().resolve("first").is_some());
        assert!(loaded.document.colormaps().resolve("second").is_some());
    }

    #[test]
    fn missing_unexpected_duplicate_and_invalid_companions_are_rejected() {
        for files in [
            vec![("a.yaml".into(), A.into())],
            vec![
                ("a.yaml".into(), A.into()),
                ("unexpected.yaml".into(), B.into()),
            ],
            vec![("a.yaml".into(), A.into()), ("a.yaml".into(), B.into())],
            vec![
                ("a.yaml".into(), A.into()),
                ("b.yaml".into(), "invalid".into()),
            ],
        ] {
            assert!(
                Candidate::new("views.yaml".into(), CONFIG.into())
                    .unwrap()
                    .finish(files, ConfigLimits::DEFAULT)
                    .is_err()
            );
        }
    }

    #[test]
    fn ambiguous_declarations_and_file_and_resource_bounds_are_rejected() {
        assert!(
            Candidate::new(
                "views.yaml".into(),
                CONFIG.replace("palettes/b.yaml", "other/a.yaml")
            )
            .is_err()
        );
        assert!(Candidate::new("views.yaml".into(), "x".repeat(MAX_BYTES + 1)).is_err());
        assert!(
            Candidate::new("views.yaml".into(), CONFIG.into())
                .unwrap()
                .finish(
                    vec![
                        ("a.yaml".into(), "x".repeat(MAX_BYTES + 1)),
                        ("b.yaml".into(), B.into())
                    ],
                    ConfigLimits::DEFAULT
                )
                .is_err()
        );
        let too_many = format!(
            "schema_version: 11\ncolormap_files: [{}]\nview: []\n",
            (0..17)
                .map(|i| format!("{i}.yaml"))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(Candidate::new("views.yaml".into(), too_many).is_err());
    }

    #[test]
    fn browser_file_configuration_enforces_operator_view_limits() {
        let mut config = BrowserViewConfig::default();
        limit_fixture::assert_operator_view_limits(|text| {
            config.local.borrow_mut().result =
                Some(LocalResult::Read(Ok(vec![("views.yaml".into(), text)])));
            config.poll().expect("completed file read")
        });
    }

    #[test]
    fn config_without_companions_still_requires_complete_shared_validation() {
        let valid = "schema_version: 11\nview: []\n";
        assert!(
            Candidate::new("views.yaml".into(), valid.into())
                .unwrap()
                .finish(Vec::new(), ConfigLimits::DEFAULT)
                .is_ok()
        );
        assert!(
            Candidate::new("views.yaml".into(), valid.replace("11", "999"))
                .unwrap()
                .finish(Vec::new(), ConfigLimits::DEFAULT)
                .is_err()
        );
    }
}
