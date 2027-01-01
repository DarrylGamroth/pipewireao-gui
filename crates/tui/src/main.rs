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
mod arrange;
mod diagnostics;
mod measurements;
mod meters;
mod mirror_settings;
mod mirror_view;
mod mirrors;
mod mouse;
mod navigation;
mod profiling;
mod satellite_spots;
mod settings;
mod text_input;
mod view;
mod wfs;
mod workspace;

use app::{App, Target};

const VIEW_LIMITS: ConfigLimits = ConfigLimits::DEFAULT;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut remote = None;
    let mut profile = false;
    let mut config = None;
    let mut target = None;
    while let Some(option) = args.next() {
        match option.to_str() {
            Some("--profile") if !profile => profile = true,
            Some("--pipewire-remote") if remote.is_none() => {
                remote = Some(
                    args.next()
                        .ok_or("Missing observation remote")?
                        .into_string()
                        .map_err(|_| "Invalid observation remote")?,
                );
            }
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
                println!(
                    "Usage: pipewireao-tui [--view-config FILE] [--pipewire-remote SOCKET [--profile]] [--edit GRAPH PROPERTY]"
                );
                return Ok(());
            }
            _ => return Err(format!("Unsupported option {option:?}").into()),
        }
    }
    if profile && remote.is_none() {
        return Err("--profile requires --pipewire-remote SOCKET".into());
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
    app.configure_simulators();
    arrange::restore(&mut app, arrange::storage_path(config.as_deref()));
    app.detach_views();
    if let Some(remote) = remote {
        app.observe_remote(remote)?;
        if profile {
            app.open_profiler();
        }
    }
    ratatui::run(|terminal| {
        let _capture = TerminalEvents;
        // Report clicks and wheel events using SGR coordinates.
        execute!(
            io::stdout(),
            Print("\x1b[?1000h\x1b[?1006h"),
            event::EnableFocusChange
        )?;
        run(terminal, &mut app)
    })?;
    Ok(())
}

struct TerminalEvents;

impl Drop for TerminalEvents {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            event::DisableFocusChange,
            Print("\x1b[?1006l\x1b[?1000l")
        );
    }
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    if app.standalone_remote().is_none() {
        app.refresh();
    }
    let mut redraw = true;
    let mut mouse = mouse::MouseTargets::default();
    let size = terminal.size()?;
    let mut area = Rect::new(0, 0, size.width, size.height);
    loop {
        app.workspace.resize(area.width);
        let panels = view::displayed_panels(area, app);
        redraw |= app.poll_visible(&panels);
        redraw |= panels.contains(&workspace::Panel::SatelliteSpots);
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
                    let panels: Vec<_> = mouse.tiles.iter().map(|&(panel, _)| panel).collect();
                    if app.key_with_panels(key, &panels) {
                        break;
                    }
                    redraw = true;
                }
                Event::Mouse(event) => redraw = mouse.handle(app, event),
                Event::FocusLost => redraw |= app.cancel_release_confirmation(),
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
