//! Compact values for ABI 1. A save has its own dictionary. A live connection
//! has two, one for each direction, lasting until the instance is replaced.

use crate::{Map, Value};
use serde_json::Number;
use std::collections::BTreeMap;
use std::fmt;

mod numbers;
pub use numbers::{NumericChanges, same};

/// Limit both the wire size and the expanded UTF-8 in a single value.
pub const MAX_BYTES: usize = 1024 * 1024;
/// Default limit on the reply to one call, for a Tick with its save.
pub const DEFAULT_REPLY: usize = 256 * 1024;
/// Maximum independent save, in bytes.
pub const MAX_KEEP: usize = 64 * 1024;
/// Maximum paths in one permitted snapshot.
pub const MAX_READS: usize = 10_000;
/// Total calls in one host tick: 1,024 questions, a Tick and any recovery Begin. The last Keep does not count.
pub const MAX_CALLS: usize = 1026;
/// Maximum values and keys in one packet.
pub const MAX_NODES: usize = 65_536;
const MAX_DEPTH: usize = 64;
const DICTIONARY: usize = 16_384;
const SHORT: usize = 128;
// Recovery shares the request budget with at least one [ {}, [] ] tick.
const MAX_BEGIN: usize = MAX_BYTES - 6;

const NULL: u8 = 0;
const FALSE: u8 = 1;
const TRUE: u8 = 2;
const POSITIVE: u8 = 3;
const NEGATIVE: u8 = 4;
const FLOAT: u8 = 5;
const TEXT: u8 = 6;
const REPEAT: u8 = 7;
const ARRAY: u8 = 8;
const OBJECT: u8 = 9;

/// Why a packet cannot be sent or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(&'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Error {}

const TOO_BIG: Error = Error("a packed value or its expanded text exceeds 1 MiB");
const TOO_MANY: Error = Error("more than 65536 values and keys in a packet");
const TOO_MANY_LEFT: Error = Error("more values and keys than are left for this tick");
const SHORT_PACKET: Error = Error("a packed value ends too soon");

/// Pack a self-contained value, for instance a save.
pub fn encode(value: &Value) -> Result<Vec<u8>, Error> {
    Encoder::default().encode(value)
}

/// Read exactly one self-contained value.
pub fn decode(bytes: &[u8]) -> Result<Value, Error> {
    Decoder::default().decode(bytes)
}

// A short reference can stand for much more text than fits in the packet.
// Count expanded bytes and nodes before allocating for either.
#[derive(Clone, Copy)]
struct Budget {
    nodes: usize,
    text: usize,
}

impl Budget {
    fn new() -> Self {
        Self { nodes: MAX_NODES, text: MAX_BYTES }
    }

    fn node(&mut self, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(Error("a packed value is nested more than 64 levels deep"));
        }
        self.nodes = self.nodes.checked_sub(1).ok_or(TOO_MANY)?;
        Ok(())
    }

    fn text(&mut self, len: usize) -> Result<(), Error> {
        self.text = self.text.checked_sub(len).ok_or(TOO_BIG)?;
        Ok(())
    }

    fn value(&mut self, value: &Value, depth: usize) -> Result<(), Error> {
        self.node(depth)?;
        match value {
            Value::String(s) => self.text(s.len())?,
            Value::Array(array) => {
                for item in array {
                    self.value(item, depth + 1)?;
                }
            }
            Value::Object(object) => self.object(object, depth)?,
            _ => {}
        }
        Ok(())
    }

    fn object(&mut self, object: &Map<String, Value>, depth: usize) -> Result<(), Error> {
        for (key, value) in object {
            self.node(depth + 1)?;
            self.text(key.len())?;
            self.value(value, depth + 1)?;
        }
        Ok(())
    }
}

/// Check the bounds before copying a value into a request.
pub fn check(value: &Value) -> Result<(), Error> {
    Budget::new().value(value, 0)
}

/// Check a complete read snapshot before taking a copy or computing its changes.
pub fn check_object(object: &Map<String, Value>) -> Result<(), Error> {
    let mut budget = Budget::new();
    budget.node(0)?;
    budget.object(object, 0)
}

