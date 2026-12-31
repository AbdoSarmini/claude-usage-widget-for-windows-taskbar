#![windows_subsystem = "windows"]

mod api;
mod backdrop;
mod http;
mod render;
mod update;

use http::wide;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, ShellExecuteW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
    BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const WM_APP_RESULT: u32 = WM_APP + 1;
const WM_APP_CSWAP: u32 = WM_APP + 2; // claude-swap finished; lparam: Box<Result<(), String>>
const WM_APP_UPDATE: u32 = WM_APP + 3; // update check or install finished; lparam: Box<UpdateMsg>
const T_LAYOUT: usize = 1; // keeps the widget attached and positioned
const T_ROLL: usize = 5; // animation frames while numbers roll
/// How long a changed number rolls.
const ROLL_SECS: f32 = 0.45;
const T_TICK: usize = 3; // refreshes tooltip countdowns
const T_COLOR: usize = 6; // one-shot: read the taskbar's color for the solid background
const T_UPDATE: usize = 4; // one-shot: next check for a new release
const T_FETCH_BASE: usize = 1000; // + account id, one-shot: that account's next fetch

const ID_REFRESH: usize = 1;
const ID_OPEN: usize = 2;
const ID_CSWAP: usize = 9;
const ID_UPDATE: usize = 10;
const ID_AUTOSTART: usize = 3;
const ID_EXIT: usize = 4;
const ID_SHOW_LEFT: usize = 5;
const ID_HIDE_ICON: usize = 6;
const ID_HIDE_LABELS: usize = 8;
const ID_ON_LEFT: usize = 11;
const ID_PIXEL_ICON: usize = 12;
const ID_RINGS: usize = 13;
const ID_RING_TEXT: usize = 14;
const ID_ROLL: usize = 15;
const ID_HIDE_FIVE: usize = 16;
const ID_HIDE_WEEK: usize = 17;
const ID_HIDE_FABLE: usize = 18;
const ID_CLAUDE_ICON: usize = 19;
const ID_RING_COLOR_ONLY: usize = 20;
const ID_RING_SPACE: usize = 21;
const ID_HIDE_PERCENT: usize = 22;
const ID_FAKE_DATA: usize = 23;
const ID_MOVE: usize = 24;
const ID_RESET_POS: usize = 25;
const ID_SOLID_BG: usize = 26;
const ID_SHOW_RESETS: usize = 27; // reset times as clock times
const ID_RESET_COUNTDOWN: usize = 28; // reset times as countdowns
const ID_RESET_HIDE: usize = 29;
const ID_RING_MARGIN_BASE: usize = 600; // + index into RING_MARGINS
/// Gap between a ring's number and the ring (pixels at 100% scaling).
const RING_MARGINS: [u32; 7] = [0, 1, 2, 3, 4, 5, 6];
const DEFAULT_RING_MARGIN: u32 = 2;
/// Dev-only options exist in debug builds and with `--features dev`.
const DEV: bool = cfg!(any(debug_assertions, feature = "dev"));
/// Fake data changes this often.
const FAKE_DATA_SECS: u32 = 15;
const ID_ADD_ACCOUNT: usize = 7;
const ID_REMOVE_BASE: usize = 300; // + index into accounts
const ID_PER_COL_BASE: usize = 400; // + accounts per column (1 to 3)
const DEFAULT_PER_COL: u32 = 2;
const ID_FONT_BASE: usize = 200; // + index into FONT_SIZES
const ID_ICON_SIZE_BASE: usize = 500; // + index into ICON_SIZES
const ID_INTERVAL_BASE: usize = 100; // + index into INTERVALS

