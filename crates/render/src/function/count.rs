//! What a function may consist of, and how much it calculates. All on the checked form of the compiler.
use super::{Read, Role, line};
use agentengine_core::Result;
use wgpu::naga::{
    self, AddressSpace, ArraySize, BinaryOperator as Op, Block, Expression as E, Function, Handle, MathFunction as M,
    Module, ScalarKind, Span, Statement as S, Type, TypeInner as Ty, valid::FunctionInfo,
};

/// Numbers in all constants together. The card keeps them in memory, also those that a short text makes, such as
/// `array<f32, 400000000>()`.
pub(super) const TABLES: u32 = 4096;
/// Statements and steps with all calls counted, also those that cost the card nothing. The driver puts each function in
/// wherever it is called, and reads all of that before the first picture.
pub(super) const PARTS: u32 = 16 << 10;

/// What `near` costs more than its stand-in calculates, measured beside the noise: the picture alone, or with it nine
/// depths and the face through them. The compiler leaves the depth out if nobody asks for it.
const NEAR: [u32; 2] = [32, 128];
/// How much longer than its stand-in it is, in statements and steps. As many calls as [`NEAR`] allows take the driver
/// about a second.
const NEAR_PARTS: u32 = 120;

/// Numbers in a value of this type, and whether there is an array in it.
fn numbers(module: &Module, ty: &Ty) -> (u32, bool) {
    let inner = |ty: Handle<Type>| numbers(module, &module.types[ty].inner);
    match ty {
        Ty::Vector { size, .. } => (*size as u32, false),
        Ty::Matrix { columns, rows, .. } => (*columns as u32 * *rows as u32, false),
        Ty::Array { base, size: ArraySize::Constant(n), .. } => (inner(*base).0.saturating_mul(n.get()), true),
        Ty::Struct { members, .. } => members.iter().fold((0, false), |(sum, array), member| {
            let (more, has_array) = inner(member.ty);
            (sum.saturating_add(more), array || has_array)
        }),
        _ => (1, false),
    }
}
/// An array of more numbers lies in memory, and each look into it is dear.
const HELD: u32 = 16;

/// To move a value costs nothing, until it lies in memory.
fn moved(module: &Module, ty: &Ty) -> u32 {
    match numbers(module, ty) {
        (many, _) if many > 64 => many.saturating_mul(8),
        (many, true) if many > HELD => many * 2,
        _ => 0,
    }
}

/// To make a value, or a variable. One small array finds room without memory, but not the ones after it.
fn made(module: &Module, ty: &Ty) -> u32 {
    match numbers(module, ty) {
        (many, true) if many <= 64 => many * 4,
        _ => moved(module, ty),
    }
}

/// What a step with `n` numbers costs. One is an ordinary step on a `vec4f`, such as `+` or `max`: 1 microsecond for a
/// whole picture of 1920x1080 on an Apple M5 Pro. There each kind was measured alone, on one number and on vectors, in
/// a chain where each step needs the one before. The classes are 1 for all numbers together, and 1/2, 1, 2, 8 or 16 for
/// each number. 512 of them stay near one millisecond.
fn math(fun: M, n: u32) -> u32 {
    use M::*;
    match fun {
        Abs | Min | Max | Saturate | Radians | Degrees | QuantizeToF16 | CountOneBits | ReverseBits => 1,
        Ceil | Floor | Round | Trunc | Step | Fma | Dot | FaceForward | Exp2 | Log2 | InverseSqrt | Transpose
        | Determinant | Pack4x8snorm | Pack4x8unorm | Pack2x16snorm | Pack2x16unorm | Pack2x16float | Pack4xI8
        | Pack4xU8 | Pack4xI8Clamp | Pack4xU8Clamp | Unpack4x8snorm | Unpack4x8unorm | Unpack2x16snorm
        | Unpack2x16unorm | Unpack2x16float | Unpack4xI8 | Unpack4xU8 => half(n),
        Clamp | Mix | Fract | Sign | Exp | Log | Sqrt | Length | Distance | Normalize | Reflect | Cross
        | ExtractBits | InsertBits => n,
        Pow | SmoothStep | Sinh | Cosh | Tanh | Asinh | Acosh | Atanh | Refract | CountLeadingZeros
        | CountTrailingZeros | FirstLeadingBit => 2 * n,
        Sin | Cos | Tan | Atan | Atan2 | Modf | Frexp | Ldexp | FirstTrailingBit => 8 * n,
        // `acos` and `asin`.
        _ => 16 * n,
    }
}
fn half(n: u32) -> u32 {
    (n / 2).max(1)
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
            return Err(read.fault(span, format!("a type that {} has no use for", read.role), read.role.only()));
        }
    }
    Ok(())
}

