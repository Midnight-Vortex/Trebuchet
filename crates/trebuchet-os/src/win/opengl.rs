#![allow(unsafe_code)]
//! Window startup probes for the desktop and OpenGL of this session.

use crate::graphics::WorkArea;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetDC, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, ReleaseDC};
use windows_sys::Win32::Graphics::OpenGL::{
    ChoosePixelFormat, GL_RENDERER, GL_VENDOR, GL_VERSION, HGLRC, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE,
    PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR, SetPixelFormat, glGetString, wglCreateContext,
    wglDeleteContext, wglMakeCurrent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SPI_GETWORKAREA, SystemParametersInfoW, WS_POPUP,
};

// The windows-sys binding requires the optional Shell_Common feature.
#[link(name = "shcore")]
unsafe extern "system" {
    fn GetScaleFactorForMonitor(monitor: HMONITOR, percent: *mut i32) -> i32;
}

/// SPI_GETWORKAREA returns physical pixels even before winit enables DPI awareness.
pub(crate) fn work_area() -> Option<WorkArea> {
    let mut rect = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT. The primary monitor contains (0, 0).
    let monitor = unsafe {
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut rect).cast(), 0) == 0 {
            return None;
        }
        MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
    };
    let mut percent = 0;
    // SAFETY: the monitor handle is non-null and the output is a writable DEVICE_SCALE_FACTOR.
    if monitor.is_null() || unsafe { GetScaleFactorForMonitor(monitor, &mut percent) } < 0 {
        return None;
    }
    logical_area(rect, percent)
}

fn logical_area(rect: RECT, percent: i32) -> Option<WorkArea> {
    if percent <= 0 || rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }
    let points = |px: i32| px as f32 * 100.0 / percent as f32;
    Some(WorkArea {
        origin: [points(rect.left), points(rect.top)],
        size: [points(rect.right - rect.left).floor(), points(rect.bottom - rect.top).floor()],
    })
}

/// The hidden window, destroyed when dropped.
struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by CreateWindowExW on this thread and is destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}

/// The device context of the window, released when dropped.
struct DeviceContext(HWND, HDC);

impl Drop for DeviceContext {
    fn drop(&mut self) {
        // SAFETY: the context came from GetDC for this window and is released once.
        unsafe { ReleaseDC(self.0, self.1) };
    }
}

/// The OpenGL context, made not current and deleted when dropped.
struct Context(HGLRC);

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: no context stays current on this thread, then the context made here is deleted once.
        unsafe {
            wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
            wglDeleteContext(self.0);
        }
    }
}

/// One of the strings of the current context (`glGetString`).
fn gl_string(name: u32) -> String {
    // SAFETY: a context is current on this thread; the result is null or a NUL terminated string owned by the driver
    // that stays valid while the context lives.
    let text = unsafe { glGetString(name) };
    if text.is_null() {
        return String::new();
    }
    // SAFETY: checked for null above, NUL terminated by the contract of glGetString.
    unsafe { std::ffi::CStr::from_ptr(text.cast()) }.to_string_lossy().into_owned()
}

/// Version, renderer and vendor of the default OpenGL context, or why there is none.
pub(crate) fn probe() -> Result<(String, String, String), String> {
    let class = super::wide("STATIC");
    let title = super::wide("");
    // SAFETY: "STATIC" is a window class of the system; both strings are NUL terminated and outlive the call; no
    // parent, menu, module or creation data.
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return Err("no window for the test".into());
    }
    let window = Window(window);
    // SAFETY: the window exists (checked above) and belongs to this thread.
    let dc = unsafe { GetDC(window.0) };
    if dc.is_null() {
        return Err("no device context".into());
    }
    let dc = DeviceContext(window.0, dc);
    let format = PIXELFORMATDESCRIPTOR {
        nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
        iPixelType: PFD_TYPE_RGBA,
        cColorBits: 32,
        cDepthBits: 0,
        iLayerType: PFD_MAIN_PLANE as u8,
        // SAFETY: the structure is plain data, all zero is a valid value for the remaining fields.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: a valid device context and a descriptor that lives during the call.
    let index = unsafe { ChoosePixelFormat(dc.1, &format) };
    if index == 0 {
        return Err("no pixel format with OpenGL".into());
    }
    // SAFETY: the index was chosen for this device context; the descriptor lives during the call.
    if unsafe { SetPixelFormat(dc.1, index, &format) } == 0 {
        return Err("the pixel format cannot be set".into());
    }
    // SAFETY: the device context has a pixel format with OpenGL support.
    let context = unsafe { wglCreateContext(dc.1) };
    if context.is_null() {
        return Err("no OpenGL context".into());
    }
    let context = Context(context);
    // SAFETY: both handles are valid and belong to this thread.
    if unsafe { wglMakeCurrent(dc.1, context.0) } == 0 {
        return Err("the OpenGL context cannot be used".into());
    }
    Ok((gl_string(GL_VERSION), gl_string(GL_RENDERER), gl_string(GL_VENDOR)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_and_display_scale_are_applied_once() {
        let rect = RECT { left: 0, top: 40, right: 1280, bottom: 720 };
        let area = logical_area(rect, 125).unwrap();
        assert_eq!(area.origin, [0.0, 32.0]);
        assert_eq!(area.size, [1024.0, 544.0]);
        assert!(logical_area(rect, 0).is_none());
        assert!(logical_area(RECT::default(), 100).is_none());
    }
}
