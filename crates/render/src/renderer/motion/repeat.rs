//! Identical clip positions in both draws of a surface, including a material's own vertex code.
use agentengine_core::{Fault, Result};
use agentengine_gpu::wgpu::naga::{Binding, BuiltIn, Module, ShaderStage, TypeInner};

/// Apply after settling and before validation. Both drawings must also use the same Metal code
/// generator. Keep a pair on wgpu's ordinary path if either shader cannot be bundled.
pub(in crate::renderer) fn positions(module: &mut Module) -> Result<()> {
    fn mark(binding: &mut Option<Binding>) {
        if let Some(Binding::BuiltIn(BuiltIn::Position { invariant })) = binding {
            *invariant = true;
        }
    }
    for entry in &mut module.entry_points {
        if entry.stage != ShaderStage::Vertex {
            continue;
        }
        let Some(result) = &mut entry.function.result else { continue };
        mark(&mut result.binding);
        let mut ty = module.types[result.ty].clone();
        let TypeInner::Struct { members, .. } = &mut ty.inner else { continue };
        for member in members {
            mark(&mut member.binding);
        }
        if ty == module.types[result.ty] {
            continue;
        }
        // Keep the handle. All constructors, local variables and helpers must agree on this type.
        if module.types.get(&ty).is_some() {
            return Err(Fault::new(format!("Vertex output of {} duplicates an invariant type", entry.name))
                .fix("Share one output struct with @invariant @builtin(position) between vertex entries"));
        }
        module.types.replace(result.ty, ty);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_gpu::wgpu::naga::{front::wgsl, valid};

    #[test]
    fn shared_struct_and_direct_output_keep_their_positions() -> Result<()> {
        let mut module = wgsl::parse_str(
            "
            struct V { @builtin(position) p: vec4f, @location(0) uv: vec2f }
            fn make() -> V { return V(vec4f(1.), vec2f(0.2)); }
            @vertex fn vs() -> V { return make(); }
            @vertex fn again() -> V { return make(); }
            @vertex fn other() -> @builtin(position) vec4f { return make().p; }
            @fragment fn fs(v: V) -> @location(0) vec4f { return vec4f(v.uv,v.p.xy); }
        ",
        )
        .unwrap();
        let count = module.types.len();
        for _ in 0..2 {
            positions(&mut module)?;
            valid::Validator::new(Default::default(), valid::Capabilities::all()).validate(&module).unwrap();
            assert_eq!(count, module.types.len());
            for vertex in &module.entry_points[..3] {
                let result = vertex.function.result.as_ref().unwrap();
                let position = match &module.types[result.ty].inner {
                    TypeInner::Struct { members, .. } => &members[0].binding,
                    _ => &result.binding,
                };
                assert_eq!(position, &Some(Binding::BuiltIn(BuiltIn::Position { invariant: true })));
            }
        }
        Ok(())
    }
}
