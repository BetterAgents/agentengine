//! What a stranger can make of a short text. Each type that reads its values by hand stands here, so whoever adds one
//! adds a line. The memory is measured, so nobody has to believe what a type says of itself.
use agentengine_game::physics::{Layers, Physics};
use agentengine_game::reflect::{Reader, Reflect, Value, held, json};
use agentengine_game::{Focus, Map, animation, nav, particles, sprite};
use agentengine_game::{prelude::Entity, reflect::Cost};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

struct Counted;
// SAFETY: It gives each request to the system as it is.
#[expect(unsafe_code, reason = "an allocator")]
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        MOST.fetch_max(NOW.fetch_add(layout.size(), Relaxed) + layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counted = Counted;

/// Bytes that the reader may make beyond the text.
const ROOM: usize = 1 << 20;
/// Bytes at most from one of the text, while it is read and afterwards. The most are the defaults of a derived type, which
/// `{}` stands for.
const MADE: usize = 500;
/// A type may hold so much more than it is counted for, and its text may be so much longer.
const HIDDEN: usize = 4;

/// Whether a stranger can write this at all.
fn read<T: Reflect>(name: &str, value: &Value) -> bool {
    let text = value.to_string().len();
    let before = NOW.load(Relaxed);
    MOST.store(before, Relaxed);
    let mut reader = Reader::strict().finite().room(ROOM);
    let read = T::from_value(value, &mut reader);
    let most = MOST.load(Relaxed) - before;
    assert!(most <= MADE * text + 2 * ROOM, "{name}: {most} bytes from {text}");
    let holds = NOW.load(Relaxed).saturating_sub(before);
    let Some(read) = read.filter(|_| reader.problems().is_empty()) else { return false };
    let counted = 64 * held(&read, "");
    let shown = read.to_save().to_string().len();
    println!("{name}: {text} bytes of text made {most}, hold {holds}, count for {counted} and show {shown}");
    assert!(counted <= MADE * text + 2 * ROOM, "{name}: {counted} from {text}");
    assert!(holds.max(shown) <= HIDDEN * counted, "{name}: {holds} and {shown}, counted {counted}");
    true
}

#[test]
fn a_short_text_becomes_nothing_large() {
    let long = "a".repeat(200_000);
    let many = |one: Value| Value::Array(vec![one; 20_000]);
    // One long row, and many that are empty.
    let rows: Vec<&str> = std::iter::once(&*long).chain([""; 4000]).collect();
    let some = |one: &str| Value::Array(vec![json!(one); 300]);
    // By hand, and each as short as it can be written.
    for (name, reads) in [
        ("parameter", read::<Vec<animation::Parameter>>("parameter", &many(json!(1)))),
        ("beginning", read::<Vec<animation::Beginning>>("beginning", &many(json!(1)))),
        ("amount of a graph", read::<Vec<animation::Amount>>("amount of a graph", &many(json!("")))),
        ("its name", read::<animation::Amount>("its name", &json!(long))),
        ("spot", read::<Vec<animation::Spot>>("spot", &many(json!(1)))),
        ("names", read::<animation::Names>("names", &many(json!("a")))),
        ("lists of names", read::<Vec<animation::Names>>("lists of names", &many(json!("a")))),
        ("times", read::<animation::Times>("times", &many(json!(1)))),
        ("curve", read::<particles::Curve>("curve", &json!([[0, 1], [1, 0]]))),
        ("amount", read::<Vec<particles::Amount>>("amount", &many(json!(1)))),
        ("tint", read::<Vec<particles::Tint>>("tint", &many(json!("red")))),
        ("layers", read::<Vec<Layers>>("layers", &many(json!("a")))),
        ("names of layers", read::<Layers>("names of layers", &many(json!("a")))),
        ("focus", read::<Vec<Focus>>("focus", &many(json!(1)))),
        ("entity", read::<Vec<Entity>>("entity", &many(json!("1v0")))),
        ("grid", read::<nav::Grid>("grid", &json!({ "rows": vec![".".repeat(300); 300] }))),
        ("frame", read::<Vec<sprite::Frame>>("frame", &many(json!(1)))),
        ("name of a frame", read::<sprite::Frame>("name of a frame", &json!(long))),
        ("frames", read::<sprite::Frames>("frames", &json!("0-30000"))),
        ("names of frames", read::<sprite::Frames>("names of frames", &json!("a,".repeat(9000)))),
        ("cells", read::<sprite::Cells>("cells", &json!(["6000*1"]))),
        ("cells far apart", read::<sprite::Cells>("cells far apart", &json!({ "rows": vec!["1 31*."; 200] }))),
        // Cells without a tile take no memory, however many there are.
        ("empty cells", read::<sprite::Cells>("empty cells", &json!({ "rows": some("1000000*."), "at": [-9, -9] }))),
        ("empty rows", read::<sprite::Cells>("empty rows", &json!({ "rows": ".\n".repeat(100_000) + "1" }))),
        // By a derive: what is not named takes its default.
        ("sprite", read::<Vec<sprite::Sprite>>("sprite", &many(json!({})))),
        ("nothing", read::<Vec<Option<u32>>>("nothing", &many(Value::Null))),
        ("text", read::<Vec<String>>("text", &many(json!("")))),
        ("value", read::<Value>("value", &many(json!({ "": [] })))),
    ] {
        assert!(reads, "{name} has to be right");
    }
    for (name, reads) in [
        ("frames", read::<sprite::Frames>("frames", &json!("0-100000,".repeat(2000)))),
        ("a list of frames", read::<Vec<sprite::Frames>>("a list of frames", &some("0-100000"))),
        ("cells", read::<sprite::Cells>("cells", &some("1000000*1"))),
        ("a terrain", read::<sprite::Cells>("a terrain", &json!({ "rows": ["#"], "legend": { "#": long } }))),
        ("points", read::<particles::Curve>("points", &many(json!([0, 1])))),
        ("a grid", read::<nav::Grid>("a grid", &json!({ "rows": rows }))),
        // These are for a save.
        ("a mesh", read::<nav::NavMesh>("a mesh", &json!({}))),
        ("a map", read::<Map>("a map", &json!({}))),
        ("physics", read::<Physics>("physics", &json!({ "state": { "format": 1, "sum": 1, "data": "" } }))),
    ] {
        assert!(!reads, "{name} has to be refused");
    }
    // A copy of a map shares its cells, and what it holds does not depend on that.
    let mut reader = Reader::strict();
    let cells = sprite::Cells::from_value(&json!(["6000*1"]), &mut reader).unwrap();
    assert!(cells.more_bytes(Cost::Copy) * 10 < cells.more_bytes(Cost::Hold));
}
