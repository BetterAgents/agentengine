//! Fixed close and distant views of the two heavy surfaces in town.
use super::{Action, Fault, Kind, Leg, PieceDetail, Result, Vec3, fixture, json};
use std::str::FromStr;

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Study {
    pub hall: Mode,
    pub scan: Mode,
    pub focus: Option<Focus>,
    pub detail: PieceDetail,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Full,
    #[default]
    Default,
    Halves,
    Pieces,
}

impl FromStr for Mode {
    type Err = Fault;
    fn from_str(name: &str) -> Result<Self> {
        match name {
            "full" => Ok(Self::Full),
            "default" => Ok(Self::Default),
            "halves" => Ok(Self::Halves),
            "pieces" => Ok(Self::Pieces),
            _ => Err(Fault::new(format!("unknown geometry mode {name}")).fix("use full, default, halves or pieces")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Focus {
    Hall,
    Scan,
    Approach,
}

impl FromStr for Focus {
    type Err = Fault;
    fn from_str(name: &str) -> Result<Self> {
        match name {
            "hall" => Ok(Self::Hall),
            "scan" => Ok(Self::Scan),
            "approach" => Ok(Self::Approach),
            _ => Err(Fault::new(format!("unknown model {name}")).fix("use hall, scan or approach")),
        }
    }
}

impl Study {
    pub(super) fn poses(&self) -> u32 {
        if self.focus == Some(Focus::Approach) { 60 } else { 100 }
    }

    pub(super) fn check(&self, kind: Kind, map: bool) -> Result {
        if kind != Kind::Town && self != &Self::default() {
            return Err(Fault::new("the heavy models are in town").fix("use town for the model comparison"));
        }
        if !map && (self.focus.is_some() || [self.hall, self.scan].contains(&Mode::Pieces)) {
            return Err(Fault::new("the model comparison needs streamed cells").fix("add --map"));
        }
        Ok(())
    }

    pub(super) fn description(&self) -> serde_json::Value {
        json!({"hall": format!("{:?}", self.hall), "scan":format!("{:?}", self.scan),
             "focus":self.focus.map(|f| format!("{f:?}")), "piece_detail":format!("{:?}", self.detail)})
    }

    pub(super) fn prepare(&self, fixture: &mut fixture::Fixture) {
        if let Some(focus) = self.focus {
            let (file, cell, from, to) = match focus {
                Focus::Hall => ("models/hall.glb", "2_0", Vec3::new(120., 1.6, 44.), Vec3::new(120., 1.6, 12.)),
                // Walk at 1.5 m/s through pose 67 of the longer route.
                Focus::Approach => ("models/scan.glb", "2_-1", Vec3::new(120., 6., 0.28), Vec3::new(120., 6., -1.22)),
                Focus::Scan => ("models/scan.glb", "2_-1", Vec3::new(120., 6., 27.), Vec3::new(120., 6., -14.)),
            };
            let path = format!("scenes/town/{cell}.toml");
            fixture.models.retain(|m| m.file() == file);
            fixture.assets.retain(|p, _| *p == path);
            fixture.assets.insert(
                "maps/town.toml".into(),
                "cell = 48\nnear = 72\nahead = 1\nalways = ['town-always']\ncells = 'town/*'\n".into(),
            );
            fixture.assets.insert("scenes/town-always.toml".into(), format!(
                "[entities.sky]\nsky.mood = 'day'\n[entities.player]\nat = [{}, {}, {}]\ncamera.fov = 65\nanchor = {{}}\n",
                from.x, from.y, from.z));
            fixture.walk = vec![Leg { action: Action::Slow, from, to, yaw: 0, ticks: self.poses() }];
        }
        let mut rules = String::new();
        for &model in &fixture.models {
            let mode = match model {
                fixture::Model::Hall => self.hall,
                fixture::Model::Scan(_) => self.scan,
            };
            let rule = match mode {
                Mode::Full => "lods = false",
                Mode::Default => continue,
                Mode::Halves => "halves = true",
                Mode::Pieces => "pieces = true",
            };
            rules.push_str(&format!("[[model]]\nfiles = ['{}']\n{rule}\n", model.file()));
        }
        if !rules.is_empty() {
            fixture.assets.insert("assets.toml".into(), rules);
        }
    }
}
