//! A picture for several players: a view for each of them, and the interface over all. Each view is a whole picture of its
//! own, with its own past, sun maps and light meter. What all share is the state and what the card holds of the scene.
use super::{Composed, Composer, Drawn, Painted, Painter, Part, Shot, WIDEST, menus, screen, sign, temporal};
use crate::any::AnyGame;
use crate::look::Sky;
use crate::menu::Menu;
use crate::rig::{self, NOBODY};
use crate::session::{Live, Session};
use crate::sky::Weather;
use crate::stage::Stage;
use crate::veil::Line;
use crate::view::Eye;
use crate::{figures, frame, probes};
use agentengine_canvas::Canvas;
use agentengine_core::{Aabb, Fault, Rect2, Result, Transform2D, Transform3D, Vec2, Vec3};
use agentengine_gpu::wgpu;
use agentengine_render::{MotionFrame, Texture, View};
use agentengine_scene::Map;
use agentengine_world::{Entity, World};
use std::collections::HashMap;

/// A part of the window, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area {
    pub corner: [u32; 2],
    pub size: [u32; 2],
}
impl Area {
    pub fn rect(self) -> Rect2 {
        let whole = |v: [u32; 2]| Vec2::new(v[0] as f32, v[1] as f32);
        Rect2 { position: whole(self.corner), size: whole(self.size) }
    }
}

/// Where so many views lie: two beside each other, or one above the other in a window that is higher than wide. Three and
/// four are quarters, so that nobody sees more than the others.
pub(crate) fn areas(size: [u32; 2], count: usize) -> Vec<Area> {
    let [wide, high] = size;
    if count < 2 {
        return vec![Area { corner: [0; 2], size }];
    }
    let line = (wide.min(high) / 270).max(1) * 2;
    let halves = |side: u32| {
        let own = (side.saturating_sub(line) / 2).max(1);
        [(0, own), (side.saturating_sub(own), own)]
    };
    let all = |side: u32| [(0, side); 2];
    let (columns, rows, step) = match count {
        2 if wide >= high => (halves(wide), all(high), 1),
        2 => (all(wide), halves(high), 2),
        _ => (halves(wide), halves(high), 1),
    };
    let at = |i: usize| {
        let ((x, w), (y, h)) = (columns[i % 2], rows[i / 2]);
        Area { corner: [x, y], size: [w, h] }
    };
    (0..count.min(rig::VIEWS)).map(|i| at(i * step)).collect()
}

/// The part of the window that each player has, in its pixels, for [`Ui::in_view`](crate::Ui::in_view). Nothing if it is
/// not divided. In a picture of one player alone, see [`Shot::player`], they have all of it, and nobody else has a part.
pub(crate) fn shares(world: &World, size: [u32; 2], alone: Option<usize>) -> Vec<(usize, Rect2)> {
    let views = rig::views(world);
    if views.len() < 2 {
        return Vec::new();
    }
    if let Some(who) = alone {
        let who = if who == 0 { views[0].into() } else { who };
        return vec![(who, Area { corner: [0; 2], size }.rect())];
    }
    views.iter().zip(areas(size, views.len())).map(|(who, area)| ((*who).into(), area.rect())).collect()
}

/// The height of the scene in a view, if that of the whole window was asked for: the same share of it.
/// Every view goes through here, whatever steers the height.
pub(super) fn render_height(wanted: u32, view: [u32; 2], window: [u32; 2]) -> u32 {
    let share = u64::from(wanted) * u64::from(view[1]) + u64::from(window[1] / 2);
    if wanted == 0 { 0 } else { (share / u64::from(window[1].max(1))).max(1) as u32 }
}

