//! What mods have done and kept, as text in a recording and in a save.
//!
//! In the start of a recording, after the state: `"mods":{"keeps":{"lights":"01ff"},"asks":{"damage":[5,70]},"until":90,
//! "ticks":[[12,[["lights",["write","power",2]]],[[8234,5.5]],[["lights","02ff"]]]],"ends":{"lights":"03ff"}}`. A tick has
//! its number, the acts, the answers with the hash of each question, and what a mod keeps from then on. That is left out
//! where it would be too much. `keeps` is what they keep at the start, and `ends` after the last whole tick. `asks` has
//! the questions with the ticks from which mods answer them, answer them no more, answer them again and so on. `bodies` has
//! the entities that each has in play at the start, as numbers.
use super::bodies::InPlay;
use super::code::{Done, Keeps, Memory, Names, Table};
use crate::recording::set_mods;
use agentengine_core::{Fault, Result};
use agentengine_mods::{Answer, Did, action};
use agentengine_reflect::serde_json::from_slice;
use agentengine_reflect::{Map, Value, json};
use agentengine_sim::Replay;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The name of a question that the game asks.
pub(crate) type Question = Arc<str>;

/// How much of a recording comes from what.
#[derive(Debug, Default)]
pub(crate) struct Shares {
    pub mods: BTreeMap<String, usize>,
    pub answers: BTreeMap<Question, usize>,
}

impl Shares {
    /// Whoever has written the most, for a fault. Several mods can have a part in an answer.
    pub fn most(&self) -> String {
        let mods = self.mods.iter().max_by_key(|(_, size)| **size);
        let answers = self.answers.iter().max_by_key(|(_, size)| **size);
        match (mods, answers) {
            (mods, Some((question, size))) if mods.is_none_or(|(_, most)| most < size) => {
                format!("in answers to `{question}`")
            }
            (Some((name, _)), _) => format!("by the mod `{name}`"),
            _ => "by nobody".into(),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]).map(|digit| char::from(DIGITS[usize::from(digit)])).collect()
}
fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let pairs = text.as_bytes().chunks(2);
    pairs.map(|pair| u8::try_from((digit(pair[0])? << 4) | digit(*pair.get(1)?)?).ok()).collect()
}

pub(crate) fn keeps(all: &Keeps) -> Value {
    Value::Object(all.iter().map(|(name, bytes)| (name.clone(), hex(bytes).into())).collect())
}

pub(crate) fn start(start: &[u8], memory: &Memory) -> Vec<u8> {
    let mut all = json!({"keeps": keeps(&memory.keeps)});
    if !memory.bodies.is_empty() {
        all["bodies"] = memory.bodies.to_value();
    }
    set_mods(start, |_| all.to_string().into_bytes())
}

/// One tick of a table. `shares` counts how much of it comes from each mod.
pub(crate) fn tick(tick: u64, done: Option<&Done>, keeps: &Keeps, shares: &mut Shares) -> String {
    let (mut acts, mut answers) = (Vec::new(), Vec::new());
    let mut of = |name: &str, what: Value| {
        let text = json!([name, what]).to_string();
        *shares.mods.entry(name.to_owned()).or_default() += text.len();
        text
    };
    if let Some(Done { names, did, .. }) = done {
        let name = |who: &u8| names.get(usize::from(*who)).map_or("", String::as_str);
        acts.extend(did.acts.iter().map(|(who, act)| of(name(who), act.clone().into_value())));
        answers.extend(did.answers.iter().map(|answer| json!([answer.asked, answer.value]).to_string()));
    }
    for (question, text) in done.into_iter().flat_map(|done| &done.questions).zip(&answers) {
        *shares.answers.entry(question.clone()).or_default() += text.len();
    }
    let keeps: Vec<String> = keeps.iter().map(|(name, bytes)| of(name, hex(bytes).into())).collect();
    format!("[{tick},[{}],[{}],[{}]]", acts.join(","), answers.join(","), keeps.join(","))
}

