//! Looks at what is really on the screen, in one of two independent ways.
//! Only the number of black pixels is kept. Nothing is saved.
//!
//! - `Dxgi`: Desktop Duplication. Windows hands over every new desktop picture, so few frames are missed.
//! - `Gdi`: copies the window's area from the desktop with `StretchBlt` after each DWM composition.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClientRect, WindowFromPoint};
use windows::core::Interface;

use crate::options::Watch;
use crate::{OVERLAY, poke};

type WatchFn = unsafe fn(HWND, &AtomicBool, &Mutex<Counts>) -> windows::core::Result<()>;

#[derive(Default)]
struct Counts {
    /// Desktop pictures looked at.
    samples: u32,
    /// Pictures in which every pixel of the window was black.
    black: u32,
    /// Pictures in which some pixels, but not all, were black.
    partly_black: u32,
    /// Pictures that were fine except that the overlay was missing.
    no_overlay: u32,
    /// For every bad picture: milliseconds since the last `--poke` finished.
    after_poke: Vec<u32>,
    /// Pictures thrown away because another window was on top.
    covered: u32,
}

impl Counts {
    fn add(&mut self, black: usize, total: usize, overlay_seen: bool) {
        self.samples += 1;
        if black == total {
            self.black += 1;
        } else if black > 0 {
            self.partly_black += 1;
        } else if !overlay_seen {
            self.no_overlay += 1;
        } else {
            return;
        }
        self.after_poke.extend(poke::ms_since_last());
    }
}

pub struct ScreenWatch {
    name: &'static str,
    stop: Arc<AtomicBool>,
    counts: Arc<Mutex<Counts>>,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl ScreenWatch {
    /// Starts the watchers that `method` asks for.
    pub fn start_all(hwnd: isize, method: Watch) -> Vec<Self> {
        let mut all = Vec::new();
        if matches!(method, Watch::Dxgi | Watch::Both) {
            all.push(Self::start(hwnd, "DXGI", watch_dxgi));
        }
        if matches!(method, Watch::Gdi | Watch::Both) {
            all.push(Self::start(hwnd, "GDI", watch_gdi));
        }
        all
    }

    fn start(hwnd: isize, name: &'static str, watch: WatchFn) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let counts = Arc::new(Mutex::new(Counts::default()));
        let (s, c) = (stop.clone(), counts.clone());
        let thread = std::thread::spawn(move || {
            unsafe { watch(HWND(hwnd as _), &s, &c) }.map_err(|e| format!("{name} capture failed: {e}"))
        });
        Self { name, stop, counts, thread: Some(thread) }
    }

    pub fn reset(&self) {
        *self.counts.lock().unwrap() = Counts::default();
    }

    /// Stops watching and describes what was seen.
    pub fn finish(mut self) -> Result<String, String> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().map_err(|_| "the watcher panicked")??;
        let c = self.counts.lock().unwrap();
        let mut text = format!("{}: black {}, overlay missing {} of {}", self.name, c.black, c.no_overlay, c.samples);
        if c.partly_black > 0 {
            text += &format!(", partly black {}", c.partly_black);
        }
        if c.covered > 0 {
            text += &format!(", covered {}", c.covered);
        }
        if !c.after_poke.is_empty() {
            text += &format!(", ms after a read {:?}", &c.after_poke[..c.after_poke.len().min(40)]);
        }
        Ok(text)
    }
}

fn is_black(pixel: &[u8]) -> bool {
    pixel[0] < 8 && pixel[1] < 8 && pixel[2] < 8
}

/// The part of the window to look at, in screen coordinates, or `None` when another window covers it.
/// 160 pixels at the right and bottom are left out, because they may be off a small screen.
unsafe fn visible_area(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        let mut o = POINT::default();
        ClientToScreen(hwnd, &mut o).ok().ok()?;
        let area = RECT { left: o.x, top: o.y, right: o.x + client.right - 160, bottom: o.y + client.bottom - 160 };
        let points = [
            ((area.left + area.right) / 2, (area.top + area.bottom) / 2),
            (area.left + 40, area.top + 40),
            (area.right - 40, area.top + 40),
            (area.left + 40, area.bottom - 40),
            (area.right - 40, area.bottom - 40),
        ];
        points.into_iter().all(|(x, y)| GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) == hwnd).then_some(area)
    }
}

