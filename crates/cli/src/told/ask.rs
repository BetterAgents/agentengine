//! One search across the API, examples, pieces, manuals and command help.
use super::{
    File, Path, Result, all, answer, brief, engine, fonts, fs, kit, module, own_files, pages, parts_of, plain,
    source_types,
};
use crate::{Args, Context, help, recipe, recipes};
use serde_json::json;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const LIMIT: usize = 1200;

struct Hit {
    score: usize,
    command: String,
    text: String,
    /// Fingerprint of the same member or recipe printed by its own command.
    prior: Option<u64>,
}

struct Search {
    query: String,
    terms: Vec<String>,
    hits: Vec<Hit>,
}

impl Search {
    fn new(query: &str) -> Self {
        let query = query
            .strip_prefix("if let ")
            .or_else(|| query.strip_prefix("let "))
            .and_then(|line| line.split_once('=').map(|(_, expr)| expr.trim()))
            .unwrap_or(query);
        let query = query.strip_prefix("self.").or_else(|| query.strip_prefix("use ")).unwrap_or(query);
        let query = ["what is a ", "what is an ", "what is ", "What is a ", "What is an ", "What is "]
            .iter()
            .find_map(|v| query.strip_prefix(v))
            .unwrap_or(query);
        let time = query.ends_with("Res<Time>");
        let raw = query.trim_end_matches(';').split(['(', '<']).next().unwrap_or(query).trim_end_matches(':');
        let raw = raw.strip_prefix("agentengine ").unwrap_or(raw);
        let query =
            ["ask ", "describe ", "recipes ", "kits ", "help "].iter().find_map(|v| raw.strip_prefix(v)).unwrap_or(raw);
        let bevy = query.split_whitespace().any(|w| w.eq_ignore_ascii_case("bevy"));
        let words: Vec<_> = query
            .split_whitespace()
            .filter(|w| !["unity", "godot", "bevy", "unreal"].contains(&w.to_lowercase().as_str()))
            .map(str::to_owned)
            .collect();
        let mut query = words.join(" ");
        let lower = query.to_lowercase().replace("::", ".");
        let alias = match lower.as_str() {
            "res" if time => Some("Step tick"),
            "timeline" if raw.to_lowercase().contains("unity") => Some("cut-scene"),
            "sequencer" | "animationplayer" => Some("cut-scene"),
            "i18n" | "localization" | "localisation" => Some("localised-texts"),
            "label" if raw.to_lowercase().contains("godot") => Some("Ui label"),
            "prefab" if raw.to_lowercase().contains("unity") => Some("prefab"),
            "rigidbody.addforce" => Some("Physics push"),
            "rigidbody2d.addforce" => Some("Physics2 push"),
            "node2d" => Some("Transform2"),
            "node3d" => Some("Transform"),
            "commands.despawn" => Some("World despawn"),
            "commands.spawn" => Some("Step spawn"),
            "startup" if bevy => Some("Game new"),
            "actor" if raw.to_lowercase().contains("unreal") => Some("Entity"),
            _ => None,
        };
        if let Some(alias) = alias {
            query = alias.into();
        } else {
            let (owner, part) = brief::split(&query);
            let kind = match owner.to_lowercase().as_str() {
                "vector2" => Some("Vec2"),
                "vector3" => Some("Vec3"),
                "quaternion" => Some("Quat"),
                _ => None,
            };
            if let Some(kind) = kind {
                query = match part {
                    Some(key) if key.eq_ignore_ascii_case("distance") => format!("{kind} distance_to"),
                    Some(key) => format!("{kind} {key}"),
                    None => kind.into(),
                };
            }
        }
        let terms = recipes::asked(std::slice::from_ref(&query));
        let mut search = Self { query, terms, hits: Vec::new() };
        let example = match lower.as_str() {
            "commands.spawn" | "commands" if bevy || lower.contains('.') => {
                Some(("describe Step spawn", r#"step.spawn(&mut self.world, "crate", "", at);"#))
            }
            "query" | "with" if bevy => Some((
                "describe World each",
                "world.each::<(&mut Transform, &Enemy)>(|entity, (place, enemy)| { /* ... */ });",
            )),
            "res" | "resmut" if bevy => Some((
                "recipes thinking",
                "Keep shared data in the game state. In Game::step, read or change a field such as `self.score += 1;`.",
            )),
            "eventreader" => Some((
                "recipes events",
                "Pass events between functions in Game::step. For physics, read `self.physics.events()`.",
            )),
            "handle" if bevy => Some((
                "recipes own-files",
                "Name assets by their path below `assets`, for example `sprite = { image = \"hero.png\" }`.",
            )),
            "option" if search.query == "Option" => Some((
                "describe World get",
                "Rust's Option<T> is Some(value) or None. For example: `if let Some(place) = world.get::<Transform>(entity) { /* ... */ }`.",
            )),
            "assetserver" => Some((
                "recipes own-files",
                "Put assets below `assets` and name them in the scene, for example `sprite = { image = \"hero.png\" }`.",
            )),
            "plugin" if bevy => Some((
                "help add",
                "Reusable pieces are modules in the game. `agentengine add system/health` copies one with its dependencies.",
            )),
            _ => None,
        };
        if let Some((command, line)) = example {
            search.hit(230, command.into(), line.into());
        }
        search
    }

    fn hit(&mut self, score: usize, command: String, text: String) {
        if score > 0 && !text.trim().is_empty() {
            self.hits.push(Hit { score, command, text, prior: None });
        }
    }

    /// A word only in the body can suggest a neighbour. A direct answer must cover every significant word.
    fn coverage(&self, text: &str) -> usize {
        let known = recipes::parts(text);
        let count = self.terms.iter().filter(|word| known.contains(word)).count();
        100 * count / self.terms.len().max(1)
    }

    fn guides(&mut self, root: &Path, world: Option<&str>) {
        let recipes = recipe::all(&root.join("docs/recipes")).0;
        // A call from a tested recipe alongside the exact signature. Do not invent arguments.
        for hit in self.hits.iter_mut().filter(|h| h.score >= 240) {
            if let Some(example) = example(&recipes, &hit.command, world) {
                hit.text.insert_str(0, &format!("{example}\n"));
            }
        }
        let book = recipes::Book::new(recipes);
        let question = self.query.to_lowercase();
        let kits = kit::all(&root.join("kits")).0;
        let add_piece = question.strip_prefix("add ").is_some_and(|arg| {
            let name = arg.split_whitespace().next().unwrap_or("");
            kits.iter().any(|k| k.name == name || k.short() == name)
        });
        let mut subject = question.as_str();
        if !add_piece && let Some(rest) = subject.strip_prefix("add ") {
            subject = rest.strip_prefix("a ").or_else(|| rest.strip_prefix("an ")).unwrap_or(rest);
        }
        let words = [subject.to_owned()];
        let exact = subject.replace([' ', '_'], "-");
        if self.query.is_empty() {
            self.hit(
                150,
                "recipes unity".into(),
                "Try a name such as Unity GameObject, Godot CharacterBody3D or Bevy Query.".into(),
            );
            return;
        }
        for row in book.rows_of(&words) {
            if let Some(name) = row.recipes.first() {
                self.hit(175, format!("recipes {name}"), format!("{}\n{}", row.what, row.here));
            }
        }
        // A missing member (Game sheet) is different from a recipe phrase (Camera shake).
        let (owner, member) = brief::split(&self.query);
        let missing =
            member.is_some() && owner.starts_with(char::is_uppercase) && self.hits.iter().any(|hit| hit.score == 99);
        for (rank, (_, r)) in book.search(&words).into_iter().take(6).enumerate() {
            if missing && r.name != exact && !r.words.iter().any(|word| word.eq_ignore_ascii_case(subject)) {
                continue;
            }
            let score = if r.name == exact || r.title.trim_end_matches('?').eq_ignore_ascii_case(subject) {
                190
            } else {
                let tags = format!("{} {} {}", r.name, r.title, r.words.join(" "));
                let coverage = self.coverage(&tags);
                if subject.contains('_') && !subject.contains(' ') && !r.text.contains(subject) {
                    coverage.min(90)
                } else if coverage == 100 || rank == 0 && coverage > 0 && self.coverage(&r.text) == 100 {
                    150 + usize::from(rank == 0)
                } else {
                    coverage.max(self.coverage(&r.text) / 2)
                }
            };
            let label = if r.world.is_empty() { String::new() } else { format!("({}) ", r.world) };
            let text = r
                .text
                .lines()
                .map(|l| super::follow(root, Path::new("docs/recipes"), l))
                .collect::<Vec<_>>()
                .join("\n");
            if score > 0 {
                self.hits.push(Hit {
                    score: score + usize::from(score >= 100 && world == Some(&r.world)),
                    command: format!("recipes {}", r.name),
                    text: format!("{label}{text}"),
                    prior: Some(digest(&r.text)),
                });
            }
        }
        if missing {
            return;
        }
        let named_recipe = self.hits.iter().any(|hit| hit.command == format!("recipes {exact}"));
        for k in kits {
            let score = if question == k.name {
                210
            } else if question == k.short() {
                165
            } else {
                let coverage = self.coverage(&format!("{} {} {}", k.name, k.tags.join(" "), k.about));
                if coverage == 100 { 130 } else { coverage }
            };
            if score == 0 {
                continue;
            }
            let command =
                if k.is_start() { format!("new NAME --start {}", k.short()) } else { format!("add {}", k.name) };
            let usage = k
                .usage
                .lines()
                .map(|l| super::follow(root, &Path::new("kits").join(&k.name), l))
                .collect::<Vec<_>>()
                .join("\n");
            let text = format!("agentengine {command}  ({})\n{}\n{usage}", k.world.name(), k.about);
            self.hit(
                score + usize::from(score >= 100 && world == Some(k.world.name())),
                format!("kits {}", k.name),
                text,
            );
        }
        for &name in crate::COMMANDS.iter().chain(crate::step::NAMES) {
            let Some(text) = help::about(name).or_else(|| {
                help::ALL
                    .lines()
                    .find(|line| line.split_whitespace().next().is_some_and(|word| word.trim_end_matches(',') == name))
            }) else {
                continue;
            };
            let mut body = String::new();
            if let Some(overview) = self.hits.iter().find(|hit| hit.command == format!("describe {name} --all")) {
                body.push_str(overview.text.split("\n\n").nth(1).unwrap_or_default());
                body.push('\n');
            }
            if text.len() > 1100 {
                let mut seen = std::collections::BTreeSet::new();
                let flags: Vec<_> = text
                    .split_whitespace()
                    .map(|s| s.trim_matches(['[', ']', ',', '|', ':']))
                    .filter(|s| s.starts_with("--") && seen.insert(*s))
                    .collect();
                if !flags.is_empty() {
                    body.push_str(&flags.join(" "));
                    body.push('\n');
                }
            }
            body.push_str(text);
            let score = if self.query == name {
                215
            } else if self.terms == ["run", name] {
                211
            } else if self.query.starts_with(&format!("{name} ")) {
                let coverage = self.coverage(text);
                let rest = self.query[name.len()..].trim();
                if let Some(line) = text.lines().find(|l| l.contains(rest)) {
                    let first = text.lines().next().unwrap_or_default();
                    body = if first == line { line.into() } else { format!("{first}\n{line}") };
                }
                let argument = rest.starts_with(['-', '"', '\''])
                    || rest.contains('/')
                    || rest.contains(" --")
                    || name == "state" && !rest.contains(' ')
                    || name == "add" && add_piece;
                if argument && !named_recipe {
                    210
                } else if coverage == 100 && name != "add" {
                    155
                } else {
                    coverage.min(99)
                }
            } else {
                self.coverage(text) / 2
            };
            self.hit(score, format!("help {name}"), body);
        }
        if let Some(text) = crate::names::otherwise(&question) {
            self.hit(125, "help".into(), text.into());
        }
        for file in pages::index(root) {
            let Some(stem) = Path::new(&file).file_stem().and_then(|s| s.to_str()) else { continue };
            let Ok(page) = pages::open(root, &file) else { continue };
            if question == stem.to_lowercase() {
                self.hit(145, format!("ask --page {file} --all"), page);
                continue;
            }
            let mut best = (0, String::new());
            for (_, heading) in pages::headings(&page) {
                let score = self.coverage(heading);
                if score > best.0 {
                    best = (score, pages::slug(heading));
                }
            }
            if best.0 > 0 {
                let path = format!("{file}#{}", best.1);
                if let Ok(section) = pages::open(root, &path) {
                    self.hit(if best.0 == 100 { 115 } else { best.0 / 2 }, format!("ask --page {path} --all"), section);
                }
            }
        }
    }

    fn source(&mut self, root: &Path, game: Option<&Path>, files: &[File], world: Option<&str>) {
        let query = self.query.clone();
        let (owner, part) = brief::split(&query);
        let (path, name) = module(owner);
        let lower = name.to_ascii_lowercase();
        if part.is_none()
            && let Some(code) = super::source_types::function(files, &query)
        {
            let score = if code.starts_with("use agentengine_game::math::") { 205 } else { 167 };
            self.hit(score, format!("describe {query}"), code);
        }
        let topic = super::ALSO.iter().find(|(alias, _)| *alias == lower).map_or(lower.as_str(), |(_, page)| page);
        let page = super::PAGES.iter().find(|(key, _)| *key == topic);
        let text = if let Some((_, file)) = page {
            pages::open(root, file).ok()
        } else if super::TOPICS.iter().any(|(key, ..)| *key == topic) {
            answer(root, files, topic)
        } else if topic == "fonts" {
            fs::read_to_string(root.join("crates/game/src/frame.rs")).ok().map(|src| fonts(&src))
        } else {
            game.and_then(|game| own_files(files, game, owner))
        };
        if let Some(text) = text {
            let body = match part {
                Some(part) => text
                    .lines()
                    .filter(|l| l.to_lowercase().contains(&part.to_lowercase()))
                    .collect::<Vec<_>>()
                    .join("\n"),
                None => text,
            };
            self.hit(
                if name == lower && help::about(topic).is_none() { 185 } else { 135 },
                format!("describe {topic} --all"),
                body,
            );
        }
        if super::RUNNING.contains(&topic) && part.is_none() {
            self.hit(
                185,
                format!("describe {topic}"),
                "The running game knows these. Start it with `agentengine run`.".into(),
            );
        }
        let same = |a: &str, b: &str| a.replace('_', "").eq_ignore_ascii_case(&b.replace('_', ""));
        let types = all(files);
        let prelude = source_types::prelude(files);
        let mut near = Vec::new();
        for one in &types {
            if !one.file.path.ends_with(path) {
                continue;
            }
            let direct = same(one.name, name) || one.component.as_ref().is_some_and(|key| same(key, name));
            let flat = world == Some("flat")
                && name.starts_with(char::is_lowercase)
                && one.name.strip_suffix('2').is_some_and(|base| same(base, name));
            near.push(one.name);
            if !direct && !flat {
                if part.is_none()
                    && one.component.is_some()
                    && one.file.text.contains(&format!("pub {name}:"))
                    && let Some((_, lines)) =
                        super::inside(&one.file.text, one.name).into_iter().find(|(field, _)| field == name)
                {
                    let place = format!("{}{}", one.file.path, one.name);
                    let fits = one.name.ends_with('2') == (world == Some("flat"));
                    let score = match one.name.trim_end_matches('2') {
                        "Body" | "Character" => 180,
                        "Sounds" | "TerrainLook" => 140,
                        _ => 176,
                    };
                    self.hit(score + usize::from(fits), format!("describe {place} {name}"), signature(&place, &lines));
                }
                continue;
            }
            let place = format!("{}{}", one.file.path, one.name);
            let parts = parts_of(files, one);
            let command = format!("describe {place}");
            let preferred = if !one.file.shown.is_empty() { 4 } else { usize::from(prelude.contains(&place)) };
            if let Some(part) = part {
                let mut matches = parts.iter().filter(|(key, _)| same(key, part)).peekable();
                if let Some((key, _)) = matches.peek().copied() {
                    let mut block = vec![format!("impl {} {{", one.name)];
                    let mut text = format!("use {place};");
                    for (_, lines) in matches {
                        block.extend_from_slice(lines);
                        text.push('\n');
                        text.push_str(&declaration(lines));
                    }
                    self.hits.push(Hit {
                        score: 240 + 2 * usize::from(flat) + preferred,
                        command: format!("{command} {key}"),
                        text,
                        prior: brief::part(&block, key).map(|lines| digest(lines.join("\n"))),
                    });
                } else if part.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
                    let known: Vec<_> = parts.iter().map(|(name, _)| name.as_str()).collect();
                    let closest = if part.len() <= 96 { crate::closest::closest(part, &known) } else { String::new() };
                    let related = known
                        .iter()
                        .copied()
                        .filter(|name| name.split('_').any(|s| s == part) || part == "contains" && *name == "has_point")
                        .min_by_key(|name| name.len());
                    let suggestion = if let Some(near) = related {
                        format!("did you mean `{near}`?")
                    } else if closest.starts_with("did you mean") {
                        closest
                    } else {
                        String::new()
                    };
                    self.hit(99, command, format!("{place} has no documented `{part}`. {suggestion}"));
                }
            } else {
                let mut out = format!("use {place};\n");
                if let Some(def) = source_types::definition(&one.file.text, one.name) {
                    let intro = def.lines().map_while(|line| line.strip_prefix("/// ")).collect::<Vec<_>>().join(" ");
                    out.push_str(&brief::clip(&plain(&intro), 230));
                    out.push('\n');
                }
                for group in parts.chunks(8) {
                    let names: Vec<_> = group.iter().map(|(key, _)| key.as_str()).collect();
                    out.push_str(&names.join(", "));
                    out.push('\n');
                }
                for (_, lines) in parts.iter().take(6) {
                    let code =
                        lines.iter().map(|l| l.trim()).filter(|l| !l.starts_with("///")).collect::<Vec<_>>().join(" ");
                    if !code.is_empty() {
                        out.push_str(&code);
                        if parts.len() <= 8
                            && let Some(note) = lines.first().and_then(|line| line.trim().strip_prefix("/// "))
                        {
                            out.push_str("  // ");
                            out.push_str(&brief::clip(note, 100));
                        }
                        out.push('\n');
                    }
                }
                let score = if name == one.name {
                    220
                } else if one.file.path.ends_with("motion::") {
                    120
                } else {
                    182 + 2 * usize::from(flat)
                };
                self.hit(score + preferred, command, out);
            }
        }
        if part.is_none() && !self.hits.iter().any(|hit| hit.score >= 200) {
            // Only read impls in files that contain the requested method.
            let needle = format!("fn {name}");
            for file in files.iter().filter(|f| !name.is_empty() && f.text.contains(&needle)) {
                let defined = super::types(&file.text);
                for one in types.iter().filter(|one| {
                    one.file.path == file.path
                        && super::names(&file.text, one.name)
                        && (std::ptr::eq(one.file, file) || !defined.iter().any(|(name, _)| *name == one.name))
                }) {
                    for (_, lines) in super::functions(&file.text, one.name) {
                        for (key, lines) in
                            super::source::parts(lines.into_iter()).into_iter().filter(|(key, _)| key == name)
                        {
                            let place = format!("{}{}", file.path, one.name);
                            self.hit(166, format!("describe {place} {key}"), signature(&place, &lines));
                        }
                    }
                }
            }
        }
        if name.len() > 96 || name.is_empty() {
            return;
        }
        if self.hits.is_empty()
            && let Some((distance, near)) = crate::closest::nearest(name, &near)
        {
            let score = if part.is_none() && distance <= 1 + name.len() / 5 { 95 } else { 1 };
            self.hit(score, format!("describe {near}"), format!("Closest spelling to `{name}`: `{near}`."));
        }
    }
}

fn example<'a>(recipes: &'a [recipe::Recipe], command: &str, world: Option<&str>) -> Option<&'a str> {
    let (_, rest) = command.split_once(' ')?;
    let (place, method) = rest.split_once(' ')?;
    let (_, kind) = module(place);
    let receiver = match kind {
        "Controls" => "input".into(),
        "World" => "self.world".into(),
        _ => kind.to_lowercase(),
    };
    let world =
        if place.contains("::physics::") { Some(if kind.ends_with('2') { "flat" } else { "space" }) } else { world };
    let call = format!("{receiver}.{method}(");
    let matches =
        |line: &&str| line.contains(&call) && line.ends_with(';') && !line.starts_with("//") && line.len() < 110;
    recipes
        .iter()
        .filter(|r| world.is_none() || r.world.is_empty() || Some(r.world.as_str()) == world)
        .flat_map(|r| r.text.split("```").skip(1).step_by(2))
        .filter(|block| block.starts_with("rust"))
        .flat_map(|block| block.lines().map(str::trim))
        .filter(matches)
        .min_by_key(|l| l.len())
}

