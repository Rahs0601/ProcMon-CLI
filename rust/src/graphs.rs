//! In-memory rolling history buffers, color gradients, and block charts.
//!
//! All buffers have fixed capacity and keep memory usage bounded during
//! long monitoring runs.

use std::collections::{HashMap, HashSet, VecDeque};

/// Vertical one-eighth bar characters from empty to full.
pub const BARS: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

/// Sparkline block characters from empty to full.
pub const SPARK_CHARS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Rising trend indicator.
pub const UP_ARROW: &str = "▲";
/// Falling trend indicator.
pub const DOWN_ARROW: &str = "▼";
/// Flat trend indicator.
pub const FLAT_ARROW: &str = "►";

/// 24-bit RGB color triplet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Semantic threshold style level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleLevel {
    /// Missing or muted value.
    Dim,
    /// Healthy value below low threshold.
    Green,
    /// Elevated value between low and high thresholds.
    Yellow,
    /// Critical value at or above high threshold.
    Red,
}

impl StyleLevel {
    /// Return lowercase style name matching Python helper output.
    pub fn as_str(self) -> &'static str {
        match self {
            StyleLevel::Dim => "dim",
            StyleLevel::Green => "green",
            StyleLevel::Yellow => "yellow",
            StyleLevel::Red => "red",
        }
    }
}

/// Renderer-independent styled character cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyledChar {
    /// Character glyph.
    pub ch: char,
    /// Optional 24-bit foreground color.
    pub color: Option<Rgb>,
    /// Dim styling flag.
    pub dim: bool,
}

impl StyledChar {
    /// Create a plain character with default terminal color.
    pub fn plain(ch: char) -> Self {
        Self {
            ch,
            color: None,
            dim: false,
        }
    }

    /// Create a dimmed character.
    pub fn dim(ch: char) -> Self {
        Self {
            ch,
            color: None,
            dim: true,
        }
    }

    /// Create a character with an RGB foreground color.
    pub fn colored(ch: char, color: Rgb) -> Self {
        Self {
            ch,
            color: Some(color),
            dim: false,
        }
    }
}

/// Convert styled characters into plain text without colors.
pub fn styled_to_plain(chars: &[StyledChar]) -> String {
    chars.iter().map(|c| c.ch).collect()
}

/// Return semantic style level for a 0-100 load percentage.
pub fn pct_style(value: Option<f64>, lo: f64, hi: f64) -> StyleLevel {
    let Some(v) = value else {
        return StyleLevel::Dim;
    };
    if v < lo {
        StyleLevel::Green
    } else if v < hi {
        StyleLevel::Yellow
    } else {
        StyleLevel::Red
    }
}

/// Return semantic style level for a temperature in degrees Celsius.
pub fn temp_style(celsius: Option<f64>, lo: f64, hi: f64) -> StyleLevel {
    let Some(c) = celsius else {
        return StyleLevel::Dim;
    };
    if c < lo {
        StyleLevel::Green
    } else if c < hi {
        StyleLevel::Yellow
    } else {
        StyleLevel::Red
    }
}

const RAMP: [(f64, Rgb); 5] = [
    (0.00, Rgb(40, 190, 90)),
    (0.25, Rgb(150, 214, 64)),
    (0.50, Rgb(250, 208, 40)),
    (0.75, Rgb(250, 150, 44)),
    (1.00, Rgb(250, 55, 46)),
];

/// Interpolate along the five-stop green-to-red color ramp for `[0.0, 1.0]`.
pub fn lerp_color(ratio: f64) -> Rgb {
    let r = ratio.clamp(0.0, 1.0);
    for pair in RAMP.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if r <= t1 {
            let u = (r - t0) / (t1 - t0);
            let rr = (c0.0 as f64 + (c1.0 as f64 - c0.0 as f64) * u) as u8;
            let gg = (c0.1 as f64 + (c1.1 as f64 - c0.1 as f64) * u) as u8;
            let bb = (c0.2 as f64 + (c1.2 as f64 - c0.2 as f64) * u) as u8;
            return Rgb(rr, gg, bb);
        }
    }
    RAMP[RAMP.len() - 1].1
}

