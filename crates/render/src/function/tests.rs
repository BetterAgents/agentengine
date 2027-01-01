use super::*;

const LAVA: &str = "//! numbers heat=1 size=2 speed=0.05 crust=0.5
fn surface(at: Point) -> Look {
    var look = plain(at);
    let p = at.place / at.my.size;
    let drift = vec3f(at.time * at.my.speed, 0.0, 0.0);
    let bend = hills3(p + drift, 64) * 2.0;
    let fine = hills3(p * 3.0 + bend - drift, 256);
    let crack = 1.0 - smoothstep(0.0, max(0.3 - 0.2 * at.my.crust, 0.01), abs(fine - 0.5));
    let glow = mix(crack, 0.3, saturate(at.pixel * 3.0 / at.my.size));
    look.color = mix(vec3f(0.09, 0.07, 0.07), vec3f(0.5, 0.1, 0.02), glow);
    look.roughness = mix(0.9, 0.5, glow);
    look.light = vec3f(6.0, 1.1, 0.12) * (glow * glow * at.my.heat);
    return look;
}
";
const PLAIN: &str = "fn surface(at: Point) -> Look { return plain(at); }";

fn read(text: &str) -> Result<Function> {
    Function::read("lava", "shaders/lava.wgsl", text, &|_| Ok(()))
}
/// `with` is a line of the function, the fourth of the file.
fn body(with: &str) -> String {
    format!(
        "const HALF = 0.5;\nfn surface(at: Point) -> Look {{\n    var look = plain(at);\n    {with}\n    return look;\n}}\n"
    )
}
#[track_caller]
fn refused(text: &str, line: u32, cause: &str, fix: &str) {
    let fault = read(text).expect_err(text);
    let fits = fault.file == "shaders/lava.wgsl" && fault.line == line;
    assert!(fits && fault.cause.contains(cause) && fault.fix.contains(fix), "{fault}");
}

#[test]
fn a_function_brings_its_numbers_and_how_much_it_calculates() -> Result<()> {
    let lava = read(LAVA)?;
    let names: Vec<_> = lava.numbers().iter().map(|(name, value)| (name.as_str(), *value)).collect();
    assert_eq!(names, [("heat", 1.), ("size", 2.), ("speed", 0.05), ("crust", 0.5)]);
    assert!((200..OPERATIONS).contains(&lava.operations()), "{}", lava.operations());
    assert!(read(PLAIN)?.numbers().is_empty() && read(PLAIN)?.operations() < 4);
    // Helpers, structs, constants, names for types, branches and Windows line ends are its own business.
    let text = "/* a /* note */ */\r\nalias Tone = vec3f;\r\nstruct Two { a: Tone, b: Tone }\r\nconst TWO = array<f32, 2>(1.0, 2.0);\r\n\
                @must_use fn two(cell: Tone) -> Two { return Two(cell, cell * TWO[1]); }\r\n\
                fn change(tone: ptr<function, Tone>) { *tone *= 0.5; }\r\n\
                fn surface(at: Point) -> Look {\r\n var look = plain(at); let both = two(at.color); look.color = both.b;\r\n\
                change(&look.color); switch i32(at.uv.x) { case 1: { look.light = both.a; } default: {} }\r\n\
                if at.uv.y > 0.5 { return look; } return plain(at); }";
    read(text).map(drop)
}

#[test]
fn the_signature_is_the_one_that_the_engine_calls() {
    let fix = "fn surface(at: Point) -> Look";
    refused("fn surfase(at: Point) -> Look { return plain(at); }", 1, "no function `surface`", fix);
    refused("\nfn surface(at: Point, more: f32) -> Look { return plain(at); }", 2, "more : f32", fix);
    refused("fn surface(at: vec3f) -> Look { return Look(); }", 1, "at : vec3f", fix);
    refused("fn surface(at: Point) -> vec4f { return vec4f(); }", 1, "vec4f", fix);
    refused("fn surface(at: Point) { }", 1, "( at : Point )", fix);
    refused("", 1, "no function `surface`", fix);
}

