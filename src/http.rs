//! Minimal HTTPS client on top of WinHTTP (ships with Windows, no TLS crate needed).

use std::ffi::c_void;
use std::ptr::null;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::System::Time::SystemTimeToFileTime;

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
    /// Seconds from the `Retry-After` header, if there was one.
    pub retry_after: Option<u64>,
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn check(h: *mut c_void, what: &str) -> Result<Handle, String> {
    if h.is_null() {
        Err(format!("{what} failed ({})", last_error()))
    } else {
        Ok(Handle(h))
    }
}

fn last_error() -> u32 {
    unsafe { windows_sys::Win32::Foundation::GetLastError() }
}

/// Reads `Retry-After`: either a number of seconds or an HTTP date.
unsafe fn retry_after(req: *mut c_void) -> Option<u64> {
    let mut buf = [0u16; 64];
    let mut size = std::mem::size_of_val(&buf) as u32;
    if WinHttpQueryHeaders(
        req,
        WINHTTP_QUERY_RETRY_AFTER,
        null(),
        buf.as_mut_ptr() as *mut c_void,
        &mut size,
        std::ptr::null_mut(),
    ) == 0
    {
        return None;
    }
    let text = String::from_utf16_lossy(&buf[..size as usize / 2]);
    if let Ok(secs) = text.trim().parse() {
        return Some(secs);
    }
    let mut st = std::mem::zeroed();
    let mut ft = std::mem::zeroed::<FILETIME>();
    if WinHttpTimeToSystemTime(wide(text.trim()).as_ptr(), &mut st) == 0 || SystemTimeToFileTime(&st, &mut ft) == 0 {
        return None;
    }
    let at = ((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) / 10_000_000;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() + 11_644_473_600;
    Some(at.saturating_sub(now))
}

/// `headers` are CRLF-separated "Name: value" lines.
pub fn request(
    method: &str,
    host: &str,
    path: &str,
    headers: &str,
    body: Option<&[u8]>,
) -> Result<Response, String> {
    unsafe {
        let session = check(
            WinHttpOpen(
                wide("claude-usage-widget/1.0").as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ),
            "WinHttpOpen",
        )?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000);
        let conn = check(
            WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0),
            "connect",
        )?;
        let req = check(
            WinHttpOpenRequest(
                conn.0,
                wide(method).as_ptr(),
                wide(path).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ),
            "open request",
        )?;
        let hdrs = wide(headers);
        let (bptr, blen) = match body {
            Some(b) => (b.as_ptr() as *const c_void, b.len() as u32),
            None => (null(), 0),
        };
        if WinHttpSendRequest(req.0, hdrs.as_ptr(), u32::MAX, bptr, blen, blen, 0) == 0 {
            return Err(format!("network error ({})", last_error()));
        }
        if WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0 {
            return Err(format!("network error ({})", last_error()));
        }
        let mut status: u32 = 0;
        let mut size = 4u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            &mut status as *mut u32 as *mut c_void,
            &mut size,
            std::ptr::null_mut(),
        );
        let retry_after = retry_after(req.0);
        let mut out = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(format!("read error ({})", last_error()));
            }
            if avail == 0 {
                break;
            }
            let start = out.len();
            out.resize(start + avail as usize, 0);
            let mut read = 0u32;
            if WinHttpReadData(req.0, out[start..].as_mut_ptr() as *mut c_void, avail, &mut read) == 0 {
                return Err(format!("read error ({})", last_error()));
            }
            out.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }
        Ok(Response { status, body: out, retry_after })
    }
}
