use super::*;

fn frame(tick: u64, cell: &str, resident: u64, cached: u64) -> Value {
    json!({"tick":tick, "image":picture(tick as usize - 1), "frame":tick-1, "name":"walk",
        "map":{"name":"field","files":"abc","live":[cell],"pending":false,"waits":[],"stale":[],
            "coverage":{"checked":1,"holes":[]}},
        "camera":{"position":[0,1,2]}, "light":{"exposure":1.},
        "drawn":{"stream":{"pending":0,"coverage":{(cell):16},
            "total":{"resident":resident},"cached":{"resident":cached}}}})
}

fn capture(walk: &mut map::Walk, mut row: Value, image: Picture) -> Value {
    let view = tiny("crop=[1,0,3,1]\nmask=[[3,0,1,1]]").unwrap();
    row["crop"] = json!(view.crop);
    row["mask"] = json!(view.mask);
    let baseline = gray([0; 4]);
    row["metrics"] =
        measure::measure(&view, &image, None, Some(&baseline), walk.transition(&row), &mut Vec::new()).unwrap();
    let mut checks = Vec::new();
    walk.record(&mut row, image, &mut checks);
    row["checks"] = json!(checks);
    row
}

fn finding<'a>(row: &'a Value, name: &str) -> &'a Value {
    row["checks"].as_array().unwrap().iter().find(|c| c["what"] == name).unwrap_or(&Value::Null)
}

#[test]
fn cell_waits_belong_to_one_tick_and_a_retained_warning_is_reported_once() {
    let mut walk = map::Walk::default();
    let mut row = frame(5, "0_0", 12, 0);
    row["map"]["waits"] = json!([
        {"tick":2,"cell":"1_0","wait_ms":10.,"prepare_ms":25.2,"lead_ticks":12},
        {"tick":2,"cell":"0_0","wait_ms":7.,"prepare_ms":30.7,"lead_ticks":14},
        {"tick":3,"cell":"2_0","wait_ms":8.}
    ]);
    row["map"]["stale"] = json!([{"tick":4,"text":"previous distant scenery"}]);
    row["map"]["coverage"]["holes"] = json!([{"cell":"-1_0","group":"far/block_-1_0","near":0,"far":8,"block":4}]);
    let first = capture(&mut walk, row.clone(), gray([0; 4]));
    let waits = finding(&first, "map cell waits");
    assert_eq!(waits["status"], "fail");
    assert_eq!(waits["detail"]["wait_ms"], 17.);
    assert_eq!(waits["detail"]["tick"], 2);
    assert_eq!(waits["detail"]["cells"], json!(["1_0", "0_0"]));
    let fix = waits["detail"]["fix"].as_str().unwrap();
    assert!(fix.contains("1_0 (10.00 ms blocked, 25.20 ms preparing cell data, 12 ticks available)"));
    assert!(fix.contains("0_0 (7.00 ms blocked, 30.70 ms preparing cell data, 14 ticks available)"));
    assert!(!fix.contains("2_0"));
    assert!(fix.contains("Increase ahead") && fix.contains("coarser") && fix.contains("fewer objects"));
    assert_eq!(finding(&first, "map distant scenery")["status"], "fail");
    assert_eq!(finding(&first, "map cell coverage")["status"], "fail");
    assert_eq!(finding(&first, "map cell coverage")["detail"]["cell"], "-1_0");
    row["map"]["coverage"]["holes"] = json!([]);
    let repeated = capture(&mut walk, row.clone(), gray([0; 4]));
    assert_eq!(repeated["map"]["waits"], json!([]));
    assert_eq!(repeated["map"]["stale"], json!([]));
    assert!(repeated["checks"].as_array().unwrap().iter().all(|c| c["status"] == "pass"));
    row["tick"] = json!(7);
    row["map"]["files"] = json!("edited");
    row["map"]["waits"] = json!([{"tick":6,"cell":"0_0","wait_ms":12.},{"tick":7,"cell":"1_0","wait_ms":13.}]);
    let short = capture(&mut walk, row, gray([0; 4]));
    assert_eq!(short["map"]["stale"], json!([]));
    assert_eq!(finding(&short, "map cell waits")["status"], "pass");
    assert_eq!(finding(&short, "map cell waits")["detail"]["wait_ms"], 13.);
}

