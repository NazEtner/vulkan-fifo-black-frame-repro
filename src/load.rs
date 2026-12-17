/// Keeps the GPU time per frame near the target by changing the shader's loop count.
pub struct LoadController {
    target_ms: f32,
    iterations: f32,
    recent: Vec<f32>,
    /// All frame times since `restart`, for the report.
    log: Vec<f32>,
}

impl LoadController {
    pub fn new(target_ms: f32) -> Self {
        Self { target_ms, iterations: 20.0, recent: Vec::new(), log: Vec::new() }
    }

    pub fn iterations(&self) -> u32 {
        self.iterations as u32
    }

    pub fn record(&mut self, gpu_ms: f32) {
        self.log.push(gpu_ms);
        self.recent.push(gpu_ms);
        if self.recent.len() == 15 {
            self.recent.sort_by(f32::total_cmp);
            let ratio = (self.target_ms / self.recent[7].max(0.01)).clamp(0.5, 2.0);
            self.iterations = (self.iterations * ratio).clamp(1.0, 1_000_000.0);
            self.recent.clear();
        }
    }

    pub fn restart(&mut self) {
        self.log.clear();
    }

    /// Median, 5th and 95th percentile.
    pub fn summary(&self) -> Option<(f32, f32, f32)> {
        let mut v = self.log.clone();
        v.sort_by(f32::total_cmp);
        let at = |q: f32| v.get((v.len().saturating_sub(1) as f32 * q) as usize).copied();
        Some((at(0.5)?, at(0.05)?, at(0.95)?))
    }
}
