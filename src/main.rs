//! Counts black frames that reach the screen although every rendered frame is a constant blue.

mod environment;
mod load;
mod options;
mod poke;
mod raw_vulkan;
mod screen_watch;
mod wgpu_renderer;

use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use load::LoadController;
use options::{Api, Options};
use screen_watch::ScreenWatch;

/// Time for the window to open and the load to settle before counting starts.
const WARM_UP: Duration = Duration::from_secs(6);

/// The white box drawn last, over the finished picture: x, y, width, height.
pub const OVERLAY: [u32; 4] = [200, 150, 500, 200];

/// A mistake made on purpose, to test the watcher.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    None,
    Black,
    NoOverlay,
}

pub trait Renderer {
    fn info(&self) -> &str;
    fn resize(&mut self, width: u32, height: u32);
    fn render(&mut self, load: &mut LoadController, fault: Fault);
}

struct Running {
    // Dropped in this order: the renderer uses the window.
    renderer: Box<dyn Renderer>,
    watches: Vec<ScreenWatch>,
    window: Arc<Window>,
    started: Instant,
    measuring_since: Option<Instant>,
    frames: u32,
}

struct App {
    options: Options,
    load: LoadController,
    running: Option<Running>,
    error: Option<String>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let full = PhysicalSize::new(1600, 900);
        let first = if self.options.start_small { PhysicalSize::new(800, 600) } else { full };
        let attributes = WindowAttributes::default().with_title("black frame repro").with_inner_size(first);
        let window = Arc::new(event_loop.create_window(attributes).expect("creating the window failed"));
        let renderer: Result<Box<dyn Renderer>, String> = match self.options.api {
            Api::RawVulkan => raw_vulkan::RawVulkanRenderer::new(&window, &self.options).map(|r| Box::new(r) as _),
            _ => wgpu_renderer::WgpuRenderer::new(window.clone(), &self.options).map(|r| Box::new(r) as _),
        };
        let renderer = match renderer {
            Ok(r) => r,
            Err(e) => {
                self.error = Some(e);
                return event_loop.exit();
            }
        };
        println!("GPU: {} | {}", renderer.info(), environment::describe(&window));
        if self.options.start_small {
            let _ = window.request_inner_size(full);
        }
        let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw() else { panic!("not a Win32 window") };
        poke::start(handle.hwnd.get(), self.options.poke, self.options.poke_ms);
        self.running = Some(Running {
            renderer,
            watches: ScreenWatch::start_all(handle.hwnd.get(), self.options.watch),
            window,
            started: Instant::now(),
            measuring_since: None,
            frames: 0,
        });
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else { return };
        match event {
            WindowEvent::CloseRequested => {
                self.error = Some("the window was closed".into());
                event_loop.exit();
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => running.renderer.resize(size.width, size.height),
            WindowEvent::RedrawRequested => {
                let fault = match (self.options.inject, running.frames.checked_rem(self.options.inject)) {
                    (_, Some(0)) => Fault::Black,
                    (n, Some(i)) if i == n / 2 => Fault::NoOverlay,
                    _ => Fault::None,
                };
                running.renderer.render(&mut self.load, fault);
                running.frames += 1;
                match running.measuring_since {
                    None if running.started.elapsed() > WARM_UP => {
                        running.measuring_since = Some(Instant::now());
                        running.frames = 0;
                        running.watches.iter().for_each(ScreenWatch::reset);
                        poke::reset_counts();
                        self.load.restart();
                    }
                    Some(since) if since.elapsed().as_secs() >= self.options.seconds => {
                        let seen: Result<Vec<_>, _> = running.watches.drain(..).map(ScreenWatch::finish).collect();
                        match seen {
                            Ok(mut seen) => {
                                seen.extend(poke::summary());
                                let (median, low, high) = self.load.summary().unwrap_or_default();
                                let fps = running.frames as f32 / since.elapsed().as_secs_f32();
                                println!("RESULT {} | fps {fps:.1} | GPU ms {median:.1} ({low:.1}-{high:.1})", seen.join(" | "));
                            }
                            Err(e) => self.error = Some(e),
                        }
                        event_loop.exit();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(running) = &self.running {
            running.window.request_redraw();
        }
    }
}

const SUITE: &[&str] = &[
    // Control: 5% of the frames are black and 5% lack the overlay on purpose, so the counts must be close to that.
    "--api raw --inject 20",
    "--api raw",
    "--api raw --poke bitblt",
    "--api raw --poke printwindow",
    "--api wgpu-vulkan",
    "--api wgpu-vulkan --poke bitblt",
    "--api wgpu-vulkan --poke printwindow",
    "--api wgpu-dx12",
    "--api wgpu-dx12 --poke bitblt",
    "--api wgpu-dx12 --poke printwindow",
];

/// Runs every case in its own process, so one case cannot affect the next.
fn run_suite(common: &[String]) -> ExitCode {
    let exe = std::env::current_exe().expect("finding this program failed");
    println!("Running {} cases. Please do not cover the window.", SUITE.len());
    for (i, case) in SUITE.iter().enumerate() {
        let output = Command::new(&exe).args(case.split(' ')).args(common).stderr(Stdio::inherit()).output();
        let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_else(|e| format!("FAILED {e}"));
        if i == 0
            && let Some(gpu) = text.lines().find(|l| l.starts_with("GPU"))
        {
            println!("{gpu}");
        }
        let line = text.lines().find(|l| l.starts_with("RESULT") || l.starts_with("FAILED")).unwrap_or("FAILED without a message");
        println!("{case:40} {line}");
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match options::parse(&args) {
        Ok(o) if !args.is_empty() => o,
        Ok(_) => {
            println!("{}", options::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{}", options::USAGE);
            return ExitCode::FAILURE;
        }
    };
    if args.iter().any(|a| a == "--suite") {
        let common: Vec<String> = args.into_iter().filter(|a| a != "--suite").collect();
        return run_suite(&common);
    }
    let event_loop = EventLoop::new().expect("creating the event loop failed");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App { load: LoadController::new(options.gpu_ms), options, running: None, error: None };
    event_loop.run_app(&mut app).expect("the event loop failed");
    match app.error {
        Some(e) => {
            println!("FAILED {e}");
            ExitCode::FAILURE
        }
        None => ExitCode::SUCCESS,
    }
}
