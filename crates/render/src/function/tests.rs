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
    refused(&body("discard;"), 4, "discard", "color");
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
    for name in ["shoulder", "hills3", "scatter", "lit", "fs", "soft_lit", "ae_finite", "ae_mine"] {
        refused(&own(name), 3, &format!("the engine has a `{name}` too"), "another name");
    }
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
    refused(&with("//! numbers a=1 b=1 c=1 d=1 e=1"), 1, "5 numbers, a shader has at most 4", fix);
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
    // A large value in memory is work too, and both sides of a branch count.
    assert!(of("var many: array<f32, 4096>; look.color *= many[i32(at.time)];").is_err());
    assert!(
        of("if at.time > 1.0 { look.color *= 2.0; } else { look.color *= 3.0; }")? >= of("look.color *= 2.0;")? + 2
    );
    Ok(())
}

#[test]
fn a_further_check_sees_what_was_read_and_can_refuse_it() {
    let check = |read: &Read| {
        assert!(read.text == LAVA && read.numbers.len() == 4 && read.operations > 200);
        let span = read.module.functions.get_span(read.surface);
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