/// Update interval choices (seconds, menu label).
const INTERVALS: [(u32, &str); 7] = [
    (30, "30 seconds"),
    (60, "1 minute"),
    (120, "2 minutes"),
    (300, "5 minutes"),
    (600, "10 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
];
const DEFAULT_INTERVAL: u32 = 120;
/// Numbers may be this much older than the interval before they count as outdated.
const OUTDATED_GRACE_SECS: i64 = 60;
/// Longest wait the backoff grows to on its own.
const MAX_BACKOFF: u32 = 3600;
/// Longest `Retry-After` honored.
const MAX_RETRY_AFTER: u32 = 7200;

/// Font size choices (pixels at 100% scaling, menu label).
const FONT_SIZES: [(u32, &str); 6] = [
    (12, "Smallest"),
    (13, "Small"),
    (14, "Default"),
    (15, "Large"),
    (16, "Larger"),
    (18, "Largest"),
];
/// Icon size choices (pixels at 100% scaling, menu label).
const ICON_SIZES: [(u32, &str); 4] = [(14, "Small"), (18, "Default"), (22, "Large"), (26, "Largest")];
const DEFAULT_ICON_SIZE: u32 = 18;
use render::DEFAULT_FONT_SIZE;

/// Largest distance from the tray a saved position can have (pixels at 100% scaling).
const MAX_TRAY_OFFSET: u32 = 20_000;
/// The pointer has to move this far (pixels) before a press counts as a drag.
const DRAG_THRESHOLD: i32 = 4;

/// Wait after a change before reading the taskbar's color, and between two readings
/// that check it has settled.
const COLOR_SETTLE_MS: u32 = 1000;
/// Wait before another try when the taskbar was covered or the reading was unclear.
const COLOR_RETRY_MS: u32 = 5000;
/// Most readings per change, so an animated background can't keep them going.
const COLOR_TRIES: u32 = 5;
/// The widget has to move this far (pixels) for the color to be read again.
const COLOR_MOVE: i32 = 40;

const USAGE_URL: &str = "https://claude.ai/settings/usage";
const RUN_KEY: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: *const u16 = w!("ClaudeUsageWidget");
const SETTINGS_KEY: *const u16 = w!("Software\\ClaudeUsageWidget");

#[derive(Clone, PartialEq)]
struct RenderKey {
    h: i32,
    vertical: bool,
    dpi: u32,
    dark: bool,
    hover: bool,
    moving: bool,
    backdrop: Option<backdrop::Rgb>,
    /// Per account: rounded 5-hour %, weekly %, Fable %, stale, outdated, roll, reset times.
    rows: Vec<(Option<i64>, Option<i64>, Option<i64>, bool, bool, Option<u32>, [Option<String>; 3])>,
    show_left: bool,
    font_size: u32,
    icon_size: u32,
    hide_icon: bool,
    pixel_icon: bool,
    rings: bool,
    ring_text: bool,
    ring_color_only: bool,
    ring_space: bool,
    ring_margin: u32,
    hide_labels: bool,
    hide_percent: bool,
    hide_five: bool,
    hide_week: bool,
    hide_fable: bool,
    rows_per_col: u32,
}

/// One Claude Code login, found in its config folder.
struct Account {
    /// Stable id; also picks the account's fetch timer.
    id: u32,
    dir: PathBuf,
    /// Email, or the folder name until it's known.
    label: String,
    usage: Option<api::Usage>,
    /// While the numbers roll: the usage before the last update, and when it arrived.
    prev: Option<(api::Usage, Instant)>,
    last_ok: Option<i64>,
    error: Option<String>,
    fetching: bool,
    /// Rate-limit errors since the last successful fetch; each one doubles the wait.
    rate_limited: u32,
    /// After a rate-limit error: when (unix seconds) the wait ends.
    limited_until: Option<i64>,
}

impl Account {
    fn new(id: u32, dir: PathBuf) -> Account {
        let label = api::account_label(&dir);
        Account { id, dir, label, usage: None, prev: None, last_ok: None, error: None, fetching: false, rate_limited: 0, limited_until: None }
    }

    fn is_stale(&self) -> bool {
        self.error.is_some() && self.last_ok.map_or(true, |t| now() - t > 600)
    }

    /// The numbers are older than the update interval allows, or couldn't be
    /// loaded: shows the warning triangle. Waits for a fetch already under way
    /// unless the last one failed.
    fn is_outdated(&self, interval: u32) -> bool {
        match self.last_ok {
            None => self.error.is_some(),
            Some(t) => (self.error.is_some() || !self.fetching) && now() - t > interval as i64 + OUTDATED_GRACE_SECS,
        }
    }

    /// Seconds left of a rate-limit wait.
    fn limit_left(&self) -> u32 {
        self.limited_until.map_or(0, |t| (t - now()).clamp(0, MAX_RETRY_AFTER as i64) as u32)
    }
}

/// The widget being dragged along the taskbar.
#[derive(Clone, Copy)]
struct Drag {
    /// Pointer position along the bar at the press, and from the widget's start to it.
    pressed: i32,
    grab: i32,
    /// Past the threshold: a drag, not a click.
    moved: bool,
    /// `tray_offset` before the drag, to put back if it is cancelled.
    before: Option<u32>,
}

struct State {
    ctl: HWND,
    widget: HWND,
    tip: HWND,
    taskbar: HWND,
    taskbar_created_msg: u32,
    accounts: Vec<Account>,
    next_id: u32,
    hover: bool,
    dark: bool,
    rendered: Option<RenderKey>,
    pos: (i32, i32, i32, i32),
    /// Paint the taskbar's color behind the widget.
    solid_bg: bool,
    /// That color, once read.
    taskbar_bg: Option<backdrop::Rgb>,
    /// Readings left before giving up until the next change.
    color_tries: u32,
    /// The bar's thickness, DPI and the widget's start when a reading was last asked for.
    color_for: (i32, u32, i32),
    /// Seconds between usage fetches.
    interval: u32,
    /// Show what's left instead of what's used.
    show_left: bool,
    /// Text size in pixels at 100% scaling.
    font_size: u32,
    icon_size: u32,
    /// Leave out the Claude mark.
    hide_icon: bool,
    /// Leave out the `5h` / `W` labels.
    hide_labels: bool,
    hide_percent: bool,
    /// Sit at the taskbar's left end instead of next to the tray.
    on_left: bool,
    /// Where the user dragged the widget: its distance from the tray in pixels at 100%
    /// scaling. Takes precedence over `on_left`.
    tray_offset: Option<u32>,
    /// "Move widget" was picked: the next drag moves the widget.
    moving: bool,
    drag: Option<Drag>,
    /// The left button went down on the widget as a plain click, not to move it.
    pressed: bool,
    /// Pixel-art mark instead of the asterisk.
    pixel_icon: bool,
    /// A progress ring for each limit, and whether its number sits inside it.
    rings: bool,
    ring_text: bool,
    ring_color_only: bool,
    ring_space: bool,
    ring_margin: u32,
    /// Roll the digits when a number changes.
    roll: bool,
    /// Limits turned off in "Show/hide limits". The 5-hour and Fable groups
    /// also hide on their own for plans without them.
    hide_five: bool,
    hide_week: bool,
    hide_fable: bool,
    /// Accounts stacked in each column of the widget.
    rows_per_col: u32,
    /// Draw each limit's reset time after its value.
    show_resets: bool,
    /// Reset times as "in 2h 10m" instead of "15:00".
    reset_countdown: bool,
    /// Dev only: random usage instead of the API.
    fake_data: bool,
    /// Dev only: the tooltip shown while hovering a menu item.
    menu_tip: HWND,
    /// claude-swap's `cswap.exe`, found once at launch.
    cswap: Option<PathBuf>,
    /// A `cswap switch` is running.
    cswap_running: bool,
    /// A newer release, once a check found one.
    update: Option<update::Release>,
    /// What the updater is doing, shown greyed out in the menu.
    update_busy: Option<&'static str>,
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State {
        ctl: null_mut(), widget: null_mut(), tip: null_mut(), taskbar: null_mut(),
        taskbar_created_msg: 0, accounts: Vec::new(), next_id: 0,
        hover: false, dark: false, rendered: None, pos: (0, 0, 0, 0),
        solid_bg: false, taskbar_bg: None, color_tries: 0, color_for: (0, 0, 0),
        interval: DEFAULT_INTERVAL, show_left: false,
        font_size: DEFAULT_FONT_SIZE, icon_size: DEFAULT_ICON_SIZE, hide_icon: false, hide_labels: false, hide_percent: false, on_left: false, tray_offset: None, moving: false, drag: None, pressed: false, pixel_icon: false, rings: false, ring_text: false, ring_color_only: false, ring_space: false, ring_margin: DEFAULT_RING_MARGIN, roll: false, hide_five: false, hide_week: false, hide_fable: false, rows_per_col: DEFAULT_PER_COL,
        show_resets: false, reset_countdown: false, fake_data: false, menu_tip: null_mut(),
        cswap: None, cswap_running: false, update: None, update_busy: None,
    });
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn main() {
    unsafe {
        // Single instance. Right after an update the previous copy may still
        // be exiting, so the new one waits for it instead of quitting.
        let after_update = std::env::args().any(|a| a == update::UPDATED_ARG);
        let mut tries = 0;
        loop {
            let m = CreateMutexW(null(), 0, w!("Local\\ClaudeUsageWidget.Singleton"));
            if GetLastError() != ERROR_ALREADY_EXISTS {
                break;
            }
            CloseHandle(m);
            tries += 1;
            if !after_update || tries > 50 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if let Ok(exe) = std::env::current_exe() {
            std::thread::spawn(move || update::clean_up_old(&exe));
        }
        repoint_autostart();
        // The folder picker needs COM on this thread.
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let hinst = GetModuleHandleW(null());
        let cursor = LoadCursorW(null_mut(), IDC_ARROW);
        for (name, proc_) in [
            (w!("ClaudeUsageCtl"), Some(ctl_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT)),
            (w!("ClaudeUsageWidget"), Some(widget_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT)),
        ] {
            let wc = WNDCLASSW {
                lpfnWndProc: proc_,
                hInstance: hinst,
                lpszClassName: name,
                hCursor: cursor,
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
        }
        let mut icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        InitCommonControlsEx(&mut icc);

        // Hidden top-level window: owns timers and receives broadcasts
        // (TaskbarCreated, theme changes) that a taskbar child would not.
        let ctl = CreateWindowExW(
            WS_EX_TOOLWINDOW, w!("ClaudeUsageCtl"), w!("Claude Usage Widget"), WS_POPUP,
            0, 0, 0, 0, null_mut(), null_mut(), hinst, null(),
        );
        let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        with(|s| {
            s.ctl = ctl;
            s.taskbar_created_msg = msg;
            s.dark = system_dark();
            s.interval = read_setting("IntervalSeconds")
                .filter(|v| (30..=1800).contains(v))
                .unwrap_or(DEFAULT_INTERVAL);
            s.show_left = read_setting("ShowRemaining") == Some(1);
            s.icon_size = read_setting("IconSize")
                .filter(|v| ICON_SIZES.iter().any(|(px, _)| px == v))
                .unwrap_or(DEFAULT_ICON_SIZE);
            s.font_size = read_setting("FontSize")
                .filter(|v| FONT_SIZES.iter().any(|(f, _)| f == v))
                .unwrap_or(DEFAULT_FONT_SIZE);
            s.hide_icon = read_setting("HideIcon") == Some(1);
            s.hide_labels = read_setting("HideLabels") == Some(1);
            s.hide_percent = read_setting("HidePercent") == Some(1);
            s.on_left = read_setting("OnLeft") == Some(1);
            s.tray_offset = read_setting("TrayOffset").filter(|v| *v <= MAX_TRAY_OFFSET);
            s.solid_bg = read_setting("SolidBackground") == Some(1);
            s.pixel_icon = read_setting("PixelIcon") == Some(1);
            s.rings = read_setting("Rings") == Some(1);
            s.ring_text = read_setting("RingText") == Some(1);
            s.ring_color_only = read_setting("RingColorOnly") == Some(1);
            s.ring_space = read_setting("RingSpace") == Some(1);
            s.ring_margin = read_setting("RingMargin")
                .filter(|m| RING_MARGINS.contains(m))
                .unwrap_or(DEFAULT_RING_MARGIN);
            s.roll = read_setting("RollNumbers") == Some(1);
            s.hide_five = read_setting("HideFiveHour") == Some(1);
            s.hide_week = read_setting("HideWeekly") == Some(1);
            s.hide_fable = read_setting("HideFable") == Some(1);
            s.show_resets = read_setting("ShowResetTimes") == Some(1);
            s.reset_countdown = read_setting("ResetCountdown") == Some(1);
            s.fake_data = DEV && read_setting("FakeData") == Some(1);
            s.cswap = find_cswap();
            s.rows_per_col = read_setting("AccountsPerColumn")
                .filter(|v| (1..=render::MAX_ROWS_PER_COLUMN as u32).contains(v))
                .unwrap_or(DEFAULT_PER_COL);
            for dir in load_account_dirs() {
                let id = s.next_id;
                s.next_id += 1;
                s.accounts.push(Account::new(id, dir));
            }
        });
        ensure_widget();
        color_changed();
        read_color();
        SetTimer(ctl, T_LAYOUT, 1000, None);
        SetTimer(ctl, T_TICK, 30_000, None);
        SetTimer(ctl, T_UPDATE, UPDATE_FIRST_CHECK_MS, None);
        start_fetch_all();

        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

// ---------- data ----------

fn start_fetch(id: u32) {
    let job = with(|s| {
        let a = s.accounts.iter_mut().find(|a| a.id == id)?;
        if a.fetching {
            return None;
        }
        a.fetching = true;
        Some((s.ctl as isize, a.dir.clone(), s.fake_data))
    });
    let Some((ctl, dir, fake)) = job else { return };
    unsafe { KillTimer(ctl as HWND, T_FETCH_BASE + id as usize) };
    std::thread::spawn(move || {
        let r = if fake { Ok(api::fake_usage()) } else { api::fetch(&dir) };
        let label = api::account_label(&dir);
        let msg = Box::new(FetchResult { id, label, r });
        unsafe { PostMessageW(ctl as HWND, WM_APP_RESULT, 0, Box::into_raw(msg) as LPARAM) };
    });
}

fn start_fetch_all() {
    for id in with(|s| s.accounts.iter().map(|a| a.id).collect::<Vec<_>>()) {
        start_fetch(id);
    }
}

struct FetchResult {
    id: u32,
    label: String,
    r: Result<api::Usage, api::FetchError>,
}

fn on_result(res: FetchResult) {
    let next = with(|s| {
        let interval = s.interval;
        let roll = s.roll;
        // Ignore results for an account removed while it was fetching.
        let a = s.accounts.iter_mut().find(|a| a.id == res.id)?;
        a.fetching = false;
        a.label = res.label;
        let mut wait = interval;
        match res.r {
            Ok(u) => {
                a.prev = a.usage.filter(|_| roll).map(|old| (old, Instant::now()));
                a.usage = Some(u);
                a.last_ok = Some(now());
                a.error = None;
                a.rate_limited = 0;
                a.limited_until = None;
                if s.fake_data {
                    wait = FAKE_DATA_SECS;
                }
            }
            Err(api::FetchError::RateLimited(retry_after)) => {
                // "Refresh now" during a wait doesn't make the wait grow.
                if a.limit_left() == 0 {
                    a.rate_limited += 1;
                }
                wait = backoff_secs(interval, a.rate_limited, retry_after);
                let until = now() + wait as i64;
                a.limited_until = Some(until);
                a.error = Some(format!("Rate limited, retrying at {}.", local_time(until, false)));
            }
            Err(e) => {
                // Not a rate limit, but one may still be running.
                wait = wait.max(a.limit_left());
                a.error = Some(e.message());
            }
        }
        Some((s.ctl, wait))
    });
    if let Some((ctl, secs)) = next {
        unsafe {
            SetTimer(ctl, T_FETCH_BASE + res.id as usize, secs * 1000, None);
            SetTimer(ctl, T_ROLL, 15, None); // stops itself once nothing rolls
        }
    }
    ensure_widget();
    update_tooltip();
}

/// Wait after a rate-limit error: the user's interval, doubled for each error,
/// up to an hour. The server's `Retry-After` can only make it longer, as it is
/// sometimes 0.
fn backoff_secs(interval: u32, rate_limited: u32, retry_after: Option<u64>) -> u32 {
    let grown = interval.saturating_mul(1 << rate_limited.min(10)).min(MAX_BACKOFF);
    grown.max(retry_after.unwrap_or(0).min(MAX_RETRY_AFTER as u64) as u32)
}

// ---------- widget ----------

/// The taskbar's geometry, in screen pixels.
struct Bar {
    rect: RECT,
    tray: RECT,
    /// A vertical taskbar (ExplorerPatcher, Windhawk, Windows 10) is taller than wide:
    /// the widget then stacks its lines and its height follows the content.
    vertical: bool,
    dpi: u32,
    scale: f32,
}

impl Bar {
    /// Where the bar starts, and the room before the tray, along the bar.
    fn span(&self) -> (i32, i32) {
        if self.vertical {
            (self.rect.top, self.tray.top - self.rect.top)
        } else {
            (self.rect.left, self.tray.left - self.rect.left)
        }
    }
}

unsafe fn measure_bar(taskbar: HWND) -> Bar {
    let mut tb = std::mem::zeroed::<RECT>();
    GetWindowRect(taskbar, &mut tb);
    let tray = FindWindowExW(taskbar, null_mut(), w!("TrayNotifyWnd"), null());
    let mut tr = std::mem::zeroed::<RECT>();
    if tray.is_null() || GetWindowRect(tray, &mut tr) == 0 {
        tr = tb;
        tr.left = tb.right;
        tr.top = tb.bottom;
    }
    let dpi = GetDpiForWindow(taskbar).max(96);
    Bar { rect: tb, tray: tr, vertical: tb.bottom - tb.top > tb.right - tb.left, dpi, scale: dpi as f32 / 96.0 }
}

/// Where the widget starts along the bar. `room` is the space before the tray and `size`
/// the widget's length, in pixels.
fn place(room: i32, size: i32, scale: f32, on_left: bool, tray_offset: Option<u32>) -> i32 {
    let gap = (2.0 * scale) as i32;
    let start = match tray_offset {
        Some(o) => room - size - (o as f32 * scale).round() as i32,
        None if on_left => gap,
        None => room - size - gap,
    };
    start.max(0)
}

/// The `tray_offset` that puts the widget at `start`, kept between the bar's edge and the tray.
fn offset_at(start: i32, room: i32, size: i32, scale: f32) -> u32 {
    let px = (room - size - start.max(0)).max(0);
    ((px as f32 / scale).round() as u32).min(MAX_TRAY_OFFSET)
}

/// Creates the widget inside the taskbar if needed, positions it, and redraws it
/// when anything visible changed.
fn ensure_widget() {
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), null());
        let (mut widget, old_taskbar) = with(|s| (s.widget, s.taskbar));
        if taskbar.is_null() {
            return;
        }
        if widget.is_null() || IsWindow(widget) == 0 || taskbar != old_taskbar {
            if !widget.is_null() && IsWindow(widget) != 0 {
                DestroyWindow(widget);
            }
            widget = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("ClaudeUsageWidget"), w!("Claude Usage"),
                WS_CHILD | WS_CLIPSIBLINGS,
                0, 0, 1, 1, taskbar, null_mut(), GetModuleHandleW(null()), null(),
            );
            if widget.is_null() {
                return;
            }
            let tip = create_tooltip(widget);
            with(|s| {
                s.widget = widget;
                s.taskbar = taskbar;
                s.tip = tip;
                s.rendered = None;
                s.pos = (0, 0, 0, 0);
            });
            update_tooltip();
        }

        let Bar { rect: tb, tray: tr, vertical, dpi, scale } = measure_bar(taskbar);
        let h = if vertical { tb.right - tb.left } else { tb.bottom - tb.top };

        let (key, needs_render, model) = with(|s| {
            let rows: Vec<render::Row> = s
                .accounts
                .iter()
                .map(|a| {
                    let u = a.usage.unwrap_or_default();
                    render::Row {
                        five: u.five_hour.map(|l| l.percent),
                        week: u.weekly.map(|l| l.percent),
                        fable: u.fable.map(|l| l.percent),
                        roll: a.prev.and_then(|(o, at)| {
                            let t = at.elapsed().as_secs_f32() / ROLL_SECS;
                            let pct = |l: Option<api::Limit>| l.map(|l| l.percent);
                            (t < 1.0).then_some(([pct(o.five_hour), pct(o.weekly), pct(o.fable)], t))
                        }),
                        stale: a.is_stale(),
                        outdated: a.is_outdated(s.interval),
                        // Not drawn on vertical taskbars, so leave them out of the render key too.
                        resets: if s.show_resets && !vertical {
                            // Countdown ("in 2h 10m"), or the clock time: time only for
                            // the 5-hour limit, day and time for weekly ones, in the Windows language.
                            let n = now();
                            let at = |l: Option<api::Limit>, with_day: bool| {
                                l.and_then(|l| l.resets_at).filter(|&t| t > n).map(|t| {
                                    if s.reset_countdown { format!("in {}", countdown(t - n)) } else { local_time(t, with_day) }
                                })
                            };
                            [at(u.five_hour, false), at(u.weekly, true), at(u.fable, true)]
                        } else {
                            [None, None, None]
                        },
                    }
                })
                .collect();
            // Plans without a 5-hour limit (Ultra) report none: hide the group
            // on its own once every loaded account says so.
            let mut loaded = s.accounts.iter().filter_map(|a| a.usage).peekable();
            let hide_five = s.hide_five || (loaded.peek().is_some() && loaded.all(|u| !u.has_five_hour));
            let backdrop = s.solid_bg.then(|| {
                // Until a reading lands, the stock taskbar grays.
                s.taskbar_bg.unwrap_or(if s.dark { [0x20; 3] } else { [0xF3; 3] })
            });
            let key = RenderKey {
                h,
                vertical,
                dpi,
                dark: s.dark,
                hover: s.hover,
                moving: s.moving,
                backdrop,
                rows: rows
                    .iter()
                    .map(|r| {
                        let pct = |v: Option<f64>| v.map(|p| p.round() as i64);
                        (pct(r.five), pct(r.week), pct(r.fable), r.stale, r.outdated, r.roll.map(|(_, t)| (t * 1000.0) as u32), r.resets.clone())
                    })
                    .collect(),
                show_left: s.show_left,
                font_size: s.font_size,
                icon_size: s.icon_size,
                hide_icon: s.hide_icon,
                pixel_icon: s.pixel_icon,
                rings: s.rings,
                ring_text: s.ring_text,
                ring_color_only: s.ring_color_only,
                ring_space: s.ring_space,
                ring_margin: s.ring_margin,
                hide_labels: s.hide_labels,
                hide_percent: s.hide_percent,
                hide_five,
                hide_week: s.hide_week,
                hide_fable: s.hide_fable,
                rows_per_col: s.rows_per_col,
            };
            let model = render::Model {
                rows,
                hover: s.hover,
                moving: s.moving,
                backdrop: backdrop.map(|c| {
                    let f = |i: usize| c[i] as f32 / 255.0;
                    render::Rgba(f(0), f(1), f(2), 1.0)
                }),
                dark: s.dark,
                show_left: s.show_left,
                font_size: s.font_size,
                icon_size: s.icon_size,
                hide_icon: s.hide_icon,
                pixel_icon: s.pixel_icon,
                rings: s.rings,
                ring_text: s.ring_text,
                ring_color_only: s.ring_color_only,
                ring_space: s.ring_space,
                ring_margin: s.ring_margin,
                hide_labels: s.hide_labels,
                hide_percent: s.hide_percent,
                hide_five,
                hide_week: s.hide_week,
                hide_fable: s.hide_fable,
                rows_per_col: s.rows_per_col as usize,
            };
            let changed = s.rendered.as_ref() != Some(&key);
            (key, changed, model)
        });

        let (mut w, mut wh) = with(|s| (s.pos.2, s.pos.3));
        if needs_render {
            let frame = render::render(&model, h, scale, vertical.then_some(h));
            w = frame.w;
            wh = frame.h;
            present(widget, &frame);
            with(|s| s.rendered = Some(key));
        }

        let (on_left, tray_offset) = with(|s| (s.on_left, s.tray_offset));
        let pos = if vertical {
            // Centered across the bar, above the tray, or at the top with "left side".
            let y = place(tr.top - tb.top, wh, scale, on_left, tray_offset);
            (((h - w) / 2).max(0), y, w, wh)
        } else {
            // The left end is free on a centered taskbar (unless the Widgets button is on).
            (place(tr.left - tb.left, w, scale, on_left, tray_offset), 0, w, h)
        };
        let moved = with(|s| {
            let changed = s.pos != pos;
            s.pos = pos;
            changed
        });
        // Stay above the taskbar's own XAML content.
        let on_top = GetWindow(taskbar, GW_CHILD) == widget;
        if moved || !on_top || IsWindowVisible(widget) == 0 {
            SetWindowPos(widget, HWND_TOP, pos.0, pos.1, pos.2, pos.3,
                SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        // The bar's tint can vary along its length.
        let start = if vertical { pos.1 } else { pos.0 };
        let (th, tdpi, tstart) = with(|s| s.color_for);
        if (th, tdpi) != (h, dpi) || (start - tstart).abs() >= COLOR_MOVE {
            color_changed();
        }
    }
}

/// The taskbar's color may have changed: read it soon, once it has settled.
fn color_changed() {
    let ctl = with(|s| {
        let k = s.rendered.as_ref();
        let start = if k.is_some_and(|k| k.vertical) { s.pos.1 } else { s.pos.0 };
        s.color_for = k.map_or((0, 0, 0), |k| (k.h, k.dpi, start));
        s.color_tries = COLOR_TRIES;
        s.solid_bg.then_some(s.ctl)
    });
    if let Some(ctl) = ctl {
        unsafe { SetTimer(ctl, T_COLOR, COLOR_SETTLE_MS, None) };
    }
}

/// Reads the taskbar's color, until two readings in a row agree. Never reads the screen
/// with "Solid background" off, or while something covers the taskbar.
unsafe fn read_color() {
    let (ctl, on, taskbar, pos, dragging, none_yet) =
        with(|s| (s.ctl, s.solid_bg, s.taskbar, s.pos, s.drag.is_some(), s.taskbar_bg.is_none()));
    KillTimer(ctl, T_COLOR);
    if !on {
        return;
    }
    let reading = if dragging || taskbar.is_null() || pos.2 == 0 {
        backdrop::Reading::Covered
    } else {
        let bar = measure_bar(taskbar);
        let (start, size) = if bar.vertical { (pos.1, pos.3) } else { (pos.0, pos.2) };
        // Past the thin line on the bar's edge, before the buttons begin.
        let edge = (2.0 * bar.scale).round() as i32;
        backdrop::read(taskbar, bar.rect, bar.vertical, start, start + size, edge, none_yet)
    };
    let again = with(|s| match reading {
        // Doesn't use up a try: a fullscreen app can run for hours, and this is cheap.
        backdrop::Reading::Covered => Some(COLOR_RETRY_MS),
        backdrop::Reading::Unclear => {
            s.color_tries = s.color_tries.saturating_sub(1);
            (s.color_tries > 0).then_some(COLOR_RETRY_MS)
        }
        backdrop::Reading::Color(c) => {
            s.color_tries = s.color_tries.saturating_sub(1);
            if s.taskbar_bg.is_some_and(|old| backdrop::near(old, c, 1)) {
                None
            } else {
                s.taskbar_bg = Some(c);
                (s.color_tries > 0).then_some(COLOR_SETTLE_MS)
            }
        }
    });
    if let Some(ms) = again {
        SetTimer(ctl, T_COLOR, ms, None);
    }
    ensure_widget();
}

/// The pointer's position along the bar, in screen pixels.
unsafe fn pointer_along(bar: &Bar) -> i32 {
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    if bar.vertical { pt.y } else { pt.x }
}

/// Turns "Move widget" on or off.
fn set_moving(on: bool) {
    with(|s| s.moving = on);
    ensure_widget();
    update_tooltip();
}

unsafe fn begin_drag(widget: HWND) {
    let bar = measure_bar(with(|s| s.taskbar));
    let at = pointer_along(&bar);
    with(|s| {
        let start = bar.span().0 + if bar.vertical { s.pos.1 } else { s.pos.0 };
        s.drag = Some(Drag { pressed: at, grab: at - start, moved: false, before: s.tray_offset });
    });
    SetCapture(widget);
}

unsafe fn drag_to_pointer() {
    let bar = measure_bar(with(|s| s.taskbar));
    let at = pointer_along(&bar);
    let (origin, room) = bar.span();
    with(|s| {
        let size = if bar.vertical { s.pos.3 } else { s.pos.2 };
        let Some(d) = &mut s.drag else { return };
        d.moved |= (at - d.pressed).abs() >= DRAG_THRESHOLD;
        if d.moved {
            s.tray_offset = Some(offset_at(at - d.grab - origin, room, size, bar.scale));
        }
    });
    ensure_widget();
}

/// Ends the drag and "Move widget". `keep` saves the new place; otherwise the old one returns.
fn end_drag(keep: bool) {
    let Some(d) = with(|s| s.drag.take()) else { return };
    if keep && d.moved {
        // The new place replaces "left side".
        let offset = with(|s| {
            s.on_left = false;
            s.tray_offset
        });
        write_setting("OnLeft", 0);
        if let Some(o) = offset {
            write_setting("TrayOffset", o);
        }
    } else {
        with(|s| s.tray_offset = d.before);
    }
    set_moving(false);
}

/// Forgets where the user dragged the widget.
fn clear_tray_offset() {
    with(|s| s.tray_offset = None);
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, SETTINGS_KEY, w!("TrayOffset")) };
}

unsafe fn present(widget: HWND, f: &render::Frame) {
    let dc = CreateCompatibleDC(null_mut());
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: f.w,
            biHeight: -f.h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        },
        ..std::mem::zeroed()
    };
    let mut bits = null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    std::ptr::copy_nonoverlapping(f.px.as_ptr(), bits as *mut [u8; 4], f.px.len());
    let old = SelectObject(dc, bmp);
    let size = SIZE { cx: f.w, cy: f.h };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    UpdateLayeredWindow(widget, null_mut(), null(), &size, dc, &src, 0, &blend, ULW_ALPHA);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
}

