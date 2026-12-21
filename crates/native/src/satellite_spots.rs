//! Bounded read-only inspection of the satellite-spot observer's owned snapshots.
//! No camera access, calibration, session discovery or RTC command paths.
use std::{
    collections::VecDeque,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;

pub const REFRESH: Duration = Duration::from_millis(250);
const LIMIT: u64 = 8 * 1024 * 1024;
const HISTORY: usize = 120;

/// Conventional location shared with the local observer. No session connection.
pub fn default_file() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
        .unwrap_or_default()
        .join("pipewireao-satellite-spots/latest.json")
}

#[derive(Deserialize)]
pub struct Order {
    pub status: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub flux: Option<f64>,
    pub major_px: Option<f64>,
    pub minor_px: Option<f64>,
    pub fringe_status: String,
    pub fringe_amplitude: Option<f64>,
    pub fringe_phase_rad: Option<f64>,
}

#[derive(Deserialize)]
pub struct Family {
    pub status: String,
    pub center_xy: [Option<f64>; 2],
    pub pixels_per_lod: Option<f64>,
    pub mas_per_pixel: Option<f64>,
    pub angle_deg: Option<f64>,
    pub residual_px: Option<f64>,
    pub mean_flux: Option<f64>,
    pub predicted_xy: Option<[[f64; 2]; 4]>,
    pub spots: [Order; 4],
}

#[derive(Deserialize, PartialEq)]
struct Source {
    kind: String,
    stage: Option<String>,
    role: Option<String>,
    sequence: Option<u64>,
    generation: Option<u64>,
    domain: Option<String>,
    lost_samples: Option<u64>,
    fringed_sequence: Option<u64>,
}

#[derive(Deserialize)]
struct Signal {
    status: String,
    mean_flux: Option<f64>,
}

impl Signal {
    fn value(&self) -> Option<f64> {
        self.mean_flux.filter(|_| self.status == "ok")
    }
}

#[derive(Deserialize)]
struct Sample {
    stage: Option<String>,
    center_xy: Option<[Option<f64>; 2]>,
    pixels_per_lod: Option<f64>,
    angle_deg: Option<f64>,
    sequence: u64,
    alarms: Vec<String>,
    drift_px: Option<f64>,
    width_ratio: Option<f64>,
    fringe_change: Option<f64>,
    #[serde(flatten)]
    primary: Signal,
    dm: Option<Signal>,
}

#[derive(Deserialize)]
struct Observation {
    #[serde(default)]
    history: Vec<Sample>,
    schema_version: u32,
    profile_sha256: String,
    units: String,
    source: Source,
    predicted_center_xy: Option<[f64; 2]>,
    center_scatter: Option<Scatter>,
    #[serde(flatten)]
    primary: Family,
    dm: Option<Family>,
}

#[derive(Deserialize)]
struct Preview {
    shape: [usize; 2],
    pixels: String,
}

#[derive(Deserialize)]
struct Packet {
    generated_unix_s: f64,
    row: Observation,
    preview: Preview,
}

#[derive(Deserialize)]
struct Scatter {
    major_px: f64,
    minor_px: f64,
    angle_deg: f64,
    count: usize,
}

/// All points are one-based detector columns and rows, with y increasing down.
pub struct Trajectory {
    pub trail: Vec<Option<[f64; 2]>>,
    pub current: Option<[f64; 2]>,
    pub predicted: Option<[f64; 2]>,
    pub ellipse: Vec<[f64; 2]>,
    pub origin: [f64; 2],
    pub span: f64,
    axes: Option<[f64; 2]>,
}

impl Trajectory {
    pub fn position(&self, point: [f64; 2]) -> [f64; 2] {
        std::array::from_fn(|i| (point[i] - self.origin[i]) / self.span + 0.5)
    }

