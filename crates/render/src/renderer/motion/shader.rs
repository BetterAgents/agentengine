//! Run the material's own vertex code twice. In the second call only the camera,
//! time, instance rows and private scratch differ. Working on the parsed shader
//! also covers helpers, variants and shaders that name their inputs differently.
use super::super::lamps;
use crate::Blend;
use agentengine_core::{Fault, Result};
use agentengine_gpu::wgpu::naga::{
    self, Binding, Block, BuiltIn, Expression as E, Function, FunctionArgument, FunctionResult, Handle, Module, Span,
    Statement as S, StructMember, Type, TypeInner,
};
use std::collections::{HashMap, HashSet};

type Value = Handle<E>;
type Call = Handle<Function>;
const HERE: Span = Span::UNDEFINED;
/// Of the vertex as it was bent in the previous picture, after those in `include/spatial.wgsl`.
pub(in crate::renderer) const EARLIER: u32 = 6;

fn redirect(block: &mut Block, earlier: &HashMap<Call, Call>) {
    for statement in block.iter_mut() {
        match statement {
            S::Call { function, .. } => *function = earlier[function],
            S::Block(b) => redirect(b, earlier),
            S::If { accept, reject, .. } => {
                redirect(accept, earlier);
                redirect(reject, earlier);
            }
            S::Switch { cases, .. } => cases.iter_mut().for_each(|c| redirect(&mut c.body, earlier)),
            S::Loop { body, continuing, .. } => {
                redirect(body, earlier);
                redirect(continuing, earlier);
            }
            _ => (),
        }
    }
}

fn before(module: &mut Module, vertex: Call) -> Call {
    let mut pending = vec![vertex];
    let mut needed = HashSet::new();
    while let Some(own) = pending.pop() {
        if needed.insert(own) {
            lamps::calls(&module.functions[own].body, &mut pending);
        }
    }
    let mut globals = HashMap::new();
    let mut earlier = HashMap::new();
    // In Naga, a function can only call those before it.
    let mut ordered: Vec<_> = needed.into_iter().collect();
    ordered.sort_unstable();
    for current in ordered {
        let mut f = module.functions[current].clone();
        f.name = f.name.map(|n| format!("ae_before_{n}"));
        for (_, e) in f.expressions.iter_mut() {
            match e {
                E::CallResult(id) => *id = earlier[id],
                E::GlobalVariable(id) => {
                    let g = &module.global_variables[*id];
                    let binding = match g.binding {
                        Some(naga::ResourceBinding { group: 0, binding: b @ (0 | 3) }) => {
                            Some(naga::ResourceBinding { group: 3, binding: if b == 0 { 3 } else { 4 } })
                        }
                        None if g.space == naga::AddressSpace::Private => None,
                        _ => continue,
                    };
                    let mut copy = g.clone();
                    *id = *globals.entry(*id).or_insert_with(|| {
                        copy.name = copy.name.map(|n| format!("ae_before_{n}"));
                        copy.binding = binding;
                        module.global_variables.append(copy, HERE)
                    });
                }
                _ => (),
            }
        }
        redirect(&mut f.body, &earlier);
        earlier.insert(current, module.functions.append(f, HERE));
    }
    earlier[&vertex]
}

/// Leave the argument bindings on the new entry point, and turn the old one into a callable function.
fn helper(module: &mut Module, f: &mut Function) -> Call {
    let mut body = std::mem::take(f);
    f.arguments.clone_from(&body.arguments);
    for a in &mut body.arguments {
        a.binding = None;
    }
    if let Some(out) = &mut body.result {
        out.binding = None;
    }
    body.name = body.name.map(|n| format!("ae_surface_{n}"));
    module.functions.append(body, HERE)
}

fn call(f: &mut Function, function: Call, arguments: Vec<Value>) -> Value {
    let value = f.expressions.append(E::CallResult(function), HERE);
    f.body.push(S::Call { function, arguments, result: Some(value) }, HERE);
    value
}
fn emit(f: &mut Function, expression: E) -> Value {
    let value = f.expressions.append(expression, HERE);
    f.body.push(S::Emit(naga::Range::new_from_bounds(value, value)), HERE);
    value
}
fn member(f: &mut Function, base: Value, index: u32) -> Value {
    emit(f, E::AccessIndex { base, index })
}
fn argument(f: &mut Function, name: &str, ty: Handle<Type>, binding: Binding) -> Value {
    let i = f.arguments.len() as u32;
    f.arguments.push(FunctionArgument { name: Some(name.into()), ty, binding: Some(binding) });
    f.expressions.append(E::FunctionArgument(i), HERE)
}
fn arguments(f: &mut Function) -> Vec<Value> {
    (0..f.arguments.len() as u32).map(|i| f.expressions.append(E::FunctionArgument(i), HERE)).collect()
}
fn builtin(module: &Module, f: &mut Function, args: &[Value], name: &str, ty: Handle<Type>, kind: BuiltIn) -> Value {
    let same = |b: &Option<Binding>| match b {
        Some(Binding::BuiltIn(BuiltIn::Position { .. })) => matches!(kind, BuiltIn::Position { .. }),
        Some(Binding::BuiltIn(b)) => *b == kind,
        _ => false,
    };
    for (input, &value) in f.arguments.iter().zip(args) {
        if same(&input.binding) {
            return value;
        }
        if let TypeInner::Struct { members, .. } = &module.types[input.ty].inner
            && let Some(index) = members.iter().position(|m| same(&m.binding))
        {
            return member(f, value, index as u32);
        }
    }
    argument(f, name, ty, Binding::BuiltIn(kind))
}

