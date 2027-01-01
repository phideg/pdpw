//! Binary entry point: parse the CLI, lock the store path, run the egui app.

use std::process::ExitCode;
use std::sync::Arc;

use eframe::egui;
use pdpw::app::AppState;
use pdpw::cli::Cli;
use pdpw::storage::{PathLock, SharedPathLock};
use pdpw::ui::view::View;

/// The eframe app wrapper.
struct PdpwApp {
    state: AppState,
    view: View,
    lock: SharedPathLock,
    skip_clipboard_cleanup: bool,
}

impl eframe::App for PdpwApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.view.handle_close_request(ctx, &mut self.state);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.view.show(ui, &mut self.state, &self.lock);
    }

    /// Wipe the plaintext held in memory and clear the clipboard on exit.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.state.scrub();
        if let Err(err) = pdpw::cleanup::on_exit(self.skip_clipboard_cleanup) {
            eprintln!("pdpw: {err}");
        }
    }
}

/// The 64x64 RGBA icon, embedded at compile time.
const ICON: &[u8] = include_bytes!("../assets/pdpw_icon.rgba");

fn icon() -> egui::IconData {
    assert_eq!(ICON.len(), 64 * 64 * 4);
    egui::IconData {
        rgba: ICON.to_vec(),
        width: 64,
        height: 64,
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse_args();
    let path = match cli.store_path() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("pdpw: {err}");
            return ExitCode::from(2);
        }
    };
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let state = AppState::new(path);
    let app = PdpwApp {
        state,
        view: View::default(),
        lock,
        skip_clipboard_cleanup: cli.skip_clipboard_cleanup,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 640.0])
            .with_icon(icon()),
        ..Default::default()
    };
    let result = eframe::run_native("pdpw", options, Box::new(move |_cc| Ok(Box::new(app))));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pdpw: {err}");
            ExitCode::FAILURE
        }
    }
}
