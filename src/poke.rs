//! Reads the window's picture again and again, the way screenshot tools do, and throws it away.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::OVERLAY;
use crate::options::Poke;

/// PW_CLIENTONLY | PW_RENDERFULLCONTENT
const CLIENT_FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(3);

/// When the last read finished.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

pub fn ms_since_last() -> Option<u32> {
    LAST.lock().unwrap().map(|t| t.elapsed().as_millis() as u32)
}

/// Whether the reads really worked. Without this, "no black frames" could just mean that nothing was read.
struct Reads {
    total: u32,
    /// The Windows function reported an error.
    failed: u32,
    /// The function succeeded, but the picture it gave lacks the white box.
    without_box: u32,
    /// Those of `without_box` that are black at every point looked at.
    black: u32,
}

static READS: Mutex<Reads> = Mutex::new(Reads { total: 0, failed: 0, without_box: 0, black: 0 });

pub fn reset_counts() {
    *READS.lock().unwrap() = Reads { total: 0, failed: 0, without_box: 0, black: 0 };
}

/// Describes the reads since `reset_counts`, or `None` when nothing was read.
pub fn summary() -> Option<String> {
    let r = READS.lock().unwrap();
    (r.total > 0).then(|| format!("reads {} (failed {}, box not in picture {}, of these black {})", r.total, r.failed, r.without_box, r.black))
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
            // Erase the last picture, so a read that does nothing is not mistaken for a good one.
            let _ = PatBlt(memory, 0, 0, 1600, 900, BLACKNESS);
            let ok = match poke {
                Poke::PrintWindow => PrintWindow(hwnd, memory, CLIENT_FULL_CONTENT).as_bool(),
                Poke::ScreenBitBlt => BitBlt(memory, 0, 0, r.right, r.bottom, Some(screen), o.x, o.y, SRCCOPY).is_ok(),
                Poke::None => unreachable!(),
            };
            *LAST.lock().unwrap() = Some(Instant::now());
            let [x, y, w, h] = OVERLAY.map(|v| v as i32);
            let box_seen = GetPixel(memory, x + w / 2, y + h / 2).0 == 0x00FF_FFFF;
            let black = [(40, 40), (x + w / 2, y + h / 2), (800, 600), (1400, 700)].iter().all(|&(x, y)| GetPixel(memory, x, y).0 == 0);
            let mut reads = READS.lock().unwrap();
            reads.total += 1;
            reads.failed += !ok as u32;
            reads.without_box += (ok && !box_seen) as u32;
            reads.black += (ok && black) as u32;
        }
    });
}