/// One of several views, while it is composed.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// Which view it is, from 0 on.
    pub index: usize,
    area: Area,
    window: [u32; 2],
    /// Pixels for a unit of the interface, which is as large as in the whole window.
    unit: f32,
}
impl Place {
    pub fn unit(&self, canvas: [f32; 2]) -> f32 {
        self.unit / frame::scale(self.area.size, canvas.into()) as f32
    }
    /// From the canvas of the window to that of the view.
    pub fn pointer(&self, at: Vec2, canvas: [f32; 2]) -> Vec2 {
        let [x, y] = self.area.corner.map(|side| side as f32);
        (at * frame::scale(self.window, canvas.into()) - Vec2::new(x, y))
            * (1. / frame::scale(self.area.size, canvas.into()))
    }
    pub fn render_height(&self, wanted: u32) -> u32 {
        render_height(wanted, self.area.size, self.window)
    }
}

/// One of several views, as it is drawn.
pub(crate) struct Pane {
    /// Whose it is, or 0 for the camera of nobody.
    pub player: usize,
    pub area: Area,
    pub picture: Composed,
    turn: Option<Turn>,
}

/// What the stage holds for one eye. It is one for all views, so it is turned to each before that is drawn.
#[derive(Clone)]
pub(super) struct Turn {
    /// Who is not drawn, or only in part, because the camera is in front of them.
    unseen: Option<[Entity; 2]>,
    thin: Option<([Entity; 2], f32)>,
    fading: Option<(Line, [Entity; 2])>,
    alone: Vec<Entity>,
    sky: Sky,
    camera: Option<(Entity, Transform3D)>,
    eye: Eye,
    size: [u32; 2],
    weight: f64,
    exact: bool,
}
impl Turn {
    fn same_scene(&self, other: &Self, world: &World) -> bool {
        // What hangs on a camera is where its picture shows it.
        let hangs = |one: &Self| one.camera.filter(|(camera, _)| !world.children(*camera).is_empty());
        (self.unseen, self.thin, self.fading, hangs(self)) == (other.unseen, other.thin, other.fading, hangs(other))
            && self.alone == other.alone
            && self.sky == other.sky
    }
}

/// The box around what the scene is for this view. On a map each player brings their own cells. Those around another one who
/// is far away are no part of it, and neither is that player.
pub(super) fn bounds(stage: &Stage, map: Option<&Map>, who: u8, eye: &Eye) -> Option<Aabb> {
    let views = map.map_or_else(Vec::new, |map| rig::views(&map.world));
    let Some(map) = map.filter(|_| views.len() > 1 && who != NOBODY) else { return stage.bounds() };
    let who = if who == 0 { views[0] } else { who };
    let others = views.iter().filter(|other| **other != who && **other != NOBODY);
    let others: Vec<Vec3> =
        others.filter_map(|one| rig::placed(&map.world, *one)).map(|eye| eye.place.origin).collect();
    let reach = map.radii()[1] + map.cell_size();
    let is_near = |one: &Aabb, at: Vec3| (at.clamp(one.position, one.end()) - at).length() <= reach;
    stage.bounds_of(|one| is_near(one, eye.place.origin) || !others.iter().any(|at| is_near(one, *at)))
}

/// What holds the light of this view. Those with the same sky share it, because the card keeps the light of a picture of
/// the sky for the material that it was made from.
pub(super) fn weather<'a>(
    first: &'a mut Weather,
    others: &'a mut Vec<Weather>,
    sky: &Sky,
    pane: Option<&Place>,
) -> &'a mut Weather {
    let i = pane.map_or(0, |pane| pane.index);
    if i == 0 || first.known.as_ref() == Some(sky) {
        return first;
    }
    others.resize_with(others.len().max(i), Weather::default);
    let same = others[..i].iter().position(|one| one.known.as_ref() == Some(sky));
    &mut others[same.unwrap_or(i - 1)]
}

impl Composer {
    /// The sky of a picture that is painted now.
    pub(super) fn sky_of(&self, picture: &Composed) -> Option<&Sky> {
        if picture.pane { self.turned.as_ref().map(|turn| &turn.sky) } else { self.weather.known.as_ref() }
    }
    pub(super) fn turn_of(
        &mut self,
        session: &Session<dyn AnyGame>,
        shot: &Shot,
        sky: &Sky,
        eye: Option<Eye>,
        size: [u32; 2],
    ) -> Option<Turn> {
        let turn = Turn {
            unseen: self.stage.unseen,
            thin: self.stage.thin,
            fading: self.stage.fading,
            alone: self.stage.alone.clone(),
            sky: sky.clone(),
            camera: session.places.camera.get(),
            eye: eye?,
            size,
            weight: shot.weight,
            exact: shot.exact,
        };
        self.turned = Some(turn.clone());
        Some(turn)
    }