fn signature(place: &str, lines: &[String]) -> String {
    format!("use {place};\n{}", declaration(lines))
}

fn declaration(lines: &[String]) -> String {
    let (docs, code): (Vec<_>, Vec<_>) = lines.iter().map(|line| line.trim()).partition(|l| l.starts_with("///"));
    format!("{}\n{}", code.join(" "), plain(&docs.join("\n")))
}

fn digest(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn session() -> Option<String> {
    ["AGENTENGINE_SESSION", "CODEX_THREAD_ID", "CLAUDE_CODE_SESSION_ID"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|id| !id.is_empty()))
}

pub(crate) fn remember(game: &Path, text: &str) {
    if let Some(session) = session() {
        seen(game, &session, text, None);
    }
}

/// A bounded history of answer digests. Only a known caller in a game can leave a pointer.
fn seen(game: &Path, session: &str, text: &str, prior: Option<u64>) -> Option<bool> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let dir = game.join(".x/ask");
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join("read");
    let lock = fs::File::options().create(true).truncate(false).write(true).open(dir.join("lock")).ok()?;
    lock.try_lock().ok()?;
    let mut records = VecDeque::new();
    let id = digest((session, digest(text)));
    let other = prior.map(|key| digest((session, key)));
    let mut found = false;
    for line in fs::read_to_string(&path).unwrap_or_default().lines() {
        let Some((when, key)) = line.split_once(' ') else { continue };
        if let (Ok(when), Ok(key)) = (when.parse::<u64>(), key.parse::<u64>())
            && now.saturating_sub(when) < 43200
        {
            found |= key == id || Some(key) == other;
            if key != id {
                records.push_back(line.to_owned());
            }
        }
    }
    records.push_back(format!("{now} {id}"));
    while records.len() > 256 {
        records.pop_front();
    }
    let next = dir.join("next");
    fs::write(&next, records.make_contiguous().join("\n")).ok()?;
    fs::rename(next, path).ok()?;
    Some(found)
}

