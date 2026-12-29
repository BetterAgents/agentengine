//! What a function may consist of, and how much it calculates. All on the checked form of the compiler.
use super::{OPERATIONS, Read};
use agentengine_core::Result;
use wgpu::naga::{
    self, AddressSpace, ArraySize, Block, Expression as E, Function, Handle, Module, Span, Statement as S, Type,
    TypeInner as Ty,
};

const ONLY: &str = "use only what is in Point";

/// Numbers in a value of this type.
fn numbers(module: &Module, ty: Handle<Type>) -> u32 {
    match &module.types[ty].inner {
        Ty::Vector { size, .. } => *size as u32,
        Ty::Matrix { columns, rows, .. } => *columns as u32 * *rows as u32,
        Ty::Array { base, size: ArraySize::Constant(n), .. } => numbers(module, *base).saturating_mul(n.get()),
        Ty::Struct { members, .. } => members.iter().fold(0, |sum, m| sum.saturating_add(numbers(module, m.ty))),
        _ => 1,
    }
}
/// To move a value costs nothing, until it is so large that it lies in memory.
fn moved(module: &Module, ty: Handle<Type>) -> u32 {
    let numbers = numbers(module, ty);
    if numbers <= 64 { 0 } else { numbers / 4 }
}

fn types(read: &Read) -> Result<()> {
    for (handle, ty) in read.module.types.iter() {
        let is_known = match &ty.inner {
            Ty::Scalar(_) | Ty::Vector { .. } | Ty::Matrix { .. } | Ty::Struct { .. } => true,
            Ty::Array { size, .. } => matches!(size, ArraySize::Constant(_)),
            Ty::Pointer { space, .. } | Ty::ValuePointer { space, .. } => *space == AddressSpace::Function,
            _ => false,
        };
        if !is_known {
            // A type can lose its place, but not the function that takes it.
            let (types, functions) = (&read.module.types, &read.module.functions);
            let taken = functions.iter().find(|(_, f)| f.arguments.iter().any(|a| a.ty == handle));
            let known = Some(types.get_span(handle)).filter(Span::is_defined);
            let span = known.or(taken.map(|(f, _)| functions.get_span(f))).unwrap_or_default();
            return Err(read.fault(span, "a type that a surface function has no use for", ONLY));
        }
    }
    Ok(())
}

fn statements(read: &Read, block: &Block) -> Result<()> {
    for (statement, &span) in block.span_iter() {
        let refused = |cause: &str, fix: &str| Err(read.fault(span, cause, fix));
        match statement {
            S::Emit(_) | S::Break | S::Return { .. } | S::Store { .. } | S::Call { .. } => {}
            S::Block(inner) => statements(read, inner)?,
            S::If { accept, reject, .. } => {
                statements(read, accept)?;
                statements(read, reject)?;
            }
            S::Switch { cases, .. } => cases.iter().try_for_each(|case| statements(read, &case.body))?,
            S::Loop { .. } | S::Continue => {
                return refused("a loop", "a surface function has none, write its rounds out");
            }
            S::Kill => return refused("discard: a surface function leaves no holes", "give the pixel a color instead"),
            _ => return refused("a surface function only calculates", ONLY),
        }
    }
    Ok(())
}

fn expressions(read: &Read, function: &Function) -> Result<()> {
    for (handle, expression) in function.expressions.iter() {
        let (cause, fix) = match expression {
            E::Literal(_) | E::Constant(_) | E::ZeroValue(_) | E::Compose { .. } | E::Access { .. } => continue,
            E::AccessIndex { .. } | E::Splat { .. } | E::Swizzle { .. } | E::FunctionArgument(_) => continue,
            E::LocalVariable(_) | E::Load { .. } | E::Unary { .. } | E::Binary { .. } | E::Select { .. } => continue,
            E::Relational { .. } | E::Math { .. } | E::As { .. } | E::Bitcast { .. } | E::CallResult(_) => continue,
            E::Derivative { .. } => ("a derivative", "use at.pixel, the metres that a pixel covers"),
            _ => ("a surface function only calculates", ONLY),
        };
        return Err(read.fault(function.expressions.get_span(handle), cause, fix));
    }
    Ok(())
}

/// Every step of a function without those that it calls. Both sides of an `if` count.
fn own(module: &Module, info: &naga::valid::FunctionInfo, function: &Function) -> u32 {
    let columns = |handle: Handle<E>| match info[handle].ty.inner_with(&module.types) {
        Ty::Matrix { columns, .. } => *columns as u32,
        _ => 1,
    };
    let size = |handle: Handle<E>| info[handle].ty.handle().map_or(0, |ty| moved(module, ty));
    let mut sum = 0u32;
    for (handle, expression) in function.expressions.iter() {
        sum = sum.saturating_add(match expression {
            E::Binary { left, right, .. } => columns(*left).max(columns(*right)),
            E::Math { arg, .. } => columns(*arg),
            E::Unary { .. } | E::Select { .. } | E::Relational { .. } | E::As { .. } | E::Bitcast { .. } => 1,
            E::Access { .. } => 1 + size(handle),
            _ => size(handle),
        });
    }
    // Memory that starts as zero.
    function.local_variables.iter().fold(sum, |sum, (_, local)| sum.saturating_add(moved(module, local.ty)))
}

fn called(block: &Block, whole: &[u32]) -> u32 {
    let all =
        |blocks: &mut dyn Iterator<Item = &Block>| blocks.fold(1u32, |sum, b| sum.saturating_add(called(b, whole)));
    block.iter().fold(0, |sum, statement| {
        sum.saturating_add(match statement {
            S::Call { function, .. } => whole.get(function.index()).map_or(1, |own| own.saturating_add(1)),
            S::Block(inner) => called(inner, whole),
            S::If { accept, reject, .. } => all(&mut [accept, reject].into_iter()),
            S::Switch { cases, .. } => all(&mut cases.iter().map(|case| &case.body)),
            _ => 0,
        })
    })
}

/// The steps of a function with all that it calls, as often as it calls it. The compiler puts a function behind those
/// that it calls, so each one is looked at once, however deep they are.
pub(super) fn operations(module: &Module, info: &naga::valid::ModuleInfo, surface: Handle<Function>) -> u32 {
    let mut whole: Vec<u32> = Vec::with_capacity(module.functions.len());
    for (handle, function) in module.functions.iter() {
        whole.push(own(module, &info[handle], function).saturating_add(called(&function.body, &whole)));
    }
    whole.get(surface.index()).copied().unwrap_or(u32::MAX)
}

pub(super) fn limits(read: &Read) -> Result<()> {
    types(read)?;
    if let Some((_, global)) = read.module.global_variables.iter().next() {
        let name = global.name.as_deref().unwrap_or_default();
        return Err(read.fault(Span::UNDEFINED, format!("a global: {name}"), ONLY));
    }
    if let Some(entry) = read.module.entry_points.first() {
        return Err(read.fault(Span::UNDEFINED, format!("an entry point: {}", entry.name), "the engine has its own"));
    }
    for (_, function) in read.module.functions.iter() {
        statements(read, &function.body)?;
        expressions(read, function)?;
    }
    if read.operations > OPERATIONS {
        let many = if read.operations == u32::MAX { "far too many".into() } else { read.operations.to_string() };
        let cause = format!("{many} operations with all calls counted, a surface function has at most {OPERATIONS}");
        let span = read.module.functions.get_span(read.surface);
        return Err(read.fault(span, cause, "use fewer noises: `hills3` is the most expensive"));
    }
    Ok(())
}
