//! Taskbar Widgets protocol (https://github.com/Tsprnay/taskbar-widgets-protocol): the programs
//! that follow it write to the registry how wide they are, and all work out the same places
//! next to the tray from that.
//!
//! The work is done on a thread of its own: measuring the taskbar waits for Explorer, and
//! Explorer can wait for our widget, a child of its taskbar.
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use taskbar_widgets::{Measurer, Place, Taskbar, Widget};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

const ID: &str = "abdosarmini.claude-usage";
/// Taskbar buttons come and go without a change in the registry: look again this often.
const TICK: Duration = Duration::from_secs(1);
/// How often to look for a new width of our own while waiting.
const LOOK: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Spot {
    /// No place from the protocol (yet).
    #[default]
    Unknown,
    /// No room, or hidden by the user.
    Hidden,
    /// The widget ends this many pixels left of the tray.
    At(i32),
}

#[derive(Default)]
struct State {
    /// Logical pixels; `None` while the widget isn't next to the tray.
    want: Option<u32>,
    spot: Spot,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Protocol {
    shared: Arc<Shared>,
    done: Receiver<()>,
}

impl Protocol {
    /// `notify` gets `msg` whenever the spot changes.
    pub fn start(notify: HWND, msg: u32) -> Protocol {
        let shared = Arc::new(Shared::default());
        let (tx, done) = sync_channel(1);
        let (worker, notify) = (shared.clone(), notify as isize);
        std::thread::spawn(move || run(&worker, notify, msg, &tx));
        Protocol { shared, done }
    }

    /// Tells the others how wide the widget is and returns its place.
    pub fn update(&self, want: Option<u32>) -> Spot {
        let mut s = self.shared.lock();
        if s.want != want {
            s.want = want;
            if want.is_none() {
                s.spot = Spot::Unknown;
            }
            self.shared.changed.notify_one();
        }
        s.spot
    }
}

impl Drop for Protocol {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_one();
        // It may be waiting for Explorer. If it is late, the others see that this process is gone.
        let _ = self.done.recv_timeout(Duration::from_millis(1500));
    }
}

/// Pixels at `dpi` as pixels at 100%, rounded up. Both ends of a place are rounded, which can
/// take a pixel off between whole scales.
pub fn logical(px: i32, dpi: u32) -> u32 {
    (px.max(0) as u32 * 96).div_ceil(dpi) + (dpi % 96 != 0) as u32
}

fn run(shared: &Shared, notify: isize, msg: u32, done: &SyncSender<()>) {
    loop {
        {
            let mut s = shared.lock();
            while s.want.is_none() && !s.stop {
                s = shared.changed.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if s.stop {
                break;
            }
        }
        // Without a registration the widget is placed as if there were no protocol.
        let Ok(widget) = Widget::register(ID) else { break };
        follow(shared, &widget, notify, msg);
    }
    let _ = done.send(());
}

/// Takes part until the widget leaves the tray's side.
fn follow(shared: &Shared, widget: &Widget, notify: isize, msg: u32) {
    let mut measurer = Measurer::default();
    let mut joined: Option<String> = None;
    loop {
        let want = {
            let s = shared.lock();
            if s.stop { None } else { s.want }
        };
        let Some(width) = want else { return };
        let bar = Taskbar::main();
        let monitor = bar.as_ref().map(|b| b.monitor().to_string());
        if joined != monitor {
            if let Some(old) = &joined {
                let _ = widget.remove_monitor(old);
            }
            joined = monitor;
            measurer = Measurer::default();
        }
        let mut spot = Spot::Unknown;
        if let Some(bar) = &bar {
            let _ = widget.set_width(bar.monitor(), width, width);
        }
        let snapshot = widget.snapshot();
        if let Some(bar) = &bar {
            let layout = snapshot.layout(bar.monitor());
            // The widget nearest to the tray measures the free room for all.
            if layout.is_leader(ID) {
                if let Some(m) = measurer.update(bar, &snapshot) {
                    let _ = widget.set_space(bar.monitor(), m.space, m.reserved);
                }
            }
            spot = match layout.place(ID) {
                Place::Unknown => Spot::Unknown,
                Place::Hidden => Spot::Hidden,
                Place::At(slot) => Spot::At(-bar.rect(0, &slot).right),
            };
        }
        let changed = {
            let mut s = shared.lock();
            let changed = s.want.is_some() && s.spot != spot;
            if changed {
                s.spot = spot;
            }
            changed
        };
        if changed {
            unsafe { PostMessageW(notify as HWND, msg, 0, 0) };
        }
        let since = Instant::now();
        while since.elapsed() < TICK && !widget.wait(&snapshot, LOOK) {
            let s = shared.lock();
            if s.stop || s.want != want {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::logical;

    #[test]
    fn widths_are_rounded_up() {
        assert_eq!(logical(179, 96), 179);
        assert_eq!(logical(401, 192), 201);
        // 268 / 1.25 = 214.4, and a pixel to spare.
        assert_eq!(logical(268, 120), 216);
    }
}