/// `log` can begin before the recording, and go on after one that has got too long. `memory` is that of its end.
pub(crate) fn finish(replay: &mut Replay, memory: &Memory, log: &[(u64, String)]) {
    let ticks: Vec<&str> = log
        .iter()
        .filter(|(tick, _)| *tick > replay.from.0 && *tick <= replay.until.0)
        .map(|(_, text)| text.as_str())
        .collect();
    // Whoever ends in the middle of a playback knows more of it than belongs here.
    let turns = memory.asks.iter().map(|(name, turns)| {
        let until = turns.partition_point(|at| *at <= replay.until.0);
        (name.to_string(), json!(turns[..until]))
    });
    let asks: Map<String, Value> = turns.filter(|(_, turns)| *turns != json!([])).collect();
    if ticks.is_empty() && asks.is_empty() && memory.keeps.is_empty() {
        return;
    }
    replay.start = set_mods(&replay.start, |before| {
        // It has only what they kept at the start, or nothing.
        let mut text = before.strip_suffix(b"}").map_or_else(|| b"{".to_vec(), |before| [before, b","].concat());
        let (asks, ticks, ends) = (Value::Object(asks), ticks.join(","), keeps(&memory.keeps));
        let rest = format!("\"asks\":{asks},\"until\":{},\"ticks\":[{ticks}],\"ends\":{ends}}}", replay.until.0);
        text.extend(rest.into_bytes());
        text
    });
}

pub(super) fn damaged(what: &str) -> Fault {
    Fault::new(format!("what the mods did is damaged in this file: {what}")).fix("use the file as it was written")
}

pub(crate) fn read_keeps(value: &Value) -> Result<Keeps> {
    let bad = || damaged("`keeps` is no table of bytes");
    let one = |(name, text): (&String, &Value)| -> Option<(String, Arc<[u8]>)> {
        Some((name.clone(), unhex(text.as_str()?)?.into()))
    };
    value.as_object().ok_or_else(bad)?.iter().map(|entry| one(entry).ok_or_else(bad)).collect()
}

pub(crate) fn read(text: &[u8]) -> Result<Memory> {
    let mut all: Map<String, Value> = from_slice(text).map_err(|e| damaged(&e.to_string()))?;
    let mut memory = Memory::default();
    if let Some(keeps) = all.get("keeps") {
        memory.keeps = read_keeps(keeps)?;
    }
    if let Some(bodies) = all.get("bodies") {
        memory.bodies = InPlay::read(bodies)?;
    }
    let Some(ticks) = all.remove("ticks") else { return Ok(memory) };
    let until = all.get("until").and_then(Value::as_u64).ok_or_else(|| damaged("`until` is no tick"))?;
    let asks = all.get("asks").and_then(Value::as_object).ok_or_else(|| damaged("`asks` is no table"))?;
    for (name, turns) in asks {
        let turns = turns.as_array().and_then(|turns| turns.iter().map(Value::as_u64).collect::<Option<Vec<_>>>());
        let turns = turns.filter(|turns| turns.is_sorted() && turns.last().is_none_or(|last| *last <= until));
        let turns = turns.ok_or_else(|| damaged(&format!("`asks` has no ticks in their order for `{name}`")))?;
        memory.asks.insert(name.as_str().into(), turns);
    }
    let Value::Array(ticks) = ticks else { return Err(damaged("`ticks` is no list")) };
    let mut names = Vec::new();
    let mut read = Vec::with_capacity(ticks.len());
    let mut before = 0;
    for one in ticks {
        let at = one[0].as_u64().filter(|at| *at > before && *at <= until);
        let at = at.ok_or_else(|| damaged(&format!("after tick {before} comes {}", one[0])))?;
        let did = did(one, &mut names).map_err(|f| Fault { cause: format!("{} (in tick {at})", f.cause), ..f })?;
        read.push((at, did));
        before = at;
    }
    // What the last tick leaves behind. So it is there for all that comes after the recording.
    let ends = all.get("ends").map(read_keeps).transpose()?.unwrap_or_default();
    if !ends.is_empty() {
        if before < until {
            read.push((until, Did::default()));
        }
        if let Some((_, last)) = read.last_mut() {
            for (name, bytes) in &ends {
                last.keeps.push((number(&mut names, name)?, bytes.to_vec()));
            }
        }
    }
    let names: Names = names.into();
    let ticks: BTreeMap<_, _> = read
        .into_iter()
        .map(|(at, did)| (at, Arc::new(Done { names: names.clone(), did, ..Done::default() })))
        .collect();
    memory.table = Some(Arc::new(Table { until, ticks }));
    Ok(memory)
}