#[test]
fn a_fault_names_its_line_and_what_was_probably_meant() {
    refused(&body("look.color = at.colour;"), 4, "colour", "did you mean `color`?");
    refused(&body("look.color *= at.my.heat;"), 4, "heat", "Point has place");
    refused(&body("look.color *= hils3(at.place, 64);"), 4, "hils3", "did you mean `hills3`?");
    refused(&body("look.color *= HALV;"), 4, "HALV", "did you mean `HALF`?");
    refused(&body("look.color *= frame.time;"), 4, "frame", "knows only `at`");
    refused(&body("look.color = 1.0;"), 4, "type", "correct the WGSL");
    refused(&body("look.color = "), 5, "", "correct the WGSL");
    let text = LAVA.replace("my.heat", "my.heatt");
    refused(&text, 12, "heatt", "did you mean `heat`?");
    // The checker of the compiler finds this one, and not its parser.
    refused(&body("let bits = 1u << u32(at.time); let v = array<f32, 2>(1.0, 2.0)[2];"), 4, "", "");
}

#[test]
fn what_a_surface_cannot_do_is_refused_with_its_line() {
    let only = "use only what is in Point";
    refused(&body("for (var i = 0; i < 4; i++) { look.color *= 0.5; }"), 4, "a loop", "write its rounds out");
    refused(&body("while at.time > 1.0 { look.color *= 0.5; }"), 4, "a loop", "write its rounds out");
    refused(&body("loop { break; }"), 4, "a loop", "write its rounds out");
    refused(&body("discard;"), 4, "discard", "look.cut");
    refused(&body("look.color *= dpdx(at.uv.x);"), 4, "a derivative", "at.pixel");
    refused(&body("look.color *= fwidth(at.uv.x);"), 4, "a derivative", "at.pixel");
    refused(&body("storageBarrier();"), 4, "only calculates", only);
    refused(&format!("var<private> kept: f32;\n{PLAIN}"), 1, "a global: kept", only);
    refused(
        &format!("{PLAIN}\n@group(1) @binding(0) var<uniform> kept: f32;"),
        2,
        "an attribute: @group",
        "the engine",
    );
    refused(&format!("{PLAIN}\n@fragment fn main() {{}}"), 2, "an attribute: @fragment", "the engine");
    refused(&format!("override SIZE = 1.0;\n{PLAIN}"), 1, "a global: SIZE", only);
    refused(&format!("enable f16;\n{PLAIN}"), 1, "a directive: enable", "none");
    refused(&format!("diagnostic(off, derivative_uniformity);\n{PLAIN}"), 1, "a directive: diagnostic", "none");
    refused(&format!("#include \"include/tone.wgsl\"\n{PLAIN}"), 1, "an include", "this file");
    refused(&format!("fn odd(a: ptr<private, f32>) -> f32 {{ return *a; }}\n{PLAIN}"), 1, "a type", only);
    refused(&format!("fn odd(a: texture_2d<f32>) {{}}\n{PLAIN}"), 1, "a type", only);
    refused(&format!("{PLAIN}\n// so\u{2028}var<private> kept: f32;"), 2, "no line break", "plain");
    refused(&format!("{PLAIN}\n/* so"), 2, "a comment without an end", "close it");
}

#[test]
fn a_helper_with_a_name_of_the_engine_is_refused() {
    let own = |name: &str| format!("{PLAIN}\n\nfn {name}(x: f32) -> f32 {{ return x; }}");
    for name in ["shoulder", "hills3", "scatter", "lit", "fs", "soft_lit"] {
        refused(&own(name), 3, &format!("the engine has a `{name}` too"), "another name");
    }
    refused(&own("ae_mine"), 3, "`ae_mine` is a name of the engine", "another name");
    refused(&body("look.color *= ae_numbers(vec4f(1.0)).none;"), 4, "`ae_numbers` is a name of the engine", "");
    // The text around the function would call these too.
    for name in ["saturate", "max", "vec3f", "mat4x4f"] {
        refused(&own(name), 3, &format!("WGSL has a `{name}` too"), "another name");
    }
    refused(&format!("alias Material = f32;\n{PLAIN}"), 1, "the engine has a `Material` too", "another name");
    refused(&format!("const frame = 1.0;\n{PLAIN}"), 1, "the engine has a `frame` too", "another name");
    refused(&format!("{}\n{}", own("mine"), "const mine = 1;"), 4, "`mine` is there twice", "another name");
    let fault = Function::read("soft", "shaders/soft.wgsl", PLAIN, &|_| Ok(())).unwrap_err();
    assert!(fault.cause.contains("`soft` is a shader of the engine") && fault.fix.contains("another name"), "{fault}");
}

