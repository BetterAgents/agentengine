//! Read links relative to the engine, even when the caller is in a game.
use super::{Path, Problem, Result, follow, fs, read};

pub(super) fn open(engine: &Path, name: &str) -> Result<String> {
    let (file, section) = name.split_once('#').unwrap_or((name, ""));
    let root = engine.canonicalize().map_err(|e| Problem::file(engine, &e))?;
    let path = root.join(file);
    let path = path.canonicalize().map_err(|e| {
        let known = index(engine);
        let names: Vec<_> = known.iter().map(String::as_str).collect();
        let near = (file.len() <= 200)
            .then(|| crate::closest::nearest(file, &names))
            .flatten()
            .map_or("docs/Interface.md", |(_, n)| n);
        Problem::file(&path, &e).fix(format!("try `agentengine ask --page {near}`"))
    })?;
    if !path.starts_with(&root) || !path.extension().is_some_and(|e| e == "md") || !path.is_file() {
        return Err(Problem::usage("a page must be a Markdown file inside the engine")
            .fix("try `agentengine ask --page docs/Interface.md`"));
    }
    let from = path.strip_prefix(root).unwrap_or(&path).parent().unwrap_or(Path::new(""));
    let page = read(&path)?;
    let page = if section.is_empty() {
        page.as_str()
    } else {
        let mut headings = headings(&page);
        let Some((level, head)) = headings.find(|(_, head)| slug(head) == section) else {
            return Err(Problem::no(format!("no section `{section}` in {file}"))
                .fix(format!("`agentengine ask --page {file}` lists its sections")));
        };
        // Match the actual heading slice. The same words may occur earlier in a code sample.
        let offset = |line: &str| line.as_ptr().addr() - page.as_ptr().addr();
        let start = offset(head);
        let end = headings.find(|(depth, _)| *depth <= level).map_or(page.len(), |(_, next)| offset(next));
        &page[start..end]
    };
    Ok(page.lines().map(|line| follow(engine, from, line)).collect::<Vec<_>>().join("\n"))
}

pub(super) fn slug(s: &str) -> String {
    s.trim_start_matches('#')
        .trim()
        .to_lowercase()
        .replace(' ', "-")
        .replace(|c: char| !c.is_alphanumeric() && !"-_".contains(c), "")
}

pub(super) fn headings(page: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut code = false;
    page.lines().filter_map(move |line| {
        if line.starts_with("```") {
            code = !code;
        }
        let rest = line.trim_start_matches('#');
        let depth = line.len() - rest.len();
        (!code && depth > 0 && rest.starts_with(' ')).then_some((depth, line))
    })
}

/// The manuals and the pages of each crate. Recipes have their own index.
pub(super) fn index(engine: &Path) -> Vec<String> {
    let mut folders = vec![engine.join("docs")];
    folders.extend(fs::read_dir(engine.join("crates")).into_iter().flatten().flatten().map(|e| e.path()));
    let mut pages = Vec::new();
    for folder in folders {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let file = entry.path();
            if file.extension().is_some_and(|e| e == "md")
                && let Ok(name) = file.strip_prefix(engine)
            {
                pages.push(name.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    pages.sort();
    pages
}