fn scale(vals: &[Option<f64>], low: Option<f64>, high: Option<f64>) -> (f64, f64) {
    let mut min_v: Option<f64> = None;
    let mut max_v: Option<f64> = None;
    for v in vals.iter().flatten() {
        min_v = Some(min_v.map_or(*v, |m| m.min(*v)));
        max_v = Some(max_v.map_or(*v, |m| m.max(*v)));
    }
    let lo = low.or(min_v).unwrap_or(0.0);
    let mut hi = high.or(max_v).unwrap_or(1.0);
    if hi <= lo {
        hi = lo + 1.0;
    }
    (lo, hi)
}

/// Shrink `vals` to at most `width` averaged buckets while skipping `None`.
pub fn downsample(vals: &[Option<f64>], width: usize) -> Vec<Option<f64>> {
    if vals.len() <= width || width == 0 {
        return vals.to_vec();
    }
    let step = vals.len() as f64 / width as f64;
    let mut out = Vec::with_capacity(width);
    for i in 0..width {
        let start = (i as f64 * step) as usize;
        let end = (((i + 1) as f64) * step) as usize;
        let mut sum = 0.0;
        let mut count = 0usize;
        for v in vals[start..end].iter().flatten() {
            sum += *v;
            count += 1;
        }
        out.push(if count > 0 {
            Some(sum / count as f64)
        } else {
            None
        });
    }
    out
}

/// Render a vertical block bar chart for a time series.
pub fn bar_series(
    values: &[Option<f64>],
    width: usize,
    low: Option<f64>,
    high: Option<f64>,
    colorize: bool,
) -> Vec<StyledChar> {
    let vals = downsample(values, width);
    if vals.is_empty() {
        return vec![StyledChar::plain('…')];
    }
    let (lo, hi) = scale(&vals, low, high);
    let span = hi - lo;
    let max_idx = (BARS.len() - 1) as f64;

    vals.into_iter()
        .map(|item| match item {
            None => StyledChar::plain(' '),
            Some(v) => {
                let ratio = ((v - lo) / span).clamp(0.0, 1.0);
                let idx = (ratio * max_idx).round_ties_even() as usize;
                let ch = BARS[idx];
                if colorize {
                    StyledChar::colored(ch, lerp_color(idx as f64 / max_idx))
                } else {
                    StyledChar::plain(ch)
                }
            }
        })
        .collect()
}

/// Render one horizontal progress bar with internal gradient depth.
pub fn bar_single(
    value: Option<f64>,
    width: usize,
    lo: f64,
    hi: f64,
    colorize: bool,
) -> Vec<StyledChar> {
    let Some(v) = value else {
        return vec![StyledChar::dim('░'); width];
    };
    let ratio = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let filled = (ratio * width as f64).round_ties_even() as usize;
    if !colorize {
        return (0..width)
            .map(|i| StyledChar::plain(if i < filled { '█' } else { '░' }))
            .collect();
    }
    let denom = width.saturating_sub(1).max(1) as f64;
    (0..width)
        .map(|i| {
            if i < filled {
                StyledChar::colored('█', lerp_color(i as f64 / denom))
            } else {
                StyledChar::dim('░')
            }
        })
        .collect()
}

/// Render per-core vertical bars separated by spaces.
pub fn cores_bars(per_core: &[f64], colorize: bool) -> Vec<StyledChar> {
    let mut out = Vec::with_capacity(per_core.len() * 2);
    let max_idx = (BARS.len() - 1) as f64;
    for &c in per_core {
        let clamped = c.clamp(0.0, 100.0);
        let level = ((clamped / 100.0) * max_idx).round_ties_even() as usize;
        let ch = BARS[level];
        if colorize {
            out.push(StyledChar::colored(ch, lerp_color(c / 100.0)));
        } else {
            out.push(StyledChar::plain(ch));
        }
        out.push(StyledChar::plain(' '));
    }
    out
}