#[test]
fn the_numbers_of_the_first_line_are_checked() {
    let with = |line: &str| format!("{line}\n{PLAIN}");
    let fix = "`//! numbers heat=1 size=2`";
    refused(&with("//! numbers a=1 b=1 c=1 d=1 e=1"), 1, "5 numbers, a surface function has at most 4", fix);
    refused(&with("//! numbers heat=1 heat=2"), 1, "`heat` is there twice", fix);
    refused(&with("//! numbers heat=hot"), 1, "`hot` is no number for `heat`", fix);
    refused(&with("//! numbers heat=inf"), 1, "`inf` is no number", fix);
    refused(&with("//! numbers heat"), 1, "`heat` has no value", fix);
    refused(&with("//! numbers for=1"), 1, "`for` cannot be the name", fix);
    refused(&with("//! numbers 2x=1"), 1, "`2x` cannot be the name", fix);
    refused(&with("//! number heat=1"), 1, "names no numbers", fix);
    refused(&with("\n//! numbers heat=1"), 2, "not in the first line", fix);
    refused(&with("//! pass=opaque"), 1, "a whole shader", "remove the line");
}

/// Each one calls the one before twice, so all of them together are more steps than any computer can walk.
#[test]
fn deep_calls_that_double_are_refused_at_once() {
    let mut text = String::from("fn deep0(x: f32) -> f32 { return x * 1.5 + 1.0; }\n");
    for i in 1..200 {
        text += &format!("fn deep{i}(x: f32) -> f32 {{ return deep{0}(x) + deep{0}(x + 1.0); }}\n", i - 1);
    }
    let with = |deep: usize| {
        format!(
            "{text}fn surface(at: Point) -> Look {{ var look = plain(at); look.color *= deep{deep}(1.0); return look; }}"
        )
    };
    let began = std::time::Instant::now();
    refused(&with(199), 201, "far too many operations", "fewer noises");
    refused(&with(30), 201, "far too many operations", "fewer noises");
    assert!(began.elapsed().as_secs() < 5);
    refused(&with(7), 201, "a surface function has at most 512", "fewer noises");
    assert!(read(&with(5)).is_ok());
}

#[test]
fn calls_count_as_often_as_they_are_made() -> Result<()> {
    let of = |with: &str| read(&body(with)).map(|f| f.operations());
    let one = of("look.color *= hills3(at.place, 64);")?;
    assert_eq!(of("look.color *= hills3(at.place, 64) * hills3(at.own, 64);")? - one, one - of("")?);
    // The numbers in the recipe. The other one is the `*=`.
    assert_eq!(one - of("")?, 191 + 1);
    assert_eq!(of("look.color *= hills2(at.uv, 64);")? - of("")?, 102 + 1);
    // A large value in memory is work too, and both sides of a branch count.
    assert!(of("var many: array<f32, 4096>; look.color *= many[i32(at.time)];").is_err());
    assert!(
        of("if at.time > 1.0 { look.color *= 2.0; } else { look.color *= 3.0; }")? >= of("look.color *= 2.0;")? + 2
    );
    Ok(())
}

#[test]
fn a_dear_step_counts_as_often_as_it_costs() -> Result<()> {
    let of = |with: &str| read(&body(with)).map(|f| f.operations());
    let ground = "let n = at.uv.x; let v = at.place; let i = vec3i(at.place); var many = array<f32, 16>();";
    let without = of(ground)?;
    for (step, cost) in [
        ("max(v, at.eye)", 1),
        ("floor(v)", 1),
        ("v / at.eye", 1),
        ("mix(v, at.eye, n)", 3),
        ("vec3f(exp(n))", 1),
        ("exp(v)", 3),
        ("v % at.eye", 6),
        ("vec3f(pow(n, 2.5))", 2),
        ("pow(v, at.eye)", 6),
        ("vec3f(sin(n))", 8),
        ("sin(v)", 24),
        ("atan2(v, at.eye)", 24),
        ("acos(v)", 48),
        ("vec3f(bitcast<f32>(i.x / 7))", 1 + 16),
        ("bitcast<vec3f>(i % vec3i(7))", 1 + 48),
        ("vec3f(modf(n).fract)", 8),
        ("vec3f(f32(unpack4xU8(bitcast<u32>(n)).x))", 1 + 2 + 1),
        // From the array, and the choice of the place.
        ("vec3f(many[u32(i.x) & 15u])", 1 + 1 + 1 + 1),
        ("vec3f(many[3])", 1),
    ] {
        assert_eq!(of(&format!("{ground} look.color = {step};"))? - without, cost, "{step}");
    }
    Ok(())
}

