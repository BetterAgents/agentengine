//! Apply the same limits before either engine compiles or instantiates a module.
//! The store limiter covers growth, not the work of parsing a file.

use crate::{Fault, Limits, Result};
use agentengine_core::closest;
use wasmparser::{ElementItems, ExternalKind, KnownCustom, Name, Parser, Payload, TypeRef, Validator, WasmFeatures};

pub(crate) const TABLE: usize = 16_384;
const MODULE: usize = 8 * 1024 * 1024;
const FUNCTIONS: u32 = 16_384;
const EXPORTS: [&str; 4] = ["memory", "mod_abi", "mod_space", "mod_call"];

fn invalid(error: impl std::fmt::Display) -> Fault {
    Fault::new(format!("invalid mod WebAssembly: {error}"))
        .fix("build an ABI 1 module for wasm32-unknown-unknown without threads, SIMD or WASI")
}

/// A compiler may use what is called multi-value, and the author has to know how to switch it off.
fn one_value(error: impl std::fmt::Display) -> Fault {
    Fault::new(format!("a jump or a function of the mod gives more than one value: {error}"))
        .fix("build it with RUSTFLAGS=\"-C target-feature=-multivalue\"")
}

fn bound(what: &str, count: u64, limit: u64) -> Result<()> {
    if count > limit {
        return Err(Fault::new(format!("mod has {count} {what}, limit {limit}"))
            .fix(format!("reduce the number of {what} in the module")));
    }
    Ok(())
}

