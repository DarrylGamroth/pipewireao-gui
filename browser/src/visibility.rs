//! Page visibility affects sample demand, independently of animation frames.

use std::collections::HashSet;

use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use crate::{PipeWireAoApp, panel_lifecycle, workspace};

const VISIBILITY_CHANGE: &str = "visibilitychange";

pub(super) struct VisibilityListener {
    document: web_sys::Document,
    callback: Closure<dyn FnMut(web_sys::Event)>,
}

impl Drop for VisibilityListener {
    fn drop(&mut self) {
        let _ = self.document.remove_event_listener_with_callback(
            VISIBILITY_CHANGE,
            self.callback.as_ref().unchecked_ref(),
        );
    }
}

pub(super) fn page_visible() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .is_some_and(|document| document.visibility_state() == web_sys::VisibilityState::Visible)
}

impl PipeWireAoApp {
    pub(super) fn release_background_observations(&mut self) {
        panel_lifecycle::reconcile_controls(
            &mut self.views,
            &self.rtc_model.snapshot(),
            eframe::web::now_sec(),
        );
        let mut intents = Vec::new();
        if let Some(tiles) = &self.tiles_workspace {
            workspace::release_undisplayed_observations(
                |tab| tiles.admits(tab),
                &HashSet::new(),
                self.client_model.snapshot(),
                &mut self.views,
                &mut intents,
            );
        }
        self.process_intents(intents);
    }

    fn visibility_changed(&mut self) {
        let visible = page_visible();
        if self.page_visible == visible {
            return;
        }
        self.page_visible = visible;
        if !visible {
            // This runs in the visibility event, before browsers suspend RAF.
            self.release_background_observations();
        }
        self.persistence_context.request_repaint();
    }
}

pub(super) fn install(
    runner: &eframe::WebRunner,
    document: &web_sys::Document,
) -> Result<(), JsValue> {
    let callback_runner = runner.clone();
    let callback = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
        if let Some(mut app) = callback_runner.app_mut::<PipeWireAoApp>() {
            app.visibility_changed();
            schedule_background_tick(&callback_runner, &mut app);
        }
    });
    let mut app = runner
        .app_mut::<PipeWireAoApp>()
        .ok_or_else(|| JsValue::from_str("Browser application is unavailable"))?;
    document
        .add_event_listener_with_callback(VISIBILITY_CHANGE, callback.as_ref().unchecked_ref())?;
    app.visibility_listener = Some(VisibilityListener {
        document: document.clone(),
        callback,
    });
    app.visibility_changed();
    schedule_background_tick(runner, &mut app);
    Ok(())
}

fn schedule_background_tick(runner: &eframe::WebRunner, app: &mut PipeWireAoApp) {
    if app.page_visible || app.background_tick_scheduled {
        return;
    }
    app.background_tick_scheduled = true;
    let delay = app.display_period.as_millis().clamp(
        crate::workspace::MINIMUM_UPDATE_RATE_MILLIS as u128,
        crate::workspace::MAXIMUM_UPDATE_RATE_MILLIS as u128,
    ) as i32;
    let next = runner.clone();
    let callback = Closure::once_into_js(move || {
        if let Some(mut app) = next.app_mut::<PipeWireAoApp>() {
            app.background_tick_scheduled = false;
            // Recheck actual visibility, including a missed/queued transition.
            app.visibility_changed();
            if !app.page_visible {
                let context = app.persistence_context.clone();
                app.poll(&context);
                app.release_background_observations();
            }
            schedule_background_tick(&next, &mut app);
        }
    });
    // A single bounded poll remains live without RAF. Browsers may throttle or
    // suspend this timer; it is optional history, not a recording guarantee.
    if let Err(error) = web_sys::window()
        .unwrap()
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), delay)
    {
        app.background_tick_scheduled = false;
        app.diagnostic = Some(format!("Background history timer unavailable: {error:?}"));
    }
}