/// Check that a packed Begin leaves room for an unchanged recovery tick.
pub fn check_begin_size(bytes: usize) -> Result<(), Error> {
    if bytes > MAX_BEGIN {
        return Err(Error("begin and an empty tick exceed 1 MiB"));
    }
    Ok(())
}

/// Validate the length of ABI 1's action list before processing its entries.
pub fn check_action_count(count: usize) -> Result<(), Error> {
    if count > 256 {
        return Err(Error("more than 256 actions in one tick"));
    }
    Ok(())
}

/// Validate a spawn or positional sound point at the game's precision.
pub fn check_position(at: &Value) -> Result<(), Error> {
    if at
        .as_array()
        .is_some_and(|xyz| xyz.len() == 3 && xyz.iter().all(|v| v.as_f64().is_some_and(|n| (n as f32).is_finite())))
    {
        Ok(())
    } else {
        Err(Error("expected a position with three finite coordinates"))
    }
}

/// Space left in a future Begin packet. The host can check settings once,
/// the read snapshot once per scheduled tick and the save after each answer.
#[derive(Clone, Copy)]
pub struct BeginBudget(Budget);

impl BeginBudget {
    /// Count the outer array and its settings field.
    pub fn new(settings: &Value) -> Result<Self, Error> {
        let mut budget = Budget::new();
        budget.node(0)?;
        budget.value(settings, 1)?;
        Ok(Self(budget))
    }

    /// Count the full snapshot at the depth where Begin will send it.
    pub fn with_reads(mut self, reads: &Map<String, Value>) -> Result<Self, Error> {
        if reads.len() > MAX_READS {
            return Err(Error("more than 10000 paths for one mod"));
        }
        self.0.node(1)?;
        self.0.object(reads, 1)?;
        Ok(self)
    }

    /// Check depth, expanded text and node counts with the proposed save.
    /// If the returned upper bound exceeds the wire limit, pack the actual
    /// packet with a fresh dictionary to find out whether it fits.
    pub fn with_keep(mut self, kept: &Value) -> Result<usize, Error> {
        self.0.value(kept, 1)?;
        // At most one tag and ten LEB128 bytes (u64::MAX) per value or key,
        // plus all literal text. This covers even references to empty strings.
        Ok((MAX_NODES - self.0.nodes) * 11 + (MAX_BYTES - self.0.text))
    }

    /// Pack an independent save and check it will fit in a new instance.
    /// Supply the same settings and reads used to construct this budget.
    pub fn save(self, kept: &Value, settings: &Value, reads: &Map<String, Value>) -> Result<Vec<u8>, Error> {
        let upper_bound = self.with_keep(kept)?;
        let bytes = if kept.is_null() { Vec::new() } else { encode(kept)? };
        if bytes.len() > MAX_KEEP {
            return Err(Error("mod keep exceeds 64 KiB"));
        }
        if upper_bound > MAX_BEGIN {
            // Near the limit use the exact key order and fresh dictionary
            // a replacement instance will see.
            let mut reads = reads.clone();
            reads.sort_keys();
            let begin = Value::Array(vec![kept.clone(), settings.clone(), Value::Object(reads)]);
            check_begin_size(encode(&begin)?.len())?;
        }
        Ok(bytes)
    }
}

/// The sender's dictionary. Only short strings are numbered.
#[derive(Default)]
pub struct Encoder {
    texts: BTreeMap<String, u32>,
}

impl Encoder {
    /// Pack a message if it fits the remaining allowance. A valid packet
    /// deferred until the next tick must not teach the sender any new words.
    pub fn encode_within(&mut self, value: &Value, remaining: usize) -> Result<Option<Vec<u8>>, Error> {
        self.encode_after_begin(value, MAX_BYTES.saturating_sub(remaining), 0)
    }

