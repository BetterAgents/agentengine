//! What scenes and prefabs name and nobody has: a model, a picture, a graph, a material, an effect, a sound or a bone.
//! The game goes on without it, so somebody who plays another scene never hears of it.
use crate::alone::{Stand, advance};
use crate::base::{Base, shown};
use crate::game::Settings;
use crate::ground;
use crate::library::Library;
use crate::picture::{self, Composer, Shot};
use crate::session::Session;
use agentengine_animation::Graph;
use agentengine_core::table::{self, Problems};
use agentengine_core::{Fault, Result};
use agentengine_reflect::Value;
use agentengine_scene::is_warning;
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// So many more lines of a file are told that name the same thing.
const MOST: usize = 5;
/// The fields of the engine that name a file with a picture, a model or a sound.
const FILES: [&str; 14] = [
    "texture",
    "normal",
    "normals",
    "mask",
    "orm",
    "emission_texture",
    "height",
    "picture",
    "next",
    "image",
    "model",
    "file",
    "font",
    "lut",
];

/// A scene, or a prefab by itself.
pub(crate) struct Page {
    name: String,
    pub is_scene: bool,
    pub world: World,
}

/// What is wrong in the files, with what they and the code name and nobody has, and the warnings.
pub fn mistakes(base: &Base) -> (Vec<Fault>, Vec<Fault>) {
    #[cfg(feature = "mods")]
    let _tables = base.tables();
    // Then no file is cooked, and each one would be missing that lies there.
    let rules = agentengine_assets::Rules::mistakes(&base.folder.join("assets"));
    if !rules.is_empty() {
        let own = rules.into_iter().map(|fault| {
            let file = Path::new(&fault.file);
            let shown = file.strip_prefix(&base.folder).unwrap_or(file).display().to_string().replace('\\', "/");
            Fault { file: shown, ..fault }
        });
        return own.chain(base.check()).partition(|fault| !is_warning(fault));
    }
    let named = crate::names::mistakes(base);
    let letters = crate::letters::mistakes(base, &isolated(base));
    let all = base.check().into_iter().chain(named).chain(letters).chain(look(base));
    let (mut warnings, mut errors): (Vec<Fault>, Vec<Fault>) = all.partition(is_warning);
    #[cfg(not(feature = "packaged"))]
    errors.extend(crate::critic::lookdev::mistakes(base));
    // What a scene shows is told there already.
    let told: BTreeSet<(String, u32)> = errors.iter().map(|fault| (fault.file.clone(), fault.line)).collect();
    let others = files(base).into_iter().filter(|fault| !told.contains(&(fault.file.clone(), fault.line)));
    let (more, others): (Vec<Fault>, Vec<Fault>) = others.partition(is_warning);
    warnings.extend(more);
    errors.extend(others);
    if !warnings.is_empty() {
        let code = crate::names::code(base);
        warnings.retain(|fault| !is_answered(fault, &code));
    }
    (errors, warnings)
}

/// A file alone cannot tell what the code does with it. So whoever checks one names the call that would make it right, as
/// in "if no `quests.begin(\"cat\")` is in the code", and here somebody looks.
fn is_answered(fault: &Fault, code: &[(String, String)]) -> bool {
    let calls = fault.fix.split('`').skip(1).step_by(2).filter(|call| call.contains("(\"") && call.ends_with(')'));
    let mut calls = calls.filter(|_| fault.fix.contains("is in the code"));
    calls.any(|call| code.iter().any(|(_, text)| crate::names::calls(text, call)))
}

fn isolated(base: &Base) -> Library {
    #[cfg(feature = "mods")]
    if base.library.mods().is_some() {
        return Library::with(base.library.common());
    }
    Library::new(base.folder.clone())
}

