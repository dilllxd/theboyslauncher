mod app;
mod service;
mod ui;

use anyhow::Result;
use app::{App, PAGES};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    },
    execute,
};
use ratatui::{
    backend::TestBackend,
    style::{Color, Modifier},
    Terminal,
};
use std::{io, path::Path, time::Duration};

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--snapshot") {
        let out = args
            .get(1)
            .ok_or_else(|| anyhow::anyhow!("Usage tbl --snapshot DIRECTORY"))?;
        return snapshots(Path::new(out));
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("TheBoysLauncher terminal client\n\nRun tbl in a terminal. Press ? for controls.\nMouse support is enabled. Hold Shift to select terminal text.\n\nTHEBOYS_LAUNCHER_ROOT_DIR isolates launcher data.\ntbl --snapshot DIRECTORY writes sample-data TestBackend frames as JSON.");
        return Ok(());
    }
    anyhow::ensure!(args.is_empty(), "Unknown arguments. Use --help.");
    let mut app = App::new();
    app.dispatch(service::Command::Refresh);
    let mut terminal = ratatui::try_init()?;
    let result = (|| -> Result<()> {
        execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
        loop {
            app.drain();
            terminal.draw(|f| ui::draw(f, &mut app))?;
            if app.quit {
                break;
            }
            if event::poll(Duration::from_millis(80))? {
                app.event(event::read()?);
            }
        }
        Ok(())
    })();
    app.shutdown();
    let mouse_result = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    result?;
    mouse_result?;
    Ok(())
}

fn rgb(color: Color, fallback: [u8; 3]) -> [u8; 3] {
    match color {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Black => [0, 0, 0],
        Color::White => [255, 255, 255],
        Color::Reset => fallback,
        _ => fallback,
    }
}
fn snapshots(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    let mut a = App::preview();
    for (page, name) in PAGES.iter().enumerate() {
        a.action(app::Action::Page(page));
        let mut terminal = Terminal::new(TestBackend::new(120, 36))?;
        terminal.draw(|f| ui::draw(f, &mut a))?;
        let buffer = terminal.backend().buffer();
        let cells: Vec<_> = buffer
            .content
            .iter()
            .map(|cell| {
                serde_json::json!({
                    "text": cell.symbol(), "fg": rgb(cell.fg, [221,229,224]),
                    "bg": rgb(cell.bg, [14,18,20]), "bold": cell.modifier.contains(Modifier::BOLD)
                })
            })
            .collect();
        std::fs::write(
            path.join(format!("{}.json", name.to_lowercase())),
            serde_json::to_vec(
                &serde_json::json!({"width":120,"height":36,"sampleData":true,"cells":cells}),
            )?,
        )?;
    }
    println!("Sample-data terminal frames written to {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests;
