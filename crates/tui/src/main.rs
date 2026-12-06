use std::{io, path::PathBuf, time::Duration};

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    style::Print,
};
use pipewireao_gui::operator_view::{ConfigLimits, load_and_validate};
use ratatui::DefaultTerminal;
use ratatui::layout::Rect;

mod app;
mod measurements;
mod mirror_settings;
mod mirror_view;
mod mirrors;
mod mouse;
mod settings;
mod view;
mod wfs;
mod workspace;

use app::{App, Page, Target};

const VIEW_LIMITS: ConfigLimits = ConfigLimits {
    max_views: std::num::NonZeroUsize::new(64).unwrap(),
    max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
    max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut config = None;
    let mut target = None;
    while let Some(option) = args.next() {
        match option.to_str() {
            Some("--view-config") if config.is_none() => {
                config = Some(PathBuf::from(
                    args.next().ok_or("Missing view configuration path")?,
                ));
            }
            Some("--edit") if target.is_none() => {
                let graph = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .ok_or("Missing graph name")?;
                let property = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .ok_or("Missing scalar key")?;
                target = Some(Target { graph, property });
            }
            Some("-h" | "--help") => {
                println!("Usage: pipewireao-tui [--view-config FILE] [--edit GRAPH PROPERTY]");
                return Ok(());
            }
            _ => return Err(format!("Unsupported option {option:?}").into()),
        }
    }
    let document = config
        .as_deref()
        .map(|path| load_and_validate(path, VIEW_LIMITS))
        .transpose()?;
    let binding = document
        .as_ref()
        .and_then(|document| document.session().cloned());
    if let Some(target) = &target
        && !binding
            .as_ref()
            .is_some_and(|binding| binding.graphs.contains(&target.graph))
    {
        return Err(
            "--edit requires a graph declared in the view configuration's RTC session".into(),
        );
    }
    let mut app = App::new(binding, target);
    app.measurements = measurements::Measurements::new(document.as_ref());
    app.wfs.configure(document.as_ref());
    app.mirrors = mirrors::Mirrors::new(document);
    ratatui::run(|terminal| {
        let _capture = MouseCapture;
        // Report clicks and wheel events using SGR coordinates.
        execute!(io::stdout(), Print("\x1b[?1000h\x1b[?1006h"))?;
        run(terminal, &mut app)
    })?;
    Ok(())
}

struct MouseCapture;

impl Drop for MouseCapture {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), Print("\x1b[?1006l\x1b[?1000l"));
    }
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    app.refresh();
    let mut redraw = true;
    let mut mouse = mouse::MouseTargets::default();
    let size = terminal.size()?;
    let mut area = Rect::new(0, 0, size.width, size.height);
    loop {
        app.workspace.resize(area.width);
        let maps = view::content_area(area, Page::Mirrors, app);
        let [maps, _] = mirror_view::regions(maps, app.mirrors.settings.is_some());
        app.mirrors.set_slots(mirror_view::slots(maps));
        app.measurements.slots = measurements::slots(
            view::content_area(area, Page::Measurements, app),
            app.measurements.settings.is_some(),
        );
        redraw |= app.poll();
        if redraw {
            terminal.draw(|frame| {
                mouse = view::draw(frame, app);
            })?;
            redraw = false;
        }
        let interval = if app.mirrors.clipping_animating() {
            16
        } else if app.busy()
            || app.mirrors.is_streaming()
            || app.measurements.is_streaming()
            || app.wfs.is_streaming()
        {
            50
        } else {
            250
        };
        if event::poll(Duration::from_millis(interval))? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.code == KeyCode::Char('c')
                        && key.modifiers.contains(event::KeyModifiers::CONTROL)
                    {
                        break;
                    }
                    if app.key(key.code) {
                        break;
                    }
                    redraw = true;
                }
                Event::Mouse(event) => redraw = mouse.handle(app, event),
                Event::Resize(width, height) => {
                    area = Rect::new(0, 0, width, height);
                    redraw = true;
                }
                _ => {}
            }
        }
    }
    app.disconnect();
    Ok(())
}