/// What is wrong in the other files, also in those that no scene asks for: the code of a game can ask for them later.
fn files(base: &Base) -> Vec<Fault> {
    let library = isolated(base);
    let mut all = crate::effects::mistakes(&library);
    all.extend(crate::sound::mistakes(&library));
    all.extend(crate::speak::mistakes(&library));
    all.extend(crate::ground::mistakes(&library));
    all.extend(crate::materials::mistakes(&library));
    for (_, path, text) in library.texts("animations").unwrap_or_default() {
        all.extend(Graph::parse(&format!("assets/{path}"), &text).err().unwrap_or_default());
    }
    for folder in [crate::materials::FOLDER, crate::ground::FOLDER, crate::effects::FOLDER] {
        for (_, path, text) in library.texts(folder).unwrap_or_default() {
            let path = format!("assets/{path}");
            // Whoever reads such files has told what is wrong with the text itself.
            let Ok(value) = table::parse::<Value>(&path, &text) else { continue };
            let mut problems = Problems::default();
            each_text(&value, "", &mut |at, name| {
                let field = key(at);
                let material = folder == crate::materials::FOLDER;
                let map = material && matches!(field, "orm" | "height" | "mask" | "emission_texture");
                if !map && !matches!(field, "texture" | "picture" | "normal") {
                    return;
                }
                let at = at.trim_start_matches('/').replace('/', ".");
                if folder != crate::effects::FOLDER {
                    let fault = if material {
                        crate::materials::map_fault(&library, &base.folder, field, name)
                    } else {
                        library.lacks_texture(name)
                    };
                    if let Some(fault) = fault {
                        problems.at(at, format!("`{name}`: {}", fault.cause), fault.fix);
                    }
                } else if !agentengine_particles::textures().any(|own| own == name) {
                    let fix = agentengine_reflect::closest(name, agentengine_particles::textures());
                    problems.at(at, format!("there is no texture `{name}` for effects"), fix);
                }
            });
            all.extend(problems.faults(&path, &text));
        }
    }
    all
}

/// Each scene and each prefab, made once and away from the game.
pub(crate) fn pages(base: &Base) -> Vec<Page> {
    let scenes = base.scenes.scenes().map(|name| (name, true));
    let page = |(name, is_scene): (&str, bool)| {
        let mut world = base.world();
        let made = match is_scene {
            true => base.scenes.load(&mut world, name).map(drop),
            false => base.scenes.spawn(&mut world, name, name.rsplit('/').next().unwrap_or(name), ()).map(drop),
        };
        // Why it cannot be made is told by whoever checks the files.
        made.ok().map(|()| Page { name: name.to_owned(), is_scene, world })
    };
    scenes.chain(base.scenes.prefabs().map(|name| (name, false))).filter_map(page).collect()
}

/// Ask for everything that the scenes and prefabs name.
fn look(base: &Base) -> Vec<Fault> {
    // A library tells of each file once, and that of the game has told already.
    let mut base = base.clone();
    base.library = isolated(&base);
    let mut composer = Composer::new(base.library.clone());
    let (pages, mut found) = (pages(&base), Vec::new());
    for (page, one) in pages.iter().enumerate() {
        let mut faults = faults(&mut composer, &base, &one.world).unwrap_or_default();
        // The terrain below a prefab is in the scene that uses it.
        if !one.is_scene && one.world.first::<agentengine_land::Terrain>().is_none() {
            faults.retain(|fault| !fault.cause.ends_with(ground::NO_TERRAIN));
        }
        found.extend(faults.into_iter().map(|fault| (page, fault)));
    }
    let (mut all, mut told) = (Vec::<Fault>::new(), BTreeMap::<(String, String), (usize, BTreeSet<u32>)>::new());
    for (page, fault) in found {
        for (word, fault) in placed(&base, &pages, page, fault) {
            // Several look for the same thing, and each says it in its own words. A long file can name it often.
            let (_, lines) = told.entry((fault.file.clone(), word)).or_insert_with(|| {
                all.push(fault.clone());
                (all.len() - 1, BTreeSet::new())
            });
            lines.insert(fault.line);
        }
    }
    for (at, lines) in told.into_values() {
        let others: Vec<String> = lines.iter().filter(|line| **line != all[at].line).map(u32::to_string).collect();
        let more = others.len().saturating_sub(MOST);
        if !others.is_empty() {
            let end = if more > 0 { format!(" and {more} more") } else { String::new() };
            all[at].cause += &format!(", also line {}{end}", others[..others.len() - more].join(", "));
        }
    }
    all.extend(blind(&base, &pages));
    all
}

