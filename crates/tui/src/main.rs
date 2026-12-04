use std::{io, path::PathBuf, time::Duration};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use pipewireao_gui::operator_view::{ConfigLimits, load_and_validate};
use ratatui::DefaultTerminal;

mod app;
mod view;

use app::{App, Target};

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
    let binding = config
        .as_deref()
        .map(|path| {
            load_and_validate(
                path,
                ConfigLimits {
                    max_views: 64.try_into().unwrap(),
                    max_identifier_bytes: 96.try_into().unwrap(),
                    max_title_bytes: 160.try_into().unwrap(),
                },
            )
        })
        .transpose()?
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
    ratatui::run(|terminal| run(terminal, &mut app))?;
    Ok(())
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    app.refresh();
    let mut redraw = true;
    loop {
        redraw |= app.poll();
        if redraw {
            terminal.draw(|frame| view::draw(frame, app))?;
            redraw = false;
        }
        let interval = if app.busy() { 50 } else { 250 };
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
                Event::Resize(..) => redraw = true,
                _ => {}
            }
        }
    }
    app.disconnect();
    Ok(())
}