    pub fn zoom(&self, point: [f64; 2]) -> [f64; 2] {
        let span = self.axes.map_or(1., |[major, _]| (2.5 * major).max(1e-10));
        std::array::from_fn(|i| (point[i] - self.origin[i]) / span + 0.5)
    }

    pub fn label(&self) -> String {
        let uncertainty = self.axes.map_or_else(String::new, |[a, b]| {
            format!(" · detector 1σ zoom · {a:.4} × {b:.4} px")
        });
        format!("Center trail · {:.3} px wide{uncertainty}", self.span)
    }
}

pub struct Frame {
    time: f64,
    row: Observation,
    pub shape: [usize; 2],
    pub pixels: Vec<u8>,
}

impl Frame {
    fn read(path: &Path) -> Result<Self, String> {
        let fail = |e: std::io::Error| e.to_string();
        let meta = path.metadata().map_err(fail)?;
        if !meta.is_file() || meta.len() > LIMIT {
            return Err("Expected a snapshot file up to 8 MiB".into());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(fail)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(fail)?;
        if bytes.len() as u64 > LIMIT {
            return Err("Snapshot too large".into());
        }
        let Packet {
            generated_unix_s,
            row,
            preview,
        } = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let [h, w] = preview.shape;
        if row.schema_version != 1
            || row.center_scatter.as_ref().is_some_and(|s| {
                s.count < 3
                    || s.minor_px < 0.
                    || s.major_px < s.minor_px
                    || s.major_px > w.max(h) as f64
                    || s.angle_deg.abs() > 180.
            })
            || row
                .predicted_center_xy
                .is_some_and(|p| p.into_iter().any(|x| x.abs() > 8192.))
            || row.history.len() > HISTORY
            || row
                .history
                .last()
                .is_some_and(|s| Some(s.sequence) != row.source.sequence)
            || row
                .history
                .windows(2)
                .any(|w| w[0].sequence >= w[1].sequence)
            || !(1..=4096).contains(&w)
            || !(1..=4096).contains(&h)
            || row.profile_sha256.len() != 64
            || !row.profile_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(
                row.source.kind.as_str(),
                "live" | "simulation" | "fits" | "cube"
            )
            || (row.source.kind == "live"
                && (row.source.sequence.is_none()
                    || row.source.domain.is_none()
                    || row.source.generation.is_none()
                    || row.source.lost_samples.is_none()))
        {
            return Err("Unsupported satellite-spot snapshot".into());
        }
        let pixels = STANDARD.decode(preview.pixels).map_err(|e| e.to_string())?;
        if pixels.len() != w * h {
            return Err("Detector preview dimensions disagree".into());
        }
        let result = Self {
            time: generated_unix_s,
            row,
            shape: [h, w],
            pixels,
        };
        for (_, family) in result.families() {
            let inside = |xy: [Option<f64>; 2]| {
                matches!(xy, [Some(x),Some(y)] if
                (1.0..=w as f64).contains(&x) && (1.0..=h as f64).contains(&y))
            };
            if (family.status == "ok" && !inside(family.center_xy))
                || family
                    .predicted_xy
                    .is_some_and(|orders| orders.iter().any(|p| !inside(p.map(Some))))
                || result
                    .row
                    .history
                    .iter()
                    .any(|s| s.primary.status == "ok" && s.center_xy.is_some_and(|p| !inside(p)))
                || family
                    .spots
                    .iter()
                    .any(|o| o.status == "ok" && !inside([o.x, o.y]))
            {
                return Err("Fit outside the detector".into());
            }
        }
        Ok(result)
    }

    pub fn families(&self) -> impl Iterator<Item = (&'static str, &Family)> {
        std::iter::once(("Apodizer", &self.row.primary))
            .chain(self.row.dm.as_ref().map(|dm| ("DM", dm)))
    }

    pub fn trajectory(&self) -> Trajectory {
        let center = |status: &str, xy: [Option<f64>; 2]| match xy {
            [Some(x), Some(y)] if status == "ok" => Some([x, y]),
            _ => None,
        };
        let current = center(&self.row.primary.status, self.row.primary.center_xy);
        let predicted = self.row.predicted_center_xy;
        let trail: Vec<_> = self
            .row
            .history
            .iter()
            .map(|s| center(&s.primary.status, s.center_xy.unwrap_or_default()))
            .collect();
        let mut ellipse = vec![];
        if let (Some([x, y]), Some(s)) = (current, &self.row.center_scatter) {
            let (sin, cos) = s.angle_deg.to_radians().sin_cos();
            for i in 0..=64 {
                let (v, u) = (f64::from(i) * std::f64::consts::TAU / 64.).sin_cos();
                let (a, b) = (u * s.major_px, v * s.minor_px);
                ellipse.push([x + a * cos - b * sin, y + a * sin + b * cos]);
            }
        }
        let origin = current
            .or(predicted)
            .or_else(|| trail.iter().rev().flatten().next().copied())
            .unwrap_or_default();
        let span = trail
            .iter()
            .flatten()
            .chain(predicted.iter())
            .chain(&ellipse)
            .flat_map(|p| [(p[0] - origin[0]).abs(), (p[1] - origin[1]).abs()])
            .fold(0.001_f64, f64::max)
            * 2.25;
        Trajectory {
            trail,
            current,
            predicted,
            ellipse,
            origin,
            span,
            axes: current
                .and(self.row.center_scatter.as_ref())
                .map(|s| [s.major_px, s.minor_px]),
        }
    }

    /// Square crop in zero-based image indices, including orders near an edge.
    pub fn cutout(&self, family: &Family, index: usize) -> Option<[usize; 3]> {
        let order = &family.spots[index];
        let [x, y] = family.predicted_xy.map(|p| p[index]).or_else(|| {
            if order.status != "ok" {
                return None;
            }
            Some([order.x?, order.y?])
        })?;
        let [h, w] = self.shape;
        let size = 25.min(w).min(h);
        let start = |v: f64, len: usize| {
            (v.round() as usize - 1)
                .saturating_sub(size / 2)
                .min(len - size)
        };
        Some([start(x, w), start(y, h), size])
    }

    pub fn difference(&self) -> bool {
        self.row.source.role.as_deref() == Some("difference")
    }

    pub fn caption(&self) -> String {
        let s = &self.row.source;
        let pair = if s.fringed_sequence.is_some() {
            "paired"
        } else {
            "unpaired"
        };
        let source = match (s.sequence, s.lost_samples) {
            (Some(n), Some(lost)) if s.kind == "live" => {
                format!("Live #{n} · lost {lost} · {pair}")
            }
            (Some(n), _) => format!(
                "{} #{} · {} · {pair}",
                s.kind,
                n,
                s.stage.as_deref().unwrap_or("camera")
            ),
            _ => s.kind.clone(),
        };
        let signal = if self.difference() {
            "Fringe envelope"
        } else {
            "Unfringed"
        };
        format!(
            "{source} · {signal} · {} × {} · {}",
            self.shape[1], self.shape[0], self.row.units
        )
    }

    pub fn alarms(&self) -> Option<String> {
        let current = self.row.history.last()?;
        if current.alarms.is_empty() {
            return None;
        }
        Some(current.alarms.join(" · ").replace('_', " "))
    }

    pub fn comparison(&self) -> Option<String> {
        let samples = &self.row.history;
        let current = samples.last()?;
        let flagged = samples.iter().filter(|s| !s.alarms.is_empty()).count();
        Some(format!(
            "Drift {} px · width ×{} · fringe Δ{} · {flagged}/{} flagged",
            number(current.drift_px),
            number(current.width_ratio),
            number(current.fringe_change),
            samples.len()
        ))
    }

    pub fn previous_count(&self) -> usize {
        self.row.history.len().saturating_sub(1)
    }

    /// The detector and active alarms always describe the latest snapshot.
    pub fn previous(&self, age: usize) -> Option<String> {
        if age == 0 {
            return None;
        }
        let sample = self.row.history.iter().rev().nth(age)?;
        let [x, y] = sample.center_xy.unwrap_or_default();
        Some(format!(
            "Earlier #{} {} · x {} y {} · {} px/λD · {}° · width ×{} · fringe Δ{} · {}",
            sample.sequence,
            sample.stage.as_deref().unwrap_or(""),
            number(x),
            number(y),
            number(sample.pixels_per_lod),
            number(sample.angle_deg),
            number(sample.width_ratio),
            number(sample.fringe_change),
            if sample.alarms.is_empty() {
                sample.primary.status.clone()
            } else {
                sample.alarms.join(", ").replace('_', " ")
            }
        ))
    }

    fn same_series(&self, other: &Self) -> bool {
        let (a, b) = (&self.row.source, &other.row.source);
        a.kind == "live"
            && b.kind == "live"
            && a.generation == b.generation
            && a.domain == b.domain
            && a.sequence < b.sequence
            && self.row.profile_sha256 == other.row.profile_sha256
    }
}

/// Keep only one preview plus bounded scalar histories for each family.
pub struct Monitor {
    file: PathBuf,
    next: Instant,
    pending: Option<JoinHandle<Result<Frame, String>>>,
    pub frame: Option<Frame>,
    pub error: Option<String>,
    pub paused: bool,
    pub lookback: usize,
    pub history: VecDeque<[Option<f64>; 2]>,
}

impl Monitor {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            next: Instant::now(),
            pending: None,
            frame: None,
            error: None,
            paused: false,
            lookback: 0,
            history: VecDeque::new(),
        }
    }

    pub fn inspect(&mut self, age: usize) {
        self.lookback = self
            .frame
            .as_ref()
            .map_or(0, |f| age.min(f.previous_count()));
        if self.lookback > 0 {
            self.paused = true;
        }
    }

    pub fn poll(&mut self) -> bool {
        if !self.paused {
            self.lookback = 0;
        }
        let now = Instant::now();
        if self.paused
            || self
                .pending
                .as_ref()
                .is_some_and(|task| !task.is_finished())
        {
            return false;
        }
        let completed = self.pending.take().map(|task| {
            task.join()
                .unwrap_or_else(|_| Err("Snapshot worker stopped".into()))
        });
        if now >= self.next {
            self.next = now + REFRESH;
            let file = self.file.clone();
            match std::thread::Builder::new().spawn(move || Frame::read(&file)) {
                Ok(task) => self.pending = Some(task),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        let Some(result) = completed else {
            return false;
        };
        self.accept(result)
    }

    fn accept(&mut self, result: Result<Frame, String>) -> bool {
        match result {
            Ok(frame) => {
                self.error = None;
                if let Some(prev) = &self.frame {
                    if prev.time == frame.time
                        && prev.row.source == frame.row.source
                        && prev.row.profile_sha256 == frame.row.profile_sha256
                    {
                        return false;
                    }
                    if !prev.same_series(&frame) {
                        self.history.clear()
                    }
                }
                if !frame.row.history.is_empty() {
                    self.history = frame
                        .row
                        .history
                        .iter()
                        .map(|s| [s.primary.value(), s.dm.as_ref().and_then(Signal::value)])
                        .collect();
                    self.frame = Some(frame);
                    return true;
                }
                if self.history.len() == HISTORY {
                    self.history.pop_front();
                }
                let signal = |f: &Family| f.mean_flux.filter(|_| f.status == "ok");
                self.history.push_back([
                    signal(&frame.row.primary),
                    frame.row.dm.as_ref().and_then(signal),
                ]);
                self.frame = Some(frame);
                true
            }
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    pub fn status(&self) -> &str {
        if self.paused {
            return "Paused";
        }
        if let Some(e) = &self.error {
            return e;
        }
        let Some(frame) = &self.frame else {
            return "Waiting for snapshot";
        };
        if frame.row.source.kind != "live" {
            return "Snapshot";
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        if (now - frame.time).abs() > 2.0 {
            "Stale feed"
        } else {
            "Receiving"
        }
    }
}

pub fn number(v: Option<f64>) -> String {
    match v {
        None => "—".into(),
        Some(x) if x != 0.0 && !(0.001..10000.0).contains(&x.abs()) => format!("{x:.2e}"),
        Some(x) => format!("{x:.3}"),
    }
}

impl Family {
    pub fn geometry(&self) -> String {
        format!(
            "{}   x {}   y {}   RMS {} px",
            self.status,
            number(self.center_xy[0]),
            number(self.center_xy[1]),
            number(self.residual_px)
        )
    }
    pub fn scale(&self) -> String {
        let mut text = format!(
            "{} px/λ/D    {}°",
            number(self.pixels_per_lod),
            number(self.angle_deg)
        );
        if self.mas_per_pixel.is_some() {
            text.push_str(&format!("    {} mas/px", number(self.mas_per_pixel)))
        }
        text
    }
}

/// Shared desktop and terminal columns for the standalone snapshot.
pub const ORDER_HEADERS: [&str; 6] = [
    "#",
    "Signal",
    "RMS axes (px)",
    "Fringe",
    "φ (rad)",
    "Quality",
];

impl Order {
    pub fn cells(&self, difference: bool) -> [String; 5] {
        let quality = if self.status != "ok" {
            &self.status
        } else if difference {
            "envelope"
        } else {
            &self.fringe_status
        };
        [
            number(self.flux),
            format!("{}/{}", number(self.major_px), number(self.minor_px)),
            number(self.fringe_amplitude),
            number(self.fringe_phase_rad),
            quality.into(),
        ]
    }
}

/// Invalid fits leave gaps. Scale separately within each family's recent range.
pub fn trend(history: &VecDeque<[Option<f64>; 2]>, family: usize, width: usize) -> String {
    let values = history
        .iter()
        .skip(history.len().saturating_sub(width))
        .map(|v| v[family]);
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for x in values.clone().flatten() {
        low = low.min(x);
        high = high.max(x);
    }
    values
        .map(|v| match v {
            None => '·',
            Some(_) if low == high => '▄',
            Some(x) => ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
                [((x - low) / (high - low) * 7.).round() as usize],
        })
        .collect()
}

#[cfg(any(test, feature = "test-support"))]
pub fn fixture() -> serde_json::Value {
    use serde_json::json;
    let order = json!({"status":"ok","x":2,"y":3,"flux":0.035,"major_px":1.7,"minor_px":1.4,
        "fringe_status":"ok","fringe_amplitude":0.15,"fringe_phase_rad":0.4});
    let mut row = json!({"status":"ok","center_xy":[4,3],"angle_deg":70,"mean_flux":0.03,"residual_px":0.04,
        "pixels_per_lod":6.4,"mas_per_pixel":3.6,"spots":vec![order;4]});
    row["predicted_xy"] = json!([[3, 3], [3, 3], [3, 3], [3, 3]]);
    row["predicted_center_xy"] = json!([4.2, 3]);
    row["center_scatter"] = json!({"major_px":0.2,"minor_px":0.1,"angle_deg":90,"count":20});
    row["dm"] = row.clone();
    row["schema_version"] = json!(1);
    row["profile_sha256"] = json!("a".repeat(64));
    row["units"] = json!("ADU");
    row["source"] = json!({"kind":"live","sequence":45,"generation":2,"domain":"camera","lost_samples":1,"fringed_sequence":44});
    json!({"row":row,"generated_unix_s":1.0,"preview":{"shape":[6,8],"pixels":STANDARD.encode([123u8;48])}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn satellite_spots_restore_history_and_compare() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut monitor = Monitor::new(file.path().into());
        let mut p = fixture();
        p["row"]["source"]["kind"] = json!("simulation");
        let sample = json!({"status":"ok","sequence":45,"mean_flux":0.03,
            "width_ratio":1.1,"fringe_change":0.2,"drift_px":0.7,"alarms":["pointing","fringe_change"]});
        p["row"]["history"] =
            json!([{"status":"invalid","sequence":43,"alarms":["missing_spots"]},sample]);
        let read = |v: &serde_json::Value| {
            fs::write(file.path(), v.to_string()).unwrap();
            Frame::read(file.path())
        };
        assert!(monitor.accept(read(&p)));
        let f = monitor.frame.as_ref().unwrap();
        let track = f.trajectory();
        assert_eq!(track.trail, [None, None]);
        assert_eq!(track.position(track.current.unwrap()), [0.5, 0.5]);
        assert_eq!(track.ellipse.len(), 65);
        assert_eq!(track.ellipse[0], [4., 3.2]);
        assert!((track.zoom(track.ellipse[0])[1] - 0.9).abs() < 1e-10);
        assert!(track.label().contains("1σ"));
        assert_eq!(f.cutout(&f.row.primary, 0), Some([0, 0, 6]));
        let mut legacy = p.clone();
        for field in ["center_scatter", "predicted_center_xy", "predicted_xy"] {
            legacy["row"].as_object_mut().unwrap().remove(field);
        }
        let old = read(&legacy).unwrap();
        assert!(old.trajectory().ellipse.is_empty());
        assert_eq!(old.cutout(&old.row.primary, 0), Some([0, 0, 6]));
        assert!(f.caption().contains("simulation #45"));
        assert!(f.comparison().unwrap().contains("2/2 flagged"));
        assert_eq!(f.alarms().unwrap(), "pointing · fringe change");
        assert!(f.previous(0).is_none());
        assert!(f.previous(1).unwrap().contains("missing spots"));
        assert!(f.previous(2).is_none());
        monitor.inspect(300);
        assert_eq!(monitor.lookback, 1);
        assert!(monitor.paused);
        monitor.paused = false;
        monitor.poll();
        assert_eq!(monitor.lookback, 0);
        assert_eq!(monitor.history, [[None, None], [Some(0.03), None]]);
        p["row"]["history"][1]["alarms"] = json!([]);
        assert!(read(&p).unwrap().alarms().is_none());
        p["row"]["history"][0]["sequence"] = json!(45);
        assert!(read(&p).is_err());
        p["row"]["history"] = json!([sample]);
        p["row"]["source"]["sequence"] = json!(46);
        assert!(read(&p).is_err());
        p["row"]["history"] = json!(vec![sample; 121]);
        assert!(read(&p).is_err());
    }

    #[test]
    fn satellite_spots_distinguish_frames_with_the_same_timestamp() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut monitor = Monitor::new(file.path().into());
        let mut packet = fixture();
        fs::write(file.path(), packet.to_string()).unwrap();
        assert!(monitor.accept(Frame::read(file.path())));
        assert!(!monitor.accept(Frame::read(file.path())));
        packet["row"]["source"]["sequence"] = json!(46);
        fs::write(file.path(), packet.to_string()).unwrap();
        assert!(monitor.accept(Frame::read(file.path())));
        assert_eq!(monitor.history.len(), 2);
        packet["row"]["profile_sha256"] = json!("b".repeat(64));
        fs::write(file.path(), packet.to_string()).unwrap();
        assert!(monitor.accept(Frame::read(file.path())));
        assert_eq!(monitor.history.len(), 1);
        assert!(!monitor.accept(Frame::read(file.path())));
        packet["row"]["source"]["generation"] = json!(3);
        fs::write(file.path(), packet.to_string()).unwrap();
        assert!(monitor.accept(Frame::read(file.path())));
        assert_eq!(monitor.history.len(), 1);
    }

    #[test]
    fn satellite_spots_follow_latest_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("latest.json");
        let mut monitor = Monitor::new(path.clone());
        assert!(default_file().ends_with("latest.json"));
        assert_eq!(monitor.status(), "Waiting for snapshot");
        let mut packet = fixture();
        fs::write(&path, packet.to_string()).unwrap();
        assert!(!monitor.poll());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !monitor.poll() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(monitor.status(), "Stale feed");
        assert!(!monitor.accept(Frame::read(&path)));
        let frame = monitor.frame.as_ref().unwrap();
        assert_eq!(frame.pixels, [123; 48]);
        assert!(frame.caption().contains("lost 1 · paired"));
        for (_, family) in frame.families() {
            assert!(family.geometry().contains("4.000"));
            assert!(family.scale().contains("mas/px"));
            assert_eq!(family.spots[0].cells(false)[4], "ok");
        }
        monitor.paused = true;
        assert!(!monitor.poll());
        assert_eq!(monitor.status(), "Paused");
        monitor.paused = false;
        for n in 46..170 {
            packet["row"]["source"]["sequence"] = json!(n);
            packet["generated_unix_s"] = json!(n);
            fs::write(&path, packet.to_string()).unwrap();
            assert!(monitor.accept(Frame::read(&path)));
        }
        assert_eq!(monitor.history.len(), 120);
        assert_eq!(trend(&monitor.history, 0, 4), "▄▄▄▄");
        packet["row"]["source"]["generation"] = json!(3);
        packet["row"]["source"]["fringed_sequence"] = json!(null);
        packet["generated_unix_s"] = json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs_f64()
        );
        fs::write(&path, packet.to_string()).unwrap();
        assert!(monitor.accept(Frame::read(&path)));
        assert_eq!(monitor.history.len(), 1);
        assert_eq!(monitor.status(), "Receiving");
        assert!(
            monitor
                .frame
                .as_ref()
                .unwrap()
                .caption()
                .contains("unpaired")
        );
        packet["row"]["source"] = json!({"kind":"cube","role":"difference"});
        packet["generated_unix_s"] = json!(3.0);
        fs::write(&path, packet.to_string()).unwrap();
        assert!(monitor.accept(Frame::read(&path)));
        assert_eq!(monitor.status(), "Snapshot");
        let frame = monitor.frame.as_ref().unwrap();
        assert!(frame.caption().contains("Fringe envelope"));
        assert_eq!(frame.row.primary.spots[0].cells(true)[4], "envelope");
        let missing = dir.path().join("missing");
        assert!(!monitor.accept(Frame::read(&missing)));
        assert!(monitor.error.is_some());
        assert!(!monitor.status().is_empty());
    }

    #[test]
    fn satellite_spots_reject_bad_data_and_show_gaps() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(Frame::read(file.path()).is_err());
        file.as_file().set_len(LIMIT + 1).unwrap();
        assert!(Frame::read(file.path()).is_err());
        for (key, value) in [
            ("/row/predicted_xy/0/0", json!(10)),
            ("/row/center_scatter/minor_px", json!(-1)),
            ("/row/center_scatter/count", json!(2)),
            ("/row/schema_version", json!(2)),
            ("/row/profile_sha256", json!("bad")),
            ("/preview/shape", json!([4097, 1])),
            ("/preview/shape", json!([1, 1])),
            ("/preview/pixels", json!("?")),
            ("/row/source/sequence", json!(null)),
            ("/row/spots/2/x", json!(0)),
            ("/row/center_xy", json!([2, null])),
        ] {
            let mut data = fixture();
            *data.pointer_mut(key).unwrap() = value;
            fs::write(file.path(), data.to_string()).unwrap();
            assert!(Frame::read(file.path()).is_err(), "{key}");
        }
        let v = VecDeque::from([[Some(2.), None], [None, None], [Some(4.), None]]);
        assert_eq!(trend(&v, 0, 3), "▁·█");
        assert_eq!(number(None), "—");
        assert!(number(Some(1e-7)).contains('e'));
    }
}