/// Long recipes span several files. Keep their introduction and examples of complete lines, not a cut-off block.
fn excerpt(text: &str) -> String {
    let Some((intro, blocks)) = text.split_once("```") else { return text.to_owned() };
    let mut out = intro.trim().to_owned();
    out.push_str("\nSelected lines from the example:");
    for block in blocks.split("```").step_by(2).take(3) {
        let mut lines = block.lines();
        let rust = lines.next().is_some_and(|kind| kind.starts_with("rust"));
        let mut count = 0;
        while let Some(line) = lines.next() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") || line.starts_with("#[") {
                continue;
            }
            let mut snippet = line.to_owned();
            if rust {
                if line.starts_with("pub enum ") || line.starts_with("pub struct ") {
                    if line.ends_with('{') {
                        for item in lines.by_ref().map(str::trim) {
                            if !item.starts_with("//") && !item.starts_with('#') {
                                snippet.push(' ');
                                snippet.push_str(item);
                            }
                            if item == "}" {
                                break;
                            }
                        }
                    }
                } else if line.ends_with('=') {
                    if let Some(body) = lines.next() {
                        snippet.push(' ');
                        snippet.push_str(body.trim());
                    }
                } else if !(line.ends_with(';') && !line.starts_with('}')
                    || line.starts_with("pub ") && line.ends_with(','))
                {
                    continue;
                }
            }
            if snippet.len() > 220 {
                continue;
            }
            out.push('\n');
            out.push_str(&snippet);
            count += 1;
            if count >= 14 {
                break;
            }
        }
    }
    out
}