unsafe fn create_tooltip(widget: HWND) -> HWND {
    let tip = CreateWindowExW(
        WS_EX_TOPMOST, TOOLTIPS_CLASSW, null(),
        WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
        CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT,
        widget, null_mut(), GetModuleHandleW(null()), null(),
    );
    let mut text = wide("Claude usage");
    let ti = tool_info(widget, text.as_mut_ptr());
    SendMessageW(tip, TTM_ADDTOOLW, 0, &ti as *const _ as LPARAM);
    SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, 600);
    SendMessageW(tip, TTM_SETDELAYTIME, TTDT_AUTOPOP as usize, 30_000);
    tip
}

fn tool_info(widget: HWND, text: *mut u16) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: widget,
        uId: widget as usize,
        lpszText: text,
        ..unsafe { std::mem::zeroed() }
    }
}

fn update_tooltip() {
    let (tip, widget, text) = with(|s| (s.tip, s.widget, tooltip_text(s)));
    if tip.is_null() {
        return;
    }
    let mut t = wide(&text);
    let ti = tool_info(widget, t.as_mut_ptr());
    unsafe { SendMessageW(tip, TTM_UPDATETIPTEXTW, 0, &ti as *const _ as LPARAM) };
}

fn tooltip_text(s: &State) -> String {
    if s.moving {
        return "Drag the widget along the taskbar.\nClick it to stop moving.".into();
    }
    let mut out = String::from("Claude usage");
    let multi = s.accounts.len() > 1;
    let indent = if multi { "  " } else { "" };
    let line = |name: &str, l: Option<api::Limit>, with_day: bool| -> String {
        match l {
            None => format!("\n{indent}{name}: –"),
            Some(l) => {
                let used = l.percent.round().clamp(0.0, 100.0) as i64;
                let mut t = format!("\n{indent}{name}: {used}% used, {}% left", 100 - used);
                if let Some(at) = l.resets_at {
                    t += &format!(
                        " · resets in {} ({})",
                        countdown(at - now()),
                        local_time(at, with_day)
                    );
                }
                t
            }
        }
    };
    for (i, a) in s.accounts.iter().enumerate() {
        if multi {
            // Say where the account sits: columns top to bottom, then left to right.
            let per = s.rows_per_col as usize;
            out += &format!("\n\n{}. {}", i + 1, a.label);
            if s.accounts.len() > per {
                out += &format!(" (column {}, row {})", i / per + 1, i % per + 1);
            }
        }
        let u = a.usage.unwrap_or_default();
        if a.usage.is_some() {
            if u.has_five_hour {
                out += &line("5-hour", u.five_hour, false);
            }
            out += &line("Weekly", u.weekly, true);
            if u.fable.is_some() {
                out += &line("Fable (weekly)", u.fable, true);
            }
        }
        if let Some(t) = a.last_ok {
            out += &format!("\n{indent}Updated {}", local_time(t, false));
        }
        if let Some(e) = &a.error {
            out += &format!("\n{indent}⚠ {e}");
        } else if a.usage.is_none() {
            out += &format!("\n{indent}Loading…");
        }
    }
    out
}