/// Render a plain-text sparkline using the most recent `width` samples.
///
/// ```
/// use procmon_rs::graphs::sparkline;
///
/// assert_eq!(sparkline(&[], 10, None, None), "…");
/// assert_eq!(sparkline(&[Some(50.0)], 1, Some(0.0), Some(100.0)), "▄");
/// ```
pub fn sparkline(
    values: &[Option<f64>],
    width: usize,
    low: Option<f64>,
    high: Option<f64>,
) -> String {
    let slice = if width > 0 && values.len() > width {
        &values[values.len() - width..]
    } else {
        values
    };
    if slice.is_empty() {
        return "…".to_string();
    }
    let has_num = slice.iter().any(Option::is_some);
    if !has_num {
        return " ".repeat(slice.len());
    }
    let (lo, hi) = scale(slice, low, high);
    let span = hi - lo;
    let max_idx = (SPARK_CHARS.len() - 1) as f64;
    slice
        .iter()
        .map(|item| match item {
            None => ' ',
            Some(v) => {
                let ratio = ((v - lo) / span).clamp(0.0, 1.0);
                let idx = (ratio * max_idx).round_ties_even() as usize;
                SPARK_CHARS[idx]
            }
        })
        .collect()
}

/// Render a colored sparkline with each glyph colored by its height.
pub fn sparkline_styled(
    values: &[Option<f64>],
    width: usize,
    low: Option<f64>,
    high: Option<f64>,
    colorize: bool,
) -> Vec<StyledChar> {
    let slice = if width > 0 && values.len() > width {
        &values[values.len() - width..]
    } else {
        values
    };
    if slice.is_empty() {
        return vec![StyledChar::plain('…')];
    }
    let (lo, hi) = scale(slice, low, high);
    let span = hi - lo;
    let max_idx = (SPARK_CHARS.len() - 1) as f64;

    slice
        .iter()
        .map(|item| match item {
            None => StyledChar::plain(' '),
            Some(v) => {
                let ratio = ((v - lo) / span).clamp(0.0, 1.0);
                let idx = (ratio * max_idx).round_ties_even() as usize;
                let ch = SPARK_CHARS[idx];
                if colorize {
                    StyledChar::colored(ch, lerp_color(idx as f64 / max_idx))
                } else {
                    StyledChar::plain(ch)
                }
            }
        })
        .collect()
}

/// Compute trend direction arrow by comparing recent samples to a baseline.
///
/// ```
/// use procmon_rs::graphs::{trend_arrow, UP_ARROW, DOWN_ARROW, FLAT_ARROW};
///
/// let up: Vec<Option<f64>> = (1..=7).map(|x| Some(x as f64)).collect();
/// assert_eq!(trend_arrow(&up, 3), UP_ARROW);
/// ```
pub fn trend_arrow(values: &[Option<f64>], warmup: usize) -> &'static str {
    let nums: Vec<f64> = values.iter().flatten().copied().collect();
    if nums.len() < warmup + 1 {
        return FLAT_ARROW;
    }
    let n = nums.len();
    let recent = &nums[n - warmup..];
    let baseline = if n >= warmup + 3 {
        let base_slice = &nums[n - warmup - 3..n - warmup];
        base_slice.iter().sum::<f64>() / 3.0
    } else {
        let base_slice = &nums[..n - warmup];
        base_slice.iter().sum::<f64>() / (n - warmup).max(1) as f64
    };
    let avg_recent = recent.iter().sum::<f64>() / recent.len() as f64;
    let delta = avg_recent - baseline;
    let scale_ref = baseline.abs().max(avg_recent.abs()).max(1.0);
    if delta > 0.02 * scale_ref {
        return UP_ARROW;
    }
    if delta < -0.02 * scale_ref {
        return DOWN_ARROW;
    }
    if nums[n - 1] > nums[n - 2] {
        return UP_ARROW;
    }
    if nums[n - 1] < nums[n - 2] {
        return DOWN_ARROW;
    }
    FLAT_ARROW
}

