//! Reads the window's picture again and again, the way screenshot tools do, and throws it away.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::options::Poke;

/// PW_CLIENTONLY | PW_RENDERFULLCONTENT
const CLIENT_FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(3);

/// When the last read finished.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

pub fn ms_since_last() -> Option<u32> {
    LAST.lock().unwrap().map(|t| t.elapsed().as_millis() as u32)
}

/// Runs until the process ends.
pub fn start(hwnd: isize, poke: Poke, every_ms: u64) {
    if poke == Poke::None {
        return;
    }
    std::thread::spawn(move || unsafe {
        let hwnd = HWND(hwnd as _);
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        SelectObject(memory, CreateCompatibleBitmap(screen, 1600, 900).into());
        loop {
            std::thread::sleep(Duration::from_millis(every_ms));
            let mut r = RECT::default();
            let mut o = POINT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let _ = ClientToScreen(hwnd, &mut o);
            match poke {
                Poke::PrintWindow => {
                    let _ = PrintWindow(hwnd, memory, CLIENT_FULL_CONTENT);
                }
                Poke::ScreenBitBlt => {
                    let _ = BitBlt(memory, 0, 0, r.right, r.bottom, Some(screen), o.x, o.y, SRCCOPY);
                }
                Poke::None => unreachable!(),
            }
            *LAST.lock().unwrap() = Some(Instant::now());
        }
    });
}
