//! Keep the light boxes of the panels in the draw list. A box without a
//! panel and the light falling on either belong to the current picture.
use super::Environment;
use crate::{Blocker, NodeId};
use agentengine_core::Result;
use std::{borrow::Cow, sync::Arc};

#[derive(Clone, Default)]
pub(in crate::renderer) struct Panels(Option<Arc<Vec<Blocker>>>);

impl Panels {
    pub(in crate::renderer) fn visible(env: &Environment, drawn: impl Fn(NodeId) -> bool) -> Self {
        let (Some(boxes), Some(panels)) = (&env.blockers, &env.blocker_panels) else {
            return Self::default();
        };
        let visible = |b: &Blocker| panels.get(&b.key).is_some_and(|&node| drawn(node));
        if boxes.iter().all(visible) {
            return Self(Some(boxes.clone()));
        }
        Self(Some(Arc::new(boxes.iter().copied().filter(visible).collect())))
    }

    pub(super) fn light<'a>(&self, view: &'a Environment, streaming: bool) -> Result<Cow<'a, Environment>> {
        if !streaming
            || (self.0.is_none() && view.blocker_panels.is_none())
            || self.0.as_ref().zip(view.blockers.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
        {
            return Ok(Cow::Borrowed(view));
        }
        // A list that had no panels must still hide the first one while
        // its replacement uploads.
        let held = self.0.as_deref().map_or(&[][..], Vec::as_slice);
        let current = view.blockers.iter().flat_map(|v| v.iter());
        let attached = |b: &Blocker| view.blocker_panels.as_ref().is_some_and(|p| p.contains_key(&b.key));
        if current.clone().filter(|b| attached(b)).eq(held.iter()) {
            return Ok(Cow::Borrowed(view));
        }
        // A box that lost its panel now takes its position from the world.
        let mut boxes: Vec<_> = current.filter(|b| !attached(b)).copied().collect();
        let bare = boxes.len();
        for &old in held {
            if !boxes[..bare].iter().any(|b| b.key == old.key) {
                boxes.push(old);
            }
        }
        let mut env = view.clone();
        env.blockers = Some(Arc::new(boxes));
        env.check_blockers()?;
        Ok(Cow::Owned(env))
    }
}