/// Return `(min, max, last)` across all non-missing values.
pub fn min_max_last(values: &[Option<f64>]) -> (Option<f64>, Option<f64>, Option<f64>) {
    let mut lo: Option<f64> = None;
    let mut hi: Option<f64> = None;
    let mut last: Option<f64> = None;
    for &v in values.iter().flatten() {
        lo = Some(lo.map_or(v, |m| m.min(v)));
        hi = Some(hi.map_or(v, |m| m.max(v)));
        last = Some(v);
    }
    (lo, hi, last)
}

/// Fixed-capacity rolling ring buffer of float samples.
///
/// ```
/// use procmon_rs::graphs::History;
///
/// let mut h = History::new(3);
/// for v in 0..5 {
///     h.push(Some(v as f64));
/// }
/// assert_eq!(h.values(), vec![Some(2.0), Some(3.0), Some(4.0)]);
/// assert_eq!(h.stats(), (Some(2.0), Some(4.0), Some(4.0)));
/// ```
#[derive(Debug, Clone)]
pub struct History {
    maxlen: usize,
    samples: VecDeque<Option<f64>>,
}

impl History {
    /// Create a history buffer holding at most `maxlen` samples.
    pub fn new(maxlen: usize) -> Self {
        let cap = maxlen.max(1);
        Self {
            maxlen: cap,
            samples: VecDeque::with_capacity(cap),
        }
    }

    /// Append a sample and drop the oldest entry if full.
    pub fn push(&mut self, value: Option<f64>) {
        if self.samples.len() == self.maxlen {
            self.samples.pop_front();
        }
        self.samples.push_back(value);
    }

    /// Return all samples in chronological order.
    pub fn values(&self) -> Vec<Option<f64>> {
        self.samples.iter().copied().collect()
    }

    /// Return number of stored samples.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Return true when no samples exist.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Render a plain sparkline over this buffer.
    pub fn graph(&self, width: usize, low: Option<f64>, high: Option<f64>) -> String {
        let slice = self.values();
        sparkline(&slice, width, low, high)
    }

    /// Render a colored block bar series over this buffer.
    pub fn bars(
        &self,
        width: usize,
        low: Option<f64>,
        high: Option<f64>,
        colorize: bool,
    ) -> Vec<StyledChar> {
        let slice = self.values();
        bar_series(&slice, width, low, high, colorize)
    }

    /// Return the current trend direction arrow.
    pub fn trend(&self) -> &'static str {
        let slice = self.values();
        trend_arrow(&slice, 3)
    }

    /// Return `(min, max, last)` summary statistics.
    pub fn stats(&self) -> (Option<f64>, Option<f64>, Option<f64>) {
        let slice = self.values();
        min_max_last(&slice)
    }
}

/// Rolling system metrics for CPU, memory, GPUs, and temperatures.
#[derive(Debug, Clone)]
pub struct SystemHistory {
    maxlen: usize,
    /// Total CPU usage history.
    pub cpu: History,
    /// Memory usage percentage history.
    pub mem: History,
    /// Ordered per-GPU utilization histories.
    pub gpu: Vec<(String, History)>,
    /// CPU package temperature history.
    pub cpu_temp: History,
    /// Ordered per-GPU temperature histories.
    pub gpu_temp: Vec<(String, History)>,
}

impl SystemHistory {
    /// Create rolling system history buffers of capacity `maxlen`.
    pub fn new(maxlen: usize) -> Self {
        Self {
            maxlen: maxlen.max(1),
            cpu: History::new(maxlen),
            mem: History::new(maxlen),
            gpu: Vec::new(),
            cpu_temp: History::new(maxlen),
            gpu_temp: Vec::new(),
        }
    }

    /// Push one synchronized sample across all system metrics.
    pub fn push(
        &mut self,
        cpu: Option<f64>,
        mem: Option<f64>,
        gpu_rows: &[(String, Option<f64>)],
        cpu_temp: Option<f64>,
        gpu_temp_rows: &[(String, Option<f64>)],
    ) {
        self.cpu.push(cpu);
        self.mem.push(mem);
        self.cpu_temp.push(cpu_temp);

        push_labeled_series(&mut self.gpu, self.maxlen, gpu_rows);
        push_labeled_series(&mut self.gpu_temp, self.maxlen, gpu_temp_rows);
    }

