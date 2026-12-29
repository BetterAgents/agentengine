//! Wrap just the motion variant. All shapes, including meshes, use the original
//! vertex routine. The ordinary particle shaders need no extra varying.
use super::*;
use naga::{Binding, BuiltIn, Expression, Function, Module, ShaderStage, Span, Statement};

/// Replace each vertex entry with `moving(original(arguments), instance)`.
fn wrap(module: &mut Module) -> Result<()> {
    let missing = || {
        Fault::new("Particle vertex has no instance or motion output")
            .fix("Pass @builtin(instance_index) and keep moving in motion.wgsl")
    };
    let (motion, helper) =
        module.functions.iter().find(|(_, f)| f.name.as_deref() == Some("moving")).ok_or_else(missing)?;
    let result = helper.result.clone();
    let span = Span::UNDEFINED;
    for entry in module.entry_points.iter_mut().filter(|e| e.stage == ShaderStage::Vertex) {
        let mut old = std::mem::take(&mut entry.function);
        let mut f = Function::default();
        f.arguments.clone_from(&old.arguments);
        f.result.clone_from(&result);
        let mut args = vec![];
        let mut instance = None;
        for (i, arg) in old.arguments.iter_mut().enumerate() {
            let value = f.expressions.append(Expression::FunctionArgument(i as u32), span);
            if arg.binding.take() == Some(Binding::BuiltIn(BuiltIn::InstanceIndex)) {
                instance = Some(value);
            }
            args.push(value);
        }
        old.name = Some(format!("particle_{}", entry.name));
        let original = module.functions.append(old, span);
        let mut call = |function, arguments| {
            let value = f.expressions.append(Expression::CallResult(function), span);
            f.body.push(Statement::Call { function, arguments, result: Some(value) }, span);
            value
        };
        let current = call(original, args);
        let value = call(motion, vec![current, instance.ok_or_else(missing)?]);
        f.body.push(Statement::Return { value: Some(value) }, span);
        entry.function = f;
    }
    module.entry_points.retain(|e| e.stage == ShaderStage::Vertex || e.name == "fs_motion");
    Ok(())
}

impl Holds {
    pub fn motion_name(self) -> String {
        format!("particle motion{}", self.clouds())
    }
}

impl Pipelines {
    pub(super) fn for_motion(&mut self, gpu: &Gpu, holds: Holds, samples: u32) -> Result<()> {
        let name = holds.motion_name();
        let Some((layouts, ..)) = self.scene.as_ref().filter(|_| !self.has(&name, samples)) else { return Ok(()) };
        let module = |files: &[&'static str]| {
            let mut files = files.to_vec();
            files.push("motion.wgsl");
            let mut source = read(&name, &files)?;
            wrap(&mut source)?;
            let mut settled = Holds::default().only(&source);
            Renderer::invariant_positions(&mut settled)?;
            compile(gpu, &name, settled)
        };
        let (hard, soft) = (module(HARD)?, module(SOFT)?);
        let made = jobs::map(&LOOKS, |look| {
            let light = layouts.light_for(holds.rooms, holds.cover);
            let mut groups = vec![Some(&layouts.frame), Some(&self.layout), Some(light)];
            groups.extend(look.soft.then_some(Some(&layouts.scene)));
            let target = ColorTargetState { format: Renderer::GUEST_MOTION, blend: None, write_mask: ColorWrites::ALL };
            let mut depth = tested(false);
            if look.solid {
                depth.depth_compare = Some(CompareFunction::Equal);
            }
            let module = if look.soft { &soft } else { &hard };
            pipeline_into(
                gpu,
                module,
                &groups,
                *look,
                ("fs_motion", &[Some(target)]),
                samples,
                Some(depth),
                Holds::default(),
            )
        });
        for (look, pipeline) in LOOKS.into_iter().zip(made) {
            self.made.insert((look, name.clone(), samples), pipeline?);
        }
        Ok(())
    }
}