fn statements(read: &Read, block: &Block) -> Result<()> {
    for (statement, &span) in block.span_iter() {
        let role = read.role;
        let refused = |cause: String, fix: String| Err(read.fault(span, cause, fix));
        match statement {
            S::Emit(_) | S::Break | S::Return { .. } | S::Store { .. } | S::Call { .. } => {}
            S::Block(inner) => statements(read, inner)?,
            S::If { accept, reject, .. } => {
                statements(read, accept)?;
                statements(read, reject)?;
            }
            S::Switch { cases, .. } => cases.iter().try_for_each(|case| statements(read, &case.body))?,
            S::Loop { .. } | S::Continue => {
                return refused("a loop".into(), format!("{role} has none, write its rounds out"));
            }
            S::Kill => {
                let fix = match role {
                    Role::Surface => "set `look.cut` above 0 where nothing is",
                    Role::Screen => "give the pixel a color instead",
                };
                return refused(format!("discard: {role} does not decide that itself"), fix.into());
            }
            _ => return refused(format!("{role} only calculates"), role.only()),
        }
    }
    Ok(())
}

fn expressions(read: &Read, function: &Function) -> Result<()> {
    let only = [format!("{} only calculates", read.role), read.role.only()];
    for (handle, expression) in function.expressions.iter() {
        let (cause, fix) = match expression {
            E::Literal(_) | E::Constant(_) | E::ZeroValue(_) | E::Compose { .. } | E::Access { .. } => continue,
            E::AccessIndex { .. } | E::Splat { .. } | E::Swizzle { .. } | E::FunctionArgument(_) => continue,
            E::LocalVariable(_) | E::Load { .. } | E::Unary { .. } | E::Binary { .. } | E::Select { .. } => continue,
            // On Metal two with the same number do not compile.
            E::Math { fun: M::Dot4I8Packed | M::Dot4U8Packed, .. } => {
                ("a dot product of packed numbers", "unpack them first: `dot(unpack4xU8(a), unpack4xU8(b))`")
            }
            E::Relational { .. } | E::Math { .. } | E::As { .. } | E::Bitcast { .. } | E::CallResult(_) => continue,
            E::Derivative { .. } => ("a derivative", "use at.pixel, which says how much a pixel covers"),
            _ => (only[0].as_str(), only[1].as_str()),
        };
        return Err(read.fault(function.expressions.get_span(handle), cause, fix));
    }
    Ok(())
}

