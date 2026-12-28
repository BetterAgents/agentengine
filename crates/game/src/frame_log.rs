//! Time between submissions to a real window. The clock belongs to the window, outside the simulation.
use agentengine_core::{Fault, Result};
use std::fs::File;
use std::io::{LineWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) struct FrameLog {
    file: PathBuf,
    rows: LineWriter<File>,
    start: Option<Instant>,
    last: Option<Instant>,
    number: u64,
}

pub(crate) struct Picture {
    pub tick: u64,
    pub weight: f64,
    pub size: [u32; 2],
    pub scene: Option<[u32; 2]>,
    pub waited: Duration,
    pub refresh: Option<f64>,
    pub ahead: u32,
}

fn problem(file: &Path, error: std::io::Error) -> Fault {
    Fault::new(format!("cannot write the window frame log: {error}"))
        .at(file.display().to_string(), 0)
        .fix("give --frame-log a new file in a writable folder with space for the log")
}

impl FrameLog {
    pub fn new(file: &Path) -> Result<Self> {
        let mut rows = LineWriter::new(File::create_new(file).map_err(|e| problem(file, e))?);
        writeln!(
            rows,
            "frame,tick,weight,width,height,scene_width,scene_height,since_first_ns,gap_ns,acquire_ns,refresh_ns,ahead"
        )
        .map_err(|e| problem(file, e))?;
        Ok(Self { file: file.to_owned(), rows, start: None, last: None, number: 0 })
    }

    /// One line per picture, even if several pictures belong to one tick. The first gap is zero.
    pub fn presented(&mut self, now: Instant, p: Picture) -> Result<()> {
        self.number += 1;
        let since = now.duration_since(*self.start.get_or_insert(now)).as_nanos();
        let gap = now.duration_since(self.last.replace(now).unwrap_or(now)).as_nanos();
        let [w, h] = p.size;
        let [x, y] = p.scene.unwrap_or_default();
        let period = p.refresh.map_or(0, |seconds| (seconds * 1e9).round() as u64);
        writeln!(
            self.rows,
            "{},{},{:.6},{w},{h},{x},{y},{since},{gap},{},{period},{}",
            self.number,
            p.tick,
            p.weight,
            p.waited.as_nanos(),
            p.ahead
        )
        .map_err(|e| problem(&self.file, e))
    }
}

#[test]
fn a_window_can_give_two_pictures_of_one_tick_and_then_miss_another() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("game.csv");
    let mut log = FrameLog::new(&file).unwrap();
    let start = Instant::now();
    for (time, tick, weight, scene) in [(0, 9, 0.25, Some([960, 540])), (8, 9, 0.75, None), (36, 11, 0., None)] {
        log.presented(
            start + Duration::from_millis(time),
            Picture {
                tick,
                weight,
                size: [1920, 1080],
                scene,
                waited: Duration::from_micros(125),
                refresh: (time < 10).then_some(1. / 60.),
                ahead: if time < 10 { 1 } else { 2 },
            },
        )
        .unwrap();
    }
    let report = std::fs::read_to_string(&file).unwrap();
    let rows: Vec<_> = report.lines().collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].split(',').count(), 12);
    assert_eq!(rows[1], "1,9,0.250000,1920,1080,960,540,0,0,125000,16666667,1");
    assert_eq!(rows[2], "2,9,0.750000,1920,1080,0,0,8000000,8000000,125000,16666667,1");
    assert_eq!(rows[3], "3,11,0.000000,1920,1080,0,0,36000000,28000000,125000,0,2");
    drop(log);
    let error = FrameLog::new(&file).err().unwrap();
    assert!(error.fix.contains("--frame-log"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), report);
}
