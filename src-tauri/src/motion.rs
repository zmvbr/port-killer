//! Native open, close, minimize and maximize animations for the frameless window.
//!
//! Windows only animates windows that have `WS_CAPTION`, and Tauri removes it when
//! decorations are off. The client area still covers the caption, so it is never seen.

use std::ffi::c_void;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, STYLESTRUCT, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_STYLECHANGING, WS_CAPTION,
};

/// Call from the thread that owns the window.
pub fn enable(hwnd: *mut c_void) {
    // SAFETY: `hwnd` is a live window owned by this thread, and the callback is static.
    unsafe {
        SetWindowSubclass(hwnd, Some(keep_caption), 1, 0);
        // The callback adds the style to this and every later style change.
        SetWindowLongPtrW(hwnd, GWL_STYLE, GetWindowLongPtrW(hwnd, GWL_STYLE));
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
    }
}

unsafe extern "system" fn keep_caption(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let result = DefSubclassProc(hwnd, message, wparam, lparam);
    if message == WM_STYLECHANGING && wparam as i32 == GWL_STYLE as i32 {
        // SAFETY: for this message lparam points to a writable STYLESTRUCT.
        (*(lparam as *mut STYLESTRUCT)).styleNew |= WS_CAPTION as u32;
    }
    result
}
