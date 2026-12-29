//! Resolve the responses of the two sounding rooms. Keep their fitted networks ready
//! while the exact filters are being built, or while the mixer is too busy to run them.
use super::Room;
use super::space::{Answer, Whose};
use crate::library::Library;
use agentengine_assets::{Echo, echo};
use agentengine_audio::{Bounce, Energy, Place, ROOMS, Response, Reverb};
use agentengine_core::{Fault, Result, Vec3};
use agentengine_world::World;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

const FITTED: &str = "response_exact = false";

#[derive(Default)]
pub(super) struct Responses {
    cache: Option<Box<Cache>>,
    // Requested files can disappear while the mixer still owns a return.
    // Only a successful Controller::room changes these slots.
    playing: [Option<Rc<Active>>; ROOMS],
}

/// A named response accepted for one mixer slot. Keep this with the speaker so
/// inspection can report what is playing even when the queue rejected a change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Model {
    Missing,
    Fitted { source: &'static str, reason: &'static str },
    Exact { source: &'static str, seconds: f32, limited: bool },
}

/// The accepted filters stay with their own room. A new room using the same
/// file can prepare a full bake while this one continues with a shortened tail.
pub(super) struct Active {
    whose: Whose,
    world: Weak<()>,
    file: Arc<Echo>,
    response: Response,
}

type Choice = (Option<Place>, Option<Model>, Option<Rc<Active>>);

struct Cache {
    library: Library,
    version: u32,
    // Resolve a name, including a missing one, just once per edition. Two names may share a file.
    names: Vec<(String, Option<Arc<Echo>>)>,
    filters: Vec<Filters>,
    busy: bool,
}

struct Filters {
    file: Arc<Echo>,
    state: State,
    asked: bool,
}

enum State {
    Start,
    Waiting(Receiver<Result<Response>>),
    Ready(Response),
    Retry(u8),
    Failed,
}

pub(super) fn network(reverb: Reverb, level: f32) -> Place {
    Place::Network(Reverb { early: (reverb.early * level).min(4.), late: (reverb.late * level).min(4.), ..reverb })
}

impl Responses {
    pub(super) fn places(
        &mut self,
        answers: [Option<Answer>; ROOMS],
        world: Option<&World>,
        library: &Library,
        load: f32,
        now: Option<&super::Now>,
    ) -> [Choice; ROOMS] {
        let requests = answers.map(|answer| {
            let Whose::Room(entity) = answer?.whose else { return None };
            let room = world?.get::<Room>(entity)?;
            Some((room.response.as_deref()?, room.response_exact))
        });
        if requests.iter().all(Option::is_none) {
            self.cache = None;
            return answers.map(|answer| (answer.map(|a| network(a.reverb, a.level)), None, None));
        }
        if self.cache.as_ref().is_some_and(|cache| !library.same_shelf(&cache.library)) {
            self.cache = None;
        }
        let cache = self.cache.get_or_insert_with(|| {
            Box::new(Cache {
                library: library.clone(),
                version: library.version(),
                names: Vec::new(),
                filters: Vec::new(),
                busy: false,
            })
        });
        if cache.version != library.version() {
            cache.names.clear();
            cache.version = library.version();
        }
        cache.names.retain(|(name, _)| requests.iter().flatten().any(|(want, _)| name == *want));
        let files = requests.map(|request| {
            let (name, _) = request?;
            if let Some((_, file)) = cache.names.iter().find(|(known, _)| known == name) {
                return file.clone();
            }
            let file = library.echo(name).map_err(|fault| library.fault(fault)).ok();
            cache.names.push((name.to_owned(), file.clone()));
            file
        });
        // The file itself, not its spelling, owns the pending result. Dropping the receiver
        // cancels delivery after an edit or a move to a different room.
        cache.filters.retain(|f| files.iter().flatten().any(|file| Arc::ptr_eq(file, &f.file)));
        // Above half load the mixer already shortens new responses. Above three quarters
        // switch to the fitted network and give it room to recover before switching back.
        cache.busy = load > 0.75 || cache.busy && load > 0.5;
        for filters in &mut cache.filters {
            filters.asked = false;
        }
        std::array::from_fn(|i| {
            let Some(answer) = answers[i] else { return (None, None, None) };
            let Some((name, exact)) = requests[i] else {
                return (Some(network(answer.reverb, answer.level)), None, None);
            };
            let Some(file) = &files[i] else { return (None, Some(Model::Missing), None) };
            let source = source(file);
            let reason = if !exact {
                FITTED
            } else if cache.busy {
                "mixer load"
            } else {
                let origin = now.map(super::Now::room_world).unwrap_or_default();
                let playing = match &self.playing[i] {
                    Some(old)
                        if old.whose == answer.whose && old.world.ptr_eq(&origin) && Arc::ptr_eq(&old.file, file) =>
                    {
                        Ok(old.clone())
                    }
                    _ => cache.response(name, file, load).map(|response| {
                        // Share the filter bank without inheriting another room's
                        // history or the load limit the mixer chose for it.
                        Rc::new(Active {
                            whose: answer.whose,
                            world: origin.clone(),
                            file: file.clone(),
                            response: response.for_room(),
                        })
                    }),
                };
                match playing {
                    Ok(active) => {
                        let response = &active.response;
                        let model = Model::Exact { source, seconds: response.seconds(), limited: response.limited() };
                        return match response.with_level(answer.level) {
                            Ok(response) => (Some(Place::Response(response)), Some(model), Some(active)),
                            Err(fault) => {
                                library.fault(fault);
                                (None, Some(Model::Missing), None)
                            }
                        };
                    }
                    Err(reason) => reason,
                }
            };
            let echo::Fit { size, decay, delay, early, late } = file.fit;
            let fit = network(Reverb { size, decay, delay, early, late, ..Reverb::HALL }, answer.level);
            (Some(fit), Some(Model::Fitted { source, reason }), None)
        })
    }