/// One function on its way through the count.
struct Steps<'a> {
    module: &'a Module,
    info: &'a FunctionInfo,
    function: &'a Function,
}
impl Steps<'_> {
    fn ty(&self, handle: Handle<E>) -> &Ty {
        self.info[handle].ty.inner_with(&self.module.types)
    }
    fn numbers(&self, handle: Handle<E>) -> u32 {
        numbers(self.module, self.ty(handle)).0
    }
    fn moved(&self, handle: Handle<E>) -> u32 {
        moved(self.module, self.ty(handle))
    }
    /// To read or write this place, if it is in an array.
    fn place(&self, pointer: Handle<E>) -> u32 {
        let (mut at, mut is_chosen, mut cost) = (pointer, false, 0);
        loop {
            at = match self.function.expressions[at] {
                E::Access { base, .. } => {
                    is_chosen = true;
                    base
                }
                E::AccessIndex { base, .. } => base,
                _ => return cost,
            };
            if let Ty::Pointer { base, .. } = self.ty(at)
                && let whole @ Ty::Array { .. } = &self.module.types[*base].inner
            {
                cost = cost.max(if is_chosen && numbers(self.module, whole).0 > HELD { 4 } else { 1 });
            }
        }
    }
    /// To choose a part by a changing index. A matrix goes into memory for that, with all that it is a part of.
    fn chosen(&self, base: Handle<E>) -> u32 {
        let whole = |at| match self.ty(at) {
            Ty::Pointer { base, .. } => &self.module.types[*base].inner,
            ty => ty,
        };
        let is_far = matches!(self.ty(base), Ty::Array { .. }) && self.numbers(base) > HELD;
        let (mut at, mut has_matrix) = (base, false);
        loop {
            has_matrix |= matches!(whole(at), Ty::Matrix { .. });
            at = match self.function.expressions[at] {
                E::Access { base, .. } | E::AccessIndex { base, .. } => base,
                E::Constant(_) => return 1,
                _ if has_matrix => return numbers(self.module, whole(at)).0.saturating_mul(4),
                _ => return if is_far { 4 } else { 1 },
            };
        }
    }
    fn binary(&self, op: Op, left: Handle<E>, right: Handle<E>) -> u32 {
        let n = self.numbers(left).max(self.numbers(right));
        let is_whole = matches!(self.ty(left).scalar_kind(), Some(ScalarKind::Sint | ScalarKind::Uint));
        match (op, self.ty(left), self.ty(right)) {
            (Op::Divide | Op::Modulo, ..) if is_whole => 16 * n,
            (Op::Divide, ..) => half(n),
            (Op::Modulo, ..) => 2 * n,
            (Op::Multiply, Ty::Matrix { .. }, Ty::Matrix { columns, .. }) => half(self.numbers(left)) * *columns as u32,
            (Op::Multiply, Ty::Matrix { .. }, Ty::Vector { .. })
            | (Op::Multiply, Ty::Vector { .. }, Ty::Matrix { .. }) => half(n),
            (_, Ty::Matrix { columns, .. }, _) | (_, _, Ty::Matrix { columns, .. }) => *columns as u32,
            _ => 1,
        }
    }
    fn step(&self, handle: Handle<E>) -> u32 {
        match self.function.expressions[handle] {
            E::Binary { op, left, right } => self.binary(op, left, right),
            E::Math { fun, arg, .. } => {
                // One packed number becomes a vector.
                let made = if matches!(self.ty(handle), Ty::Vector { .. }) { self.numbers(handle) } else { 1 };
                math(fun, self.numbers(arg).max(made))
            }
            // A number with a fraction is held between the ends of the whole ones.
            E::As { expr, target }
                if matches!(target.kind, ScalarKind::Sint | ScalarKind::Uint)
                    && self.ty(expr).scalar_kind() == Some(ScalarKind::Float) =>
            {
                self.numbers(expr)
            }
            E::As { expr, .. } => half(self.numbers(expr)),
            E::Unary { .. } | E::Select { .. } | E::Relational { .. } | E::Bitcast { .. } => 1,
            E::Access { base, .. } => self.chosen(base).saturating_add(self.moved(handle)),
            E::Load { pointer } => self.place(pointer).saturating_add(self.moved(handle)),
            // A table that is only looked into stays where it is.
            E::Constant(_) => 0,
            E::Compose { .. } | E::ZeroValue(_) => made(self.module, self.ty(handle)),
            _ => self.moved(handle),
        }
    }
    fn store(&self, pointer: Handle<E>, value: Handle<E>) -> u32 {
        let is_table = matches!(self.function.expressions[value], E::Constant(_));
        self.place(pointer).saturating_add(if is_table { self.moved(value) } else { 0 })
    }
    /// All of it without the functions that it calls. Both sides of an `if` count.
    fn own(&self) -> u32 {
        let sum = self.function.expressions.iter().fold(0u32, |sum, (at, _)| sum.saturating_add(self.step(at)));
        // Memory that starts as zero.
        let locals = self.function.local_variables.iter();
        locals.fold(sum, |sum, (_, own)| sum.saturating_add(made(self.module, &self.module.types[own.ty].inner)))
    }
    fn called(&self, block: &Block, whole: &[u32]) -> u32 {
        let all = |blocks: &mut dyn Iterator<Item = &Block>| {
            blocks.fold(1u32, |sum, b| sum.saturating_add(self.called(b, whole)))
        };
        block.iter().fold(0, |sum, statement| {
            sum.saturating_add(match statement {
                S::Call { function, .. } => call(*function, whole),
                S::Store { pointer, value } => self.store(*pointer, *value),
                S::Block(inner) => self.called(inner, whole),
                S::If { accept, reject, .. } => all(&mut [accept, reject].into_iter()),
                S::Switch { cases, .. } => all(&mut cases.iter().map(|case| &case.body)),
                _ => 0,
            })
        })
    }
}
fn call(function: Handle<Function>, whole: &[u32]) -> u32 {
    whole.get(function.index()).map_or(1, |own| own.saturating_add(1))
}

