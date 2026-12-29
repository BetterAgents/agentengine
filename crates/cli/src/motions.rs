//! Let the game open its own library and write the search tables beside their sources.
use crate::args::Args;
use crate::problem::{Kind, Problem, Result};
use crate::{Context, calls, compile, suite};
use serde_json::Value;

pub fn run(context: &mut Context, words: &[String]) -> Result<()> {
    let mut args = Args::new("motions", words.iter().map(|s| s.as_str().into()).collect());
    let target = compile::target(&mut args)?;
    let name = args.maybe()?.map_or_else(|| "*".to_owned(), |word| word.text);
    if name.is_empty() || name.starts_with('-') || args.next().is_some() {
        return Err(Problem::usage("expected one motion set or none")
            .fix("use `agentengine motions walks` or `agentengine motions` for all sets"));
    }
    let built = compile::build(context, &target)?;
    context.is_built();
    calls::tell(|| "the game is cooking motions".into());
    let (status, out, errors) = suite::program(context, &built, &["--cook-motions", &name], "the game")?;
    let answer = suite::said(&out).unwrap_or_default();
    if let Some(fault) = answer["fault"].as_str() {
        return Err(Problem::no(fault));
    }
    if !status.success() {
        let reason = if errors.trim().is_empty() { out.trim() } else { errors.trim() };
        if status.code() == Some(2) && reason.contains("there is no argument `--cook-motions`") {
            return Err(Problem::no("the game does not know `--cook-motions`")
                .fix("build the game with a version of agentengine-game that supports `motions`"));
        }
        if status.code() == Some(1) && !reason.is_empty() {
            return Err(Problem::no(reason));
        }
        return Err(suite::ended(status, reason));
    }
    context.answer(lines(&answer)?, &answer, "use `--all` for the complete reports");
    Ok(())
}

fn lines(answer: &Value) -> Result<Vec<String>> {
    let bad = || {
        Problem::new(Kind::Lost, "the game gave no valid motion report after `--cook-motions`")
            .fix("print a JSON object with a sets list containing name, file, bytes and report for each set")
    };
    let sets = answer["sets"].as_array().filter(|sets| !sets.is_empty()).ok_or_else(bad)?;
    let mut lines = Vec::new();
    for set in sets {
        let name = set["name"].as_str().ok_or_else(bad)?;
        let file = set["file"].as_str().ok_or_else(bad)?;
        let bytes = set["bytes"].as_u64().ok_or_else(bad)?;
        let report = set["report"].as_str().ok_or_else(bad)?;
        lines.push(format!("cooked {name} in {file} ({bytes} bytes)"));
        lines.extend(report.lines().map(str::to_owned));
    }
    Ok(lines)
}

#[test]
fn each_set_keeps_its_own_report() {
    use serde_json::json;
    let entry = json!({"name":"walks", "file":"motions/walks.motion", "bytes":2134, "report":"ahead\nback"});
    let both = json!({"sets":[entry,entry]});
    let text = lines(&both).unwrap();
    assert_eq!(text[0], "cooked walks in motions/walks.motion (2134 bytes)");
    assert_eq!(text[1..3], ["ahead", "back"]);
    assert_eq!(text[..3], text[3..]);
    for bad in [json!({}), json!({"sets":[]}), json!({"sets":[entry,{}]})] {
        assert_eq!(lines(&bad).unwrap_err().kind, Kind::Lost);
    }
}