/// Somebody walks in a scene, and nothing in the whole game is a camera, also not in its code.
fn blind(base: &Base, pages: &[Page]) -> Option<Fault> {
    let page = pages.iter().find(|page| page.is_scene && picture::is_blind(&page.world))?;
    let looks = |text: &str| ["Camera", ".look(", ".look_along("].iter().any(|word| text.contains(word));
    let is_seen = pages.iter().any(|page| page.world.first::<crate::Camera>().is_some())
        || pages.iter().any(|page| crate::plane::has_plane(&page.world))
        || crate::names::code(base).iter().any(|(_, text)| looks(text));
    (!is_seen).then(|| picture::blind().at(format!("assets/scenes/{}.toml", page.name), 0))
}

fn faults(composer: &mut Composer, base: &Base, world: &World) -> Result<Vec<Fault>> {
    let library = &base.library;
    let stand = Stand { world: world.clone(), moves: false };
    let mut session = Session::around(stand, base.clone(), Settings::of::<Stand>())?;
    advance(&mut session, 1);
    // Those of the files first: they know best what to do.
    let mut faults = library.take_faults();
    // What is only seen is looked for by whoever draws. That needs no graphics card.
    if let Ok(composed) = composer.compose(&session, &Shot::new([64, 64]), &[]) {
        // A part of a scene has no camera of its own.
        faults.extend(composed.faults.into_iter().filter(|fault| !fault.cause.ends_with(picture::BLIND)));
    }
    faults.extend(library.take_faults());
    faults.extend(session.problems(true));
    crate::hints::held(&session.state.game.world, library, &mut faults);
    faults.extend(crate::sound::problems(world, library));
    Ok(faults)
}

/// The same fault at each line that names what is missing, with the name.
fn placed(base: &Base, pages: &[Page], page: usize, mut fault: Fault) -> Vec<(String, Fault)> {
    if !fault.file.is_empty() && base.folder.join(&fault.file).is_file() {
        return vec![(fault.cause.clone(), fault)];
    }
    let mut words: Vec<String> = fault.cause.split('`').skip(1).step_by(2).map(str::to_owned).collect();
    if !fault.file.is_empty() {
        let name = fault.file.strip_prefix("assets/").unwrap_or(&fault.file);
        let stem = name.rsplit('/').next().and_then(|file| file.strip_suffix(".toml"));
        words.extend([name.to_owned()].into_iter().chain(stem.map(str::to_owned)));
        fault.cause = format!("`{}`: {}", fault.file, fault.cause);
    }
    let own = &pages[page];
    if let [field, component, ..] = &words[..]
        && fault.cause.contains("` of the `")
        && let Some((file, line)) = written(base, &own.world, field, component)
    {
        return vec![(fault.cause.clone(), shown(Fault { file, line, ..fault }))];
    }
    // An entity of this name is the one, whoever else says the same word.
    let named = words.iter().find_map(|word| own.world.find(word));
    let (mut places, mut sure) = (Vec::new(), Vec::new());
    let mut look = |page: &Page, entity: Entity| {
        for component in page.world.component_names(entity) {
            let Some(item) = page.world.component(entity, component) else { continue };
            each_text(&item.to_value(), component, &mut |path, text| {
                if !can_name(path, &fault.file) {
                    return;
                }
                let list = if is_file(path, &fault.file) { &mut sure } else { &mut places };
                let text = crate::dye::read(text).map_or(text, |(file, _)| file);
                let path = format!("{}/{path}", page.world.label(entity));
                if words.iter().any(|word| word == text)
                    && let Ok(source) = base.scenes.where_from(&page.world, &path)
                    && let Some((file, line, _)) = source.lines.first()
                {
                    list.push((text.to_owned(), shown(Fault { file: file.clone(), line: *line, ..fault.clone() })));
                }
            });
        }
    };
    match named {
        Some(entity) => look(own, entity),
        None => pages.iter().for_each(|page| page.world.entities().for_each(|entity| look(page, entity))),
    }
    // The same word in a field of the game, such as `kind = "stone"`, is only meant when no field for files has it.
    if !sure.is_empty() {
        places = sure;
    }
    if places.is_empty() && own.is_scene {
        // Nobody has written it as it is asked for, such as when a piece makes it.
        let label = named.map(|entity| own.world.label(entity));
        let line = label.and_then(|name| Some(base.scenes.where_from(&own.world, &name).ok()?.lines.first()?.clone()));
        let (file, line, _) = line.unwrap_or_else(|| (format!("scenes/{}.toml", own.name), 0, String::new()));
        places.push((fault.cause.clone(), shown(Fault { file, line, ..fault })));
    }
    places
}