fn countdown(secs: i64) -> String {
    let m = (secs.max(0) + 59) / 60;
    let (d, h, mm) = (m / 1440, (m % 1440) / 60, m % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {mm}m")
    } else {
        format!("{mm}m")
    }
}

fn local_time(unix: i64, with_day: bool) -> String {
    unsafe {
        let ft_val = (unix + 11_644_473_600) as u64 * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ft_val as u32, dwHighDateTime: (ft_val >> 32) as u32 };
        let mut utc = std::mem::zeroed();
        let mut local = std::mem::zeroed();
        FileTimeToSystemTime(&ft, &mut utc);
        SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local);
        let mut buf = [0u16; 64];
        let mut out = String::new();
        if with_day {
            let n = GetDateFormatEx(null(), 0, &local, w!("ddd"), buf.as_mut_ptr(), 64, null());
            if n > 1 {
                out = String::from_utf16_lossy(&buf[..n as usize - 1]) + " ";
            }
        }
        let n = GetTimeFormatEx(null(), TIME_NOSECONDS, &local, null(), buf.as_mut_ptr(), 64);
        if n > 1 {
            out += &String::from_utf16_lossy(&buf[..n as usize - 1]);
        }
        out
    }
}

// ---------- settings ----------

fn system_dark() -> bool {
    let mut v: u32 = 1;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD, null_mut(), &mut v as *mut u32 as *mut _, &mut size,
        )
    };
    r == ERROR_SUCCESS && v == 0
}

fn read_setting(name: &str) -> Option<u32> {
    let mut v: u32 = 0;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, SETTINGS_KEY, wide(name).as_ptr(), RRF_RT_REG_DWORD,
            null_mut(), &mut v as *mut u32 as *mut _, &mut size)
    };
    (r == ERROR_SUCCESS).then_some(v)
}

fn write_setting(name: &str, v: u32) {
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, SETTINGS_KEY, wide(name).as_ptr(), REG_DWORD,
            &v as *const u32 as *const _, 4);
    }
}

fn set_interval(secs: u32) {
    with(|s| s.interval = secs);
    write_setting("IntervalSeconds", secs);
    // Apply right away: fetch now, then keep the new pace. Accounts that are
    // mid-fetch pick up the new pace when they finish.
    start_fetch_all();
}

fn read_string_setting(name: &str) -> Option<String> {
    let name = wide(name);
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, SETTINGS_KEY, name.as_ptr(), RRF_RT_REG_SZ,
            null_mut(), null_mut(), &mut size) != ERROR_SUCCESS
        {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        size = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_CURRENT_USER, SETTINGS_KEY, name.as_ptr(), RRF_RT_REG_SZ,
            null_mut(), buf.as_mut_ptr() as *mut _, &mut size) != ERROR_SUCCESS
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn write_string_setting(name: &str, v: &str) {
    let v = wide(v);
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, SETTINGS_KEY, wide(name).as_ptr(), REG_SZ,
            v.as_ptr() as *const _, (v.len() * 2) as u32);
    }
}

// ---------- accounts ----------

/// Saved account folders, separated by `|` (which paths can't contain).
/// With nothing saved, the one account Claude Code uses by default.
fn load_account_dirs() -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = read_string_setting("Accounts")
        .unwrap_or_default()
        .split('|')
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .collect();
    if dirs.is_empty() {
        vec![api::default_dir()]
    } else {
        dirs
    }
}

fn save_accounts() {
    let joined = with(|s| {
        s.accounts.iter().map(|a| a.dir.display().to_string()).collect::<Vec<_>>().join("|")
    });
    write_string_setting("Accounts", &joined);
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    norm(a) == norm(b)
}

unsafe fn message(text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let ctl = with(|s| s.ctl);
    MessageBoxW(ctl, wide(text).as_ptr(), w!("Claude Usage Widget"), flags | MB_SETFOREGROUND)
}

/// Asks for a folder with the standard Windows folder picker.
unsafe fn pick_folder() -> Option<PathBuf> {
    let ctl = with(|s| s.ctl);
    let title = wide(
        "Select the account's Claude Code folder (the one CLAUDE_CONFIG_DIR points to, \
         e.g. .claude-work), or the user folder that contains .claude.",
    );
    let bi = BROWSEINFOW {
        hwndOwner: ctl,
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..std::mem::zeroed()
    };
    let pidl = SHBrowseForFolderW(&bi);
    if pidl.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr()) != 0;
    CoTaskMemFree(pidl as *const _);
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

unsafe fn add_account() {
    let Some(picked) = pick_folder() else { return };
    // Accept the config folder itself, or a home folder holding `.claude`.
    let dir = if api::has_login(&picked) {
        picked
    } else if api::has_login(&picked.join(".claude")) {
        picked.join(".claude")
    } else {
        let text = format!(
            "No Claude Code login found in\n{}\n\nAdd it anyway? It will show up once you sign in \
             to Claude Code with this folder.",
            picked.display()
        );
        if message(&text, MB_YESNO | MB_ICONWARNING) != IDYES {
            return;
        }
        picked
    };
    if with(|s| s.accounts.iter().any(|a| same_dir(&a.dir, &dir))) {
        message("This account is already in the widget.", MB_OK | MB_ICONINFORMATION);
        return;
    }
    let id = with(|s| {
        let id = s.next_id;
        s.next_id += 1;
        s.accounts.push(Account::new(id, dir));
        id
    });
    save_accounts();
    ensure_widget();
    update_tooltip();
    start_fetch(id);
}

unsafe fn remove_account(index: usize) {
    let Some(label) = with(|s| s.accounts.get(index).map(|a| a.label.clone())) else { return };
    let text = format!("Remove {label} from the widget?\n\nThis doesn't sign it out of Claude Code.");
    if message(&text, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    let (ctl, id) = with(|s| {
        let a = s.accounts.remove(index);
        (s.ctl, a.id)
    });
    KillTimer(ctl, T_FETCH_BASE + id as usize);
    save_accounts();
    ensure_widget();
    update_tooltip();
}

fn autostart_enabled() -> bool {
    let mut size = 0u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ,
            null_mut(), null_mut(), &mut size) == ERROR_SUCCESS
    }
}