/// The number of a mod in this file.
fn number(names: &mut Vec<String>, name: &str) -> Result<u8> {
    let at = names.iter().position(|known| known == name).unwrap_or_else(|| {
        names.push(name.to_owned());
        names.len() - 1
    });
    u8::try_from(at).map_err(|_| damaged("it names more than 256 mods"))
}

fn did(tick: Value, names: &mut Vec<String>) -> Result<Did> {
    let bad = |what: &str| damaged(&format!("{what} is not as it was written"));
    let Value::Array(parts) = tick else { return Err(bad("a tick")) };
    let [_, acts, answers, keeps]: [Value; 4] = parts.try_into().map_err(|_| bad("a tick"))?;
    let mut number = |name: &Value| number(names, name.as_str().ok_or_else(|| bad("the name of a mod"))?);
    let mut did = Did::default();
    for [name, act] in pairs(acts).ok_or_else(|| bad("an act"))? {
        did.acts.push((number(&name)?, action(act).map_err(|fault| damaged(&fault.cause))?));
    }
    for [asked, value] in pairs(answers).ok_or_else(|| bad("an answer"))? {
        did.answers.push(Answer { asked: asked.as_u64().ok_or_else(|| bad("an answer"))?, value });
    }
    for [name, bytes] in pairs(keeps).ok_or_else(|| bad("what a mod keeps"))? {
        let bytes = bytes.as_str().and_then(unhex).ok_or_else(|| bad("what a mod keeps"))?;
        did.keeps.push((number(&name)?, bytes));
    }
    Ok(did)
}