#[test]
fn a_jump_needs_changed_streaming_and_comparable_pictures() {
    let pair = |second, pixels| {
        let mut walk = map::Walk::default();
        capture(&mut walk, frame(1, "0_0", 12, 0), gray([0, 60, 60, 0]));
        capture(&mut walk, second, gray(pixels))
    };
    let mut change = frame(2, "0_0", 12, 0);
    change["drawn"]["stream"]["coverage"] = json!({"0_0":4,"far/cell_0_0":12});
    let jump = pair(change.clone(), [0, 100, 20, 0]);
    assert_eq!(jump["metrics"]["jump"], 40.);
    assert_eq!(jump["metrics"]["difference"], 60.);
    let issue = finding(&jump, "map picture jump");
    assert_eq!(issue["status"], "fail");
    assert_eq!(issue["detail"]["changed"], json!(["0_0", "far/cell_0_0"]));
    assert_eq!(issue["detail"]["before"], "0001.png");
    let masked = pair(change.clone(), [255, 60, 60, 255]);
    assert_eq!(masked["metrics"]["jump"], 0.);
    assert_eq!(finding(&masked, "map picture jump")["status"], "pass");
    let mut moved = change.clone();
    moved["camera"]["position"][2] = json!(2.1);
    let mut metered = change.clone();
    metered["light"]["auto_exposure"] = json!(true);
    let mut edited = change.clone();
    edited["map"]["files"] = json!("def");
    let mut gap = change;
    gap["tick"] = json!(4);
    let mut churn = frame(2, "0_0", 80, 0);
    churn["drawn"]["stream"]["lists"] = json!(14);
    for skip in [moved, metered, edited, gap, churn, json!({"tick":2})] {
        let row = pair(skip, [255; 4]);
        assert!(row["metrics"].get("jump").is_none());
        assert!(finding(&row, "map picture jump").is_null());
        assert!(finding(&row, "map memory after return").is_null());
    }
    let mut checks = Vec::new();
    check::expectations(&jump, &mut checks);
    assert_eq!(checks[0]["status"], "pass");
}

#[test]
fn changing_view_on_a_return_keeps_the_first_view_as_the_memory_reference() {
    let mut walk = map::Walk::default();
    let image = || gray([0; 4]);
    let memory = "map memory after return";
    capture(&mut walk, frame(1, "0_0", 100, 0), image());
    capture(&mut walk, frame(2, "1_0", 80, 0), image());
    // Near grass can require more patches from a lower camera, even
    // when the same files and cells are live.
    let mut lower = frame(3, "0_0", 200, 0);
    lower["camera"]["position"] = json!([0, 0, 2]);
    let row = capture(&mut walk, lower, image());
    assert_eq!(row["map"]["active_bytes"], 200);
    assert!(finding(&row, memory).is_null());
    let back = capture(&mut walk, frame(4, "0_0", 130, 10), image());
    assert_eq!(finding(&back, memory)["detail"]["tick"], 1);
    assert_eq!(finding(&back, memory)["detail"]["growth_bytes"], 20);
    assert_eq!(finding(&back, memory)["status"], "fail");
}

#[test]
fn only_active_memory_on_settled_returns_counts_and_strict_review_keeps_the_evidence() {
    let root = tempfile::tempdir().unwrap();
    let mut walk = map::Walk::default();
    let mut pending = frame(5, "0_0", 300, 0);
    pending["map"]["pending"] = true.into();
    let mut uploading = frame(6, "0_0", 300, 0);
    uploading["drawn"]["stream"]["pending"] = json!(2);
    let mut changed = frame(8, "1_0", 400, 0);
    changed["map"]["files"] = json!("def");
    let rows = [
        frame(1, "0_0", 100, 0),
        frame(2, "1_0", 150, 0),
        frame(3, "0_0", 150, 50),
        frame(4, "1_0", 200, 50),
        pending,
        uploading,
        frame(7, "0_0", 180, 60),
        changed,
    ];
    let rows: Vec<_> = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            let image = gray([20; 4]);
            image.write(&root.path().join(picture(i))).unwrap();
            capture(&mut walk, row, image)
        })
        .collect();
    let memory = "map memory after return";
    assert_eq!(finding(&rows[2], memory)["status"], "pass");
    assert_eq!(finding(&rows[2], memory)["detail"]["growth_bytes"], 0);
    for i in [0, 1, 4, 5, 7] {
        assert!(finding(&rows[i], memory).is_null());
    }
    assert_eq!(finding(&rows[6], memory)["detail"]["growth_bytes"], 20);
    assert_eq!(finding(&rows[6], memory)["detail"]["tick"], 3);
    let mut context = Context::new(root.path().into(), None, std::time::Duration::from_secs(1));
    context.collect();
    let review = Review { against: None, compare_art: false, strict: true };
    let result = report::write(&mut context, root.path(), &review, rows, 0., Instant::now());
    assert_eq!(result.unwrap_err().kind, Kind::No);
    assert!(context.take().contains("20 extra active bytes since tick 3"));
    let report: Value = serde_json::from_slice(&fs::read(root.path().join("report.json")).unwrap()).unwrap();
    assert_eq!(report["failed"], 1);
    assert_eq!(report["capture"]["map"]["returns"], 3);
    assert_eq!(report["capture"]["map"]["max_growth_bytes"], 20);
    assert_eq!(report["capture"]["map"]["jump"]["worst"], 0.);
}
