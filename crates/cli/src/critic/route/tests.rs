use super::*;

mod maps;

#[test]
fn the_documented_walk_plays_in_order() {
    let guide = include_str!("../../../../../docs/Routes.md");
    let text = guide.split_once("```toml\n").unwrap().1.split_once("```").unwrap().0;
    let route = Route::parse(text, Path::new(".")).unwrap();
    assert_eq!(route.views.iter().map(|v| v.frames).sum::<u32>(), 9);
    assert_eq!(route.views[1].every, 2);
    assert_eq!(route.views[2].pan, Some([0.04, 0., 0.]));
    let crossing = guide.split_once("## Check streaming on a map").unwrap().1;
    let crossing = crossing.split_once("```toml\n").unwrap().1.split_once("```").unwrap().0;
    let route = Route::parse(crossing, Path::new(".")).unwrap();
    assert_eq!(route.views[0].every, 1);
    assert_eq!(route.views[0].sight(0), route.views[0].sight(1));
    let mirror = guide.rsplit_once("```toml\n").unwrap().1.split_once("```").unwrap().0;
    let route = Route::parse(mirror, Path::new(".")).unwrap();
    assert_eq!(route.views[1].min_contrast, Some(100.));
}

#[test]
fn a_route_loads_the_game_camera_and_a_frozen_pan() {
    let route = Route::parse(
        r#"
seed = 9
size = [320,180]
[[view]]
name = "first"
play = "press a; step 8"
expect = ["count == 1"]
[[view]]
name = "pan"
eye = [0,1,4]
target = [0,1,0]
pan = [0.1,0,0]
frames = 5
fine = 4
max_crawl = 8
"#,
        Path::new("."),
    )
    .unwrap();
    assert_eq!(route.seed, 9);
    assert_eq!(route.views[0].sight(0), "game");
    assert_eq!(route.views[1].sight(4)["eye"], json!([0.1, 1., 4.]));
    assert_eq!(route.views[1].sight(4)["target"], json!([0.1, 1., 0.]));
}

fn tiny(options: &str) -> Result<View> {
    let text = format!("size=[4,1]\n[[view]]\nname='control'\n{options}\n");
    Ok(Route::parse(&text, Path::new("."))?.views.remove(0))
}

#[test]
fn refuse_bad_inputs_even_in_a_branch_that_wont_run() {
    for bad in [
        "frames=2",
        "frames=0",
        "fine=65",
        "mask=[[0,0,0,1]]",
        "crop=[1,0,4,1]",
        "crop=[4294967295,0,2,1]",
        "eye=[0,1]",
        "max_crawl=1",
        "min_contrast=inf",
        "play='if won { save a }'",
        "play='call shot file=x.png'",
        "play='repeat 1 { resume }'",
        "expect=['won; set score 2']",
        "play='start --player old; step 3'",
        "[[view]]\nname='control'",
    ] {
        assert!(tiny(bad).is_err(), "{bad}");
    }
    assert!(tiny("subjcts=['post']").err().unwrap().fix.contains("subjects"));
}