/// Else a function without a single operation could move arrays for as long as it likes.
#[test]
fn an_array_in_memory_is_work() -> Result<()> {
    let of = |with: &str| read(&body(with)).map(|f| f.operations());
    let two = |n: u32| format!("var a = array<f32, {n}>(); var b = a;");
    // Up to 16 numbers it needs no memory.
    assert_eq!(of(&format!("{} a = b;", two(16)))?, of(&two(16))?);
    assert_eq!(of(&format!("{} a = b;", two(20)))? - of(&two(20))?, 40);
    assert_eq!(of(&format!("{} a[3] = b[4];", two(20)))? - of(&two(20))?, 2);
    assert_eq!(of(&format!("{} a[i32(at.time)] = 1.0;", two(20)))? - of(&two(20))?, 1 + 1 + 4);
    // Only the first small one would find room, so each has to count.
    assert_eq!(of("var a: array<f32, 16>; a[i32(at.time)] = 1.0;")? - of("")?, 64 + 3);
    // A matrix goes there too, but only for a changing index.
    let turned = "let m = mat3x3f(at.eye, at.own, at.place); look.color = m";
    assert_eq!(of(&format!("{turned}[1];"))?, of("")?);
    assert_eq!(of(&format!("{turned}[i32(at.time)];"))? - of("")?, 1 + 9 * 4);
    assert_eq!(of("look.color *= at.place[i32(at.time)];")? - of("")?, 3);
    refused(&body(&two(65)), 4, "a surface function has at most 512", "`array<f32, 65>()`");
    // A table that never changes stays outside.
    let table = |n: u32| format!("const TABLE = array<f32, {n}>({}1.0);\n", "2.0, ".repeat(n as usize - 1));
    let look = body("look.color *= TABLE[i32(at.time) & 255];");
    assert_eq!(
        read(&format!("{}{look}", table(256)))?.operations(),
        read(&format!("{}{look}", table(8)))?.operations()
    );
    let copied = body("var own = TABLE; own[i32(at.time) & 255] = 2.0; look.color *= own[1];");
    assert!(read(&format!("{}{copied}", table(256))).is_err());
    Ok(())
}

#[test]
fn too_many_dear_steps_are_told_with_the_dearest() {
    let many = |step: &str, times: usize| format!("look.color += {step};\n").repeat(times);
    let text =
        body(&format!("\n{}look.color += acos(at.eye);\n{}", many("sin(at.place)", 12), many("sin(at.own)", 12)));
    let line = 1 + text.lines().position(|line| line.contains("acos")).unwrap() as u32;
    refused(&text, line, "a surface function has at most 512", "`acos`, which counts 48");
    // Also in a helper of the author, but a noise of the engine is one step.
    let helper = "fn bent(x: vec3f) -> vec3f { return tan(x); }\n";
    refused(&format!("{helper}{}", body(&many("bent(at.place)", 30))), 1, "at most 512", "`tan`, which counts 24");
    let noises = body(&format!("\n{}", many("hills3(at.place, 64)", 3)));
    refused(&noises, 5, "at most 512", "`hills3(at.place, 64)`, which counts 191");
}

#[test]
fn a_further_check_sees_what_was_read_and_can_refuse_it() {
    let check = |read: &Read| {
        assert!(read.text == LAVA && read.numbers.len() == 4 && read.operations > 200);
        let span = read.module.functions.get_span(read.entry);
        Err(read.fault(span, "not here", "not so"))
    };
    let fault = Function::read("lava", "mods/hot/lava.wgsl", LAVA, &check).unwrap_err();
    assert_eq!(fault, Fault::new("not here").at("mods/hot/lava.wgsl", 2).fix("not so"));
}

#[test]
fn number_seventeen_names_those_in_use_and_its_file() -> Result<()> {
    let some = |count: usize| -> Result<Vec<Function>> {
        (1..=count)
            .map(|i| Function::read(&format!("own{i}"), &format!("shaders/own{i}.wgsl"), PLAIN, &|_| Ok(())))
            .collect()
    };
    Function::check_all(&some(16)?)?;
    let fault = Function::check_all(&some(17)?).unwrap_err();
    assert!(fault.file == "shaders/own17.wgsl" && fault.cause.contains("at most 16"), "{fault}");
    assert!(fault.fix.contains("own1, own2,") && fault.fix.ends_with("own16"), "{fault}");
    Ok(())
}