    /// Set the stage for this view, if it is set for another one.
    fn turn(&mut self, pane: &Pane, session: &Session<dyn AnyGame>) {
        let (Some(to), Some(world), Some(lit)) = (&pane.turn, session.world(), &pane.picture.lit) else { return };
        if self.turned.as_ref().is_none_or(|now| !now.same_scene(to, world)) {
            session.places.camera.set(to.camera);
            let stage = &mut self.stage;
            (stage.unseen, stage.thin, stage.fading) = (to.unseen, to.thin, to.fading);
            stage.alone.clone_from(&to.alone);
            let shown = figures::shown(world, &self.library, &session.poses, to.weight, session.tick);
            stage.sync_map(
                (
                    world,
                    &to.sky,
                    session.state.game.map(),
                    [session.settings.cull_rooms, session.settings.map_occlusion],
                ),
                &session.places,
                to.weight,
                &shown,
                &self.library,
                to.exact,
            );
            // They were told when it was composed.
            stage.faults.clear();
            stage.mirrored.clear();
            stage.set_apart(world, &to.alone);
        }
        let [radius, strength] = lit.contact;
        self.stage.contact(radius, strength);
        self.stage.look(&to.eye, to.size);
        probes::lamps(&mut self.stage, world, &to.sky, &self.library, to.eye.place.origin, &lit.environment);
        self.turned = Some(to.clone());
    }

    /// The views of several players, and what lies over them.
    pub(super) fn divide(
        &mut self,
        session: &Session<dyn AnyGame>,
        shot: &Shot,
        over: &[(&Menu, [u32; 2])],
        window: bool,
        views: &[u8],
    ) -> Result<Composed> {
        let size = shot.part.map_or(shot.size, |part| part.whole(shot.size));
        if shot.part.is_some() && size.into_iter().any(|side| side > WIDEST) {
            return Err(Fault::new(format!("a picture with several views has at most {WIDEST} pixels on a side"))
                .fix("zoom in less, or look through one camera alone: `--view NAME_OF_THE_CAMERA`"));
        }
        let (canvas, mut faults) = (session.settings.canvas, Vec::new());
        let more = session.world().map_or(0, rig::more_views);
        if more > 0 {
            let cause = format!(
                "warning: {} players have a camera, and a picture has room for {}",
                views.len() + more,
                views.len()
            );
            faults.push(Fault::new(cause).fix("remove the camera of whoever only watches"));
        }
        let first = over.first().map_or(size, |(_, size)| *size);
        let ratio = f64::from(size[1]) / f64::from(first[1].max(1));
        let unit = crate::menu::scale(first, session.preferences().interface) * ratio as f32;
        // Whoever has the mouse. Somebody alone at the keyboard can have no place yet.
        let mouse = session.controls.who_types();
        let mouse = views.iter().position(|who| usize::from(*who) == mouse).unwrap_or(0);
        // A mouse that is captured moves in its own points.
        let is_free = !session.controls.captured();
        let larger = |area: Area| match is_free {
            true => frame::scale(size, canvas.into()) / frame::scale(area.size, canvas.into()),
            false => 1.,
        };
        let mut panes: Vec<Pane> = Vec::new();
        for (i, (who, area)) in views.iter().zip(areas(size, views.len())).enumerate() {
            let own = Shot {
                size: area.size,
                part: None,
                motion: if i == mouse { shot.motion * larger(area) } else { Vec2::ZERO },
                caption: String::new(),
                notice: String::new(),
                ..shot.clone()
            };
            let place = Place { index: i, area, window: size, unit };
            let (mut picture, turn) = self.compose_view(session, &own, &[], window, *who, Some(place))?;
            for fault in std::mem::take(&mut picture.faults) {
                if !faults.contains(&fault) {
                    faults.push(fault);
                }
            }
            let player = if *who == NOBODY { 0 } else { usize::from(*who) };
            panes.push(Pane { player, area, picture, turn });
        }
        // What asks for a place in the world without a word about a view means the first one.
        if let Some(camera) = panes.first().and_then(|pane| pane.turn.as_ref()).map(|turn| turn.camera) {
            session.places.camera.set(camera);
        }

        let scale = frame::scale(size, canvas.into()) as f32;
        let place = Transform2D { x: Vec2::new(scale, 0.), y: Vec2::new(0., scale), origin: Vec2::ZERO };
        let back = place.affine_inverse();
        let pointer = session.controls.pointer() * f64::from(scale);
        let under = panes.iter().find(|pane| pane.area.has(pointer)).and_then(|pane| pane.picture.cursor.clone());
        let mut front = Canvas::default();
        menus(&mut front, over, size, back, session, session.settings.cursors, under.as_deref(), &mut faults);
        let own = front.commands.len();
        front.clip(None);
        front.draw_set_transform_matrix(back);
        front.text_options.oversampling = 1.;
        let part = shot.part.unwrap_or(Part { corner: [0; 2], size, zoom: 1. });
        sign(&mut front, self.fonts()?, shot, part, size);
        let images = front.commands.iter().filter_map(|command| Some(command.image()?.path.to_string())).collect();
        Ok(Composed {
            keep: shot.part.filter(|part| part.size != size).map(|part| (part.corner, part.size)),
            settled: shot.settled,
            own,
            weight: shot.weight,
            lowest: panes.iter().filter_map(|pane| pane.picture.lowest).reduce(f64::max),
            time: panes.first().map_or(0., |pane| pane.picture.time),
            images,
            faults,
            panes,
            ..Composed::plain(size, front, place)
        })
    }
}