/// Return a short list for trap reports. Wasmi has no native backtrace, so
/// include named entry points and a few other names without implying a stack.
pub(crate) fn check(wasm: &[u8], limits: Limits) -> Result<String> {
    bound("module bytes", wasm.len() as u64, MODULE as u64)?;
    if limits.memory as u64 > (1u64 << 32) {
        return Err(Fault::new("mod memory limit exceeds the wasm32 address space")
            .fix("choose a memory limit at or below 4 GiB"));
    }
    let mut exports = Vec::new();
    let mut names = Vec::new();
    let mut start = None;
    let mut sections = 0;
    for part in Parser::new(0).parse_all(wasm) {
        sections += 1;
        bound("module sections and functions", sections, u64::from(FUNCTIONS) + 128)?;
        match part.map_err(invalid)? {
            Payload::TypeSection(types) => {
                bound("types", types.count().into(), 4096)?;
                for ty in types.into_iter_err_on_gc_types() {
                    let ty = ty.map_err(invalid)?;
                    bound("function parameters", ty.params().len() as u64, 64)?;
                    bound("results", ty.results().len() as u64, 1).map_err(|fault| one_value(fault.cause))?;
                }
            }
            Payload::ImportSection(imports) => {
                if imports.count() > 1 {
                    return Err(invalid("only one engine.log import is allowed"));
                }
                for import in imports {
                    let item = import.map_err(invalid)?;
                    if item.module != "engine" || item.name != "log" || !matches!(item.ty, TypeRef::Func(_)) {
                        let name = format!("{}.{}", brief(item.module), brief(item.name));
                        return Err(Fault::new(format!("mod import {name} is not allowed"))
                            .fix("the only import is engine.log(i32, i32) with no result"));
                    }
                }
            }
            Payload::FunctionSection(funcs) => bound("functions", funcs.count().into(), FUNCTIONS.into())?,
            Payload::TableSection(tables) => {
                bound("tables", tables.count().into(), 1)?;
                for table in tables {
                    bound("table elements", table.map_err(invalid)?.ty.initial, TABLE as u64)?;
                }
            }
            Payload::MemorySection(memories) => {
                bound("memories", memories.count().into(), 1)?;
                for memory in memories {
                    let memory = memory.map_err(invalid)?;
                    if memory.memory64 || memory.shared || memory.page_size_log2.is_some() {
                        return Err(invalid("expected unshared 32-bit memory with 64 KiB pages"));
                    }
                    bound("initial memory pages", memory.initial, (limits.memory / 65_536) as u64)?;
                }
            }
            Payload::GlobalSection(globals) => bound("globals", globals.count().into(), 1024)?,
            Payload::ExportSection(items) => {
                bound("exports", items.count().into(), 128)?;
                for item in items {
                    let item = item.map_err(invalid)?;
                    bound("export name bytes", item.name.len() as u64, 256)?;
                    exports.push(item);
                }
            }
            Payload::StartSection { func, .. } => start = Some(func),
            Payload::ElementSection(elements) => {
                bound("element segments", elements.count().into(), 1024)?;
                let mut total = 0u64;
                for element in elements {
                    total += u64::from(match element.map_err(invalid)?.items {
                        ElementItems::Functions(f) => f.count(),
                        ElementItems::Expressions(_, e) => e.count(),
                    });
                    bound("element initializers", total, TABLE as u64)?;
                }
            }
            Payload::DataCountSection { count, .. } => bound("data segments", count.into(), 1024)?,
            Payload::DataSection(data) => bound("data segments", data.count().into(), 1024)?,
            Payload::CodeSectionStart { size, count, .. } => {
                bound("code bytes", size.into(), 4 * 1024 * 1024)?;
                bound("functions", count.into(), FUNCTIONS.into())?;
            }
            Payload::CodeSectionEntry(body) => {
                bound("bytes in one function", body.range().len() as u64, 128 * 1024)?;
                let mut locals = 0u64;
                for local in body.get_locals_reader().map_err(invalid)? {
                    locals += u64::from(local.map_err(invalid)?.0);
                    bound("locals in one function", locals, 4096)?;
                }
            }
            Payload::CustomSection(custom) if custom.name() == "name" => {
                if let KnownCustom::Name(subsections) = custom.as_known() {
                    for section in subsections {
                        if let Ok(Name::Function(functions)) = section {
                            for entry in functions.into_iter().take(FUNCTIONS as usize).flatten() {
                                if names.len() >= FUNCTIONS as usize {
                                    break;
                                }
                                names.push((entry.index, entry.name));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // A jump takes one unit of fuel. Without `MULTI_VALUE` it carries one value at most, and not 64.
    let left_out = WasmFeatures::SIMD | WasmFeatures::GC_TYPES | WasmFeatures::MULTI_VALUE;
    let features = (WasmFeatures::WASM2 - left_out) | WasmFeatures::EXTENDED_CONST;
    let check = |features| Validator::new_with_features(features).validate_all(wasm);
    if let Err(error) = check(features) {
        let is_other = check(features | WasmFeatures::MULTI_VALUE).is_err();
        return Err(if is_other { invalid(error) } else { one_value(error) });
    }

    let mut labels = Vec::new();
    for name in EXPORTS {
        let Some(export) = exports.iter().find(|item| item.name == name) else {
            let hint = closest(name, exports.iter().map(|item| item.name));
            return Err(
                Fault::new(format!("mod is missing the {name} export")).fix(format!("export {name} for ABI 1. {hint}"))
            );
        };
        let kind = if name == "memory" { ExternalKind::Memory } else { ExternalKind::Func };
        if export.kind != kind {
            return Err(invalid(format!("expected {name} to be a {kind:?}")));
        }
        if kind == ExternalKind::Func {
            labels.push(name.to_owned());
            if let Some((_, internal)) =
                names.iter().find(|(index, internal)| *index == export.index && !internal.is_empty())
            {
                if name != *internal {
                    labels.push(brief(internal).to_owned());
                }
            }
        }
    }
    if let Some((_, name)) = names.iter().find(|(index, _)| Some(*index) == start) {
        labels.push(brief(name).to_owned());
    }
    for (_, name) in names {
        if labels.len() >= 10 {
            break;
        }
        let name = brief(name);
        if !labels.iter().any(|label| label == name) {
            labels.push(name.to_owned());
        }
    }
    Ok(labels.join(", "))
}

fn brief(s: &str) -> &str {
    &s[..s.floor_char_boundary(96)]
}