    /// Look up a GPU utilization history by label.
    pub fn gpu_by_label(&self, label: &str) -> Option<&History> {
        self.gpu.iter().find(|(k, _)| k == label).map(|(_, h)| h)
    }

    /// Look up a GPU temperature history by label.
    pub fn gpu_temp_by_label(&self, label: &str) -> Option<&History> {
        self.gpu_temp
            .iter()
            .find(|(k, _)| k == label)
            .map(|(_, h)| h)
    }

    /// Return true when any CPU or GPU temperature sample exists.
    pub fn has_temp_data(&self) -> bool {
        if self.cpu_temp.values().into_iter().any(|v| v.is_some()) {
            return true;
        }
        self.gpu_temp
            .iter()
            .any(|(_, h)| h.values().into_iter().any(|v| v.is_some()))
    }
}

fn push_labeled_series(
    series: &mut Vec<(String, History)>,
    maxlen: usize,
    rows: &[(String, Option<f64>)],
) {
    let mut seen = HashSet::with_capacity(rows.len());
    for (label, value) in rows {
        seen.insert(label.as_str());
        if let Some((_, hist)) = series.iter_mut().find(|(k, _)| k == label) {
            hist.push(*value);
        } else {
            let mut hist = History::new(maxlen);
            hist.push(*value);
            series.push((label.clone(), hist));
        }
    }
    for (label, hist) in series.iter_mut() {
        if !seen.contains(label.as_str()) {
            hist.push(None);
        }
    }
}

/// Per-process CPU history buffers keyed by PID with stale entry pruning.
#[derive(Debug, Clone)]
pub struct ProcessHistory {
    maxlen: usize,
    ttl: usize,
    cpu: HashMap<u32, VecDeque<Option<f64>>>,
    names: HashMap<u32, String>,
    age: HashMap<u32, usize>,
}

impl ProcessHistory {
    /// Create a per-process history store with capacity `maxlen` and `ttl` ticks.
    pub fn new(maxlen: usize, ttl: usize) -> Self {
        Self {
            maxlen: maxlen.max(1),
            ttl,
            cpu: HashMap::new(),
            names: HashMap::new(),
            age: HashMap::new(),
        }
    }

    /// Record `(pid, name, cpu_percent)` samples and prune missing PIDs past TTL.
    pub fn push(&mut self, samples: &[(u32, String, f64)]) {
        let mut seen = HashSet::with_capacity(samples.len());
        for (pid, name, cpu_val) in samples {
            let buf = self
                .cpu
                .entry(*pid)
                .or_insert_with(|| VecDeque::with_capacity(self.maxlen));
            if buf.len() == self.maxlen {
                buf.pop_front();
            }
            buf.push_back(Some(*cpu_val));
            self.names.insert(*pid, name.clone());
            self.age.insert(*pid, 0);
            seen.insert(*pid);
        }
        let existing: Vec<u32> = self.cpu.keys().copied().collect();
        for pid in existing {
            if !seen.contains(&pid) {
                if let Some(buf) = self.cpu.get_mut(&pid) {
                    if buf.len() == self.maxlen {
                        buf.pop_front();
                    }
                    buf.push_back(None);
                }
                let next_age = self.age.get(&pid).copied().unwrap_or(0) + 1;
                self.age.insert(pid, next_age);
            }
        }
        self.prune();
    }

    /// Remove PIDs unseen for more than `ttl` ticks.
    pub fn prune(&mut self) {
        let dead: Vec<u32> = self
            .age
            .iter()
            .filter_map(|(&pid, &a)| if a > self.ttl { Some(pid) } else { None })
            .collect();
        for pid in dead {
            self.cpu.remove(&pid);
            self.names.remove(&pid);
            self.age.remove(&pid);
        }
    }

    /// Render a plain-text sparkline for `pid`.
    pub fn graph(&self, pid: u32, width: usize, low: Option<f64>, high: Option<f64>) -> String {
        let Some(buf) = self.cpu.get(&pid) else {
            return "…".to_string();
        };
        let slice: Vec<Option<f64>> = buf.iter().copied().collect();
        sparkline(&slice, width, low, high)
    }