/// The command line "Start with Windows" runs, if it's on.
fn autostart_command() -> Option<String> {
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ,
            null_mut(), null_mut(), &mut size) != ERROR_SUCCESS
        {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        size = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ,
            null_mut(), buf.as_mut_ptr() as *mut _, &mut size) != ERROR_SUCCESS
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

/// If "Start with Windows" is on but points at another exe (an older copy
/// downloaded to a different name or folder), points it at this one, so a
/// reboot doesn't bring the old version back. Dev builds leave it alone so
/// testing doesn't take over the installed copy's autostart.
fn repoint_autostart() {
    if DEV {
        return;
    }
    let Some(cmd) = autostart_command() else { return };
    let Ok(exe) = std::env::current_exe() else { return };
    let current = format!("\"{}\"", exe.display());
    if !cmd.trim().eq_ignore_ascii_case(&current) {
        set_autostart(true);
    }
}

fn set_autostart(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let v = wide(&format!("\"{}\"", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ,
                v.as_ptr() as *const _, (v.len() * 2) as u32);
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}

// ---------- claude-swap ----------

/// Finds claude-swap's `cswap.exe`: on PATH, or in `~\.localin`, where
/// `uv tool install` and `pipx` put it.
fn find_cswap() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Ok(home) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(".local").join("bin"));
    }
    dirs.into_iter().map(|d| d.join("cswap.exe")).find(|p| p.is_file())
}

/// Runs `cswap switch` (rotate to the next account) in the background, then
/// refreshes the widget. JSON mode never stops to ask a question.
fn run_cswap_switch(exe: PathBuf) {
    let ctl = with(|s| {
        if s.cswap_running {
            return None;
        }
        s.cswap_running = true;
        Some(s.ctl as isize)
    });
    let Some(ctl) = ctl else { return };
    std::thread::spawn(move || {
        let r = Box::new(cswap_switch(&exe));
        unsafe { PostMessageW(ctl as HWND, WM_APP_CSWAP, 0, Box::into_raw(r) as LPARAM) };
    });
}

fn cswap_switch(exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const TIMEOUT_SECS: u64 = 60;

    let mut child = Command::new(exe)
        .args(["switch", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not start cswap: {e}"))?;
    // Read the pipes on their own threads so a chatty cswap can't block on a full pipe.
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as _));
    let err = read(child.stderr.take().map(|p| Box::new(p) as _));
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed().as_secs() < TIMEOUT_SECS => {
                std::thread::sleep(std::time::Duration::from_millis(200))
            }
            _ => {
                let _ = child.kill();
                return Err(format!("cswap didn't finish within {TIMEOUT_SECS} seconds."));
            }
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    let json: Option<serde_json::Value> = serde_json::from_str(stdout.trim()).ok();
    if let Some(v) = &json {
        if let Some(m) = v["error"]["message"].as_str() {
            return Err(m.to_string());
        }
        if v["switched"] == serde_json::Value::Bool(false) {
            let reason = v["reason"].as_str().unwrap_or("cswap didn't switch accounts.");
            return Err(reason.to_string());
        }
    }
    if status.success() {
        Ok(())
    } else {
        let detail = [stderr.trim(), stdout.trim()].into_iter().find(|t| !t.is_empty());
        Err(detail.unwrap_or("cswap failed.").chars().take(500).collect())
    }
}

// ---------- updates ----------

/// First check shortly after launch, then once a day.
const UPDATE_FIRST_CHECK_MS: u32 = 15_000;
const UPDATE_EVERY_MS: u32 = 24 * 60 * 60 * 1000;

enum UpdateMsg {
    Checked { manual: bool, r: Result<Option<update::Release>, String> },
    Installed { rel: update::Release, r: Result<(), update::InstallError> },
}

fn post_update(ctl: isize, msg: UpdateMsg) {
    unsafe { PostMessageW(ctl as HWND, WM_APP_UPDATE, 0, Box::into_raw(Box::new(msg)) as LPARAM) };
}

/// Looks for a newer release. `manual` (from the menu) also reports
/// "up to date" and errors; the daily check stays quiet.
fn start_update_check(manual: bool) {
    let ctl = with(|s| {
        if s.update_busy.is_some() {
            return None;
        }
        s.update_busy = Some("Checking for updates…");
        Some(s.ctl as isize)
    });
    let Some(ctl) = ctl else { return };
    std::thread::spawn(move || post_update(ctl, UpdateMsg::Checked { manual, r: update::check() }));
}

fn start_update_install() {
    let job = with(|s| {
        if s.update_busy.is_some() {
            return None;
        }
        let rel = s.update.clone()?;
        s.update_busy = Some("Updating…");
        Some((s.ctl as isize, rel))
    });
    let Some((ctl, rel)) = job else { return };
    std::thread::spawn(move || {
        let r = match std::env::current_exe() {
            Ok(exe) => update::install(&rel, &exe),
            Err(e) => Err(update::InstallError::Other(format!("Can't find the widget's exe: {e}"))),
        };
        post_update(ctl, UpdateMsg::Installed { rel, r });
    });
}

unsafe fn on_update_msg(msg: UpdateMsg) {
    let ctl = with(|s| {
        s.update_busy = None;
        s.ctl
    });
    match msg {
        UpdateMsg::Checked { manual, r } => {
            SetTimer(ctl, T_UPDATE, UPDATE_EVERY_MS, None);
            let current = concat!("v", env!("CARGO_PKG_VERSION"));
            match r {
                Ok(Some(rel)) => {
                    let tag = rel.tag.clone();
                    with(|s| s.update = Some(rel));
                    if manual {
                        let text = format!(
                            "Version {tag} is available (you have {current}).\n\nUpdate now? The widget restarts by itself."
                        );
                        if message(&text, MB_YESNO | MB_ICONINFORMATION) == IDYES {
                            start_update_install();
                        }
                    }
                }
                Ok(None) => {
                    with(|s| s.update = None);
                    if manual {
                        message(&format!("You have the latest version ({current})."), MB_OK | MB_ICONINFORMATION);
                    }
                }
                Err(e) => {
                    if manual {
                        message(&format!("Couldn't check for updates:\n\n{e}"), MB_OK | MB_ICONWARNING);
                    }
                }
            }
        }
        UpdateMsg::Installed { rel, r } => match r {
            Ok(()) => {
                let exe = std::env::current_exe().unwrap_or_default();
                if let Err(e) = std::process::Command::new(&exe).arg(update::UPDATED_ARG).spawn() {
                    message(
                        &format!("{} was installed but couldn't be started:\n\n{e}\n\nStart the widget again by hand.", rel.tag),
                        MB_OK | MB_ICONWARNING,
                    );
                }
                quit();
            }
            Err(update::InstallError::NoAccess) => {
                let folder = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.display().to_string()))
                    .unwrap_or_default();
                message(
                    &format!(
                        "The widget can't update itself in\n{folder}\nbecause that folder needs administrator rights.\n\n\
                         The download page will open so you can replace the exe by hand. Keeping the widget in a folder \
                         of your own, like %LOCALAPPDATA%\\Programs\\ClaudeUsageWidget, lets it update itself."
                    ),
                    MB_OK | MB_ICONINFORMATION,
                );
                open_url(&rel.page);
            }
            Err(update::InstallError::Other(e)) => {
                message(&format!("Updating to {} failed:\n\n{e}", rel.tag), MB_OK | MB_ICONWARNING);
            }
        },
    }
}

unsafe fn quit() {
    let (widget, ctl) = with(|s| (s.widget, s.ctl));
    if !widget.is_null() {
        DestroyWindow(widget);
    }
    DestroyWindow(ctl);
}

fn on_cswap_done(r: Result<(), String>) {
    with(|s| s.cswap_running = false);
    match r {
        // The live login changed: show the new account's numbers now.
        Ok(()) => start_fetch_all(),
        Err(e) => unsafe {
            message(&format!("Switching accounts with claude-swap failed:

{e}"), MB_OK | MB_ICONWARNING);
        },
    }
}

fn open_usage_page() {
    open_url(USAGE_URL);
}

fn open_url(url: &str) {
    unsafe {
        ShellExecuteW(null_mut(), w!("open"), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

/// A small yellow dot next to the item (a native menu can show an icon but not a coloured label).
/// Bright when the option is on, faint when off. Both bitmaps are made once.
unsafe fn set_menu_dot(menu: HMENU, id: usize, on: bool) {
    thread_local! { static DOTS: Cell<[HBITMAP; 2]> = const { Cell::new([null_mut(); 2]) }; }
    let mut dots = DOTS.with(|d| d.get());
    if dots[on as usize].is_null() {
        dots[on as usize] = make_dot(if on { 1.0 } else { 0.35 });
        DOTS.with(|d| d.set(dots));
    }
    let bmp = dots[on as usize];
    if bmp.is_null() {
        return;
    }
    let mii = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        hbmpItem: bmp,
        ..std::mem::zeroed()
    };
    SetMenuItemInfoW(menu, id as u32, 0, &mii);
}

unsafe fn make_dot(opacity: f32) -> HBITMAP {
    const N: i32 = 16;
    let bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: N, biHeight: -N, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB,
            ..std::mem::zeroed()
        },
        ..std::mem::zeroed()
    };
    let mut bits: *mut std::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(null_mut(), &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return null_mut();
    }
    let px = std::slice::from_raw_parts_mut(bits as *mut u32, (N * N) as usize);
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 + 0.5 - N as f32 / 2.0, y as f32 + 0.5 - N as f32 / 2.0);
            let a = (N as f32 / 2.0 - 2.0 - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0) * opacity;
            // Premultiplied ARGB: yellow (255, 200, 0).
            let c = |v: f32| (v * a) as u32;
            px[(y * N + x) as usize] = (c(255.0) << 24) | (c(255.0) << 16) | (c(200.0) << 8);
        }
    }
    bmp
}

/// Menus have no tooltips of their own, so this floats one next to the hovered item.
unsafe fn show_menu_tip(menu: HMENU, text: &str) {
    let ctl = with(|s| s.ctl);
    let mut tip = with(|s| s.menu_tip);
    if tip.is_null() {
        tip = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW, TOOLTIPS_CLASSW, null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT,
            ctl, null_mut(), GetModuleHandleW(null()), null(),
        );
        with(|s| s.menu_tip = tip);
    }
    let mut t = wide(text);
    let ti = TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_TRACK | TTF_ABSOLUTE,
        hwnd: ctl,
        uId: 1,
        lpszText: t.as_mut_ptr(),
        ..std::mem::zeroed()
    };
    let tool = &ti as *const _ as LPARAM;
    SendMessageW(tip, TTM_DELTOOLW, 0, tool);
    SendMessageW(tip, TTM_ADDTOOLW, 0, tool);
    // Beside the item, on the side with room.
    let mut item = std::mem::zeroed::<RECT>();
    for i in 0..GetMenuItemCount(menu) {
        if GetMenuItemID(menu, i) as usize == ID_FAKE_DATA {
            GetMenuItemRect(null_mut(), menu, i as u32, &mut item);
        }
    }
    let size = SendMessageW(tip, TTM_GETBUBBLESIZE, 0, tool) as u32;
    let width = (size & 0xFFFF) as i32;
    let x = if item.right + 4 + width <= GetSystemMetrics(SM_CXSCREEN) { item.right + 4 } else { item.left - 4 - width };
    SendMessageW(tip, TTM_TRACKPOSITION, 0, ((item.top as u32 & 0xFFFF) << 16 | (x as u32 & 0xFFFF)) as LPARAM);
    SendMessageW(tip, TTM_TRACKACTIVATE, 1, tool);
}