/// The compiler calls itself for each step inside another one, and a full stack ends the game. All of these are only a
/// little too deep, so that without the limit they would pass here.
#[test]
fn what_is_too_deep_for_the_stack_never_reaches_the_compiler() {
    let set = |value: String| body(&format!("look.roughness = {value};"));
    let around = |left: &str, right: &str, n: usize| format!("{}at.time{}", left.repeat(n), right.repeat(n));
    let indexed = format!("var v: {}f32{}; let w = v{};", "array<".repeat(8), ",1>".repeat(8), "[0]".repeat(130));
    let texts = [
        set(around("", " + at.time", 130)),
        set(around("", " /* , */ + array<f32, 2>(1.0, 2.0)[0]", 70)),
        set(around("- ", "", 130)),
        set(around("(", ")", 40)),
        set(around("abs(", ")", 40)),
        set(around("(", " + 1.0) + 1.0", 40)),
        set(format!("at.place{}.x", ".xyz".repeat(130))),
        body(&format!("if {}(at.time > 1.0) {{ }}", "!".repeat(130))),
        body(&format!("let v = {};", around("vec4f(", ")", 40))),
        body(&indexed),
        body(&format!("{}{}", "{".repeat(20), "}".repeat(20))),
        body(&format!("if at.time > 1.0 {{ }}{}", " else if at.time > 2.0 { }".repeat(20))),
        body(&format!("{}{}", "if at.time > 1.0 { } else { ".repeat(20), "}".repeat(20))),
        body(&format!("var v: {}f32{};", "array<".repeat(70), ",1>".repeat(70))),
    ];
    for text in texts {
        refused(&text, 4, "too deep", "its own `let`");
    }
    // Many beside each other are not deep, and a table may be long.
    let beside = "if at.time > 1.0 { look.roughness = 1.0; }\n".repeat(60);
    let table = format!(
        "const TABLE = array<vec3<f32>, 90>({}vec3<f32>(1.0, 2.0, 3.0));\n",
        "vec3<f32>(-1.0, 2.0, 3.0), ".repeat(89)
    );
    read(&format!("{table}{}", body(&beside))).unwrap();
}

#[test]
fn a_short_text_that_makes_a_large_module_is_refused() {
    // Each one is two of the one before.
    let twice = |count: usize, first: &str, next: &dyn Fn(usize) -> String| -> String {
        (0..count)
            .map(|i| if i == 0 { first.to_owned() } else { next(i - 1).replace("NEW", &format!("D{i}")) })
            .collect()
    };
    let constants = twice(16, "const D0 = array(1.0, 1.0);\n", &|i| format!("const NEW = array(D{i}, D{i});\n"));
    refused(&format!("{constants}{PLAIN}"), 13, "written out", "in one helper");
    refused(&body(&constants.replace('\n', " ")), 4, "written out", "in one helper");
    let structs = twice(14, "struct D0 { a: f32 }\n", &|i| format!("struct NEW {{ a: D{i}, b: D{i} }}\n"));
    refused(&format!("{structs}{PLAIN}"), 14, "written out", "in one helper");
    refused(&format!("const A = array(B);\nconst B = array(A);\n{PLAIN}"), 1, "`A` is made of itself", "another name");
    let many: String = (0..300).map(|i| format!("const C{i} = 1.0;\n")).collect();
    refused(&format!("{many}{PLAIN}"), 257, "more than 256 functions", "leave out");
    refused(&format!("{PLAIN}\n//{}", " ".repeat(64 << 10)), 1, "at most 64", "leave out");
    // All constants together.
    let zero = |n: u32| {
        let two = format!("const A = array<vec4f, {n}>();\nconst B = array<vec4f, {n}>();\n");
        format!("{two}{}", body("look.color *= A[i32(at.time)].xyz + B[i32(at.time)].xyz;"))
    };
    assert!(read(&zero(500)).is_ok());
    refused(&zero(520), 2, "more than 4096 numbers in constants", "smaller");
}

/// The compiler only refers to a table that a function looks into, so many looks are fine.
#[test]
fn a_noise_with_a_table_may_look_into_it_often() {
    let table = format!("const TABLE = array<vec2f, 256>({}vec2f(0.5, 0.5));\n", "vec2f(0.25, -0.75), ".repeat(255));
    let looks = "look.roughness += TABLE[u32(at.time) & 255u].x;\n".repeat(40);
    read(&format!("{table}{}", body(&looks))).unwrap();
}

/// To move a number costs the card nothing, but its driver reads each statement wherever the function is called.
#[test]
fn cheap_statements_count_as_often_as_they_are_called() {
    let cheap = |many: usize, calls: usize| {
        let with = format!("var x = 1.0; {}", "move_it(&x, 2.0);".repeat(calls));
        format!("fn move_it(to: ptr<function, f32>, x: f32) {{ {} }}\n{}", "*to = x;".repeat(many), body(&with))
    };
    assert!(read(&cheap(1000, 10)).is_ok());
    refused(&cheap(1000, 20), 1, "too long", "call `move_it` less often");
}

