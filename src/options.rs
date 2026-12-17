#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Api {
    RawVulkan,
    WgpuVulkan,
    WgpuDx12,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Present {
    Fifo,
    Mailbox,
    Immediate,
}

/// How the screen is looked at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Watch {
    Dxgi,
    Gdi,
    /// Both at the same time, to see whether they agree.
    Both,
    /// No capture at all, for looking with your own eyes.
    Off,
}

/// Something that reads the window's picture while it runs, like a screenshot tool does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Poke {
    None,
    /// `PrintWindow` with `PW_RENDERFULLCONTENT`.
    PrintWindow,
    /// `BitBlt` from the screen.
    ScreenBitBlt,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub api: Api,
    pub present: Present,
    /// Clear the swapchain image to black at the very start of the frame's GPU work.
    pub early_clear: bool,
    /// Wait on the CPU until the GPU has finished the frame, and only then present.
    pub wait_gpu: bool,
    /// Create the window and swapchain at 800x600, then grow to 1600x900.
    pub start_small: bool,
    /// Target GPU time per frame. The load is adjusted while running.
    pub gpu_ms: f32,
    pub seconds: u64,
    pub watch: Watch,
    pub poke: Poke,
    pub poke_ms: u64,
    /// Out of this many frames, draw one really black and one without the overlay, to prove that the watcher sees both. 0 = never.
    pub inject: u32,
    /// Case-insensitive part of the GPU name.
    pub adapter: String,
}

pub const USAGE: &str = "\
vulkan-fifo-black-frame-repro --suite [common options]
vulkan-fifo-black-frame-repro --api raw|wgpu-vulkan|wgpu-dx12 [options] [common options]

options:
  --present fifo|mailbox|immediate   (default fifo)
  --early-clear    clear the swapchain image to black at the start of the frame
  --wait-gpu       wait for the GPU to finish the frame before presenting
  --start-small    start at 800x600 and grow to 1600x900
  --poke none|printwindow|bitblt     read the window like a screenshot tool (default none)
  --poke-ms N      time between two reads (default 30)
common options:
  --gpu-ms N       target GPU time per frame (default 14)
  --seconds N      measuring time per case (default 60)
  --watch dxgi|gdi|both|off   how to look at the screen (default dxgi)
  --inject N       of every N frames, draw one really black and one without the overlay, to test the watcher
  --adapter TEXT   use the GPU whose name contains TEXT";

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        api: Api::RawVulkan,
        present: Present::Fifo,
        early_clear: false,
        wait_gpu: false,
        start_small: false,
        gpu_ms: 14.0,
        seconds: 60,
        watch: Watch::Dxgi,
        poke: Poke::None,
        poke_ms: 30,
        inject: 0,
        adapter: String::new(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--api" => {
                o.api = match value()?.as_str() {
                    "raw" => Api::RawVulkan,
                    "wgpu-vulkan" => Api::WgpuVulkan,
                    "wgpu-dx12" => Api::WgpuDx12,
                    v => return Err(format!("unknown api {v}")),
                }
            }
            "--present" => {
                o.present = match value()?.as_str() {
                    "fifo" => Present::Fifo,
                    "mailbox" => Present::Mailbox,
                    "immediate" => Present::Immediate,
                    v => return Err(format!("unknown present mode {v}")),
                }
            }
            "--early-clear" => o.early_clear = true,
            "--wait-gpu" => o.wait_gpu = true,
            "--start-small" => o.start_small = true,
            "--gpu-ms" => o.gpu_ms = value()?.parse().map_err(|e| format!("--gpu-ms: {e}"))?,
            "--poke" => {
                o.poke = match value()?.as_str() {
                    "none" => Poke::None,
                    "printwindow" => Poke::PrintWindow,
                    "bitblt" => Poke::ScreenBitBlt,
                    v => return Err(format!("unknown poke {v}")),
                }
            }
            "--poke-ms" => o.poke_ms = value()?.parse().map_err(|e| format!("--poke-ms: {e}"))?,
            "--inject" => o.inject = value()?.parse().map_err(|e| format!("--inject: {e}"))?,
            "--seconds" => o.seconds = value()?.parse().map_err(|e| format!("--seconds: {e}"))?,
            "--adapter" => o.adapter = value()?.to_lowercase(),
            "--watch" => {
                o.watch = match value()?.as_str() {
                    "dxgi" => Watch::Dxgi,
                    "gdi" => Watch::Gdi,
                    "both" => Watch::Both,
                    "off" => Watch::Off,
                    v => return Err(format!("unknown watch method {v}")),
                }
            }
            "--suite" => {}
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    Ok(o)
}
