//! Bounded HTTP loads owned by the current browser connection.

use std::{cell::RefCell, future::Future, rc::Rc};

use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{AbortController, Request, RequestInit, RequestMode, Response, Window};

const TIMEOUT_MILLIS: i32 = 15_000;

struct Timeout {
    window: Window,
    handle: i32,
    _callback: Closure<dyn FnMut()>,
}

impl Drop for Timeout {
    fn drop(&mut self) {
        self.window.clear_timeout_with_handle(self.handle);
    }
}

struct Pending<T> {
    timer: Option<Timeout>,
    result: Option<Result<T, String>>,
}

/// Dropping an unfinished load clears its timer and aborts headers or body reads.
pub(super) struct ResourceLoad<T> {
    controller: AbortController,
    pending: Rc<RefCell<Pending<T>>>,
}

impl<T: 'static> ResourceLoad<T> {
    pub(super) fn start<F: Future<Output = Result<T, String>> + 'static>(
        operation: &'static str,
        context: &eframe::egui::Context,
        load: impl FnOnce(Resources) -> F,
    ) -> Result<Self, String> {
        let window = web_sys::window().ok_or("Browser window unavailable")?;
        let controller = AbortController::new().map_err(|_| "Could not create resource signal")?;
        let resources = Resources {
            window: window.clone(),
            controller: controller.clone(),
            deadline: eframe::web::now_sec() + f64::from(TIMEOUT_MILLIS) / 1000.0,
            timeout_error: format!("{operation} timed out"),
        };
        let abort = controller.clone();
        let reason = JsValue::from_str(&resources.timeout_error);
        let callback = Closure::new(move || abort.abort_with_reason(&reason));
        let handle = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                callback.as_ref().unchecked_ref(),
                TIMEOUT_MILLIS,
            )
            .map_err(|_| "Could not schedule resource timeout")?;
        let pending = Rc::new(RefCell::new(Pending {
            timer: Some(Timeout {
                window,
                handle,
                _callback: callback,
            }),
            result: None,
        }));
        // Only this load's owner can admit its result. Replacements own a different slot.
        let completion = Rc::downgrade(&pending);
        let future = load(resources.clone());
        let context = context.clone();
        spawn_local(async move {
            let result = future.await;
            if let Some(pending) = completion.upgrade() {
                let result = resources.check().and(result);
                pending.borrow_mut().timer.take();
                if result.is_err() {
                    resources.controller.abort();
                }
                pending.borrow_mut().result = Some(result);
                context.request_repaint();
            }
        });
        Ok(Self {
            controller,
            pending,
        })
    }

    pub(super) fn take_result(&self) -> Option<Result<T, String>> {
        self.pending.borrow_mut().result.take()
    }
}

impl<T> Drop for ResourceLoad<T> {
    fn drop(&mut self) {
        if self.pending.borrow_mut().timer.take().is_some() {
            self.controller.abort();
        }
    }
}

#[derive(Clone)]
pub(super) struct Resources {
    window: Window,
    controller: AbortController,
    deadline: f64,
    timeout_error: String,
}

impl Resources {
    fn check(&self) -> Result<(), String> {
        // A resumed fetch can resolve before its throttled timeout callback runs.
        if eframe::web::now_sec() >= self.deadline {
            self.controller
                .abort_with_reason(&JsValue::from_str(&self.timeout_error));
        }
        let signal = self.controller.signal();
        if signal.aborted() {
            return Err(signal
                .reason()
                .as_string()
                .unwrap_or_else(|| "Resource load cancelled".into()));
        }
        Ok(())
    }

    pub(super) async fn get(
        &self,
        path: &str,
        token: &str,
        maximum: usize,
        attachment: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.check()?;
        let capabilities = path == "/backend-capabilities";
        let path = pipewireao_gui::session_bridge::endpoint(path, attachment)?;
        let init = RequestInit::new();
        init.set_method("GET");
        init.set_mode(RequestMode::SameOrigin);
        init.set_signal(Some(&self.controller.signal()));
        let request = Request::new_with_str_and_init(&path, &init)
            .map_err(|_| "Could not create resource request")?;
        if !token.is_empty() {
            request
                .headers()
                .set("Authorization", &format!("Bearer {token}"))
                .map_err(|_| "Could not authenticate resource request")?;
        }
        let response = JsFuture::from(self.window.fetch_with_request(&request)).await;
        self.check()?;
        let response = response
            .map_err(|_| "Configuration resource request failed")?
            .dyn_into::<Response>()
            .map_err(|_| "Invalid resource response")?;
        if response.status() == 404 {
            if let Some(body) = response.body() {
                let _ = JsFuture::from(body.cancel()).await;
                self.check()?;
            }
            return Ok(None);
        }
        if capabilities && matches!(response.status(), 401 | 403) {
            return Err("Bridge access denied. Check the bridge token.".into());
        }
        if !response.ok() {
            return Err(format!("Resource request rejected ({})", response.status()));
        }
        let length = response
            .headers()
            .get("Content-Length")
            .map_err(|_| "Missing resource length")?
            .and_then(|value| value.parse::<usize>().ok())
            .ok_or("Missing resource length")?;
        if length > maximum {
            return Err("Configuration resource exceeds byte limit".into());
        }
        let text = JsFuture::from(
            response
                .text()
                .map_err(|_| "Could not read configuration resource")?,
        )
        .await;
        self.check()?;
        let text = text
            .map_err(|_| "Could not read configuration resource")?
            .as_string()
            .ok_or("Configuration resource is not text")?;
        if text.len() != length || text.len() > maximum {
            return Err("Configuration resource byte count differs".into());
        }
        Ok(Some(text))
    }
}