    /// Allow fallback only if the message would fit without recovery. Count
    /// earlier requests in this tick even when they were successful.
    pub fn encode_after_begin(&mut self, value: &Value, begin: usize, sent: usize) -> Result<Option<Vec<u8>>, Error> {
        let available = MAX_BYTES.saturating_sub(sent);
        let mut size = 0;
        let bytes = self.encode_if(value, |len| {
            size = len;
            len <= available.saturating_sub(begin)
        })?;
        if size > available {
            return Err(Error("more than 1 MiB of requests this tick"));
        }
        Ok(bytes)
    }

    /// Pack a message if somebody has room for so many bytes. Otherwise the sender learns no words from it.
    pub fn encode_if(&mut self, value: &Value, fits: impl FnOnce(usize) -> bool) -> Result<Option<Vec<u8>>, Error> {
        let before = self.texts.len();
        let bytes = self.encode(value)?;
        if fits(bytes.len()) {
            return Ok(Some(bytes));
        }
        self.texts.retain(|_, index| (*index as usize) < before);
        Ok(None)
    }

    /// Pack one message. A rejected message adds no words to the dictionary.
    pub fn encode(&mut self, value: &Value) -> Result<Vec<u8>, Error> {
        check(value)?;
        let mut out = Vec::new();
        let before = self.texts.len();
        if let Err(error) = self.value(value, &mut out) {
            self.texts.retain(|_, index| (*index as usize) < before);
            return Err(error);
        }
        Ok(out)
    }

    fn value(&mut self, value: &Value, out: &mut Vec<u8>) -> Result<(), Error> {
        match value {
            Value::Null => out.push(NULL),
            Value::Bool(b) => out.push(if *b { TRUE } else { FALSE }),
            Value::Number(n) => number(n, out)?,
            Value::String(s) => self.text(s, out),
            Value::Array(items) => {
                out.push(ARRAY);
                integer(items.len() as u64, out);
                for item in items {
                    self.value(item, out)?;
                }
            }
            Value::Object(map) => {
                out.push(OBJECT);
                integer(map.len() as u64, out);
                for (key, item) in map {
                    self.text(key, out);
                    self.value(item, out)?;
                }
            }
        }
        if out.len() > MAX_BYTES {
            return Err(TOO_BIG);
        }
        Ok(())
    }

    fn text(&mut self, s: &str, out: &mut Vec<u8>) {
        if s.len() <= SHORT {
            if let Some(&number) = self.texts.get(s) {
                out.push(REPEAT);
                integer(number.into(), out);
                return;
            }
            if self.texts.len() < DICTIONARY {
                self.texts.insert(s.to_owned(), self.texts.len() as u32);
            }
        }
        out.push(TEXT);
        integer(s.len() as u64, out);
        out.extend_from_slice(s.as_bytes());
    }
}

fn number(n: &Number, out: &mut Vec<u8>) -> Result<(), Error> {
    if let Some(n) = n.as_u64() {
        out.push(POSITIVE);
        integer(n, out);
    } else if let Some(n) = n.as_i64() {
        out.push(NEGATIVE);
        integer(!n as u64, out);
    } else {
        out.push(FLOAT);
        let n = n.as_f64().filter(|x| x.is_finite()).ok_or(Error("expected a finite number"))?;
        out.extend_from_slice(&n.to_le_bytes());
    }
    Ok(())
}

