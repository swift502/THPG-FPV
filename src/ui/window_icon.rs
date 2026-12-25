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
            use windows_sys::Win32::{
                System::LibraryLoader::GetModuleHandleW,
                UI::WindowsAndMessaging::{
                    GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LoadImageW, PostMessageW,
                    SM_CXICON, SM_CXSMICON, WM_SETICON,
                },
            };
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                // small: title bar; big: taskbar, Alt+Tab
                for (which, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                    let size = GetSystemMetrics(metric);
                    let icon = LoadImageW(instance, ICON_ID as _, IMAGE_ICON, size, size, 0);
                    // posted, not sent: the window's thread may be waiting on this schedule
                    if icon != 0 {
                        PostMessageW(h.hwnd.get(), WM_SETICON, which as usize, icon);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = handle;
    }
}