/// Where "`bloom` of the `Sky`" has been written.
fn written(base: &Base, world: &World, field: &str, component: &str) -> Option<(String, u32)> {
    let field = field.split(' ').next().unwrap_or(field);
    world.entities().find_map(|entity| {
        let path = format!("{}/{}/{field}", world.label(entity), component.to_lowercase());
        let source = base.scenes.where_from(world, &path).ok()?;
        // Of one that nobody has written there is a note.
        source.lines.first().filter(|_| source.note.is_empty()).map(|(file, line, _)| (file.clone(), *line))
    })
}

/// The name of the field at the end of a path, without its place in a list.
fn key(path: &str) -> &str {
    path.rsplit('/').find(|key| key.parse::<usize>().is_err()).unwrap_or_default()
}

/// Whether this field names nothing but such files.
fn is_file(path: &str, file: &str) -> bool {
    !file.is_empty() && FILES.contains(&key(path))
}

/// Whether this part of a component can stand for this file. A material and a picture can have the same name, and what
/// something is made of (`surface`) is no file at all.
fn can_name(path: &str, file: &str) -> bool {
    let key = key(path);
    match file {
        _ if key == "surface" => false,
        "" => true,
        file if file.ends_with(".toml") => key == "graph",
        _ => !["like", "graph", "effect", "prefab", "name", "state", "bone"].contains(&key),
    }
}

