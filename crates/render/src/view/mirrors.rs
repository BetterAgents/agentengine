/// Places that a surface can reflect in addition to the sky and probes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mirrors {
    pub rooms: Vec<RoomMirror>,
    /// Trace polished surfaces in the solid picture, even in a view without a sky.
    /// Zero [background energy](crate::Environment::background_energy) disables the pass.
    /// Otherwise a hit retains the light of the original surface.
    pub screen: bool,
    /// Search single pixels near the surface. Otherwise take two-pixel steps after the first contact.
    /// Each choice has pipelines of its own. Load a view with both if it can change after `finish_loading`.
    pub fine: bool,
    /// Leave out a room whose box does not fit the walls around its eye, and the largest of too many in view. The renderer
    /// then says why in [`Renderer::take_mirror_faults`](crate::Renderer::take_mirror_faults). Otherwise there is no
    /// picture.
    pub tolerant: bool,
}

/// A room seen from one point, for reflections inside its box. The capture sees
/// opaque, stationary geometry on [`Environment::mirror_layers`](crate::Environment::mirror_layers).
/// Match the box to the walls. Where two rooms overlap the smaller one takes precedence.
/// Light and colour can change without another capture. The sun, fill and nearest
/// lamps share 32 places. [`Environment::background_energy`](crate::Environment::background_energy)
/// scales the result, including in a view without a sky.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RoomMirror {
    /// A stable name, unique among rooms in this view.
    pub key: u64,
    /// Minimum and maximum corners in world space.
    pub bounds: [[f64; 3]; 2],
    /// Where to look from in world space, away from surfaces and inside the box.
    pub eye: [f64; 3],
    /// Width of the transition at the walls, in metres.
    pub soft: f32,
}

impl Mirrors {
    /// The largest set of room captures kept by a renderer.
    pub const MAX_ROOMS: usize = 32;
    /// Only boxes that reach the camera's frustum count towards this limit.
    pub const IN_VIEW: usize = 16;

    /// Checks world-space measurements. The renderer also checks the walls it sees from each eye.
    pub fn check(&self) -> agentengine_core::Result<()> {
        use agentengine_core::Fault;
        if self.rooms.len() > Self::MAX_ROOMS {
            return Err(Self::too_many(&self.rooms, Self::MAX_ROOMS));
        }
        for (index, room) in self.rooms.iter().enumerate() {
            let [low, high] = room.bounds;
            let key = room.key;
            if !(0..3).all(|i| {
                low[i] < room.eye[i]
                    && room.eye[i] < high[i]
                    && ((high[i] - low[i]) as f32).is_finite()
                    && (room.eye[i] as f32).is_finite()
            }) {
                return Err(Fault::new(format!("mirror room {key} has an eye outside its box or an invalid size"))
                    .fix("Give finite minimum and maximum corners, with the eye strictly between them on each axis"));
            }
            if !room.soft.is_finite() || room.soft < 0. {
                return Err(Fault::new(format!("mirror room {key} has a transition of {} m", room.soft))
                    .fix("Set soft to a finite width in metres, or zero for a sharp edge"));
            }
            if self.rooms[..index].iter().any(|other| other.key == key) {
                return Err(Fault::new(format!("more than one mirror room has key {key}"))
                    .fix("Give each room its own stable key"));
            }
        }
        Ok(())
    }

    pub(crate) fn too_many(rooms: &[RoomMirror], limit: usize) -> agentengine_core::Fault {
        let smallest = rooms.iter().min_by(|a, b| a.order(b)).map_or(0, |room| room.key);
        let place = if limit == Self::IN_VIEW { "in view" } else { "in the scene" };
        agentengine_core::Fault::new(format!("{} mirror rooms {place}, at most {limit} fit", rooms.len()))
            .fix(format!("Combine adjacent boxes or remove the smallest room, key {smallest}"))
    }
}

impl RoomMirror {
    pub(crate) fn order(&self, other: &Self) -> std::cmp::Ordering {
        let volume = |room: &Self| crate::pose::sub(room.bounds[1], room.bounds[0]).into_iter().product::<f64>();
        volume(self).total_cmp(&volume(other)).then(self.key.cmp(&other.key))
    }
}
