//! Only the component registration knows that two keys name a single field.
//! Leave the original spelling and units for the strict reader to interpret.
use super::{File, Node, Scenes, Types, Value, WARNING};
use agentengine_core::Fault;
use agentengine_reflect::{FieldShape, Shape, Shapes, TypeKind};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Aliases {
    components: BTreeMap<String, Option<(Shapes, Shape)>>,
}

impl Aliases {
    pub(crate) fn resolve(
        &mut self,
        types: &Types,
        scenes: &Scenes,
        file: &File,
        key: &str,
        node: &Node,
        value: &mut Value,
        warnings: &mut Vec<Fault>,
    ) {
        if !self.components.contains_key(key) {
            let mut shapes = Shapes::default();
            let Some(shape) = types.shape(key, &mut shapes) else { return };
            let aliases = shapes.types().any(|ty| shapes.also_of(&ty.name).next().is_some());
            self.components.insert(key.to_owned(), aliases.then_some((shapes, shape)));
        }
        if let Some((shapes, shape)) = &self.components[key] {
            Fields { scenes, file, shapes, warnings }.visit(shape, node, value);
        }
    }
}

struct Fields<'a> {
    scenes: &'a Scenes,
    file: &'a File,
    shapes: &'a Shapes,
    warnings: &'a mut Vec<Fault>,
}

impl Fields<'_> {
    fn visit(&mut self, shape: &Shape, node: &Node, value: &mut Value) {
        match shape {
            Shape::Optional(inner) => self.visit(inner, node, value),
            Shape::Named(name) => {
                let Some(ty) = self.shapes.get(name) else { return };
                match &ty.kind {
                    TypeKind::Struct { fields, .. } => {
                        for (field, also) in self.shapes.also_of(name) {
                            self.choose(node, value, field, also.key);
                        }
                        self.fields(fields, node, value);
                    }
                    TypeKind::Enum { variants } => {
                        for variant in variants {
                            let Some(inner) = node.get(variant.name) else { continue };
                            let Some(at) = value.get_mut(variant.name) else { continue };
                            if let ([bare], true) = (&variant.fields[..], variant.bare) {
                                self.visit(&bare.shape, inner, at);
                            } else {
                                self.fields(&variant.fields, inner, at);
                            }
                        }
                    }
                }
            }
            Shape::Map(item) => {
                for (key, inner) in node.table().into_iter().flatten() {
                    if let Some(at) = value.get_mut(key) {
                        self.visit(item, inner, at);
                    }
                }
            }
            Shape::List(item) | Shape::Array(item, _) => {
                for (inner, at) in node.list().into_iter().flatten().zip(value.as_array_mut().into_iter().flatten()) {
                    self.visit(item, inner, at);
                }
            }
            Shape::Tuple(items) => {
                for ((shape, inner), at) in
                    items.iter().zip(node.list().into_iter().flatten()).zip(value.as_array_mut().into_iter().flatten())
                {
                    self.visit(shape, inner, at);
                }
            }
            Shape::Record(_, fields) => {
                for (key, shape) in fields {
                    if let (Some(inner), Some(at)) = (node.get(key), value.get_mut(*key)) {
                        self.visit(shape, inner, at);
                    }
                }
            }
            _ => {}
        }
    }

    fn fields(&mut self, fields: &[FieldShape], node: &Node, value: &mut Value) {
        for field in fields {
            if let (Some(inner), Some(at)) = (node.get(field.name), value.get_mut(field.name)) {
                self.visit(&field.shape, inner, at);
            }
        }
    }

    fn choose(&mut self, node: &Node, value: &mut Value, field: &str, alias: &str) {
        let (Some(a), Some(b)) = (node.get(field), node.get(alias)) else { return };
        let Some(order) = self.scenes.alias_order(self.file, a, b) else { return };
        if let Some(table) = value.as_object_mut() {
            table.shift_remove(if order.first_wins { alias } else { field });
        }
        fn owner(file: &File) -> Option<&str> {
            file.path.strip_prefix("mods/")?.split_once('/').map(|(name, _)| name)
        }
        if self.warnings.len() < 256
            && let (Some(previous), Some(winner)) = (owner(order.earlier), owner(order.later))
            && previous != winner
        {
            let cause =
                format!("{WARNING}both `{previous}` and `{winner}` write `{field}` or `{alias}`, `{winner}` wins");
            self.warnings.push(order.later.fault(order.key, cause, "change the mod order to choose the other value"));
        }
    }
}