/// Every text in a value, with its path.
fn each_text(value: &Value, path: &str, visit: &mut dyn FnMut(&str, &str)) {
    match value {
        Value::String(text) if !text.is_empty() => visit(path, text),
        Value::Array(all) => {
            all.iter().enumerate().for_each(|(i, one)| each_text(one, &format!("{path}/{i}"), visit));
        }
        Value::Object(all) => all.iter().for_each(|(key, one)| each_text(one, &format!("{path}/{key}"), visit)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;

    #[derive(Clone, Reflect)]
    struct Empty {
        world: World,
    }
    impl Game for Empty {
        const NAME: &str = "empty";
        type Command = ();
        fn new(start: &mut Start) -> agentengine_core::Result<Self> {
            let scene = start.scene.clone();
            Ok(Self { world: scene.map_or_else(|| Ok(start.world()), |scene| start.load(&scene))? })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }

    #[test]
    fn a_call_in_the_code_answers_a_warning() {
        let fix = "write `start = true` here, if no `quests.begin(\"cat\")` is in the code";
        let fault = Fault::new("warning: nobody begins it").fix(fix);
        let code = |text: &str| [("src/state.rs".to_owned(), text.to_owned())];
        assert!(is_answered(&fault, &code("self.quests.begin(\"cat\");")));
        for text in ["quests.begin(\"dog\");", "// quests.begin(\"cat\")", "/* no quests.begin(\"cat\") */ let x = 1;"]
        {
            assert!(!is_answered(&fault, &code(text)), "{text}");
        }
        let other = Fault::new("warning: an end is missing").fix("take `step.effect_for(\"cat\")`");
        assert!(!is_answered(&other, &code("step.effect_for(\"cat\")")));
    }

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (file, text) in files {
            let file = folder.path().join("assets").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        folder
    }
    /// `file:line: cause` of each.
    fn told(files: &[(&str, &str)]) -> Vec<String> {
        let folder = folder(files);
        let base = Base::open::<Empty>(folder.path()).unwrap();
        let broken: Vec<Fault> = base.check().into_iter().filter(|fault| !is_warning(fault)).collect();
        assert!(broken.is_empty(), "{broken:?}");
        look(&base).iter().map(ToString::to_string).collect()
    }

    #[test]
    fn everything_that_a_scene_names_and_nobody_has_is_told_with_its_line() {
        let scene = "[entities.camera]
camera = {}
[entities.chest]
mesh = { model = { file = \"chest.glb\" } }
[entities.floor]
mesh = { plane = { size = [8, 8] } }
material = { like = \"gras\" }
[entities.wall]
mesh = { box = {} }
material = { texture = \"bricks.png\" }
[entities.hero]
animator.model = \"mannequin\"
animator.graph = \"heroo\"
[entities.torch]
transform = {}
emitter = { effect = \"fyre\" }
sound = { file = \"crackel\" }
[entities.fire]
transform = {}
emitter = { effect = \"burn\" }
[entities.band]
music = { name = \"mach\" }
[entities.other]
mesh = { box = {} }
material = \"bricks\"
[entities.third]
mesh = { box = {} }
material = { color = \"red\", texture = \"bricks.png\" }
";
        let all = told(&[
            ("scenes/yard.toml", scene),
            ("scenes/cave.toml", "[entities.wall]\nmesh = { box = {} }\nmaterial.texture = \"bricks.png\"\n"),
            ("effects/burn.toml", "[emitters.a]\nrate = 3\nrat = 3\n"),
            ("materials/grass.toml", "color = \"#00ff00\"\n"),
            ("materials/bricks.toml", "color = \"#ff0000\"\n"),
        ]);
        let wanted = [
            ("scenes/yard.toml:4", "chest.glb"),
            ("scenes/yard.toml:7", "there is no material `gras`"),
            ("scenes/yard.toml:10", "bricks.png`: there is no such file, also line 28"),
            ("scenes/yard.toml:13", "there is no such graph"),
            ("scenes/yard.toml:16", "`fyre`, and there is no such effect"),
            ("scenes/yard.toml:17", "there is no sound `crackel`"),
            ("scenes/yard.toml:22", "there is no music `mach`"),
            ("scenes/cave.toml:3", "bricks.png"),
            ("effects/burn.toml:3", "rat"),
        ];
        for (place, cause) in wanted {
            let found = all.iter().any(|one| one.contains(&format!("{place}:")) && one.contains(cause));
            assert!(found, "{place}: {cause}\n{}", all.join("\n"));
        }
        assert_eq!(all.len(), wanted.len(), "{}", all.join("\n"));
    }

    /// The code of a game asks for them when it is too late.
    #[test]
    fn files_that_no_scene_asks_for_are_read_too() {
        let folder = folder(&[
            ("scenes/yard.toml", "[entities.a]\nmesh = { box = {} }\nmaterial = \"oak\"\n"),
            ("materials/oak.toml", "color = \"brown\"\n"),
            ("materials/moss.toml", "color = \"green\"\nover = { texture = \"moss.png\", amount = 1 }\n"),
            (
                "materials/silt.toml",
                "orm = 'mud.png'\nheight = 'h.png'\nemission_texture = 'light.png'\nover = { by = 'mask', mask = 'cover.png' }\n",
            ),
            ("effects/dust.toml", "[emitters.a]\nrate = 3\ntexture = \"smoke\"\n[emitters.b]\ntexture = \"smok\"\n"),
            ("effects/burn.toml", "[emitters.a]\nrat = 3\n"),
            ("decals/hole.toml", "size = [1, 1]\npicture = \"hole.png\"\n"),
            ("decals/ring.toml", "sise = [1, 1]\n"),
            ("music/calm.toml", "speeed = 3\n"),
            ("animations/cat.toml", "startt = \"idle\"\n"),
        ]);
        let base = Base::open::<Empty>(folder.path()).unwrap();
        let all: Vec<String> = mistakes(&base).0.iter().map(ToString::to_string).collect();
        for (place, cause) in [
            ("materials/moss.toml:2", "moss.png"),
            ("materials/silt.toml:1", "mud.png"),
            ("materials/silt.toml:2", "h.png"),
            ("materials/silt.toml:3", "light.png"),
            ("materials/silt.toml:4", "cover.png"),
            ("effects/dust.toml:5", "there is no texture `smok`"),
            ("effects/burn.toml:2", "rat"),
            ("decals/hole.toml:2", "hole.png"),
            ("decals/ring.toml:1", "sise"),
            ("music/calm.toml:1", "speeed"),
            ("animations/cat.toml:1", "startt"),
        ] {
            let found = all.iter().any(|one| one.contains(&format!("{place}:")) && one.contains(cause));
            assert!(found, "{place}: {cause}\n{}", all.join("\n"));
        }
        assert!(!all.iter().any(|one| one.contains("oak")), "{}", all.join("\n"));
    }

    #[test]
    fn normal_compression_can_drop_the_metal_of_a_material() {
        let files = [
            ("assets.toml", "[[texture]]\nfiles = ['*.png']\ncompress = 'normal'\n"),
            ("materials/iron.toml", "normal = 'bump.png'\norm = 'metal.png'\n"),
            ("materials/sand.toml", "orm = 'rough.png'\nheight = 'bump.png'\n"),
        ];
        let folder = folder(&files);
        for (name, blue) in [("bump", 255), ("metal", 220), ("rough", 0)] {
            let one = crate::picture::Pixels { width: 4, height: 4, rgba: [128, 128, blue, 255].repeat(16) };
            one.write_png(folder.path().join(format!("assets/{name}.png"))).unwrap();
        }
        let base = Base::open::<Empty>(folder.path()).unwrap();
        let all = mistakes(&base).0;
        assert_eq!(all.len(), 1, "{all:?}");
        let issue = &all[0];
        assert!(issue.file.ends_with("materials/iron.toml") && issue.line == 2);
        assert!(issue.cause.contains("metal.png") && issue.cause.contains("blue"));
        assert!(issue.fix.contains("assets.toml") && issue.fix.contains("color"));
    }

    /// Without its rules nothing is cooked. That is one mistake, and no file is missing.
    #[test]
    fn a_mistake_in_the_rules_for_assets_hides_no_file() {
        let folder = folder(&[
            ("scenes/yard.toml", "[entities.a]\nmesh = { box = {} }\nmaterial = \"oak\"\n[entities.b]\nmehs = 3\n"),
            ("materials/oak.toml", "color = \"brown\"\ntexture = \"oak.png\"\n"),
            ("textures/oak.png", "no picture"),
            ("assets.toml", "[[model]]\nfiles = [\"**/*.glb\"]\nlod = false\n"),
        ]);
        let base = Base::open::<Empty>(folder.path()).unwrap();
        let all: Vec<String> = mistakes(&base).0.iter().map(ToString::to_string).collect();
        assert!(all.len() == 2 && all[1].contains("mehs"), "{}", all.join("\n"));
        assert!(all[0].starts_with("assets/assets.toml:3: unknown field `lod`"), "{}", all[0]);
        assert!(all[0].contains("did you mean `lods`?"), "{}", all[0]);
    }

    #[test]
    fn a_game_of_code_alone_has_no_mistakes() {
        let folder = tempfile::tempdir().unwrap();
        let base = Base::open::<Empty>(folder.path()).unwrap();
        assert_eq!(mistakes(&base), (Vec::new(), Vec::new()));
    }

    /// Many components have a field that others have with one letter more.
    #[test]
    fn a_slip_is_not_sent_to_another_component() {
        for (line, near) in [
            ("light = { energy = 5, shadows = true }", "shadow"),
            ("material = { color = \"red\", shadows = false }", "shadow"),
            ("scatter = { model = \"models/urn.glb\", area = [10, 10] }", "models"),
            ("sky = { mood = \"day\", shadow = true }", "shadows"),
        ] {
            let folder = folder(&[("scenes/yard.toml", &format!("[entities.a]\n{line}\n"))]);
            let base = Base::open::<Empty>(folder.path()).unwrap();
            let all = mistakes(&base).0;
            assert!(all[0].fix.starts_with(&format!("did you mean `{near}`? `")), "{line}: {}", all[0]);
        }
    }
    /// A name that is right elsewhere is no slip, however short it is.
    #[test]
    fn a_field_in_the_wrong_component_gets_the_line_to_write() {
        for (line, fix) in [
            ("rig = { fov = 60 }", "it is a field of camera: write `camera = { fov = 60 }`"),
            ("camera = { fog = 50 }", "it is a field of sky: write `sky = { fog = 50 }`"),
            ("bloom = 0.4", "it is a field of sky: write `sky = { bloom = 0.4 }`"),
        ] {
            let folder = folder(&[("scenes/yard.toml", &format!("[entities.a]\n{line}\n"))]);
            let base = Base::open::<Empty>(folder.path()).unwrap();
            let all = mistakes(&base).0;
            assert!(all[0].fix.starts_with(fix), "{line}: {}", all[0]);
        }
    }

    #[test]
    fn somebody_walks_and_nobody_looks() {
        let box_at = "mesh = { box = {} }\n";
        let (yard, eye) = (format!("[entities.player]\n{box_at}"), "[entities.eye]\ncamera = {}\n");
        let warned = |files: &[(&str, &str)]| {
            let folder = folder(files);
            let base = Base::open::<Empty>(folder.path()).unwrap();
            let (errors, warnings) = mistakes(&base);
            assert!(errors.is_empty(), "{errors:?}");
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        let all = warned(&[("scenes/yard.toml", &yard)]);
        assert_eq!(all.len(), 1, "{all:?}");
        assert!(all[0].starts_with("assets/scenes/yard.toml: warning: no entity has a camera"), "{}", all[0]);
        // In a scene that includes this one, in the code, or nobody walks.
        assert!(warned(&[("scenes/yard.toml", &yard), ("scenes/main.toml", eye)]).is_empty());
        let code = "fn draw() { frame.look(from, at, 60.) }";
        assert!(warned(&[("scenes/yard.toml", &yard), ("../src/main.rs", code)]).is_empty());
        assert!(warned(&[("scenes/yard.toml", &format!("[entities.box]\n{box_at}"))]).is_empty());
    }

    /// A word such as `stone` stands for many things.
    #[test]
    fn one_missing_file_is_told_where_a_file_is_named_and_nowhere_else() {
        let wall = |more: &str| format!("mesh = {{ box = {{}} }}\nsurface = \"stone\"\n{more}");
        let all = told(&[
            ("scenes/yard.toml", "[entities.a]\nprefab = \"wall\"\n[entities.b]\nprefab = \"tower\"\n"),
            ("prefabs/wall.toml", &wall("material.texture = \"stone\"\n")),
            ("prefabs/tower.toml", &wall("")),
            ("prefabs/cellar.toml", &wall("material = \"stone\"\n")),
        ]);
        assert_eq!(all.len(), 2, "{}", all.join("\n"));
        assert!(all[0].contains("prefabs/wall.toml:3: `assets/stone`: there is no such file"), "{}", all[0]);
        assert!(all[1].contains("prefabs/cellar.toml:3:") && all[1].contains("no material `stone`"), "{}", all[1]);
    }

    #[test]
    fn a_sprite_without_an_image_is_told_once_and_where() {
        let scene = "[entities.camera]\ncamera2 = {}\n[entities.hero]\nsprite.frame = 2\n";
        let all = told(&[("scenes/yard.toml", scene)]);
        assert_eq!(all.len(), 1, "{}", all.join("\n"));
        assert!(all[0].contains("scenes/yard.toml:3: the sprite of `hero`: no image is named"), "{}", all[0]);
    }

    /// The scene that only includes the file has no such line.
    #[test]
    fn a_field_without_a_use_is_told_once_and_where_it_stands() {
        let all = told(&[
            ("scenes/main.toml", "include = [\"light\"]\n[entities.wall]\nmesh.box = {}\n"),
            (
                "scenes/light.toml",
                "[entities.sky]\nsky.fog = 90\nsky.bloom = 0.3\n[entities.eye]\ncamera.aperture = 1.4\n",
            ),
        ]);
        assert_eq!(all.len(), 2, "{}", all.join("\n"));
        assert!(all[0].starts_with("assets/scenes/light.toml:5: warning: `aperture` of the `Camera`"), "{}", all[0]);
        assert!(all[1].starts_with("assets/scenes/light.toml:3: `bloom` of the `Sky` does nothing"), "{}", all[1]);
    }

    #[test]
    fn a_prefab_is_told_of_where_it_says_so_and_not_where_it_is_used() {
        let all = told(&[
            ("scenes/yard.toml", "[entities.a]\nprefab = \"box\"\n[entities.b]\nprefab = \"box\"\n"),
            ("prefabs/box.toml", "mesh = { model = { file = \"box.glb\" } }\n"),
            // Half of it comes from whoever uses it.
            ("prefabs/lamp.toml", "mesh = { ball = {} }\nattached = { bone = \"hand\" }\n"),
        ]);
        assert_eq!(all.len(), 1, "{}", all.join("\n"));
        assert!(all[0].contains("prefabs/box.toml:1:"), "{}", all[0]);
    }

    #[test]
    fn a_prefab_finds_its_ground_in_the_scene() {
        let unit = ("prefabs/unit.toml", "mesh = { ball = {} }\non_ground = {}\n");
        assert_eq!(told(&[unit]), Vec::<String>::new());
        let all = told(&[unit, ("scenes/sea.toml", "[entities.lost]\nprefab = \"unit\"\nat = [0, 0, 0]\n")]);
        assert!(all.len() == 1 && all[0].contains("`lost` is `on_ground`"), "{}", all.join("\n"));
    }

    /// Nobody asks for a picture in a test.
    #[test]
    fn a_game_without_a_picture_tells_what_its_figures_miss() {
        let hero = "[entities.hero]\nanimator = { model = \"mannequin\", graph = \"fighter\" }\n";
        let folder = folder(&[("scenes/yard.toml", hero), ("animations/fighter.toml", "startt = \"idle\"\n")]);
        let mut play = Play::<Empty>::at(folder.path().into(), 1, Some("yard")).unwrap();
        play.step(1);
        let log = play.log().join("\n");
        assert!(log.contains("assets/animations/fighter.toml:1:") && log.contains("startt"), "{log}");
    }

    #[test]
    fn a_change_is_seen_before_the_next_tick_unless_nobody_looks() {
        let seen = |how: fn(Play<Empty>) -> Play<Empty>| {
            let folder = folder(&[("scenes/yard.toml", "[entities.a]\n")]);
            let mut play = how(Play::<Empty>::at(folder.path().into(), 1, Some("yard")).unwrap());
            play.step(1);
            std::fs::write(folder.path().join("assets/scenes/yard.toml"), "[entities.a]\n[entities.other]\n").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
            play.step(1);
            play.log().join("\n").contains("the scene files have changed the world")
        };
        assert!(seen(|play| play));
        assert!(!seen(Play::still));
    }
}