unsafe fn hide_menu_tip() {
    let tip = with(|s| s.menu_tip);
    if !tip.is_null() {
        let ti = TTTOOLINFOW {
            cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
            hwnd: with(|s| s.ctl),
            uId: 1,
            ..std::mem::zeroed()
        };
        SendMessageW(tip, TTM_TRACKACTIVATE, 0, &ti as *const _ as LPARAM);
    }
}

unsafe fn show_menu() {
    let ctl = with(|s| s.ctl);
    let menu = CreatePopupMenu();
    // Settings first, then the everyday actions next to Exit, closest to the
    // taskbar where the menu opens.
    let tick = |id: usize| if setting_checked(id) == Some(true) { MF_STRING | MF_CHECKED } else { MF_STRING };
    let sub = CreatePopupMenu();
    for (i, (_, label)) in INTERVALS.iter().enumerate() {
        AppendMenuW(sub, tick(ID_INTERVAL_BASE + i), ID_INTERVAL_BASE + i, wide(label).as_ptr());
    }
    AppendMenuW(menu, MF_POPUP, sub as usize, w!("Update every"));
    AppendMenuW(menu, tick(ID_SHOW_LEFT), ID_SHOW_LEFT, w!("Show remaining instead of used"));
    let custom = CreatePopupMenu();
    let fonts = CreatePopupMenu();
    for (i, (_, label)) in FONT_SIZES.iter().enumerate() {
        AppendMenuW(fonts, tick(ID_FONT_BASE + i), ID_FONT_BASE + i, wide(label).as_ptr());
    }
    AppendMenuW(custom, MF_POPUP, fonts as usize, w!("Font size"));
    let icon = CreatePopupMenu();
    AppendMenuW(icon, tick(ID_HIDE_ICON), ID_HIDE_ICON, w!("Hide icon"));
    AppendMenuW(icon, tick(ID_CLAUDE_ICON), ID_CLAUDE_ICON, w!("Show Claude icon"));
    AppendMenuW(icon, tick(ID_PIXEL_ICON), ID_PIXEL_ICON, w!("Show pixel Claude icon"));
    AppendMenuW(icon, MF_SEPARATOR, 0, null());
    let sizes = CreatePopupMenu();
    for (i, (_, label)) in ICON_SIZES.iter().enumerate() {
        AppendMenuW(sizes, tick(ID_ICON_SIZE_BASE + i), ID_ICON_SIZE_BASE + i, wide(label).as_ptr());
    }
    AppendMenuW(icon, MF_POPUP, sizes as usize, w!("Icon size"));
    AppendMenuW(custom, MF_POPUP, icon as usize, w!("Icon"));
    let rings = CreatePopupMenu();
    AppendMenuW(rings, tick(ID_RINGS), ID_RINGS, w!("Show usage rings"));
    AppendMenuW(rings, MF_SEPARATOR, 0, null());
    AppendMenuW(rings, tick(ID_RING_TEXT), ID_RING_TEXT, w!("Numbers inside the rings"));
    AppendMenuW(rings, tick(ID_RING_COLOR_ONLY), ID_RING_COLOR_ONLY, w!("Warning colors on the rings only"));
    AppendMenuW(rings, tick(ID_RING_SPACE), ID_RING_SPACE, w!("Space around the rings (small taskbars)"));
    let margins = CreatePopupMenu();
    for (i, px) in RING_MARGINS.iter().enumerate() {
        let text = wide(&format!("{px} px"));
        AppendMenuW(margins, tick(ID_RING_MARGIN_BASE + i), ID_RING_MARGIN_BASE + i, text.as_ptr());
    }
    AppendMenuW(rings, MF_POPUP, margins as usize, w!("Number margin"));
    AppendMenuW(custom, MF_POPUP, rings as usize, w!("Usage rings"));
    AppendMenuW(custom, tick(ID_ROLL), ID_ROLL, w!("Roll numbers when they change"));
    AppendMenuW(custom, tick(ID_HIDE_LABELS), ID_HIDE_LABELS, w!("Hide labels"));
    AppendMenuW(custom, tick(ID_HIDE_PERCENT), ID_HIDE_PERCENT, w!("Hide % symbol"));
    AppendMenuW(custom, tick(ID_SOLID_BG), ID_SOLID_BG, w!("Solid background"));
    let resets = CreatePopupMenu();
    AppendMenuW(resets, tick(ID_RESET_HIDE), ID_RESET_HIDE, w!("Hide"));
    AppendMenuW(resets, tick(ID_SHOW_RESETS), ID_SHOW_RESETS, w!("Time (15:00)"));
    AppendMenuW(resets, tick(ID_RESET_COUNTDOWN), ID_RESET_COUNTDOWN, w!("Countdown (in 2h 10m)"));
    AppendMenuW(custom, MF_POPUP, resets as usize, w!("Reset times"));
    let limits = CreatePopupMenu();
    AppendMenuW(limits, tick(ID_HIDE_FIVE), ID_HIDE_FIVE, w!("5-hour"));
    AppendMenuW(limits, tick(ID_HIDE_WEEK), ID_HIDE_WEEK, w!("Weekly"));
    AppendMenuW(limits, tick(ID_HIDE_FABLE), ID_HIDE_FABLE, w!("Fable (weekly)"));
    AppendMenuW(custom, MF_POPUP, limits as usize, w!("Show/hide limits"));
    // On a vertical taskbar the same setting moves the widget to the top.
    let vertical = with(|s| s.rendered.as_ref().is_some_and(|k| k.vertical));
    let side = if vertical { w!("Show on the top side") } else { w!("Show on the left side") };
    AppendMenuW(custom, tick(ID_ON_LEFT), ID_ON_LEFT, side);
    let (moving, placed) = with(|s| (s.moving, s.tray_offset.is_some()));
    AppendMenuW(custom, MF_STRING, ID_MOVE, if moving { w!("Stop moving") } else { w!("Move widget") });
    AppendMenuW(custom, if placed { MF_STRING } else { MF_STRING | MF_GRAYED }, ID_RESET_POS, w!("Reset position"));
    // Only matters with more than one account.
    let n_accounts = with(|s| s.accounts.len());
    let per = CreatePopupMenu();
    for n in 1..=render::MAX_ROWS_PER_COLUMN {
        let text = wide(&n.to_string());
        AppendMenuW(per, tick(ID_PER_COL_BASE + n), ID_PER_COL_BASE + n, text.as_ptr());
    }
    let per_flags = if n_accounts > 1 { MF_POPUP } else { MF_POPUP | MF_GRAYED };
    AppendMenuW(custom, per_flags, per as usize, w!("Accounts per column"));
    AppendMenuW(menu, MF_POPUP, custom as usize, w!("Customize"));
    let accounts = CreatePopupMenu();
    AppendMenuW(accounts, MF_STRING, ID_ADD_ACCOUNT, w!("Add account…"));
    let labels = with(|s| s.accounts.iter().map(|a| a.label.clone()).collect::<Vec<_>>());
    if !labels.is_empty() {
        AppendMenuW(accounts, MF_SEPARATOR, 0, null());
    }
    // Keep at least one account.
    let removable = if labels.len() > 1 { MF_STRING } else { MF_STRING | MF_GRAYED };
    for (i, label) in labels.iter().enumerate() {
        let text = wide(&format!("Remove {}", label.replace('&', "&&")));
        AppendMenuW(accounts, removable, ID_REMOVE_BASE + i, text.as_ptr());
    }
    AppendMenuW(menu, MF_POPUP, accounts as usize, w!("Accounts"));
    AppendMenuW(menu, tick(ID_AUTOSTART), ID_AUTOSTART, w!("Start with Windows"));
    if DEV {
        AppendMenuW(menu, tick(ID_FAKE_DATA), ID_FAKE_DATA, w!("Use fake data (dev only)"));
        set_menu_dot(menu, ID_FAKE_DATA, setting_checked(ID_FAKE_DATA) == Some(true));
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, ID_REFRESH, w!("Refresh now"));
    AppendMenuW(menu, MF_STRING, ID_OPEN, w!("Open usage page"));
    // Only when claude-swap was installed at launch.
    let (cswap, running) = with(|s| (s.cswap.clone(), s.cswap_running));
    if cswap.is_some() {
        let (flags, text) = if running {
            (MF_STRING | MF_GRAYED, w!("Switching account…"))
        } else {
            (MF_STRING, w!("Switch to next account (cswap)"))
        };
        AppendMenuW(menu, flags, ID_CSWAP, text);
    }
    let (busy, new_tag) = with(|s| (s.update_busy, s.update.as_ref().map(|r| r.tag.clone())));
    let update_text = match (busy, &new_tag) {
        (Some(b), _) => b.to_string(),
        (None, Some(tag)) => format!("Update to {tag}"),
        (None, None) => "Check for updates".to_string(),
    };
    let update_flags = if busy.is_some() { MF_STRING | MF_GRAYED } else { MF_STRING };
    AppendMenuW(menu, update_flags, ID_UPDATE, wide(&update_text).as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, ID_EXIT, w!("Exit"));
    refresh_menu(menu);
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(ctl);
    // Settings apply in place and leave the menu open; see `menu_filter`.
    MENU.set(menu);
    let hook = SetWindowsHookExW(WH_MSGFILTER, Some(menu_filter), null_mut(), GetCurrentThreadId());
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
        pt.x, pt.y, 0, ctl, null());
    UnhookWindowsHookEx(hook);
    MENU.set(null_mut());
    PostMessageW(ctl, WM_NULL, 0, 0);
    DestroyMenu(menu);
    // Enter on a setting still closes the menu and lands here.
    if apply_setting(cmd as usize) {
        return;
    }
    match cmd as usize {
        ID_REFRESH => start_fetch_all(),
        ID_MOVE => set_moving(!with(|s| s.moving)),
        ID_RESET_POS => {
            clear_tray_offset();
            ensure_widget();
        }
        ID_ADD_ACCOUNT => add_account(),
        id if (ID_REMOVE_BASE..ID_REMOVE_BASE + labels.len()).contains(&id) => {
            remove_account(id - ID_REMOVE_BASE);
        }
        ID_OPEN => open_usage_page(),
        ID_CSWAP => {
            if let Some(exe) = cswap {
                run_cswap_switch(exe);
            }
        }
        ID_UPDATE => {
            if new_tag.is_some() {
                start_update_install();
            } else {
                start_update_check(true);
            }
        }
        ID_EXIT => quit(),
        _ => {}
    }
}