    /// Render a colored sparkline for `pid`.
    pub fn spark(
        &self,
        pid: u32,
        width: usize,
        low: Option<f64>,
        high: Option<f64>,
        colorize: bool,
    ) -> Vec<StyledChar> {
        let Some(buf) = self.cpu.get(&pid) else {
            return vec![StyledChar::dim('…')];
        };
        let slice: Vec<Option<f64>> = buf.iter().copied().collect();
        sparkline_styled(&slice, width, low, high, colorize)
    }

    /// Return trend direction arrow for `pid`.
    pub fn trend(&self, pid: u32) -> &'static str {
        let Some(buf) = self.cpu.get(&pid) else {
            return FLAT_ARROW;
        };
        let slice: Vec<Option<f64>> = buf.iter().copied().collect();
        trend_arrow(&slice, 3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_color_ramp_depth_and_monotonic() {
        let g = lerp_color(0.0);
        let r = lerp_color(1.0);
        assert!(g.1 > g.0);
        assert!(r.0 > r.2);
        let reds: Vec<u8> = [0.0, 0.2, 0.4, 0.5, 0.6, 0.8, 1.0]
            .into_iter()
            .map(|x| lerp_color(x).0)
            .collect();
        let mut sorted = reds.clone();
        sorted.sort();
        assert_eq!(reds, sorted);
    }

    #[test]
    fn bar_single_internal_gradient_depth() {
        let bar = bar_single(Some(50.0), 10, 0.0, 100.0, true);
        let filled: Vec<_> = bar.iter().filter(|c| c.color.is_some()).collect();
        let empty: Vec<_> = bar.iter().filter(|c| c.dim).collect();
        assert_eq!(filled.len(), 5);
        assert_eq!(empty.len(), 5);
        assert_ne!(filled[0].color, filled[filled.len() - 1].color);
    }

    #[test]
    fn bar_series_history_height_depth() {
        let out = bar_series(&[Some(8.0), Some(92.0)], 2, Some(0.0), Some(100.0), true);
        let r0 = out[0].color.expect("colored").0;
        let r1 = out[1].color.expect("colored").0;
        assert!(r1 > r0);
        assert_ne!(styled_to_plain(&out), "  ");
    }

    #[test]
    fn sparkline_renders_within_width_and_handles_edge_cases() {
        let vals: Vec<Option<f64>> = (0..20).map(|v| Some(v as f64)).collect();
        let out = sparkline(&vals, 10, None, None);
        assert_eq!(out.chars().count(), 10);
        assert!(out.chars().all(|c| SPARK_CHARS.contains(&c)));

        assert_eq!(sparkline(&[], 40, None, None), "…");
        assert!(sparkline(&[None, None, None], 5, None, None).contains(' '));
        assert_eq!(sparkline(&[Some(50.0)], 1, Some(0.0), Some(100.0)), "▄");
    }

    #[test]
    fn trend_arrows_detect_up_down_flat() {
        let up: Vec<Option<f64>> = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]
            .into_iter()
            .map(Some)
            .collect();
        let down: Vec<Option<f64>> = [50.0, 49.0, 47.0, 45.0, 42.0, 40.0, 38.0]
            .into_iter()
            .map(Some)
            .collect();
        let flat: Vec<Option<f64>> = [5.0; 7].into_iter().map(Some).collect();
        assert_eq!(trend_arrow(&up, 3), UP_ARROW);
        assert_eq!(trend_arrow(&down, 3), DOWN_ARROW);
        assert_eq!(trend_arrow(&flat, 3), FLAT_ARROW);
    }

    #[test]
    fn history_ring_buffer_bounds() {
        let mut h = History::new(3);
        for v in 0..10 {
            h.push(Some(v as f64));
        }
        assert_eq!(h.values(), vec![Some(7.0), Some(8.0), Some(9.0)]);
        assert_eq!(h.stats(), (Some(7.0), Some(9.0), Some(9.0)));
    }