fn location(location: u32, integer: bool) -> Binding {
    Binding::Location {
        location,
        interpolation: Some(if integer { naga::Interpolation::Flat } else { naga::Interpolation::Perspective }),
        sampling: (!integer).then_some(naga::Sampling::Center),
        blend_src: None,
        per_primitive: false,
    }
}

/// The arguments with the earlier vertex of a bent figure in place of the present one. Everything else that belongs to a
/// vertex stays. A shader without a position in location 0 gets its own arguments back.
fn before_bend(module: &Module, f: &mut Function, args: &[Value]) -> Vec<Value> {
    let place = |b: &Option<Binding>| matches!(b, Some(Binding::Location { location: 0, .. }));
    let mut all = args.to_vec();
    for (i, &value) in args.iter().enumerate() {
        let ty = f.arguments[i].ty;
        if place(&f.arguments[i].binding) {
            all[i] = argument(f, "ae_bent", ty, location(EARLIER, false));
        } else if let TypeInner::Struct { members, .. } = &module.types[ty].inner
            && let Some(own) = members.iter().position(|m| place(&m.binding))
        {
            let bent = argument(f, "ae_bent", members[own].ty, location(EARLIER, false));
            let components =
                (0..members.len()).map(|m| if m == own { bent } else { member(f, value, m as u32) }).collect();
            all[i] = emit(f, E::Compose { ty, components });
        }
    }
    all
}