fn pairs(value: Value) -> Option<Vec<[Value; 2]>> {
    let Value::Array(all) = value else { return None };
    let pair = |one| match one {
        Value::Array(two) => two.try_into().ok(),
        _ => None,
    };
    all.into_iter().map(pair).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::Kept;
    use crate::recording::{unwrap, wrap};
    use agentengine_core::Tick;
    use agentengine_mods::Act;

    fn done(did: Did) -> Done {
        let questions = did.answers.iter().map(|_| "damage".into()).collect();
        Done { names: ["a".to_owned(), "b\"é".to_owned()].into(), did, questions, ..Done::default() }
    }

    #[test]
    fn a_recording_gives_back_what_was_done() {
        let did = Did {
            acts: vec![
                (1, Act::Send(json!({"Walk": 0.1}))),
                (0, Act::Write { path: "a/b".into(), value: json!(1e-300) }),
                (0, Act::Spawn { prefab: "p".into(), name: String::new(), at: json!([1.0, 2, 3]) }),
                (1, Act::Remove { entity: "x".into() }),
                (1, Act::Play { sound: "hit".into(), at: None }),
                (1, Act::Tell("\"}],".into())),
            ],
            answers: vec![Answer { asked: u64::MAX, value: json!({"amount": 0.3}) }],
            keeps: Vec::new(),
        };
        let seven: Arc<[u8]> = Arc::from([7]);
        let kept = Keeps::from([("b\"é".to_owned(), seven)]);
        let plain = wrap(7, &Kept::default(), b"{\"a\":1}");
        let from = start(&plain, &Memory { keeps: kept.clone(), ..Memory::default() });
        let mut replay = Replay { start: from, from: Tick(4), until: Tick(9), ..Replay::default() };
        let ends = Keeps::from([("a".to_owned(), Arc::from([])), ("b\"é".to_owned(), Arc::from([0, 15, 255]))]);
        let end =
            Memory { keeps: ends.clone(), asks: [("damage".into(), vec![2, 5, 9, 12])].into(), ..Memory::default() };
        // What came before its start or after its end is not a part of it.
        let mut shares = Shares::default();
        let log = [3, 6, 8, 10].map(|at| (at, tick(at, Some(&done(did.clone())), &ends, &mut shares)));
        finish(&mut replay, &end, &log);
        let opened = unwrap(&replay.start).unwrap();
        assert_eq!((opened.scenes, opened.state), (7, &b"{\"a\":1}"[..]));
        let memory = opened.mods().unwrap().unwrap();
        assert_eq!((&memory.keeps, &memory.asks["damage"][..]), (&kept, &[2, 5, 9][..]));
        let table = memory.table.unwrap();
        assert_eq!((table.until, table.ticks.keys().copied().collect::<Vec<_>>()), (9, vec![6, 8, 9]));
        let again = &table.ticks[&6];
        // The numbers are those of this file. The names are the same.
        assert_eq!(tick(6, Some(again), &ends, &mut shares), log[1].1);
        assert!(shares.mods["b\"é"] > shares.mods["a"] && shares.most() == "by the mod `b\"é`");
        *shares.answers.get_mut("damage").unwrap() += 10_000;
        assert_eq!(shares.most(), "in answers to `damage`");
        assert_eq!((&again.did.answers, again.did.keeps.len()), (&did.answers, 2));
        // The end is a part of the last tick, also when nothing else was done in that.
        let last = &table.ticks[&9];
        assert_eq!((last.did.acts.len(), last.did.answers.len()), (0, 0));
        assert_eq!(last.did.keeps, again.did.keeps);
        assert!(from_slice::<Value>(&replay.start).is_ok());
    }

    #[test]
    fn nothing_is_written_where_nothing_was_done() {
        let start = wrap(7, &Kept::default(), b"{}");
        let mut replay = Replay { start: start.clone(), ..Replay::default() };
        finish(&mut replay, &Memory::default(), &[]);
        assert_eq!(replay.start, start);
        assert!(unwrap(&start).unwrap().mods().unwrap().is_none());
    }

    #[test]
    fn a_damaged_table_is_a_fault_that_says_where() {
        for (text, cause) in [
            ("[]", "damaged"),
            ("{\"keeps\":{\"a\":\"0\"}}", "`keeps`"),
            ("{\"keeps\":{\"a\":\"é\"}}", "`keeps`"),
            ("{\"until\":9,\"ticks\":[]}", "`asks`"),
            ("{\"asks\":{\"a\":[1,\"b\"]},\"until\":9,\"ticks\":[]}", "`a`"),
            ("{\"asks\":{\"a\":[3,2]},\"until\":9,\"ticks\":[]}", "`a`"),
            ("{\"asks\":{\"a\":[3,10]},\"until\":9,\"ticks\":[]}", "`a`"),
            ("{\"asks\":[],\"ticks\":[]}", "`until`"),
            ("{\"asks\":{},\"until\":9,\"ticks\":{}}", "`ticks`"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[],\"ends\":{\"a\":\"0\"}}", "`keeps`"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[7]}", "after tick 0"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[[2,[],[],[]],[2,[],[],[]]]}", "after tick 2 comes 2"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[[10,[],[],[]]]}", "comes 10"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[[2,[],[]]]}", "in tick 2"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[[2,[[\"a\",[\"wirte\"]]],[],[]]]}", "`wirte`"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[[2,[],[[-1,0]],[]]]}", "an answer"),
            ("{\"asks\":{},\"until\":9,\"ticks\":[[2,[],[],[[\"a\",\"x0\"]]]]}", "keeps"),
        ] {
            let fault = read(text.as_bytes()).unwrap_err().to_string();
            assert!(fault.contains(cause) && fault.contains("damaged"), "{text}: {fault}");
        }
        let many: Vec<String> = (0..=256).map(|i| format!("[\"m{i}\",\"\"]")).collect();
        let text = format!("{{\"asks\":{{}},\"until\":9,\"ticks\":[[2,[],[],[{}]]]}}", many.join(","));
        assert!(read(text.as_bytes()).unwrap_err().cause.contains("256"));
    }
}
