//! Native OS backdrop blur (Windows Acrylic / blur-behind) for `rustune-gui`.

use iced::window::Window;

/// Enables or disables native translucent frosted glass blur behind `win`.
///
/// On Windows, applies Win32 rounded corners (`DWMWA_WINDOW_CORNER_PREFERENCE`),
/// dark frame preference (`DWMWA_USE_IMMERSIVE_DARK_MODE`), and Acrylic
/// composition blur (`SetWindowCompositionAttribute` with
/// `ACCENT_ENABLE_ACRYLICBLURBEHIND`) without calling `DwmExtendFrameIntoClientArea`,
/// preventing Windows from drawing duplicate native caption buttons over Rustune's
/// frameless (`decorations: false`) chrome. Acts as a no-op on non-Windows OSes.
#[cfg(target_os = "windows")]
pub fn set_window_glass_blur(win: &dyn Window, enabled: bool) {
    use iced::window::raw_window_handle::RawWindowHandle;

    let Ok(handle) = win.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as *mut std::ffi::c_void;
    win32_blur::apply(hwnd, enabled);
}

/// No-op on platforms without a Windows DWM compositor hook.
#[cfg(not(target_os = "windows"))]
pub fn set_window_glass_blur(win: &dyn Window, enabled: bool) {
    let _ = (win, enabled);
}

#[cfg(target_os = "windows")]
mod win32_blur {
    use std::ffi::c_void;
    use std::mem::size_of;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: i32 = 2;

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: i32 = 0;
    const ACCENT_ENABLE_BLURBEHIND: i32 = 3;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: i32 = 4;

    #[repr(C)]
    struct AccentPolicy {
        accent_state: i32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: i32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    }

    pub(super) fn apply(hwnd: *mut c_void, enabled: bool) {
        if hwnd.is_null() {
            return;
        }

        // SAFETY: `hwnd` is a valid non-null Win32 window handle obtained from
        // `winit` via `raw-window-handle` on the window thread. All structs are
        // `#[repr(C)]` POD matching the Win32 ABI and stay alive for each call.
        unsafe {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<i32>() as u32,
            );
            let round: i32 = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of::<i32>() as u32,
            );

            apply_acrylic_composition(hwnd, enabled);
        }
    }

    /// # Safety
    ///
    /// `hwnd` must be a valid, non-null Win32 `HWND` for a live window belonging
    /// to the current process, called from the thread owning that window.
    #[deny(unsafe_op_in_unsafe_fn)]
    unsafe fn apply_acrylic_composition(hwnd: *mut c_void, enabled: bool) {
        type SetWcaFn =
            unsafe extern "system" fn(*mut c_void, *mut WindowCompositionAttribData) -> i32;

        // SAFETY: `c"user32.dll"` is a static NUL-terminated ASCII C string;
        // `GetModuleHandleA` returns a borrowed module handle or null.
        let user32 = unsafe { GetModuleHandleA(c"user32.dll".as_ptr().cast()) };
        if user32.is_null() {
            return;
        }
        // SAFETY: `user32` is non-null and `c"SetWindowCompositionAttribute"` is
        // a static NUL-terminated ASCII C string.
        let proc =
            unsafe { GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast()) };
        if proc.is_null() {
            return;
        }

        // SAFETY: `SetWindowCompositionAttribute` in `user32.dll` matches the
        // `extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL` ABI.
        let set_wca: SetWcaFn = unsafe { std::mem::transmute::<*mut c_void, SetWcaFn>(proc) };
        let call = |mut policy: AccentPolicy| -> i32 {
            let mut data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: (&raw mut policy).cast(),
                cb_data: size_of::<AccentPolicy>(),
            };
            // SAFETY: `hwnd` is guaranteed valid by the caller, `policy` is POD
            // and lives for the duration of the synchronous Win32 call, and
            // `cb_data` equals `size_of::<AccentPolicy>()`.
            unsafe { set_wca(hwnd, &raw mut data) }
        };

        let policy = if enabled {
            AccentPolicy {
                accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
                accent_flags: 2,
                // Translucent dark ABGR tint: alpha 0x38 (~22%), blue 0x1A, green 0x14, red 0x12.
                gradient_color: 0x381A_1412,
                animation_id: 0,
            }
        } else {
            AccentPolicy {
                accent_state: ACCENT_DISABLED,
                accent_flags: 0,
                gradient_color: 0,
                animation_id: 0,
            }
        };

        let ok = call(policy);
        if ok == 0 && enabled {
            // Fallback to basic blur-behind if Acrylic is rejected on this OS build.
            let _ = call(AccentPolicy {
                accent_state: ACCENT_ENABLE_BLURBEHIND,
                accent_flags: 0,
                gradient_color: 0,
                animation_id: 0,
            });
        }
    }
}