impl Area {
    pub fn has(&self, at: Vec2) -> bool {
        let inside = |at: f32, i: usize| (self.corner[i] as f32..(self.corner[i] + self.size[i]) as f32).contains(&at);
        inside(at.x, 0) && inside(at.y, 1)
    }
}

impl Composer {
    /// The same for each view of a split screen, with the stage set for it.
    pub(crate) fn each_pane(&mut self, picture: &Composed, live: Live, mut ask: impl FnMut(&mut Self, &Pane)) {
        for pane in &picture.panes {
            self.turn(pane, live.session);
            ask(self, pane);
        }
    }
}

/// A view as the hands of its player know it: where it lies in the window, and what is seen in it.
#[derive(Clone, Debug)]
pub(crate) struct Window {
    pub player: usize,
    /// Of the whole window, from 0 to 1.
    corner: Vec2,
    share: Vec2,
    /// Of its canvas.
    pub size: Vec2,
    pub eye: Option<Eye>,
    pub flat: Option<crate::Flat>,
    /// Where the eye was put without a picture.
    pub aimed: Option<Eye>,
}
impl Window {
    /// Empty for a picture that is not divided.
    pub fn of(panes: &[Pane], size: [u32; 2], canvas: [f32; 2]) -> Vec<Self> {
        let one = |pane: &Pane| Self {
            eye: pane.picture.eye,
            flat: pane.picture.flat,
            ..Self::new(pane.player, pane.area, size, canvas)
        };
        panes.iter().map(one).collect()
    }
    fn new(player: usize, area: Area, size: [u32; 2], canvas: [f32; 2]) -> Self {
        let [whole, corner, own] = [size, area.corner, area.size].map(|v| Vec2::new(v[0] as f32, v[1] as f32));
        Self {
            player,
            corner: corner / whole,
            share: own / whole,
            size: own * (1. / frame::scale(area.size, canvas.into())),
            eye: None,
            flat: None,
            aimed: None,
        }
    }
    /// Without a picture, where the last tick has put the cameras. What a picture has shown counts more than a plain
    /// camera, because `draw` can have taken another one.
    pub fn aim(world: &World, old: &[Self], size: Vec2, canvas: [f32; 2], smooth: bool) -> Vec<Self> {
        let views = rig::views(world);
        if views.len() < 2 {
            return Vec::new();
        }
        let size = [size.x.round().max(1.) as u32, size.y.round().max(1.) as u32];
        let player = |who: u8| if who == NOBODY { 0 } else { usize::from(who) };
        let is_same = old.iter().map(|one| one.player).eq(views.iter().map(|who| player(*who)));
        let areas = areas(size, views.len());
        let one = |(i, (who, area)): (usize, (&u8, Area))| {
            let known = old.get(i).filter(|_| is_same);
            let now = Self::new(player(*who), area, size, canvas);
            // Where it lies is that of the window as it is now.
            let mut new =
                known.map_or(now.clone(), |old| Self { eye: old.eye, flat: old.flat, aimed: old.aimed, ..now });
            if new.eye == new.aimed {
                new.aimed = rig::placed(world, *who);
                new.eye = new.aimed;
            }
            if !smooth || known.is_none() {
                new.eye = rig::eye(world, *who).or(new.eye);
                if let Some(camera) = agentengine_sprite::seen(world, *who) {
                    let look = agentengine_sprite::View2::of(world, Some(camera), area.size);
                    new.flat = Some(crate::plane::on_canvas(&look, frame::scale(area.size, canvas.into())));
                }
            }
            new
        };
        views.iter().zip(areas).enumerate().map(one).collect()
    }
    /// From the canvas of the window, which is so large, to that of the view.
    pub fn inside(&self, at: Vec2, whole: Vec2) -> Vec2 {
        (at / whole - self.corner) / self.share * self.size
    }
    pub fn outside(&self, at: Vec2, whole: Vec2) -> Vec2 {
        (at / self.size * self.share + self.corner) * whole
    }
    /// So far on the canvas of the window is so far on that of the view.
    pub fn moved(&self, by: Vec2, whole: Vec2) -> Vec2 {
        by / whole / self.share * self.size
    }
    pub fn has(&self, at: Vec2, whole: Vec2) -> bool {
        let at = self.inside(at, whole);
        (0. ..self.size.x).contains(&at.x) && (0. ..self.size.y).contains(&at.y)
    }
    /// Where a place of the world is on the canvas of the view.
    pub fn shows(&self, place: Vec3) -> Option<Vec2> {
        let at = match (&self.flat, &self.eye) {
            (Some(flat), _) => flat.to_canvas(Vec2::new(place.x, place.y)),
            (None, Some(eye)) => eye.project(place, self.size)?,
            (None, None) => return None,
        };
        ((0. ..=self.size.x).contains(&at.x) && (0. ..=self.size.y).contains(&at.y)).then_some(at)
    }
}