/// The compiler writes an array of zeros out before it sees that there is no such sum. All of these are only a little too
/// long.
#[test]
fn an_array_that_would_fill_the_memory_never_reaches_the_compiler() {
    let short = "shorter";
    for length in ["4097", "4097u", "4097i", "0x1001", "0X1001u", "LONG", "SAME", "4097 /* , 1 */", "4097,"] {
        let consts = "const LONG = 4097; const SAME: i32 = 4097i;";
        for with in [format!("array<f32, {length}>() + 1.0"), format!("all(array<vec2<f32>,\t{length}>())")] {
            refused(&body(&format!("{consts} let z = {with};")), 4, "more than 4096 numbers", short);
        }
    }
    let number = "as a constant that is just a number";
    for length in ["(4096)", "1 << 13", "8 * 1024", "SUM", "NEXT", "NONE", "4e3", "-1", "8, 8"] {
        let consts = "const LONG = 4097; const SUM = 4000 + 4000; const NEXT = LONG;";
        refused(&body(&format!("{consts} let z = array<f32, {length}>() + 1.0;")), 4, "has to be calculated", number);
    }
    refused(&format!("{PLAIN}\nalias Any = array;"), 2, "has to be calculated", number);
    // What counts is the product, however it is put together.
    let more = "more than 4096 numbers";
    refused(&body("let z = array<array<f32, 65>, 65>() + 1.0;"), 4, more, short);
    refused(&format!("alias Row = array<vec4f, 40>;\nalias Rows = array<Row, 40>;\n{PLAIN}"), 2, more, short);
    refused(
        &format!("struct Two {{\n a: array<mat4x4f, 200>,\n b: array<vec3<f32>, 400>\n}}\n{PLAIN}"),
        1,
        more,
        short,
    );
    refused(&format!("struct Two {{ a: vec4f, b: f32 }}\n{}", body("var z = array<Two, 1000>();")), 5, more, short);
    // The larger one of two with the same name counts.
    let two = |n: u32| {
        format!("fn one() {{ const N = 4; }}\nfn two() {{ const N = {n}; let z = array<f32, N>(); }}\n{PLAIN}")
    };
    assert!(read(&two(5)).is_ok());
    refused(&two(5000), 2, more, short);
    let fine = "const N: u32 = 0x10u;\nalias Row = array<vec2<f32>, N>;\nstruct Rows { a: array<Row, 4,>, b: array<f32, 3i> }\n";
    read(&format!("{fine}{PLAIN}")).unwrap();
}