unsafe fn watch_dxgi(hwnd: HWND, stop: &AtomicBool, counts: &Mutex<Counts>) -> windows::core::Result<()> {
    unsafe {
        // Find the output that shows the window.
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let (adapter, output) = (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .flat_map(|a| (0..).map_while(|i| a.EnumOutputs(i).ok()).map(|o| (a.clone(), o)).collect::<Vec<_>>())
            .find(|(_, o)| o.GetDesc().is_ok_and(|d| d.Monitor == monitor))
            .ok_or(windows::core::Error::from(DXGI_ERROR_NOT_FOUND))?;
        let screen = output.GetDesc()?.DesktopCoordinates;

        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            &adapter.cast::<IDXGIAdapter>()?,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context) = (device.unwrap(), context.unwrap());
        let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
        let (width, height) = ((screen.right - screen.left) as u32, (screen.bottom - screen.top) as u32);
        let mut staging = None;
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            },
            None,
            Some(&mut staging),
        )?;
        let staging = staging.unwrap();

        while !stop.load(Ordering::Relaxed) {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match duplication.AcquireNextFrame(100, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                Err(e) => return Err(e),
            }
            // LastPresentTime is 0 when only the mouse pointer changed.
            let area = if info.LastPresentTime == 0 { None } else { visible_area(hwnd) };
            if let Some(area) = area {
                let left = (area.left - screen.left).max(0) as u32;
                let top = (area.top - screen.top).max(0) as u32;
                let right = ((area.right - screen.left) as u32).min(width);
                let bottom = ((area.bottom - screen.top) as u32).min(height);
                let texture: ID3D11Texture2D = resource.as_ref().unwrap().cast()?;
                let region = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
                context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &texture, 0, Some(&region));
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let (mut black, mut total, mut overlay) = (0, 0, false);
                for y in (0..bottom - top).step_by(20) {
                    let row = std::slice::from_raw_parts(
                        (map.pData as *const u8).add((y * map.RowPitch) as usize),
                        ((right - left) * 4) as usize,
                    );
                    for (i, pixel) in row.chunks_exact(4).step_by(20).enumerate() {
                        let x = i as u32 * 20;
                        let [ox, oy, ow, oh] = OVERLAY;
                        let inside = (ox..ox + ow).contains(&x) && (oy..oy + oh).contains(&y);
                        overlay |= inside && pixel[..3].iter().all(|&v| v > 240);
                        total += 1;
                        black += is_black(pixel) as usize;
                    }
                }
                context.Unmap(&staging, 0);
                counts.lock().unwrap().add(black, total, overlay);
            } else if info.LastPresentTime != 0 {
                counts.lock().unwrap().covered += 1;
            }
            drop(resource);
            duplication.ReleaseFrame()?;
        }
        Ok(())
    }
}

unsafe fn watch_gdi(hwnd: HWND, stop: &AtomicBool, counts: &Mutex<Counts>) -> windows::core::Result<()> {
    const W: i32 = 64;
    const H: i32 = 36;
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = W;
        info.bmiHeader.biHeight = -H;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        SelectObject(memory, bitmap.into());
        SetStretchBltMode(memory, COLORONCOLOR);

        while !stop.load(Ordering::Relaxed) {
            DwmFlush()?;
            let Some(a) = visible_area(hwnd) else {
                counts.lock().unwrap().covered += 1;
                continue;
            };
            StretchBlt(memory, 0, 0, W, H, Some(screen), a.left, a.top, a.right - a.left, a.bottom - a.top, SRCCOPY).ok()?;
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts(bits as *const u8, (W * H * 4) as usize);
            let black = pixels.chunks_exact(4).filter(|p| is_black(p)).count();
            counts.lock().unwrap().add(black, (W * H) as usize, true);
        }
        let _ = DeleteDC(memory);
        let _ = DeleteObject(bitmap.into());
        ReleaseDC(None, screen);
    }
    Ok(())
}