thread_local! {
    /// The context menu while it is open.
    static MENU: Cell<HMENU> = const { Cell::new(null_mut()) };
}

/// Whether a setting's menu item is ticked, or None for items that are not settings.
fn setting_checked(id: usize) -> Option<bool> {
    if id == ID_AUTOSTART {
        return Some(autostart_enabled());
    }
    with(|s| {
        Some(match id {
            ID_SHOW_LEFT => s.show_left,
            ID_SHOW_RESETS => s.show_resets && !s.reset_countdown,
            ID_RESET_COUNTDOWN => s.show_resets && s.reset_countdown,
            ID_RESET_HIDE => !s.show_resets,
            ID_RINGS => s.rings,
            ID_RING_TEXT => s.ring_text,
            ID_RING_COLOR_ONLY => s.ring_color_only,
            ID_RING_SPACE => s.ring_space,
            ID_ROLL => s.roll,
            ID_HIDE_LABELS => s.hide_labels,
            ID_HIDE_PERCENT => s.hide_percent,
            ID_SOLID_BG => s.solid_bg,
            ID_FAKE_DATA => s.fake_data,
            ID_ON_LEFT => s.on_left && s.tray_offset.is_none(),
            // Ticked limits are shown.
            ID_HIDE_FIVE => !s.hide_five,
            ID_HIDE_WEEK => !s.hide_week,
            ID_HIDE_FABLE => !s.hide_fable,
            ID_HIDE_ICON => s.hide_icon,
            ID_CLAUDE_ICON => !s.hide_icon && !s.pixel_icon,
            ID_PIXEL_ICON => !s.hide_icon && s.pixel_icon,
            id if (ID_PER_COL_BASE + 1..=ID_PER_COL_BASE + render::MAX_ROWS_PER_COLUMN).contains(&id) => {
                s.rows_per_col as usize == id - ID_PER_COL_BASE
            }
            id if (ID_RING_MARGIN_BASE..ID_RING_MARGIN_BASE + RING_MARGINS.len()).contains(&id) => {
                s.ring_margin == RING_MARGINS[id - ID_RING_MARGIN_BASE]
            }
            id if (ID_FONT_BASE..ID_FONT_BASE + FONT_SIZES.len()).contains(&id) => {
                s.font_size == FONT_SIZES[id - ID_FONT_BASE].0
            }
            id if (ID_ICON_SIZE_BASE..ID_ICON_SIZE_BASE + ICON_SIZES.len()).contains(&id) => {
                s.icon_size == ICON_SIZES[id - ID_ICON_SIZE_BASE].0
            }
            id if (ID_INTERVAL_BASE..ID_INTERVAL_BASE + INTERVALS.len()).contains(&id) => {
                s.interval == INTERVALS[id - ID_INTERVAL_BASE].0
            }
            _ => return None,
        })
    })
}

/// Applies a setting picked in the menu. Returns false for other items.
fn apply_setting(id: usize) -> bool {
    match id {
        ID_AUTOSTART => set_autostart(!autostart_enabled()),
        ID_SHOW_LEFT => {
            let on = with(|s| {
                s.show_left = !s.show_left;
                s.show_left
            });
            write_setting("ShowRemaining", on as u32);
            ensure_widget();
        }
        id @ (ID_SHOW_RESETS | ID_RESET_COUNTDOWN | ID_RESET_HIDE) => {
            let (show, countdown) = (id != ID_RESET_HIDE, id == ID_RESET_COUNTDOWN);
            with(|s| {
                s.show_resets = show;
                // Hiding keeps the chosen style for when they are shown again.
                if show {
                    s.reset_countdown = countdown;
                }
            });
            write_setting("ShowResetTimes", show as u32);
            if show {
                write_setting("ResetCountdown", countdown as u32);
            }
            ensure_widget();
        }
        ID_RINGS => {
            let on = with(|s| {
                s.rings = !s.rings;
                s.rings
            });
            write_setting("Rings", on as u32);
            ensure_widget();
        }
        ID_RING_SPACE => {
            let on = with(|s| {
                s.ring_space = !s.ring_space;
                s.ring_space
            });
            write_setting("RingSpace", on as u32);
            ensure_widget();
        }
        ID_RING_COLOR_ONLY => {
            let on = with(|s| {
                s.ring_color_only = !s.ring_color_only;
                s.ring_color_only
            });
            write_setting("RingColorOnly", on as u32);
            ensure_widget();
        }
        ID_RING_TEXT => {
            let on = with(|s| {
                s.ring_text = !s.ring_text;
                s.ring_text
            });
            write_setting("RingText", on as u32);
            ensure_widget();
        }
        ID_ROLL => {
            let on = with(|s| {
                s.roll = !s.roll;
                s.roll
            });
            write_setting("RollNumbers", on as u32);
        }
        ID_HIDE_FIVE => {
            let on = with(|s| {
                s.hide_five = !s.hide_five;
                s.hide_five
            });
            write_setting("HideFiveHour", on as u32);
            ensure_widget();
        }
        ID_HIDE_WEEK => {
            let on = with(|s| {
                s.hide_week = !s.hide_week;
                s.hide_week
            });
            write_setting("HideWeekly", on as u32);
            ensure_widget();
        }
        ID_HIDE_FABLE => {
            let on = with(|s| {
                s.hide_fable = !s.hide_fable;
                s.hide_fable
            });
            write_setting("HideFable", on as u32);
            ensure_widget();
        }
        ID_ON_LEFT => {
            // Picking a side drops the place the user dragged the widget to.
            clear_tray_offset();
            let on = with(|s| {
                s.on_left = !s.on_left;
                s.on_left
            });
            write_setting("OnLeft", on as u32);
            ensure_widget();
        }
        ID_HIDE_LABELS => {
            let on = with(|s| {
                s.hide_labels = !s.hide_labels;
                s.hide_labels
            });
            write_setting("HideLabels", on as u32);
            ensure_widget();
        }
        ID_FAKE_DATA if DEV => {
            let on = with(|s| {
                s.fake_data = !s.fake_data;
                s.fake_data
            });
            write_setting("FakeData", on as u32);
            // Switch sources right away instead of at the next timer.
            start_fetch_all();
        }
        ID_SOLID_BG => {
            let on = with(|s| {
                s.solid_bg = !s.solid_bg;
                s.taskbar_bg = None;
                s.solid_bg
            });
            write_setting("SolidBackground", on as u32);
            color_changed();
            unsafe { read_color() };
            ensure_widget();
        }
        ID_HIDE_PERCENT => {
            let on = with(|s| {
                s.hide_percent = !s.hide_percent;
                s.hide_percent
            });
            write_setting("HidePercent", on as u32);
            ensure_widget();
        }
        id @ (ID_HIDE_ICON | ID_CLAUDE_ICON | ID_PIXEL_ICON) => {
            let (hide, pixel) = (id == ID_HIDE_ICON, id == ID_PIXEL_ICON);
            with(|s| {
                s.hide_icon = hide;
                // Hiding keeps the chosen mark for when it is shown again.
                if !hide {
                    s.pixel_icon = pixel;
                }
            });
            write_setting("HideIcon", hide as u32);
            if !hide {
                write_setting("PixelIcon", pixel as u32);
            }
            ensure_widget();
        }
        id if (ID_PER_COL_BASE + 1..=ID_PER_COL_BASE + render::MAX_ROWS_PER_COLUMN).contains(&id) => {
            let n = (id - ID_PER_COL_BASE) as u32;
            with(|s| s.rows_per_col = n);
            write_setting("AccountsPerColumn", n);
            ensure_widget();
            update_tooltip();
        }
        id if (ID_RING_MARGIN_BASE..ID_RING_MARGIN_BASE + RING_MARGINS.len()).contains(&id) => {
            let px = RING_MARGINS[id - ID_RING_MARGIN_BASE];
            with(|s| s.ring_margin = px);
            write_setting("RingMargin", px);
            ensure_widget();
        }
        id if (ID_ICON_SIZE_BASE..ID_ICON_SIZE_BASE + ICON_SIZES.len()).contains(&id) => {
            let px = ICON_SIZES[id - ID_ICON_SIZE_BASE].0;
            with(|s| s.icon_size = px);
            write_setting("IconSize", px);
            ensure_widget();
        }
        id if (ID_FONT_BASE..ID_FONT_BASE + FONT_SIZES.len()).contains(&id) => {
            let px = FONT_SIZES[id - ID_FONT_BASE].0;
            with(|s| s.font_size = px);
            write_setting("FontSize", px);
            ensure_widget();
        }
        id if (ID_INTERVAL_BASE..ID_INTERVAL_BASE + INTERVALS.len()).contains(&id) => {
            set_interval(INTERVALS[id - ID_INTERVAL_BASE].0);
        }
        _ => return false,
    }
    true
}

/// Brings the ticks up to date, and greys out the ring options without rings.
unsafe fn refresh_menu(menu: HMENU) {
    for i in 0..GetMenuItemCount(menu) {
        let sub = GetSubMenu(menu, i);
        if !sub.is_null() {
            refresh_menu(sub);
            continue;
        }
        let id = GetMenuItemID(menu, i) as usize;
        if let Some(on) = setting_checked(id) {
            CheckMenuItem(menu, i as u32, MF_BYPOSITION | if on { MF_CHECKED } else { MF_UNCHECKED });
            if id == ID_FAKE_DATA {
                set_menu_dot(menu, id, on);
            }
        }
        if (ID_RING_MARGIN_BASE..ID_RING_MARGIN_BASE + RING_MARGINS.len()).contains(&id) {
            let on = with(|s| s.rings && s.ring_text);
            EnableMenuItem(menu, i as u32, MF_BYPOSITION | if on { MF_ENABLED } else { MF_GRAYED });
        }
        if id == ID_RESET_POS {
            let on = with(|s| s.tray_offset.is_some());
            EnableMenuItem(menu, i as u32, MF_BYPOSITION | if on { MF_ENABLED } else { MF_GRAYED });
        }
        if id == ID_RING_TEXT || id == ID_RING_COLOR_ONLY || id == ID_RING_SPACE {
            // Space around the rings only applies with the numbers inside them.
            let on = with(|s| s.rings && (id != ID_RING_SPACE || s.ring_text));
            EnableMenuItem(menu, i as u32, MF_BYPOSITION | if on { MF_ENABLED } else { MF_GRAYED });
        }
    }
}