/// What the painter keeps for each view, apart from the others: the renderer knows the past of a view by its target, so two
/// views of one size must never share one.
#[derive(Default)]
pub(super) struct Own {
    pub target: Option<Texture>,
    seconds: HashMap<String, Texture>,
    flat: Option<([u32; 2], wgpu::Texture)>,
    flat_screen: screen::FlatScreen,
    pub upscaling: temporal::Upscaling,
}
impl Own {
    /// Give the painter these in place of its own, or take them back.
    fn swap(&mut self, painter: &mut Painter) {
        std::mem::swap(&mut self.target, &mut painter.pane);
        std::mem::swap(&mut self.seconds, &mut painter.seconds);
        std::mem::swap(&mut self.flat, &mut painter.flat);
        std::mem::swap(&mut self.flat_screen, &mut painter.flat_screen);
        std::mem::swap(&mut self.upscaling, &mut painter.upscaling);
    }
    /// Where this view is drawn. It stays the same one as long as its size does.
    pub fn place(target: &mut Option<Texture>, size: [u32; 2]) -> Result<Texture> {
        match target {
            Some(known) if known.size() == size => Ok(known.clone()),
            _ => Ok(target.insert(Texture::target(size[0], size[1])?).clone()),
        }
    }
}

impl Painter {
    /// Draw the views into the picture that the interface will lie over.
    pub(super) fn paint_panes(
        &mut self,
        picture: &mut Composed,
        composer: &mut Composer,
        live: Live,
        window: bool,
    ) -> Result<Option<Drawn>> {
        let mut panes = std::mem::take(&mut picture.panes);
        self.motions.clear();
        if panes.is_empty() {
            if window {
                self.views[1].clear();
            }
            return Ok(None);
        }
        picture.divided = true;
        let mut own = std::mem::take(&mut self.views[usize::from(window)]);
        own.resize_with(panes.len(), Own::default);
        for pane in &mut panes {
            pane.picture.shift = picture.shift;
        }
        let (mut all, mut pictures) = (Drawn::default(), Vec::new());
        let mut done = Ok(());
        // The stage is still set for the last one, and what is told of the picture is about the first.
        let mut eyes: Vec<Option<View>> = Vec::new();
        for (pane, own) in panes.iter().zip(&mut own) {
            let size = own.target.as_ref().map_or(pane.area.size, Texture::size);
            eyes.push(pane.picture.view(&Own::place(&mut own.target, size)?));
        }
        while let Some(mut pane) = panes.pop() {
            composer.turn(&pane, live.session);
            let i = panes.len();
            self.beside =
                eyes.iter().enumerate().filter(|(j, _)| *j != i).filter_map(|(_, view)| view.clone()).collect();
            pane.picture.pane = true;
            own[i].swap(self);
            let painted = self.paint_all(pane.picture, composer, live, window);
            let drawn = painted.and_then(|painted| match painted {
                Painted::Flat => {
                    self.flat.as_ref().map(|(_, flat)| flat.clone()).ok_or_else(|| Fault::new("no picture"))
                }
                Painted::Scene => Ok(self.output(&painted)?.texture().clone()),
            });
            own[i].swap(self);
            if let Some(warning) = own[i].upscaling.warning.take() {
                self.upscaling.warning = Some(warning);
            }
            match drawn {
                Ok(drawn) => pictures.push((drawn, pane.area)),
                Err(fault) => {
                    done = Err(fault);
                    break;
                }
            }
            if let Some(one) = self.drawn {
                self.motions.extend(self.renderer.as_ref().and_then(|renderer| renderer.recorded_motion()));
                all.0 = Some(all.0.map_or(one, |all| sum(all, one)));
            }
            all.1 = self.mirror.take();
        }
        self.beside.clear();
        self.views[usize::from(window)] = own;
        done?;

        let whole = self.flat(picture.size)?.clone();
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let ground = whole.create_view(&wgpu::TextureViewDescriptor::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("between the views"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &ground,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        }));
        for (drawn, Area { corner: [x, y], size: [width, height] }) in &pictures {
            let to =
                wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x: *x, y: *y, z: 0 }, ..whole.as_image_copy() };
            let extent = wgpu::Extent3d { width: *width, height: *height, depth_or_array_layers: 1 };
            encoder.copy_texture_to_texture(drawn.as_image_copy(), to, extent);
        }
        self.gpu.queue.submit([encoder.finish()]);
        Ok(Some(all))
    }

    /// What each view of the last picture leaves for the next one, if the window shows it.
    pub(crate) fn take_motions(&mut self) -> Vec<MotionFrame> {
        if self.motions.is_empty() {
            return self.recorded_motion().into_iter().collect();
        }
        std::mem::take(&mut self.motions)
    }
}

fn sum(a: agentengine_render::Stats, b: agentengine_render::Stats) -> agentengine_render::Stats {
    agentengine_render::Stats {
        draws: a.draws + b.draws,
        visible: a.visible + b.visible,
        shadow: a.shadow + b.shadow,
        sun_draws: [0, 1].map(|i| a.sun_draws[i] + b.sun_draws[i]),
        sun_triangles: [0, 1].map(|i| a.sun_triangles[i] + b.sun_triangles[i]),
        clear: a.clear + b.clear,
    }
}

#[cfg(test)]
mod tests;