    /// Whether `next` belongs to another room than what plays in the slot, or to the same one after a cut.
    pub(super) fn another(&self, slot: usize, next: Option<&Rc<Active>>) -> bool {
        let same = |old: &Active, new: &Active| old.whose == new.whose && old.world.ptr_eq(&new.world);
        next.is_some_and(|new| self.playing[slot].as_deref().is_none_or(|old| !same(old, new)))
    }

    pub(super) fn accepted(&mut self, slot: usize, keep: Option<Rc<Active>>) {
        self.playing[slot] = keep;
    }

    #[cfg(test)]
    pub(super) fn finish(&mut self) {
        for filters in &mut self.cache.as_mut().unwrap().filters {
            if let State::Waiting(worker) = &filters.state {
                let response = worker.recv_timeout(std::time::Duration::from_secs(15)).unwrap().unwrap();
                filters.state = State::Ready(response);
            }
            assert!(matches!(filters.state, State::Ready(_)));
        }
    }
}

/// What plays once it is ready, on a mixer that is not busy.
pub(super) fn wanted(file: &Echo, exact: bool) -> Model {
    let source = source(file);
    match (&file.source, exact) {
        (_, false) => Model::Fitted { source, reason: FITTED },
        (echo::Source::Recording(samples), _) => {
            Model::Exact { source, seconds: samples.len() as f32 / echo::RATE as f32, limited: false }
        }
        (echo::Source::Baked(table), _) => Model::Exact { source, seconds: table.seconds, limited: false },
    }
}

fn source(file: &Echo) -> &'static str {
    match file.source {
        echo::Source::Recording(_) => "recording",
        echo::Source::Baked(_) => "baked",
    }
}

impl Cache {
    fn response(&mut self, name: &str, file: &Arc<Echo>, load: f32) -> Result<&Response, &'static str> {
        let index = self.filters.iter().position(|f| Arc::ptr_eq(&f.file, file)).unwrap_or_else(|| {
            self.filters.push(Filters { file: file.clone(), state: State::Start, asked: false });
            self.filters.len() - 1
        });
        let filters = &mut self.filters[index];
        if !filters.asked {
            filters.asked = true;
            filters.advance(&self.library, name, load);
            // A new admission can use all six seconds again. The playing slots
            // above retain their accepted length until the mixer takes a change.
            if load <= 0.5 && matches!(&filters.state, State::Ready(r) if r.limited()) {
                filters.state = State::Start;
                filters.advance(&self.library, name, load);
            }
        }
        match &filters.state {
            State::Ready(response) => Ok(response),
            State::Failed => Err("preparation failed"),
            _ => Err("preparing"),
        }
    }
}

impl Filters {
    fn advance(&mut self, library: &Library, name: &str, load: f32) {
        let report = |fault: Fault| {
            let cause = format!("cannot prepare room response `{name}`: {}", fault.cause);
            library.fault(Fault { cause, ..fault });
        };
        match &mut self.state {
            State::Ready(_) | State::Failed => {}
            State::Start | State::Retry(0) => {
                self.state = match prepare(&self.file.source, load) {
                    Ok(worker) => State::Waiting(worker),
                    Err(fault) => {
                        // The tracer can be using both workers. Keep the fit and try again later.
                        if matches!(self.state, State::Start) {
                            report(fault);
                        }
                        State::Retry(30)
                    }
                }
            }
            State::Retry(left) => *left -= 1,
            State::Waiting(worker) => {
                let result = match worker.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        Err(Fault::new("the echo worker stopped").fix("reload the room or set response_exact = false"))
                    }
                };
                self.state = match result {
                    Ok(response) => State::Ready(response),
                    Err(fault) => {
                        report(fault);
                        State::Failed
                    }
                };
            }
        }
    }
}

fn prepare(source: &echo::Source, load: f32) -> Result<Receiver<Result<Response>>> {
    // Work at the common response rate. Controller::room rebuilds each device's converter
    // when its rate changes, without discarding the recording or preparing the spectra again.
    match source {
        echo::Source::Recording(samples) => Response::prepare_samples(samples.clone(), echo::RATE),
        echo::Source::Baked(table) => {
            let (energy, early) = parts(table);
            Response::prepare(energy, early, echo::RATE, table.seconds, load)
        }
    }
}

fn parts(table: &echo::Table) -> (Energy, Vec<Bounce>) {
    let energy = Energy { early: table.early, late: table.late, from: table.from };
    let early = table
        .reflections
        .iter()
        .map(|tap| {
            let [x, y, z] = tap.from;
            Bounce { delay: tap.delay, gain: tap.gain, from: Vec3::new(x, y, z) }
        })
        .collect();
    (energy, early)
}

#[cfg(test)]
mod tests;