/// Runs inside the menu's loop. A click on a setting applies it and updates
/// the open menu instead of closing it; any other click goes on as usual.
unsafe extern "system" fn menu_filter(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let m = &*(lp as *const MSG);
    let up = matches!(m.message, WM_LBUTTONUP | WM_RBUTTONUP);
    let dbl = matches!(m.message, WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK);
    if code == MSGF_MENU as i32 && (up || dbl) {
        let hwnd = WindowFromPoint(m.pt);
        let mut class = [0u16; 8];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        // Open menus are windows of class "#32768".
        if String::from_utf16_lossy(&class[..n]) == "#32768" {
            let menu = SendMessageW(hwnd, MN_GETHMENU, 0, 0) as HMENU;
            let i = MenuItemFromPoint(null_mut(), menu, m.pt);
            let usable = i >= 0 && GetMenuState(menu, i as u32, MF_BYPOSITION) & (MF_GRAYED | MF_DISABLED) == 0;
            let id = if usable { GetMenuItemID(menu, i) as usize } else { 0 };
            if dbl && setting_checked(id).is_some() {
                // A quick second click arrives as a double-click, which the menu
                // takes as a choice and closes; its button-up toggles again.
                return 1;
            }
            if up && apply_setting(id) {
                refresh_menu(MENU.get());
                EnumThreadWindows(GetCurrentThreadId(), Some(repaint_menu), 0);
                return 1;
            }
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

unsafe extern "system" fn repaint_menu(hwnd: HWND, _: LPARAM) -> BOOL {
    InvalidateRect(hwnd, null(), 1);
    1
}

// ---------- window procs ----------

unsafe extern "system" fn ctl_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tb_msg = with(|s| s.taskbar_created_msg);
    match msg {
        WM_TIMER => {
            match wp {
                T_LAYOUT => ensure_widget(),
                T_ROLL => {
                    let rolling = with(|s| {
                        for a in &mut s.accounts {
                            a.prev = a.prev.filter(|(_, at)| at.elapsed().as_secs_f32() < ROLL_SECS);
                        }
                        s.accounts.iter().any(|a| a.prev.is_some())
                    });
                    if !rolling {
                        KillTimer(hwnd, T_ROLL);
                    }
                    ensure_widget(); // the next frame, or the settled numbers
                }
                T_UPDATE => {
                    KillTimer(hwnd, T_UPDATE);
                    start_update_check(false);
                }
                T_COLOR => read_color(),
                T_TICK => {
                    update_tooltip();
                    // A window just reset: fetch now instead of waiting.
                    // Not while the last fetch failed: that would retry every
                    // 30 seconds and skip the backoff set in on_result.
                    let reset_passed: Vec<u32> = with(|s| {
                        s.accounts
                            .iter()
                            .filter(|a| {
                                if a.error.is_some() {
                                    return false;
                                }
                                let u = a.usage.unwrap_or_default();
                                [u.five_hour, u.weekly, u.fable].iter().flatten().any(|l| {
                                    l.resets_at
                                        .is_some_and(|t| t < now() && a.last_ok.is_some_and(|ok| ok < t))
                                })
                            })
                            .map(|a| a.id)
                            .collect()
                    });
                    for id in reset_passed {
                        start_fetch(id);
                    }
                }
                id if id >= T_FETCH_BASE => start_fetch((id - T_FETCH_BASE) as u32),
                _ => {}
            }
            0
        }
        WM_MENUSELECT if DEV => {
            let id = (wp & 0xFFFF) as usize;
            let flags = ((wp >> 16) & 0xFFFF) as u32;
            if id == ID_FAKE_DATA && flags & MF_POPUP == 0 && flags != 0xFFFF {
                show_menu_tip(lp as HMENU, "Prevents rate limits in dev");
            } else {
                hide_menu_tip();
            }
            0
        }
        WM_APP_UPDATE => {
            let m = Box::from_raw(lp as *mut UpdateMsg);
            on_update_msg(*m);
            0
        }
        WM_APP_CSWAP => {
            let r = Box::from_raw(lp as *mut Result<(), String>);
            on_cswap_done(*r);
            0
        }
        WM_APP_RESULT => {
            let r = Box::from_raw(lp as *mut FetchResult);
            on_result(*r);
            0
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            let dark = system_dark();
            with(|s| {
                // The old theme's color would make the new text hard to read.
                if s.dark != dark {
                    s.taskbar_bg = None;
                }
                s.dark = dark;
            });
            color_changed();
            ensure_widget();
            0
        }
        // The accent color, or the screens, changed.
        WM_DWMCOLORIZATIONCOLORCHANGED | WM_DISPLAYCHANGE => {
            color_changed();
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_POWERBROADCAST => {
            if wp as u32 == PBT_APMRESUMEAUTOMATIC {
                // Soon, once the network is back, but not before a rate-limit wait ends.
                for (id, left) in with(|s| s.accounts.iter().map(|a| (a.id, a.limit_left())).collect::<Vec<_>>()) {
                    SetTimer(hwnd, T_FETCH_BASE + id as usize, left.max(5) * 1000, None);
                }
            }
            1
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ if msg == tb_msg && msg != 0 => {
            // Explorer restarted: our old widget died with the old taskbar.
            with(|s| s.widget = null_mut());
            ensure_widget();
            color_changed();
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            if !with(|s| std::mem::replace(&mut s.hover, true)) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
                ensure_widget();
            }
            if with(|s| s.drag.is_some()) {
                drag_to_pointer();
            }
            0
        }
        WM_MOUSELEAVE => {
            with(|s| s.hover = false);
            ensure_widget();
            0
        }
        WM_SETCURSOR if with(|s| s.moving) => {
            let vertical = with(|s| s.rendered.as_ref().is_some_and(|k| k.vertical));
            SetCursor(LoadCursorW(null_mut(), if vertical { IDC_SIZENS } else { IDC_SIZEWE }));
            1
        }
        WM_LBUTTONDOWN => {
            let moving = with(|s| {
                s.pressed = !s.moving;
                s.moving
            });
            if moving {
                begin_drag(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            // Letting go after a cancelled drag is not a click.
            let clicked = with(|s| std::mem::take(&mut s.pressed));
            if with(|s| s.drag.is_some()) {
                drag_to_pointer();
                end_drag(true);
                ReleaseCapture();
            } else if clicked {
                open_usage_page();
            }
            0
        }
        // Something else took the mouse, or a right click cancelled the drag.
        WM_CAPTURECHANGED => {
            end_drag(false);
            0
        }
        WM_RBUTTONUP => {
            if with(|s| s.drag.is_some()) {
                ReleaseCapture();
            } else {
                show_menu();
            }
            0
        }
        WM_DESTROY => {
            with(|s| {
                if s.widget == hwnd {
                    s.widget = null_mut();
                    s.tip = null_mut();
                    // Explorer closed mid-drag: keep the saved place.
                    if let Some(d) = s.drag.take() {
                        s.tray_offset = d.before;
                        s.moving = false;
                    }
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> Account {
        Account::new(0, PathBuf::from("none"))
    }

    #[test]
    fn placing() {
        // Next to the tray, at the left end, and dragged 100 px (at 100%) from the tray.
        assert_eq!(place(1000, 200, 1.0, false, None), 798);
        assert_eq!(place(1000, 200, 1.0, true, None), 2);
        assert_eq!(place(1000, 200, 1.5, true, Some(100)), 650);
        // Never past the bar's start, even when the widget grows or the tray widens.
        assert_eq!(place(1000, 200, 1.0, false, Some(900)), 0);
        assert_eq!(place(150, 200, 1.0, false, None), 0);
    }

    #[test]
    fn dragging() {
        assert_eq!(offset_at(700, 1000, 200, 1.0), 100);
        assert_eq!(offset_at(-50, 1000, 200, 1.0), 800);
        assert_eq!(offset_at(950, 1000, 200, 1.0), 0);
        // The saved distance puts the widget back within a pixel at any scale.
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for start in 0..800 {
                let back = place(1000, 200, scale, false, Some(offset_at(start, 1000, 200, scale)));
                assert!((back - start).abs() <= 1, "{scale} {start} {back}");
            }
        }
    }

    #[test]
    fn backoff() {
        let waits = |interval| (1..=6).map(|n| backoff_secs(interval, n, None) / 60).collect::<Vec<_>>();
        assert_eq!(waits(120), [4, 8, 16, 32, 60, 60]);
        assert_eq!(waits(600), [20, 40, 60, 60, 60, 60]);
        assert_eq!(waits(1800), [60; 6]);
        assert_eq!(backoff_secs(1800, u32::MAX, None), MAX_BACKOFF);
        // Retry-After is a minimum, and a huge one can't overflow the timer.
        assert_eq!(backoff_secs(120, 1, Some(0)), 240);
        assert_eq!(backoff_secs(120, 1, Some(5400)), 5400);
        assert_eq!(backoff_secs(120, 1, Some(u64::MAX)), MAX_RETRY_AFTER);
        assert!(MAX_RETRY_AFTER.checked_mul(1000).is_some_and(|ms| ms <= i32::MAX as u32));
    }

    #[test]
    fn limit_left() {
        let mut a = account();
        assert_eq!(a.limit_left(), 0);
        a.limited_until = Some(now() - 10);
        assert_eq!(a.limit_left(), 0);
        a.limited_until = Some(now() + 100);
        assert!((99..=100).contains(&a.limit_left()));
    }

    /// Feeds results through `on_result`, as the fetch thread does.
    #[test]
    fn rate_limit_sequence() {
        with(|s| s.accounts.push(account()));
        let send = |r| {
            on_result(FetchResult { id: 0, label: String::new(), r });
            with(|s| (s.accounts[0].rate_limited, s.accounts[0].limit_left()))
        };
        let near = |(n, left): (u32, u32), want: (u32, u32)| {
            assert!(n == want.0 && left <= want.1 && left + 2 >= want.1, "{n} {left}, wanted {want:?}")
        };
        let expire = || with(|s| s.accounts[0].limited_until = Some(now()));
        near(send(Err(api::FetchError::RateLimited(None))), (1, 240));
        assert!(with(|s| s.accounts[0].error.clone()).unwrap().starts_with("Rate limited, retrying at "));
        // Again during the wait (Refresh now): no growth.
        near(send(Err(api::FetchError::RateLimited(None))), (1, 240));
        // Another error keeps both the count and the wait.
        near(send(Err(api::FetchError::Busy)), (1, 240));
        expire();
        near(send(Err(api::FetchError::Other("offline".into()))), (1, 0));
        near(send(Err(api::FetchError::RateLimited(Some(900)))), (2, 900));
        near(send(Ok(api::Usage::default())), (0, 0));
        assert!(with(|s| s.accounts[0].error.is_none()));
    }

    #[test]
    fn outdated() {
        let mut a = account();
        a.fetching = true;
        assert!(!a.is_outdated(120)); // still loading
        a.fetching = false;
        a.error = Some(String::new());
        assert!(a.is_outdated(120)); // never loaded
        a.last_ok = Some(now() - 150);
        assert!(!a.is_outdated(120));
        a.last_ok = Some(now() - 200);
        assert!(a.is_outdated(120));
        a.fetching = true; // retrying: the triangle stays
        assert!(a.is_outdated(120));
        assert!(!a.is_outdated(1800)); // still fresh for a 30-minute interval
    }
}
