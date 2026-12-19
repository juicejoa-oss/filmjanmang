//! The launch splash, run as a child of this same program
//! (`--clickchat-splash <version>`): a small always-on-top loading window
//! that answers a double-click at once, while the main process probes its
//! graphics device, opens the project and paints its first frames. The
//! host closes it once the main window has painted (see `main`), before
//! any error dialog, and the child also exits when the pipe from the host
//! closes, so a crashed host never leaves it behind.
//!
//! The child renders with OpenGL (`glow`), not wgpu: it must come up
//! before the graphics probe has decided which wgpu mode is safe, and a
//! second wgpu device would compete with the main window's. If the child
//! fails to start at all, the launch simply has no splash.

use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The internal re-entry argument. Not a user option: `args::parse`
/// never sees it, because `main` answers it before anything else.
pub const SPLASH_ARG: &str = "--clickchat-splash";

/// The splash stays at least this long, so a fast start does not flash it.
const MIN_SHOW: Duration = Duration::from_millis(900);
/// The watcher gives up and kills the child after this long.
const MAX_SHOW: Duration = Duration::from_secs(90);

/// Whether this launch gets a splash: a person's stable launch only.
/// Agent/control launches and the Nightly channel start without one, and
/// `CLICKCHAT_NO_SPLASH=1` turns it off.
pub fn wanted(nightly: bool, control_port: Option<u16>, control_input_only: bool, opted_out: bool) -> bool {
    !nightly && control_port.is_none() && !control_input_only && !opted_out
}

/// A running splash child and the flag that tells its watcher the main
/// window has painted.
pub struct Splash {
    ready: Arc<AtomicBool>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl Splash {
    /// Start the splash child; `None` when it could not be spawned (the
    /// launch then proceeds without one).
    pub fn start(version: &str) -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        let mut child = Command::new(exe)
            .arg(SPLASH_ARG)
            .arg(version)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take();
        let ready = Arc::new(AtomicBool::new(false));
        let flag = ready.clone();
        let watcher = std::thread::spawn(move || watch(child, stdin, flag));
        Some(Self { ready, watcher: Some(watcher) })
    }

    /// The flag the main window sets once it has painted its first frames.
    pub fn ready_flag(&self) -> Arc<AtomicBool> {
        self.ready.clone()
    }

    /// Close the splash now and wait for the child to go, so an error
    /// dialog is never hidden behind it.
    pub fn close_and_wait(&mut self) {
        self.ready.store(true, Ordering::Relaxed);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

impl Drop for Splash {
    fn drop(&mut self) {
        // The watcher thread owns the child; the process exiting closes
        // the child's stdin pipe, which is its cue to exit too.
        self.ready.store(true, Ordering::Relaxed);
    }
}

/// Own the child until the main window is ready (and the minimum show
/// time has passed), the child exits on its own, or the cap runs out.
fn watch(mut child: Child, stdin: Option<ChildStdin>, ready: Arc<AtomicBool>) {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {}
            Err(_) => return,
        }
        let elapsed = started.elapsed();
        if (ready.load(Ordering::Relaxed) && elapsed >= MIN_SHOW) || elapsed >= MAX_SHOW {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Closing the pipe asks the child to close its window; kill it only
    // if it does not go on its own.
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// The splash child's whole program: a borderless, always-on-top window
/// that exits when the host closes its stdin or after a minute.
pub fn child_main(version: &str) -> eframe::Result {
    let closed = Arc::new(AtomicBool::new(false));
    {
        let closed = closed.clone();
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut sink);
            closed.store(true, Ordering::Relaxed);
        });
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FilmJanMang")
            .with_inner_size([560.0, 340.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top(),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let version = version.to_owned();
    eframe::run_native(
        "FilmJanMang",
        options,
        Box::new(move |_cc| Ok(Box::new(filmcraft_ui_egui::splash::SplashApp::new(version, closed)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_persons_stable_launch_gets_a_splash() {
        assert!(wanted(false, None, false, false));
        assert!(!wanted(true, None, false, false), "nightly");
        assert!(!wanted(false, Some(9886), false, false), "control server");
        assert!(!wanted(false, None, true, false), "control input only");
        assert!(!wanted(false, None, false, true), "opted out");
    }
}
