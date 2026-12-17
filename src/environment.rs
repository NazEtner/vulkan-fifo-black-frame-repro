//! Describes the computer, so that a pasted result says where it was measured.

use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{PCWSTR, w};
use winit::window::Window;

const CURRENT_VERSION: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");

/// For example "Windows build 26300.1000 | 1920x1080 60.0 Hz".
pub fn describe(window: &Window) -> String {
    let monitor = window.current_monitor().map_or("unknown monitor".into(), |m| {
        let size = m.size();
        let hz = m.refresh_rate_millihertz().unwrap_or(0) as f32 / 1000.0;
        format!("{}x{} {hz:.1} Hz", size.width, size.height)
    });
    format!("Windows build {} | {monitor}", windows_build().unwrap_or("unknown".into()))
}

fn windows_build() -> Option<String> {
    let mut build = [0u16; 32];
    let mut build_bytes = size_of_val(&build) as u32;
    let mut revision = 0u32;
    let mut revision_bytes = size_of::<u32>() as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION,
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(build.as_mut_ptr().cast()),
            Some(&mut build_bytes),
        )
        .ok()
        .ok()?;
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION,
            w!("UBR"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut revision).cast()),
            Some(&mut revision_bytes),
        )
        .ok()
        .ok()?;
    }
    let length = build.iter().position(|&c| c == 0)?;
    Some(format!("{}.{revision}", String::from_utf16_lossy(&build[..length])))
}
