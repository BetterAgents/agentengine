//! Search one numeric key. Only the first five games are independent of earlier answers.
use super::{Row, Series, USUAL, bounds, too_many};
use crate::problem::{Problem, Result};
use crate::step::{self, Action, Condition};
use crate::words;
use serde_json::{Value, json};

pub(super) struct Find {
    pub condition: Condition,
    within: f64,
    whole: bool,
    many: bool,
}

pub(super) struct Found {
    pub text: String,
    pub data: Value,
}

/// Write whole numbers as integers so they also work with integer fields.
fn number(value: f64) -> Value {
    if value.fract() == 0. && value.abs() <= (1_u64 << 53) as f64 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

fn condition(text: &str) -> Result<Condition> {
    let wrong = || {
        Problem::usage("`--find` needs one condition")
            .fix("use a condition as in `expect`, such as \"player/cleared == true\"")
    };
    let mut lines = words::split(text, 1)?;
    if lines.len() != 1 {
        return Err(wrong());
    }
    match step::action("expect", lines.remove(0).words, 1)? {
        Action::Expect { path, compare, value, within: None } if !path.is_empty() => Ok((path, compare, value)),
        _ => Err(wrong()),
    }
}

impl Find {
    pub fn read(spec: &str, text: &str, within: Option<f64>, many: bool) -> Result<(Series, Self)> {
        let wrong = || {
            Problem::usage(format!("`--find` needs one numeric range, got `{spec}`"))
                .fix("give two finite bounds, such as `player/jump=2..4` with `--within 0.01`")
        };
        let (key, range) = Series::parts(spec).ok_or_else(wrong)?;
        let (from, to, step) = bounds(range).ok_or_else(wrong)?;
        if from == to || step.is_some_and(|s| s == 0. || (s > 0.) != (to > from)) {
            return Err(wrong());
        }
        let Some(within) = within.or(step.map(f64::abs)).filter(|n| n.is_finite() && *n > 0.) else {
            return Err(Problem::usage("`--find` needs a positive, finite `--within`")
                .fix("use `--within 0.01` or give a step in the range, such as `2..4/0.01`"));
        };
        let (low, high) = (from.min(to), from.max(to));
        // Keep integer keys usable when the caller gives whole bounds and precision, with room for five.
        let whole = high - low >= 4. && [low, high, within].iter().all(|v| v.fract() == 0.);
        let find = Self { condition: condition(text)?, within, whole, many };
        let middle = find.middle(low, high);
        let points = [low, find.middle(low, middle), middle, find.middle(middle, high), high];
        if points.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(
                Problem::usage(format!("`{range}` is too narrow for five distinct numbers")).fix("give a wider range")
            );
        }
        let series = Series { key: key.to_owned(), values: points.map(number).into() };
        Ok((series, find))
    }

    fn middle(&self, low: f64, high: f64) -> f64 {
        let mid = low.midpoint(high);
        if self.whole { mid.round() } else { mid }
    }

    /// Keep the table sorted. After a single change, every new game splits the one interval still in doubt.
    pub fn narrow(&self, rows: &mut Vec<Row>, mut play: impl FnMut(Value) -> Row) -> Result<Found> {
        let failed =
            || Problem::no("a run failed during the search").fix("correct the error in the table and try again");
        if rows.iter().any(|row| row.failure.is_some()) {
            return Err(failed());
        }
        let mut changes = rows.windows(2).enumerate().filter(|(_, pair)| pair[0].passes != pair[1].passes);
        let first = rows[0].values[0].clone();
        let Some((mut at, _)) = changes.next() else {
            return if rows[0].passes == Some(true) {
                Ok(Found {
                    text: format!("all five samples pass, smallest passing {first}"),
                    data: json!({"smallest_passing": first, "first_passing": first, "last_failing": null}),
                })
            } else {
                Err(Problem::no("no passing value in the five samples").fix("try another range or sweep a finer grid"))
            };
        };
        if changes.next().is_some() {
            return Err(Problem::no("no single threshold: the condition changes more than once")
                .fix("try a smaller range or sweep a grid"));
        }
        loop {
            let (left, right) = (&rows[at].values[0], &rows[at + 1].values[0]);
            let (low, high) = (left.as_f64().unwrap(), right.as_f64().unwrap());
            if high - low <= self.within {
                return if rows[at].passes == Some(true) {
                    Ok(Found {
                        text: format!("last passing {left}, first failing {right}, smallest passing {first}"),
                        data: json!({"last_passing": left, "first_failing": right, "smallest_passing": first}),
                    })
                } else {
                    Ok(Found {
                        text: format!("last failing {left}, first passing {right}, smallest passing {right}"),
                        data: json!({"last_failing": left, "first_passing": right, "smallest_passing": right}),
                    })
                };
            }
            let middle = self.middle(low, high);
            if middle == low || middle == high {
                return Err(Problem::no(format!("no number fits between {left} and {right} at this precision"))
                    .fix("use a larger `--within`"));
            }
            if !self.many && rows.len() >= USUAL {
                return Err(too_many());
            }
            let row = play(number(middle));
            rows.insert(at + 1, row);
            if rows[at + 1].failure.is_some() {
                return Err(failed());
            }
            if rows[at + 1].passes == rows[at].passes {
                at += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(spec: &str, within: f64, many: bool, passes: impl Fn(f64) -> bool) -> (Vec<Row>, Result<Found>) {
        let (series, find) = Find::read(spec, "ok", Some(within), many).unwrap();
        let play = |v: Value| Row { passes: Some(passes(v.as_f64().unwrap())), values: vec![v], ..Row::default() };
        let mut rows = series.values.into_iter().map(&play).collect();
        let result = find.narrow(&mut rows, play);
        (rows, result)
    }

    #[test]
    fn either_end_can_be_the_only_pass() {
        let (rows, found) = search("x=0..8/0.01", 0.25, false, |x| x == 8.);
        assert_eq!(rows.len(), 8);
        assert_eq!(found.unwrap().data, json!({"last_failing": 7.75, "first_passing": 8, "smallest_passing": 8}));
        let (_, found) = search("x=8..0", 0.25, false, |x| x == 0.);
        assert_eq!(found.unwrap().data, json!({"last_passing": 0, "first_failing": 0.25, "smallest_passing": 0}));
    }

    #[test]
    fn a_gap_between_adjacent_numbers_cannot_be_split() {
        let (rows, result) = search("x=1..2", 1e-30, false, |x| x == 2.);
        assert!(result.is_err_and(|e| e.fix.contains("--within")));
        assert!(rows.windows(2).all(|w| w[0].labels() != w[1].labels()));
    }

    #[test]
    fn the_limit_counts_the_five_samples_and_every_new_game() {
        let within = 2.0_f64.powi(-62);
        let (rows, result) = search("x=0..1", within, false, |x| x > 0.);
        assert_eq!(rows.len(), USUAL);
        assert!(result.is_err_and(|e| e.fix.contains("--many")));
        let (rows, result) = search("x=0..1", within, true, |x| x > 0.);
        assert_eq!(rows.len(), USUAL + 1);
        assert_eq!(result.unwrap().data["smallest_passing"], within);
    }
}
