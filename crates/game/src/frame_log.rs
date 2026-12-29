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
    period: u64,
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
    pub cpu: crate::pace::Cpu,
}

/// Gaps between application submissions, in whole refresh intervals. A move between
/// screens, the first frame and a screen with no reported rate give no estimate.
pub(crate) fn missed(gap: u128, last: u64, now: u64) -> Option<u128> {
    if last != now || now == 0 {
        return None;
    }
    let period = u128::from(now);
    Some(((gap + period / 2) / period).saturating_sub(1))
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
            "frame,tick,weight,width,height,scene_width,scene_height,since_first_ns,gap_ns,acquire_ns,refresh_ns,ahead,\
             missed,fixed_ns,full_ns,cpu_ns,lists_changed,stream_ns,lists_ns,materials_ns,upload_ns,record_ns,submit_ns,rest_ns"
        )
        .map_err(|e| problem(file, e))?;
        Ok(Self { file: file.to_owned(), rows, start: None, last: None, period: 0, number: 0 })
    }

    /// One line per picture, even if several pictures belong to one tick. The first gap is zero.
    pub fn presented(&mut self, now: Instant, p: Picture) -> Result<()> {
        self.number += 1;
        let since = now.duration_since(*self.start.get_or_insert(now)).as_nanos();
        let gap = now.duration_since(self.last.replace(now).unwrap_or(now)).as_nanos();
        let [w, h] = p.size;
        let [x, y] = p.scene.unwrap_or_default();
        let period = p.refresh.filter(|s| s.is_finite() && *s > 0.).map_or(0, |seconds| (seconds * 1e9).round() as u64);
        let missed = missed(gap, self.period, period).map(|n| n.to_string()).unwrap_or_default();
        self.period = period;
        let [stream, lists, materials, upload, record, submit, rest] = p.cpu.marks.map(|(_, t)| t.as_nanos());
        writeln!(
            self.rows,
            "{},{},{:.6},{w},{h},{x},{y},{since},{gap},{},{period},{},{missed},{},{},{},{},\
             {stream},{lists},{materials},{upload},{record},{submit},{rest}",
            self.number,
            p.tick,
            p.weight,
            p.waited.as_nanos(),
            p.ahead,
            p.cpu.fixed_ns,
            p.cpu.full_ns,
            p.cpu.elapsed().as_nanos(),
            u8::from(p.cpu.changed)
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
                cpu: crate::pace::Cpu {
                    fixed_ns: 10,
                    full_ns: 9,
                    marks: [("", Duration::from_nanos(1)); 7],
                    changed: time == 0,
                },
            },
        )
        .unwrap();
    }
    let report = std::fs::read_to_string(&file).unwrap();
    let rows: Vec<_> = report.lines().collect();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| row.split(',').count() == 24));
    assert_eq!(rows[1], "1,9,0.250000,1920,1080,960,540,0,0,125000,16666667,1,,10,9,7,1,1,1,1,1,1,1,1");
    assert_eq!(rows[2], "2,9,0.750000,1920,1080,0,0,8000000,8000000,125000,16666667,1,0,10,9,7,0,1,1,1,1,1,1,1");
    assert_eq!(rows[3], "3,11,0.000000,1920,1080,0,0,36000000,28000000,125000,0,2,,10,9,7,0,1,1,1,1,1,1,1");
    drop(log);
    let error = FrameLog::new(&file).err().unwrap();
    assert!(error.fix.contains("--frame-log"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), report);
}