fn integer(mut n: u64, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

/// The receiver's dictionary, in the order literals arrived.
#[derive(Default)]
pub struct Decoder {
    texts: Vec<String>,
}

impl Decoder {
    /// Read one message. Reject trailing bytes and leave the dictionary untouched on error.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Value, Error> {
        self.decode_within(bytes, &mut MAX_NODES.clone())
    }

    /// Like [`Self::decode`]. Each value and key takes one from `left`, and a message with more is an error.
    pub fn decode_within(&mut self, bytes: &[u8], left: &mut usize) -> Result<Value, Error> {
        if bytes.len() > MAX_BYTES {
            return Err(TOO_BIG);
        }
        let before = self.texts.len();
        let mut reader = Reader { bytes, texts: &mut self.texts, budget: Budget::new() };
        let most = MAX_NODES.min(*left);
        reader.budget.nodes = most;
        let result = reader.value(0).and_then(|value| {
            if !reader.bytes.is_empty() {
                return Err(Error("unexpected bytes after a packed value"));
            }
            Ok(value)
        });
        *left -= most - reader.budget.nodes;
        if result.is_err() {
            self.texts.truncate(before);
        }
        result.map_err(|error| if error == TOO_MANY && most < MAX_NODES { TOO_MANY_LEFT } else { error })
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    texts: &'a mut Vec<String>,
    budget: Budget,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (bytes, rest) = self.bytes.split_at_checked(n).ok_or(SHORT_PACKET)?;
        self.bytes = rest;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        let (&byte, rest) = self.bytes.split_first().ok_or(SHORT_PACKET)?;
        self.bytes = rest;
        Ok(byte)
    }

    fn integer(&mut self) -> Result<u64, Error> {
        let mut n = 0;
        for shift in (0..=63).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte > 1 {
                return Err(Error("integer overflows 64 bits"));
            }
            n |= u64::from(byte & 127) << shift;
            if byte < 128 {
                if shift > 0 && byte == 0 {
                    return Err(Error("overlong integer"));
                }
                return Ok(n);
            }
        }
        Err(Error("unterminated integer"))
    }

    fn size(&mut self) -> Result<usize, Error> {
        usize::try_from(self.integer()?).map_err(|_| TOO_BIG)
    }

    fn text(&mut self, tag: u8) -> Result<String, Error> {
        match tag {
            TEXT => {
                let len = self.size()?;
                self.budget.text(len)?;
                let text = str::from_utf8(self.take(len)?).map_err(|_| Error("expected UTF-8 text"))?;
                if len <= SHORT && self.texts.len() < DICTIONARY {
                    self.texts.push(text.to_owned());
                }
                Ok(text.to_owned())
            }
            REPEAT => {
                let index = self.size()?;
                let text = self.texts.get(index).ok_or(Error("unknown text number"))?;
                self.budget.text(text.len())?;
                Ok(text.clone())
            }
            _ => Err(Error("expected a text key")),
        }
    }

    fn number(&mut self, tag: u8) -> Result<Number, Error> {
        match tag {
            POSITIVE => Ok(Number::from(self.integer()?)),
            NEGATIVE => {
                let n = i64::try_from(self.integer()?).map_err(|_| Error("negative number below i64::MIN"))?;
                Ok(Number::from(!n))
            }
            FLOAT => {
                let bytes = self.take(8)?.try_into().map_err(|_| SHORT_PACKET)?;
                Number::from_f64(f64::from_le_bytes(bytes)).ok_or(Error("expected a finite number"))
            }
            _ => Err(Error("expected a packed number")),
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        self.budget.node(depth)?;
        let tag = self.byte()?;
        Ok(match tag {
            NULL => Value::Null,
            FALSE | TRUE => Value::Bool(tag == TRUE),
            POSITIVE | NEGATIVE | FLOAT => Value::Number(self.number(tag)?),
            TEXT | REPEAT => Value::String(self.text(tag)?),
            ARRAY | OBJECT => {
                let count = self.size()?;
                let per_item = if tag == ARRAY { 1 } else { 2 };
                if count > self.budget.nodes / per_item {
                    return Err(TOO_MANY);
                }
                if count > self.bytes.len() / per_item {
                    return Err(SHORT_PACKET);
                }
                if tag == ARRAY {
                    let mut items = Vec::with_capacity(count.min(256));
                    for _ in 0..count {
                        items.push(self.value(depth + 1)?);
                    }
                    Value::Array(items)
                } else {
                    let mut map = Map::with_capacity(count.min(256));
                    for _ in 0..count {
                        self.budget.node(depth + 1)?;
                        let tag = self.byte()?;
                        let key = self.text(tag)?;
                        let value = self.value(depth + 1)?;
                        if map.insert(key, value).is_some() {
                            return Err(Error("duplicate object key"));
                        }
                    }
                    Value::Object(map)
                }
            }
            _ => return Err(Error("unknown packed value tag")),
        })
    }
}