const INK: &str = "//! numbers width=2
fn screen(at: Pixel) -> vec3f {
    return at.color * (1.0 - outline(at, at.my.width));
}
";
#[test]
fn a_function_for_the_whole_picture_is_told_by_its_name() -> Result<()> {
    let ink = read(INK)?;
    assert!(ink.is_screen() && ink.reads_depth() && ink.numbers() == [("width".to_owned(), 2.)]);
    // An outline looks at eight neighbours.
    assert!((1000..1500).contains(&ink.operations()), "{}", ink.operations());
    assert!(!read(PLAIN)?.is_screen());
    let colors = "fn screen(at: Pixel) -> vec3f { return near(at, vec2f(2.0, 0.0)).color.brg * hills2(at.spot, 64); }";
    assert!(!read(colors)?.reads_depth());
    for part in ["depth", "metres", "place.x", "normal.x"] {
        let helper = format!("fn deep(at: Pixel) -> f32 {{ return at.{part}; }}\n");
        let read = read(&format!("{helper}fn screen(at: Pixel) -> vec3f {{ return vec3f(deep(at)); }}"))?;
        assert!(read.reads_depth(), "{part}");
    }
    let many: Vec<_> = (0..SCREEN_NUMBERS).map(|i| format!("n{i}={i}")).collect();
    let text = |more: &str| {
        format!("//! numbers {}{more}\nfn screen(at: Pixel) -> vec3f {{ return vec3f(at.my.n15); }}", many.join(" "))
    };
    assert_eq!(read(&text(""))?.numbers().len(), SCREEN_NUMBERS);
    refused(&text(" late=1"), 1, "a screen function has at most 16", "first line");
    Ok(())
}
#[test]
fn the_other_name_can_be_that_of_a_helper() -> Result<()> {
    let blend = "fn screen(a: vec3f, b: vec3f) -> vec3f { return 1.0 - (1.0 - a) * (1.0 - b); }";
    assert!(!read(&format!("{blend}\n{PLAIN}"))?.is_screen());
    let helper = "fn surface(x: f32) -> f32 { return x; }";
    assert!(
        read(&format!("fn screen(at: Pixel) -> vec3f {{ return at.color * surface(2.0); }}\n{helper}"))?.is_screen()
    );
    Ok(())
}
#[test]
fn what_is_wrong_with_a_screen_function_is_told_in_its_words() {
    let screen = |body: &str| format!("fn screen(at: Pixel) -> vec3f {{\n    {body}\n}}\n");
    refused("fn screen(at: Point) -> vec3f { return vec3f(); }", 1, "`Point`", "fn screen(at: Pixel) -> vec3f");
    refused("fn screen(at: Pixel) -> vec4f { return vec4f(); }", 1, "vec4f", "fn screen(at: Pixel) -> vec3f");
    refused(&screen("return at.colour;"), 2, "colour", "did you mean `color`");
    refused(&screen("return at.zigzag;"), 2, "zigzag", "Pixel has spot");
    refused(&screen("return nea(at, vec2f(1.0)).color;"), 2, "nea", "did you mean `near`");
    refused(&screen("return textureSample(at);"), 2, "", "");
    refused(
        &screen("var c = at.color; loop { c *= 0.5; if c.x < 0.1 { break; } } return c;"),
        2,
        "a loop",
        "screen function",
    );
    refused(&format!("{PLAIN}\n{INK}").replace("//! numbers width=2", ""), 3, "one file", "a file of its own");
    refused(
        &format!("fn near(x: f32) -> f32 {{ return x; }}\n{}", screen("return at.color;")),
        1,
        "`near` too",
        "another name",
    );
    let most = "sin(near(near(at, vec2f(1.0)), vec2f(1.0)).color) * ".repeat(80);
    refused(&screen(&format!("return {most} 1.0;")), 2, "a screen function has at most 4096", "near");
}
#[test]
fn only_a_function_that_sets_the_cut_of_its_look_makes_holes() -> Result<()> {
    let cuts = |text: &str| read(text).map(|function| function.cuts());
    assert!(cuts(&body("look.cut = at.uv.x - 0.5;"))?);
    assert!(cuts(
        "fn hole(look: ptr<function, Look>) { (*look).cut = 1.0; }\nfn surface(at: Point) -> Look { var all = plain(at); hole(&all); return all; }"
    )?);
    assert!(!cuts(PLAIN)? && !cuts(LAVA)?);
    // A number or a field with this name stays what it was, also beside a look that is written out.
    let out = "return Look(at.color * at.my.cut, 0.0, 1.0, at.light, at.normal);";
    assert!(!cuts(&format!("//! numbers cut=1\nfn surface(at: Point) -> Look {{ {out} }}"))?);
    let own = format!("struct Cell {{ cut: f32 }}\n{}", body("let cell = Cell(0.5); look.color *= cell.cut;"));
    assert!(!cuts(&own)?);
    let both = body("look.cut = at.my.cut;").replace("const HALF = 0.5;", "//! numbers cut=0.5");
    assert!(cuts(&both)?);
    // A screen function can call its own things so.
    read("fn plain(c: vec3f) -> vec3f { return c; }\nfn screen(at: Pixel) -> vec3f { return plain(at.color); }")?;
    refused(&body("look.cutt = 1.0;"), 4, "cutt", "did you mean `cut`?");
    refused(&body("look.color *= at.cut;"), 4, "cut", "a field of `Look`, such as `look.cut`");
    let out = "look = Look(at.color, 0.0, 1.0, at.light, at.normal); look.cut = 1.0;";
    refused(&body(out), 4, "6 components", "start from `plain(at)`");
    refused(&body("look.cut = vec3f(1.0);"), 4, "", "correct the WGSL");
    refused(&body("look.cut = at.colour.x;"), 4, "colour", "did you mean `color`?");
    Ok(())
}

