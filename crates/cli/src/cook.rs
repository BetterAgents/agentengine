//! `cook --far`: build the cache where the game will read it.
use crate::args::Args;
use crate::compile::{self, many};
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::{calls, suite};

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let target = compile::target(args)?;
    let options = args.left();
    if let Some(word) = options.iter().find(|word| word.quoted || word.text != "--far") {
        return Err(args.wrong(format!("unexpected `{}` in `cook --far`", word.text)));
    }
    if options.len() != 1 {
        return Err(Problem::usage("`cook` needs `--far` exactly once").fix("use `agentengine cook --far`"));
    }
    let built = compile::build(context, &target)?;
    context.is_built();
    calls::tell(|| "the game is cooking distant geometry".into());
    let (status, out, errors) = suite::program(context, &built, &["--cook-far"], "the game")?;
    let answer = suite::said(&out).unwrap_or_default();
    if let Some(fault) = answer["fault"].as_str() {
        return Err(Problem::no(fault));
    }
    if !status.success() {
        let reason = if errors.trim().is_empty() { out.trim() } else { errors.trim() };
        if status.code() == Some(2) && reason.contains("there is no argument `--cook-far`") {
            return Err(Problem::no("the game does not know `--cook-far`")
                .fix("build the game with a version of agentengine-game that supports `cook --far`"));
        }
        if status.code() == Some(1) && !reason.is_empty() {
            return Err(Problem::no(reason));
        }
        return Err(suite::ended(status, reason));
    }
    let count = |key: &str| {
        answer[key].as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| {
            Problem::new(Kind::Lost, format!("the game gave no valid count for `{key}` after `--cook-far`"))
                .fix("print one JSON object with nonnegative integers for maps, cells, groups and bytes")
        })
    };
    let text = format!(
        "cooked {}, {}, {}, {}",
        many(count("maps")?, "map"),
        many(count("cells")?, "cell"),
        many(count("groups")?, "group"),
        many(count("bytes")?, "byte")
    );
    context.answer(vec![text], &answer, "");
    Ok(())
}
