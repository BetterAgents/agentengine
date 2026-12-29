//! Both timing examples compare the same fixed work, outside the picture interval.
use agentengine_core::{Fault, Result};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub fixed_ns: u64,
    pub full_ns: u64,
}

fn missing() -> Fault {
    Fault::new("missing or invalid processor rate")
        .fix("measure both programs again with a build that reports fixed_ns and full_ns")
}

impl Rate {
    pub fn new(fixed_ns: u64, full_ns: u64) -> Result<Self> {
        if fixed_ns == 0 || full_ns == 0 {
            return Err(missing());
        }
        Ok(Self { fixed_ns, full_ns })
    }

    pub fn read(row: &Value) -> Result<Self> {
        Self::new(row["fixed_ns"].as_u64().ok_or_else(missing)?, row["full_ns"].as_u64().ok_or_else(missing)?)
    }

    pub fn median(samples: &[Self]) -> Result<Self> {
        if samples.is_empty() {
            return Err(missing());
        }
        let middle = |mut times: Vec<u64>| {
            let i = (times.len() - 1) / 2;
            *times.select_nth_unstable(i).1
        };
        Self::new(
            middle(samples.iter().map(|s| s.fixed_ns).collect()),
            middle(samples.iter().map(|s| s.full_ns).collect()),
        )
    }

    pub fn percent(self) -> f64 {
        100. * self.full_ns as f64 / self.fixed_ns as f64
    }

    /// Check the normalized rates and also the absolute rate. Two slow calibrations
    /// can otherwise make programs on different cores both look like 100 percent.
    pub fn check(self, before: Self) -> Result {
        let outside = |new: f64, old: f64| new * 100. < old * 85. || new * 100. > old * 115.;
        let (a, b) = (before.fixed_ns as f64, self.fixed_ns as f64);
        if outside(a, b) || outside(a * self.full_ns as f64, b * before.full_ns as f64) {
            return Err(Fault::new(format!(
                "processor rates differ by more than 15% ({:.1}% at {} ns and {:.1}% at {} ns)",
                before.percent(),
                before.fixed_ns,
                self.percent(),
                self.fixed_ns
            ))
            .fix("repeat both runs together on a quiet machine with the same pacing"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod pace {
    use super::*;
    use serde_json::json;

    #[test]
    fn reject_incomplete_or_incomparable_rates_even_with_matching_calibrated_percentages() {
        for sample in [json!({}), json!({"fixed_ns":0,"full_ns":5}), json!({"fixed_ns":6,"full_ns":-1})] {
            assert!(Rate::read(&sample).is_err());
        }
        assert!(Rate::median(&[]).is_err());
        let sample = |fixed, full| Rate::new(fixed, full).unwrap();
        let before = sample(100, 100);
        let middle = Rate::median(&[sample(110, 100), sample(800, 100), before]).unwrap();
        assert_eq!(middle.fixed_ns, 110);
        assert!(middle.check(before).is_ok());
        assert!(sample(100, 85).check(before).is_ok());
        assert!(sample(100, 115).check(before).is_ok());
        assert!(sample(100, 84).check(before).is_err());
        assert!(sample(100, 116).check(before).is_err());
        assert!(sample(200, 200).check(before).is_err());
        assert!(sample(50, 50).check(before).is_err());
    }
}