fn render(hits: &[Hit], limit: usize, lines: usize) -> String {
    let best = &hits[0];
    let mut out = if best.score < 100 { "No direct answer. Closest: ".to_owned() } else { String::new() };
    out.push_str(&format!("agentengine {}", best.command));
    if out.len() >= limit {
        return "Use more bytes for the full command.".into();
    }
    if lines <= 1 {
        return out;
    }
    if lines == usize::MAX && limit == usize::MAX {
        return format!("{out}\n{}", best.text);
    }
    if best.score >= 95 || best.command.starts_with("recipes ") {
        let body = if best.command.starts_with("ask --page ") && best.text.len() + out.len() >= limit {
            let headings = pages::headings(&best.text)
                .filter(|(n, _)| *n == 2)
                .map(|(_, s)| format!("#{}", pages::slug(s)))
                .take(8)
                .collect::<Vec<_>>();
            if headings.is_empty() {
                best.text.clone()
            } else {
                format!("Sections: {}\n{}", headings.join(", "), best.text)
            }
        } else if best.command.starts_with("recipes ") && best.text.len() + out.len() >= limit {
            excerpt(&best.text)
        } else {
            best.text.clone()
        };
        for line in body.trim().lines().filter(|line| !line.trim().is_empty() && !line.starts_with("```")) {
            if out.len() + line.len() + 6 >= limit || out.lines().count() + 1 >= lines {
                if out.len() + 5 < limit {
                    out.push_str("\n...");
                }
                break;
            }
            out.push('\n');
            out.push_str(line);
        }
    }
    for hit in hits.iter().skip(1).take(2) {
        if hit.score < 100 && best.score >= 100 {
            break;
        }
        let more = format!("\nAlso: agentengine {}", hit.command);
        if out.len() + more.len() >= limit || out.lines().count() >= lines {
            break;
        }
        out.push_str(&more);
    }
    out
}

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let bytes = args.number::<usize>("--bytes")?;
    let page = args.text("--page")?;
    let query = args.left().into_iter().map(|w| w.text).collect::<Vec<_>>().join(" ");
    let all = context.most == usize::MAX;
    let limit = bytes.unwrap_or(if all { usize::MAX } else { LIMIT });
    if limit < 128 {
        return Err(args.wrong("give --bytes at least 128".into()));
    }
    if page.is_some() != query.trim().is_empty() {
        return Err(args.wrong("give either words or --page FILE.md".into()));
    }
    let (engine, game) = engine::find(context)?;
    let root = &engine.folder;
    let game = game.ok().map(|g| g.root);
    let mut search = Search::new(query.trim().trim_end_matches('?'));
    if let Some(page) = page {
        let text = pages::open(root, &page)?;
        search.hit(250, format!("ask --page {page} --all"), text);
    } else {
        let world = game
            .as_ref()
            .and_then(|g| fs::read_to_string(g.join("src/state.rs")).ok())
            .and_then(|src| recipes::world(&src));
        let files = super::files(root, game.as_deref());
        search.source(root, game.as_deref(), &files, world);
        search.guides(root, world);
        search.hits.sort_by_key(|hit| std::cmp::Reverse(hit.score));
        let mut seen = std::collections::BTreeSet::new();
        search.hits.retain(|hit| seen.insert(hit.command.clone()));
    }
    let hits = &search.hits;
    let Some(best) = hits.first() else {
        context.answer(
            vec!["No direct answer. Try `agentengine help` or `agentengine recipes`.".into()],
            &json!({"found":false}),
            "",
        );
        return Ok(());
    };
    if context.json {
        context.say(
            &json!({"found":best.score>=100,"command":best.command,"text":best.text,
            "also":hits.iter().skip(1).take(2).map(|h|&h.command).collect::<Vec<_>>()})
            .to_string(),
        );
        return Ok(());
    }
    let text = render(hits, limit, context.most);
    let memory = context.answers.as_mut();
    let again = if memory.is_some() { "all: true" } else { "--all" };
    let repeat = if all || best.score < 100 || context.most < 2 {
        false
    } else if let Some(memory) = memory {
        let id = digest((&game, &text));
        memory.retain(|(when, _)| when.elapsed().as_secs() < 43200);
        let read = memory.iter().any(|(_, key)| *key == id);
        if !read {
            memory.push_back((Instant::now(), id));
        }
        if memory.len() > 256 {
            memory.pop_front();
        }
        read
    } else {
        game.as_ref().zip(session()).is_some_and(|(game, id)| seen(game, &id, &text, best.prior) == Some(true))
    };
    let pointer = format!("Already shown. agentengine {} (repeat ask with {again})", best.command);
    if repeat && pointer.len() < text.len() {
        context.say(&pointer)
    } else {
        context.say(&text)
    }
    Ok(())
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