#[test]
fn a_function_that_sets_its_alpha_is_seen_through() -> Result<()> {
    let is = |text: &str| read(text).map(|function| (function.clear(), function.cuts()));
    assert_eq!(is(&body("look.alpha = 0.5;"))?, (true, false));
    assert_eq!(is(&body("look.alpha = 0.5; look.cut = at.uv.x; look.bend = 0.3;"))?, (true, true));
    let moves = "//! numbers reach=1\nfn vertex(at: Vertex) -> vec3f { return at.normal; }\n";
    for lines in ["look.alpha = 0.5;", "look.bend = 0.5; look.alpha = at.uv.x;"] {
        assert_eq!(is(&format!("{moves}{}", body(lines)))?, (true, false));
    }
    // Numbers and fields of the same names, one beside the real thing.
    let out = "return Look(at.color * at.my.alpha * at.my.bend * at.my.cut, 0.0, 1.0, at.light, at.normal);";
    assert_eq!(
        is(&format!("//! numbers alpha=1 bend=1 cut=1\nfn surface(at: Point) -> Look {{ {out} }}"))?,
        (false, false)
    );
    let out = "return Look(at.color * at.my.cut, 0.0, 1.0, at.light, at.normal, at.my.alpha); }
fn unused(look: Look) -> f32 { return look.alpha;";
    assert_eq!(is(&format!("//! numbers alpha=1 cut=1\nfn surface(at: Point) -> Look {{ {out} }}"))?, (true, false));
    // Written out, and no field is named.
    let out = "return Look(at.color * at.my.alpha, 0.0, 1.0, at.light, at.normal, at.my.cut);";
    assert_eq!(is(&format!("//! numbers alpha=1 cut=1\nfn surface(at: Point) -> Look {{ {out} }}"))?, (false, true));
    refused(&body("look.bend = 0.5;"), 4, "`look.bend` bends what is behind", "set `look.alpha` too");
    refused(&body("look.alhpa = 0.5;"), 4, "alhpa", "did you mean `alpha`?");
    refused(&body("look.color *= at.alpha;"), 4, "alpha", "such as `look.alpha`");
    Ok(())
}

#[test]
fn a_function_that_moves_points_says_how_far() -> Result<()> {
    const FIX: &str = "`fn vertex(at: Vertex) -> vec3f`";
    let wave = "fn vertex(at: Vertex) -> vec3f { return vec3f(0.0, sin(at.place.x + at.time) * at.my.reach, 0.0); }";
    let alone = read(&format!("//! numbers size=1 reach=0.2\n{wave}"))?;
    assert_eq!((alone.reach(), alone.cuts()), (Some(1), false));
    let both = read(&format!("//! numbers reach=0.2\n{wave}\n{}", body("look.cut = at.uv.x;")))?;
    assert_eq!((both.reach(), both.cuts()), (Some(0), true));
    // For a pixel it counts three times.
    let plain = read(PLAIN)?.operations();
    let with = |calls: &str| {
        read(&format!("//! numbers reach=1\nfn vertex(at: Vertex) -> vec3f {{ return vec3f({calls}, 0.0, 0.0); }}"))
    };
    let (one, two) = (with("sin(at.time)")?.operations(), with("sin(at.time) + cos(at.time)")?.operations());
    assert!(one > plain + 24 && two > one + 24 && two < one + 40, "{plain} {one} {two}");
    refused(&wave.replace("at.my.reach", "0.1"), 1, "no `reach` says how far", "`reach=0.3`");
    refused(&format!("//! numbers size=1\n{wave}"), 1, "no `reach`", "`//! numbers ..`");
    refused("fn vertex(at: Point) -> vec3f { return at.normal; }", 1, "nobody calls", FIX);
    refused(
        &format!("{PLAIN}\nfn vertex(at: Vertex) -> vec4f {{ return vec4f(1.0); }}").replacen(
            "fn",
            "//! numbers reach=1\nfn",
            1,
        ),
        3,
        "cannot call",
        FIX,
    );
    refused("//! numbers reach=1\nfn vertex(at: Vertex) -> vec3f { return at.color; }", 2, "color", "Vertex has place");
    refused(
        "//! numbers reach=1\nfn vertex(at: Vertex) -> vec3f { return at.plase; }",
        2,
        "plase",
        "did you mean `place`",
    );
    let dear = "//! numbers reach=1\nfn vertex(at: Vertex) -> vec3f { return vec3f(hills3(at.place, 64)); }";
    refused(dear, 2, "`fn vertex` three times", "hills3");
    // A helper with this name stays one.
    let own = "struct Vertex { a: f32 }\nfn vertex(at: Vertex) -> vec3f { return vec3f(at.a); }";
    let helper = body("look.color = vertex(Vertex(0.5));").replace("const HALF = 0.5;", own);
    assert_eq!(read(&helper)?.reach(), None);
    Ok(())
}