    #[test]
    fn system_history_gpu_and_temp_alignment() {
        let mut sh = SystemHistory::new(10);
        sh.push(
            Some(50.0),
            Some(40.0),
            &[("g0".to_string(), Some(10.0))],
            Some(35.0),
            &[("GPU 0".to_string(), Some(45.0))],
        );
        sh.push(
            Some(55.0),
            Some(42.0),
            &[("g0".to_string(), Some(20.0))],
            Some(36.0),
            &[("GPU 0".to_string(), Some(47.0))],
        );
        sh.push(Some(60.0), Some(44.0), &[], None, &[]);

        assert_eq!(
            sh.gpu_by_label("g0").expect("g0").values(),
            vec![Some(10.0), Some(20.0), None]
        );
        assert_eq!(sh.cpu_temp.values(), vec![Some(35.0), Some(36.0), None]);
        assert_eq!(
            sh.gpu_temp_by_label("GPU 0").expect("GPU 0").values(),
            vec![Some(45.0), Some(47.0), None]
        );
        assert!(sh.has_temp_data());
    }

    #[test]
    fn temp_and_pct_styles_are_distinct() {
        assert_eq!(temp_style(None, 55.0, 80.0), StyleLevel::Dim);
        assert_eq!(temp_style(Some(40.0), 55.0, 80.0), StyleLevel::Green);
        assert_eq!(temp_style(Some(65.0), 55.0, 80.0), StyleLevel::Yellow);
        assert_eq!(temp_style(Some(95.0), 55.0, 80.0), StyleLevel::Red);
        assert_eq!(temp_style(Some(50.0), 55.0, 80.0), StyleLevel::Green);
        assert_eq!(pct_style(Some(50.0), 50.0, 80.0), StyleLevel::Yellow);
    }

    #[test]
    fn process_history_prunes_dead_pids() {
        let mut ph = ProcessHistory::new(5, 2);
        ph.push(&[(1, "a".to_string(), 1.0), (2, "b".to_string(), 2.0)]);
        ph.push(&[(1, "a".to_string(), 1.0)]);
        ph.push(&[(1, "a".to_string(), 1.0)]);
        ph.push(&[(1, "a".to_string(), 1.0)]);
        assert_eq!(ph.graph(2, 20, Some(0.0), None), "…");
        assert_ne!(ph.graph(1, 20, Some(0.0), None), "…");
    }

    #[test]
    fn downsample_handles_empty_and_large_series() {
        assert!(downsample(&[], 10).is_empty());
        let vals: Vec<Option<f64>> = (0..10).map(|v| Some(v as f64)).collect();
        let shrunk = downsample(&vals, 5);
        assert_eq!(
            shrunk,
            vec![Some(0.5), Some(2.5), Some(4.5), Some(6.5), Some(8.5)]
        );
    }

    #[test]
    fn cores_bars_renders_expected_length() {
        let bars = cores_bars(&[0.0, 50.0, 100.0], true);
        assert_eq!(bars.len(), 6);
        assert_eq!(bars[0].ch, ' ');
        assert_eq!(bars[4].ch, '█');
    }

    #[test]
    fn lerp_color_hits_exact_five_stops_and_clamps() {
        assert_eq!(lerp_color(-1.0), Rgb(40, 190, 90));
        assert_eq!(lerp_color(0.0), Rgb(40, 190, 90));
        assert_eq!(lerp_color(0.25), Rgb(150, 214, 64));
        assert_eq!(lerp_color(0.50), Rgb(250, 208, 40));
        assert_eq!(lerp_color(0.75), Rgb(250, 150, 44));
        assert_eq!(lerp_color(1.0), Rgb(250, 55, 46));
        assert_eq!(lerp_color(2.0), Rgb(250, 55, 46));
    }

    #[test]
    fn bar_single_none_renders_dim_empty_blocks() {
        let bar = bar_single(None, 8, 0.0, 100.0, true);
        assert_eq!(bar.len(), 8);
        assert!(bar.iter().all(|c| c.ch == '░' && c.dim));
    }
}
