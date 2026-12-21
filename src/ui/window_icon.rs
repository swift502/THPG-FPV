//! The window icon (title bar, taskbar, Alt+Tab): the exe's own icon resource, embedded by `build.rs` from
//! `data/icon.ico`. winit's windows have none of their own.

use bevy::{prelude::*, window::RawHandleWrapper};

/// The icon group's resource id in the exe.
#[cfg(windows)]
const ICON_ID: usize = 1;

pub fn plugin(app: &mut App) {
    app.add_systems(PreUpdate, set_icon);
}

fn set_icon(windows: Query<&RawHandleWrapper, Added<RawHandleWrapper>>) {
    for handle in &windows {
        #[cfg(windows)]
        if let raw_window_handle::RawWindowHandle::Win32(h) = handle.get_window_handle() {
            unsafe extern "system" {
                fn GetModuleHandleW(name: *const u16) -> isize;
                fn LoadImageW(
                    instance: isize,
                    name: usize,
                    kind: u32,
                    cx: i32,
                    cy: i32,
                    flags: u32,
                ) -> isize;
                fn GetSystemMetrics(index: i32) -> i32;
                fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
            }
            const IMAGE_ICON: u32 = 1;
            const WM_SETICON: u32 = 0x80;
            const SM_CXICON: i32 = 11;
            const SM_CXSMICON: i32 = 49;
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                // ICON_SMALL (0): title bar; ICON_BIG (1): taskbar, Alt+Tab
                for (which, metric) in [(0, SM_CXSMICON), (1, SM_CXICON)] {
                    let size = GetSystemMetrics(metric);
                    let icon = LoadImageW(instance, ICON_ID, IMAGE_ICON, size, size, 0);
                    // posted, not sent: the window's thread may be waiting on this schedule
                    if icon != 0 {
                        PostMessageW(h.hwnd.get(), WM_SETICON, which, icon);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = handle;
    }
}