/// The steps of each function with all that it calls, as often as it calls it. The compiler puts a function behind those
/// that it calls, so each one is looked at once, however deep they are.
pub(super) fn operations(
    module: &Module,
    info: &naga::valid::ModuleInfo,
    role: Role,
    entry: Handle<Function>,
) -> Vec<u32> {
    let near = NEAR[usize::from(role == Role::Screen && reads_depth(module, info, entry))];
    let mut whole: Vec<u32> = Vec::with_capacity(module.functions.len());
    for (handle, function) in module.functions.iter() {
        let steps = Steps { module, info: &info[handle], function };
        let is_near = role == Role::Screen && function.name.as_deref() == Some("near");
        let read = if is_near { near } else { 0 };
        whole.push(steps.own().saturating_add(steps.called(&function.body, &whole)).saturating_add(read));
    }
    whole
}

fn within(block: &Block, whole: &[u32]) -> u32 {
    let all =
        |blocks: &mut dyn Iterator<Item = &Block>| blocks.fold(0u32, |sum, b| sum.saturating_add(within(b, whole)));
    block.iter().fold(0, |sum, statement| {
        let inner = match statement {
            S::Call { function, .. } => call(*function, whole),
            S::Block(inner) => within(inner, whole),
            S::If { accept, reject, .. } => all(&mut [accept, reject].into_iter()),
            S::Switch { cases, .. } => all(&mut cases.iter().map(|case| &case.body)),
            _ => 0,
        };
        sum.saturating_add(1).saturating_add(inner)
    })
}
/// The length of each function with all that it calls, to hold against [`PARTS`].
fn parts(module: &Module, role: Role) -> Vec<u32> {
    let mut whole: Vec<u32> = Vec::with_capacity(module.functions.len());
    for (_, function) in module.functions.iter() {
        let is_near = role == Role::Screen && function.name.as_deref() == Some("near");
        let own = function.expressions.len() as u32 + if is_near { NEAR_PARTS } else { 0 };
        whole.push(own.saturating_add(within(&function.body, &whole)));
    }
    whole
}
fn long(read: &Read) -> Result<()> {
    let whole = parts(read.module, read.role);
    if whole.get(read.entry.index()).is_none_or(|parts| *parts <= PARTS) {
        return Ok(());
    }
    let own = read.module.functions.iter().map(|(at, f)| (whole[at.index()], read.module.functions.get_span(at), f));
    let own = own.filter(|(_, span, _)| line(read.text, *span) > 0);
    let name = |f: &Function| f.name.clone().unwrap_or_default();
    let cause = format!("too long: more than {PARTS} statements and steps with all calls counted");
    // The largest that still fits is called too often. Without one the first is too long by itself.
    let (large, small): (Vec<_>, Vec<_>) = own.partition(|(parts, ..)| *parts > PARTS);
    Err(match (small.iter().max_by_key(|(parts, ..)| *parts), large.first()) {
        (Some((parts, span, f)), _) => {
            read.fault(*span, cause, format!("call `{}` less often or make it shorter, it has {parts}", name(f)))
        }
        (None, Some((_, span, f))) => read.fault(*span, cause, format!("make `{}` shorter", name(f))),
        (None, None) => read.fault(Span::UNDEFINED, cause, "make it shorter"),
    })
}
fn tables(read: &Read) -> Result<()> {
    let mut sum = 0u32;
    for (handle, constant) in read.module.constants.iter() {
        sum = sum.saturating_add(numbers(read.module, &read.module.types[constant.ty].inner).0);
        if sum > TABLES {
            let cause = format!("more than {TABLES} numbers in constants");
            return Err(read.fault(read.module.constants.get_span(handle), cause, "make the tables smaller"));
        }
    }
    Ok(())
}

