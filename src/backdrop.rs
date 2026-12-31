//! Reads the taskbar's background color off the screen, for "Solid background".
//! Windows has no way to ask for it: it mixes the theme, accent color and wallpaper.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{GENERIC_READ, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub type Rgb = [u8; 3];

/// Samples are this far apart, and reach this far from the widget on each side.
const STEP: i32 = 6;
const REACH: i32 = 72;
/// Fewest samples that make a reading.
const MIN_SAMPLES: usize = 4;
/// Largest difference per channel between colors that count as the same background.
const SAME_BG: u8 = 8;

#[derive(Debug, PartialEq)]
pub enum Reading {
    Color(Rgb),
    /// The taskbar is hidden, or a window is in front of it or tinting it from behind.
    /// No pixels were read.
    Covered,
    /// The samples don't agree on a color.
    Unclear,
}

pub fn near(a: Rgb, b: Rgb, by: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= by)
}

/// Where to sample along a bar of length `len`, on both sides of a widget at `start..end`.
/// Never inside the widget, which would read its own pixels back.
fn spots(start: i32, end: i32, len: i32) -> Vec<i32> {
    let steps = || (1..=REACH / STEP).map(|i| i * STEP);
    steps()
        .map(|d| start - d)
        .chain(steps().map(|d| end - 1 + d))
        .filter(|p| (0..len).contains(p))
        .collect()
}

/// The color most samples share, or None. The middle value of each channel ignores a few
/// samples that hit something else.
fn common(px: &[Rgb]) -> Option<Rgb> {
    if px.len() < MIN_SAMPLES {
        return None;
    }
    let mid = std::array::from_fn(|i| {
        let mut v: Vec<u8> = px.iter().map(|p| p[i]).collect();
        v.sort_unstable();
        v[v.len() / 2]
    });
    let agree = px.iter().filter(|p| near(**p, mid, SAME_BG)).count();
    (agree * 3 >= px.len() * 2).then_some(mid)
}

/// Reads the color next to a widget at `start..end` along the bar. The samples lie `edge`
/// pixels in from the bar's edge, which app buttons leave clear. `tinted_ok` also accepts
/// a bar with a window behind it: better than no color at all.
pub unsafe fn read(
    taskbar: HWND, bar: RECT, vertical: bool, start: i32, end: i32, edge: i32, tinted_ok: bool,
) -> Reading {
    // An auto-hidden taskbar slides off its monitor.
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let r = mi_rect(taskbar, &mut mi);
    if r.is_none_or(|m| bar.left < m.left || bar.top < m.top || bar.right > m.right || bar.bottom > m.bottom) {
        return Reading::Covered;
    }
    // The lock screen and UAC prompts are on a desktop this can't open.
    let desk = OpenInputDesktop(0, 0, GENERIC_READ);
    if desk.is_null() {
        return Reading::Covered;
    }
    CloseDesktop(desk);

    let len = if vertical { bar.bottom - bar.top } else { bar.right - bar.left };
    let at = |p: i32| if vertical { (bar.left + edge, bar.top + p) } else { (bar.left + p, bar.top + edge) };
    let mut spots = spots(start, end, len);
    spots.retain(|&p| {
        let (x, y) = at(p);
        GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) == taskbar
    });
    if spots.len() < MIN_SAMPLES {
        return Reading::Covered;
    }
    let (first, last) = (*spots.iter().min().unwrap(), *spots.iter().max().unwrap());
    // The part of the bar around the samples, along its middle.
    let (a, b) = (at(first), at(last));
    let area = if vertical {
        let x = (bar.left + bar.right) / 2;
        RECT { left: x, top: a.1, right: x + 1, bottom: b.1 + 1 }
    } else {
        let y = (bar.top + bar.bottom) / 2;
        RECT { left: a.0, top: y, right: b.0 + 1, bottom: y + 1 }
    };
    if !tinted_ok && window_behind(taskbar, area) {
        return Reading::Covered;
    }
    let Some(line) = copy_line(at(first), last - first + 1, vertical) else { return Reading::Covered };
    let px: Vec<Rgb> = spots.iter().map(|p| line[(p - first) as usize]).collect();
    common(&px).map_or(Reading::Unclear, Reading::Color)
}

