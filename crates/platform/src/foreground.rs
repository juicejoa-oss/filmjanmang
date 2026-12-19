//! Whether the foreground window belongs to this process (Windows).
//!
//! The editor's Muse web page is a child window: while the user
//! types in it, the editor window itself reports unfocused, which
//! must not read as "the user is looking at another app". The
//! foreground window's process is the truth.

/// True when the foreground window is one of this process's windows
/// (the editor, or a child view inside it such as the web page).
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn foreground_is_this_process() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: both calls only read window state; the pid out-pointer
    // is a live local, and a null foreground window is handled.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == std::process::id()
    }
}

#[cfg(not(target_os = "windows"))]
pub fn foreground_is_this_process() -> bool {
    false
}