#[test]
fn scripts_are_scoped_to_the_game_and_cannot_choose_the_output() {
    let temp = tempfile::tempdir().unwrap();
    let game = temp.path().join("game");
    fs::create_dir(&game).unwrap();
    fs::write(temp.path().join("other.play"), "step 1").unwrap();
    fs::write(game.join("path.play"), "start --seed 5 --scene woods; step 7; shot old.png; quit").unwrap();
    let read = |file: &str| Route::parse(&format!("[[view]]\nname='out'\nplay='{file}'"), &game);
    assert!(read("../other.play").is_err());
    let route = read("path.play").unwrap();
    assert_eq!(route.seed, 5);
    assert_eq!(route.scene.as_deref(), Some("woods"));
    assert_eq!(route.views[0].steps.len(), 1);
    assert_eq!(route.views[0].steps[0].text, "step 7");
    let folder = game.join("evidence");
    output(&game, Some(folder.clone())).unwrap();
    assert!(output(&game, Some(folder.clone())).is_err());
    fs::write(folder.join("manifest.jsonl"), r#"{"version":1,"image":"../other.png","state":"e"}"#).unwrap();
    assert!(check::baseline(&folder, 1).is_err());
}

fn gray(row: [u8; 4]) -> Picture {
    Picture { width: 4, height: 1, pixels: row.into_iter().flat_map(|n| [n; 3]).collect() }
}

#[test]
fn a_lost_reflection_breaks_a_declared_limit_and_dark_or_moving_regions_do_not() {
    let view = tiny("mask=[[3,0,1,1]]\nmin_contrast=60").unwrap();
    let reflected = gray([4, 128, 4, 0]);
    let moving = gray([4, 128, 4, 255]);
    let lost = gray([4, 4, 4, 255]);
    let report = |img: &Picture| measure::measure(&view, img, None, Some(&reflected), None, &mut Vec::new()).unwrap();
    let check = |view: &View, metrics: Value| {
        let mut checks = Vec::new();
        judge(view, &json!({"metrics":metrics}), &mut checks);
        checks
    };
    assert_eq!(report(&moving)["difference"], 0.);
    assert_eq!(check(&view, report(&moving))[0]["status"], "pass");
    assert_eq!(check(&view, report(&lost))[0]["status"], "fail");
    assert!(check(&tiny("").unwrap(), report(&lost)).is_empty());
    assert_eq!(measure::crop(&lost, [2, 0, 2, 1]).pixels, [4, 4, 4, 255, 255, 255]);
}

#[test]
fn shimmer_is_change_of_signed_error_not_motion_or_just_blur() {
    let view = tiny("frames=3\neye=[0,1,4]\ntarget=[0,1,0]\npan=[1,0,0]\nfine=4\nmax_crawl=12").unwrap();
    let mut previous = Vec::new();
    let mut next =
        |img: &Picture, fine: &Picture| measure::measure(&view, img, Some(fine), None, None, &mut previous).unwrap();
    let reference = gray([25, 175, 25, 175]);
    let shifted = gray([175, 25, 175, 25]);
    assert!(next(&reference, &reference)["crawl"].is_null());
    assert_eq!(next(&shifted, &shifted)["crawl"], 0.);
    let _ = next(&gray([0, 200, 0, 200]), &reference);
    let flicker = next(&gray([50, 150, 50, 150]), &reference);
    assert_eq!(flicker["crawl"], 50.);
    let mut checks = Vec::new();
    judge(&view, &json!({"frame":1,"metrics":flicker}), &mut checks);
    assert_eq!(checks[0]["status"], "fail");
    let blur = next(&gray([100; 4]), &reference);
    assert_eq!(blur["gradient_ratio"], 0.);
    assert_eq!(blur["error"], 75.);
}

#[test]
fn test_the_objective_and_contacts_without_granting_unknowns_a_pass() {
    let view = tiny("visible=['goal']\nsupport=['prop']").unwrap();
    let statuses = |subjects: Value| {
        let mut checks = Vec::new();
        judge(&view, &json!({"subjects":subjects}), &mut checks);
        checks.into_iter().map(|c| c["status"].clone()).collect::<Vec<_>>()
    };
    let result = |seen: u32, gaps: Value| statuses(json!({"goal":{"grid":{"visible":seen}},"prop":{"gaps_m":gaps}}));
    assert_eq!(result(0, json!([0.2, 0.3])), ["fail", "fail"]);
    assert_eq!(result(20, json!([0.0, 0.2])), ["pass", "pass"]);
    assert_eq!(result(20, json!([null, 0.2])), ["pass", "unknown"]);
    assert_eq!(statuses(json!({})), ["unknown", "unknown"]);
}

#[test]
fn require_matching_input_camera_and_exposure_before_differencing() {
    let first = json!({"camera":[0,1,2],"tick":8,"seed":4,"input":"walk","light":{"exposure":0.0},"state":"123"});
    for key in ["camera", "tick", "input", "seed", "size", "mask", "crop"] {
        let mut row = first.clone();
        row[key] = json!(88);
        for art in [false, true] {
            assert!(!check::compare(&first, &mut row, &mut Vec::new(), art), "{key}");
        }
    }
    let mut row = first.clone();
    row["light"]["exposure"] = Value::Null;
    let mut checks = Vec::new();
    assert!(!check::compare(&first, &mut row, &mut checks, false));
    assert_eq!(checks[1]["status"], "unknown");
    row = first.clone();
    row["light"]["auto_exposure"] = true.into();
    for (old, now) in [(&first, &row), (&row, &first), (&row, &row)] {
        let mut checks = Vec::new();
        assert!(!check::compare(old, &mut now.clone(), &mut checks, true));
        assert!(checks[1]["detail"]["fix"].as_str().unwrap().contains("sky.auto_exposure = false"));
    }
    row = first.clone();
    row["state"] = json!("456");
    row["variant"] = json!("candidate");
    let mut checks = Vec::new();
    assert!(check::compare(&first, &mut row, &mut checks, false));
    assert_eq!(checks[2]["status"], "fail");
}

#[test]
fn art_comparison_needs_both_a_route_and_an_earlier_capture() {
    let root = tempfile::tempdir().unwrap();
    let mut context = Context::new(root.path().into(), None, std::time::Duration::from_secs(1));
    for words in ["--compare-art", "--look --compare-art", "--against old --compare-art", "--route path --compare-art"]
    {
        let args = Args::new("critic", words.split_whitespace().map(crate::words::Word::from).collect());
        let problem = super::super::run(&mut context, args).unwrap_err();
        assert!(problem.kind == Kind::Usage && problem.cause.contains("--compare-art"), "{words}");
    }
}

#[test]
fn changes_to_art_leave_the_other_requirements_in_force() {
    let old = json!({"camera":[0,1,2],"light":{"exposure":1.},"state":"abc",
        "checks":[{"what":"expect won"},{"what":"matched view"},{"what":"same state"},{"what":"contrast >= 12"}]});
    let mut row = old.clone();
    row["state"] = json!("def");
    for exposure in [json!(0.), Value::Null] {
        let mut checks = Vec::new();
        row["light"]["exposure"] = exposure;
        assert!(!check::compare(&old, &mut row, &mut checks, true));
        assert_ne!(checks[1]["status"], "pass");
    }
    row["light"] = old["light"].clone();
    let mut checks = vec![check("expect won", Some(false), Value::Null)];
    assert!(check::compare(&old, &mut row, &mut checks, true));
    assert_eq!(row["baseline"]["state"], "abc");
    assert_eq!(row["baseline"]["state_changed"], true);
    assert!(checks.iter().all(|c| c["what"] != "same state"));
    checks.push(check("contrast >= 12", Some(true), Value::Null));
    let mut weaker = checks.clone();
    weaker.last_mut().unwrap()["what"] = json!("contrast >= 1");
    check::expectations(&old, &mut weaker);
    assert_eq!(weaker.last().unwrap()["status"], "fail");
    check::expectations(&old, &mut checks);
    assert_eq!(checks.last().unwrap()["status"], "pass");
    assert_eq!(checks[0]["status"], "fail");
}

#[test]
fn art_changes_are_visible_in_the_summary_and_both_hashes_reach_the_report() {
    let root = tempfile::tempdir().unwrap();
    let mut context = Context::new(root.path().into(), None, std::time::Duration::from_secs(1));
    context.collect();
    let review = Review { against: Some(root.path().into()), compare_art: true, strict: true };
    let mut frames = Vec::new();
    for (i, state) in ["abc", "def"].iter().enumerate() {
        let old = json!({"name":"pool","frame":i,"camera":[0,1,2],"light":{"exposure":1.},"state":"abc","checks":[]});
        let mut frame = old.clone();
        frame["state"] = json!(state);
        let mut checks = Vec::new();
        assert!(check::compare(&old, &mut frame, &mut checks, review.compare_art));
        check::expectations(&old, &mut checks);
        frame["checks"] = json!(checks);
        frames.push(frame);
        gray([1, 2, 3, 4]).write(&root.path().join(picture(i))).unwrap();
    }
    report::write(&mut context, root.path(), &review, frames, 0., Instant::now()).unwrap();
    let said = context.take();
    assert!(said.contains("1 state change") && said.contains("Gameplay equivalence remains unknown"));
    let report: Value = serde_json::from_slice(&fs::read(root.path().join("report.json")).unwrap()).unwrap();
    assert_eq!(report["compare_art"], true);
    assert_eq!(report["state_changes"], 1);
    assert_eq!(report["gameplay"], "unknown");
    assert_eq!(report["frames"][1]["state"], "def");
    assert_eq!(report["frames"][1]["baseline"]["state"], "abc");
    assert!(report["capture"].get("map").is_none());
}