/// Whether a window lies behind the taskbar in `area`. The taskbar is see-through, so it
/// takes on that window's color until it goes away. Maximized windows overhang the bar's
/// edge by a few invisible pixels, so `area` has to be further in.
unsafe fn window_behind(taskbar: HWND, area: RECT) -> bool {
    let mut w = GetWindow(taskbar, GW_HWNDNEXT);
    while !w.is_null() {
        let mut r: RECT = std::mem::zeroed();
        if IsWindowVisible(w) != 0
            && IsIconic(w) == 0
            && GetWindowRect(w, &mut r) != 0
            && r.left < area.right && r.right > area.left && r.top < area.bottom && r.bottom > area.top
            && !overlay(w)
            && !cloaked(w)
            && !is_desktop(w)
        {
            return true;
        }
        w = GetWindow(w, GW_HWNDNEXT);
    }
    false
}

/// Invisible or see-through layers over the whole screen, like NVIDIA's, always there.
unsafe fn overlay(w: HWND) -> bool {
    let ex = GetWindowLongW(w, GWL_EXSTYLE) as u32;
    let (mut key, mut alpha, mut flags) = (0, 0, 0);
    ex & WS_EX_TRANSPARENT != 0
        || ex & WS_EX_LAYERED != 0
            && (GetLayeredWindowAttributes(w, &mut key, &mut alpha, &mut flags) == 0
                || flags != LWA_ALPHA
                || alpha < 255)
}

/// Windows keeps some windows "visible" but not shown, like those on other virtual desktops.
unsafe fn cloaked(w: HWND) -> bool {
    let mut v = 0u32;
    DwmGetWindowAttribute(w, DWMWA_CLOAKED as u32, &mut v as *mut u32 as *mut _, 4) == 0 && v != 0
}

unsafe fn is_desktop(w: HWND) -> bool {
    let mut name = [0u16; 16];
    let n = GetClassNameW(w, name.as_mut_ptr(), name.len() as i32).max(0) as usize;
    matches!(String::from_utf16_lossy(&name[..n]).as_str(), "Progman" | "WorkerW")
}

unsafe fn mi_rect(taskbar: HWND, mi: &mut MONITORINFO) -> Option<RECT> {
    let m = MonitorFromWindow(taskbar, MONITOR_DEFAULTTONEAREST);
    (GetMonitorInfoW(m, mi) != 0).then_some(mi.rcMonitor)
}

/// Copies a line of `n` screen pixels in one go: every read of the screen is slow.
unsafe fn copy_line(from: (i32, i32), n: i32, vertical: bool) -> Option<Vec<Rgb>> {
    let (w, h) = if vertical { (1, n) } else { (n, 1) };
    let screen = GetDC(null_mut());
    if screen.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(screen);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        },
        ..std::mem::zeroed()
    };
    let mut bits = null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let mut out = None;
    if !bmp.is_null() {
        let old = SelectObject(dc, bmp);
        if BitBlt(dc, 0, 0, w, h, screen, from.0, from.1, SRCCOPY) != 0 {
            GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const [u8; 4], n as usize);
            out = Some(px.iter().map(|p| [p[2], p[1], p[0]]).collect());
        }
        SelectObject(dc, old);
        DeleteObject(bmp);
    }
    DeleteDC(dc);
    ReleaseDC(null_mut(), screen);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_spots() {
        // Both sides, never inside the widget, never off the bar.
        for (start, end) in [(0, 130), (2, 132), (30, 160), (900, 1030), (1788, 1918), (1790, 1920)] {
            let s = spots(start, end, 1920);
            assert!(s.len() >= 12, "{start}");
            assert!(s.iter().all(|&p| (0..1920).contains(&p) && !(start..end).contains(&p)), "{start}");
        }
        assert_eq!(spots(900, 1030, 1920).len(), 24);
        assert!(spots(0, 100, 100).is_empty());
    }

    #[test]
    fn common_color() {
        let bar = [230, 234, 251];
        assert_eq!(common(&[bar; 24]), Some(bar));
        // A gentle tint is one background; a few stray pixels are ignored.
        let tint: Vec<Rgb> = (0..24).map(|i| [226 + i / 4, 230 + i / 4, 250]).collect();
        assert!(near(common(&tint).unwrap(), [229, 233, 250], 1));
        let mut icons = [bar; 24];
        icons[..6].fill([217, 119, 87]);
        assert_eq!(common(&icons), Some(bar));
        // Half and half, or too few, is no reading.
        icons[..12].fill([20, 20, 20]);
        assert_eq!(common(&icons), None);
        assert_eq!(common(&[bar; 3]), None);
        let noise: Vec<Rgb> = (0..24).map(|i| [i * 10, 255 - i * 10, i * 5]).collect();
        assert_eq!(common(&noise), None);
    }

    #[test]
    fn nearness() {
        assert!(near([10, 10, 10], [12, 8, 10], 2));
        assert!(!near([10, 10, 10], [13, 10, 10], 2));
    }
}