/// `paints` is for what covers the picture and not a place in the scene.
pub(in crate::renderer) fn motion(source: &str, blend: Blend, refracts: bool, paints: bool) -> Result<Module> {
    let (mixes, blend) = (blend, blend != Blend::None);
    let wrong = || {
        Fault::new("Cannot repeat the surface shader for motion")
            .fix("Return @builtin(position) from vs and @location(0) vec4f from a blending fs")
    };
    let text = format!("{source}\n{}", include_str!("vertex.wgsl"));
    let mut module = naga::front::wgsl::parse_str(&text)
        .map_err(|e| Fault::new(e.emit_to_string(&text)).fix("Keep ae_motion names free for the motion pass"))?;
    let function = |name| module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name)).map(|(h, _)| h);
    let flags = function("ae_row_mask").ok_or_else(wrong)?;
    let result = function("ae_displacement").ok_or_else(wrong)?;
    let vector = module.functions[result].arguments[0].ty;
    let uint = module.functions[flags].arguments[0].ty;
    let mut entries = std::mem::take(&mut module.entry_points);
    let mut take = |name| entries.iter().position(|e| e.name == name).map(|i| entries.swap_remove(i)).ok_or_else(wrong);
    let mut vertex = take("vs")?;
    let mut pixel = take("fs")?;
    let vs = &mut vertex.function;
    let output = vs.result.clone().ok_or_else(wrong)?;
    let current = helper(&mut module, vs);
    let earlier = before(&mut module, current);
    let args = arguments(vs);
    let row = builtin(&module, vs, &args, "ae_row", uint, BuiltIn::InstanceIndex);
    let now = call(vs, current, args.clone());
    let bent = before_bend(&module, vs, &args);
    let old = call(vs, earlier, bent);
    let mask = call(vs, flags, vec![row]);

    // Keep the original varyings only if the fragment needs them for opacity.
    let position = Some(Binding::BuiltIn(BuiltIn::Position { invariant: false }));
    let mut fields = vec![];
    let mut values = vec![];
    let mut previous = None;
    let mut span = 16;
    if let TypeInner::Struct { members, span: size } = &module.types[output.ty].inner {
        for (i, m) in members.iter().enumerate() {
            let place = matches!(m.binding, Some(Binding::BuiltIn(BuiltIn::Position { .. })));
            if place {
                previous = Some(member(vs, old, i as u32));
            }
            if blend || place {
                let mut field = m.clone();
                if !blend {
                    field.offset = 0;
                }
                fields.push(field);
                values.push(member(vs, now, i as u32));
            }
        }
        if blend {
            span = size.next_multiple_of(16);
        }
    } else {
        fields.push(StructMember { name: Some("at".into()), ty: vector, binding: position, offset: 0 });
        values.push(now);
        previous = Some(old);
    }
    let mut free = (0..).filter(|at| {
        !fields.iter().any(|m| matches!(m.binding, Some(Binding::Location { location, .. }) if location == *at))
    });
    let prior = location(free.next().ok_or_else(wrong)?, false);
    let bits = location(free.next().ok_or_else(wrong)?, true);
    for (name, ty, binding, offset) in
        [("ae_prior", vector, prior.clone(), span), ("ae_mask", uint, bits.clone(), span + 16)]
    {
        fields.push(StructMember { name: Some(name.into()), ty, binding: Some(binding), offset });
    }
    values.extend([previous.ok_or_else(wrong)?, mask]);
    let ty = module.types.insert(
        Type { name: Some("AeMotionVaryings".into()), inner: TypeInner::Struct { members: fields, span: span + 32 } },
        HERE,
    );
    let value = emit(vs, E::Compose { ty, components: values });
    vs.result = Some(FunctionResult { ty, binding: None });
    vs.body.push(S::Return { value: Some(value) }, HERE);

    let fs = &mut pixel.function;
    let opacity = if blend {
        let output = fs.result.clone().ok_or_else(wrong)?;
        let fragment = helper(&mut module, fs);
        let args = arguments(fs);
        let mut color = call(fs, fragment, args);
        if let TypeInner::Struct { members, .. } = &module.types[output.ty].inner {
            let i = members
                .iter()
                .position(|m| matches!(m.binding, Some(Binding::Location { location: 0, .. })))
                .ok_or_else(wrong)?;
            color = member(fs, color, i as u32);
        }
        member(fs, color, 3)
    } else {
        *fs = Function::default();
        fs.expressions.append(E::Literal(naga::Literal::F32(1.)), HERE)
    };
    let args = arguments(fs);
    let at = builtin(&module, fs, &args, "ae_position", vector, BuiltIn::Position { invariant: false });
    let previous = argument(fs, "ae_prior", vector, prior);
    let mask = argument(fs, "ae_mask", uint, bits);
    // A glow can outshine what lies behind it, and what refracts moves that too.
    let clear = mixes == Blend::Mix && !refracts;
    let [blend, clear, refracts, paints] =
        [blend, clear, refracts, paints].map(|b| fs.expressions.append(E::Literal(naga::Literal::Bool(b)), HERE));
    let value = call(fs, result, vec![at, previous, mask, opacity, blend, clear, refracts, paints]);
    fs.result = Some(FunctionResult { ty: vector, binding: Some(location(0, false)) });
    fs.body.push(S::Return { value: Some(value) }, HERE);
    module.entry_points.extend([vertex, pixel]);
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::valid::{Capabilities, Validator};

    #[test]
    fn repeat_direct_and_structured_vertices_and_keep_the_shaders_own_opacity() -> Result<()> {
        for blend in [Blend::Mix, Blend::Add, Blend::None] {
            for source in [
                "
                @vertex fn vs() -> @builtin(position) vec4f { return vec4f(1.); }
                @fragment fn fs() -> @location(0) vec4f { return vec4f(0.3); }",
                "struct Camera { t: f32 }
                struct V { @location(0) uv: vec2f, @builtin(position) p: vec4f }
                struct In { @builtin(instance_index) copy: u32 }
                @group(0) @binding(0) var<uniform> camera: Camera;
                @group(0) @binding(3) var<storage,read> items: array<vec4f>;
                var<private> scratch: f32;
                fn plant(i: u32) -> vec4f { scratch += camera.t; return items[i] + scratch; }
                @vertex fn vs(input: In) -> V {
                    if input.copy > 1u { return V(vec2f(1.),plant(input.copy)); }
                    return V(vec2f(0.), plant(0u));
                }
                @fragment fn fs(v: V) -> @location(0) vec4f { return vec4f(v.uv, v.p.xy); }",
            ] {
                let mut module = agentengine_gpu::settled::<String>(&motion(source, blend, false, false)?, &[&[]]);
                super::super::repeat::positions(&mut module)?;
                Validator::new(Default::default(), Capabilities::all()).validate(&module).unwrap();
            }
        }
        Ok(())
    }
}

#[test]
fn every_engine_surface_can_be_drawn_a_second_time() -> Result<()> {
    use crate::ShaderState;
    let folder = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../gpu/shaders"));
    let mut count = 0;
    for entry in std::fs::read_dir(folder)? {
        let file = entry?.path();
        if file.extension().is_none_or(|x| x != "wgsl") {
            continue;
        }
        let source = std::fs::read_to_string(&file)?;
        if !["opaque", "transparent"].iter().any(|p| source.starts_with(&format!("//! pass={p}"))) {
            continue;
        }
        let source = agentengine_gpu::unchecked(&file)?;
        let state = ShaderState::parse(&source)?;
        let own = motion(&source, state.blend, state.reads_scene, state.paints())?;
        let mut result = agentengine_gpu::settled::<String>(&own, &[&[]]);
        super::repeat::positions(&mut result)?;
        naga::valid::Validator::new(Default::default(), naga::valid::Capabilities::all())
            .validate(&result)
            .map_err(|e| Fault::new(e.emit_to_string(&source)).at(file.display().to_string(), 0))?;
        count += 1;
    }
    assert!(count > 10);
    Ok(())
}