/// The dearest step that the author has written, and what it costs. A noise of the engine is one step.
fn dearest(read: &Read) -> Option<(u32, Span)> {
    let is_own = |span: &Span| span.to_range().is_some_and(|r| r.end <= read.text.len());
    fn calls(block: &Block, visit: &mut dyn FnMut(Handle<Function>, Span)) {
        for (statement, &span) in block.span_iter() {
            match statement {
                S::Call { function, .. } => visit(*function, span),
                S::Block(inner) => calls(inner, visit),
                S::If { accept, reject, .. } => [accept, reject].into_iter().for_each(|b| calls(b, visit)),
                S::Switch { cases, .. } => cases.iter().for_each(|case| calls(&case.body, visit)),
                _ => {}
            }
        }
    }
    let functions = &read.module.functions;
    let mut best: Option<(u32, Span)> = None;
    let mut found = |cost: u32, span: Span| {
        if best.is_none_or(|(most, _)| cost > most) {
            best = Some((cost, span));
        }
    };
    let (mut open, mut seen) = (vec![read.entry], vec![false; functions.len()]);
    while let Some(handle) = open.pop() {
        if std::mem::replace(&mut seen[handle.index()], true) {
            continue;
        }
        let function = &functions[handle];
        let steps = Steps { module: read.module, info: &read.info[handle], function };
        for (at, _) in function.expressions.iter() {
            found(steps.step(at), function.expressions.get_span(at));
        }
        calls(&function.body, &mut |to, span| {
            if is_own(&functions.get_span(to)) { open.push(to) } else { found(call(to, read.each), span) }
        });
    }
    best.filter(|(_, span)| is_own(span))
}

pub(super) fn limits(read: &Read) -> Result<()> {
    types(read)?;
    tables(read)?;
    if let Some((_, global)) = read.module.global_variables.iter().next() {
        let name = global.name.as_deref().unwrap_or_default();
        return Err(read.fault(Span::UNDEFINED, format!("a global: {name}"), read.role.only()));
    }
    if let Some(entry) = read.module.entry_points.first() {
        return Err(read.fault(Span::UNDEFINED, format!("an entry point: {}", entry.name), "the engine has its own"));
    }
    for (_, function) in read.module.functions.iter() {
        statements(read, &function.body)?;
        expressions(read, function)?;
    }
    let most = read.role.operations();
    if read.operations > most {
        let many = if read.operations == u32::MAX { "far too many".into() } else { read.operations.to_string() };
        let thrice = read.module.functions[read.entry].name.as_deref() != Some(read.role.entry());
        let thrice = if thrice { " and those of `fn vertex` three times" } else { "" };
        let cause = format!("{many} operations with all calls counted{thrice}, {} has at most {most}", read.role);
        let there = |span: &Span| read.text.get(span.to_range()?)?.lines().next();
        return Err(match dearest(read).filter(|(cost, _)| *cost > 1) {
            Some((cost, span)) => {
                let step: String = there(&span).unwrap_or_default().chars().take(40).collect();
                read.fault(span, cause, format!("use fewer such as `{step}`, which counts {cost} and is the dearest"))
            }
            None => {
                let span = read.module.functions.get_span(read.entry);
                read.fault(span, cause, "use fewer noises: `hills3` is the most expensive")
            }
        });
    }
    long(read)
}

/// Whether the function or what it calls looks at a part of `Pixel` that comes from the depth of the scene.
pub(super) fn reads_depth(module: &Module, info: &naga::valid::ModuleInfo, entry: Handle<Function>) -> bool {
    fn calls(block: &Block, open: &mut Vec<Handle<Function>>) {
        for statement in block {
            match statement {
                S::Call { function, .. } => open.push(*function),
                S::Block(inner) => calls(inner, open),
                S::If { accept, reject, .. } => [accept, reject].into_iter().for_each(|b| calls(b, open)),
                S::Switch { cases, .. } => cases.iter().for_each(|case| calls(&case.body, open)),
                _ => {}
            }
        }
    }
    let (mut open, mut seen) = (vec![entry], vec![false; module.functions.len()]);
    while let Some(handle) = open.pop() {
        if std::mem::replace(&mut seen[handle.index()], true) {
            continue;
        }
        let function = &module.functions[handle];
        let steps = Steps { module, info: &info[handle], function };
        let looks = function.expressions.iter().any(|(_, expression)| {
            let E::AccessIndex { base, index } = *expression else { return false };
            let whole = match steps.ty(base) {
                Ty::Pointer { base, .. } => &module.types[*base].inner,
                ty => ty,
            };
            let Ty::Struct { members, .. } = whole else { return false };
            // No struct of the author can have the name `Pixel`, but one can have such a part.
            let is_pixel = members.first().is_some_and(|first| first.name.as_deref() == Some("spot"));
            let name = members.get(index as usize).and_then(|part| part.name.as_deref());
            is_pixel && matches!(name, Some("depth" | "normal" | "place" | "metres"))
        });
        if looks {
            return true;
        }
        calls(&function.body, &mut open);
    }
    false
}
