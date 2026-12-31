use super::{Home, until};
use serde_json::{Value, json};
use std::fs;

#[test]
fn copies_have_private_links_and_preserve_relative_geometry() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let state = || home.run(&["workspace", "snapshot"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    home.run(&["component", "run", "diff", "--pane", "pane-2"]);
    home.run(&["mode", "space", "--fit"]);
    home.run(&["snapshot", "save", "review", "--panes", "pane-1,pane-2"]);
    home.fails(&["snapshot", "save", "review"]);
    home.run(&["snapshot", "export", "review", "review.json"]);
    home.run(&["snapshot", "import", "review.json", "shared"]);
    home.run(&["snapshot", "duplicate", "shared", "copy"]);
    assert_eq!(
        home.run(&["snapshot", "list"]),
        json!(["copy", "review", "shared"])
    );
    home.run(&["snapshot", "delete", "shared"]);
    let before = state();
    for name in ["review", "copy"] {
        let ids = home.run(&["snapshot", "restore", name])["panes"].clone();
        assert_eq!(ids.as_array().unwrap().len(), 2);
        let pane = |index: usize| home.run(&["pane", "inspect", ids[index].as_str().unwrap()]);
        until(|| pane(1)["component_ready"] == true);
        assert_eq!(pane(1)["source_panes"], json!([ids[0]]));
        assert_eq!(pane(1)["component"], "explorer");
        for axis in ["x", "y"] {
            let at = |p: &Value| p["space"][axis].as_f64().unwrap();
            let delta = at(&before["panes"][1]) - at(&before["panes"][0]);
            assert!((at(&pane(1)) - at(&pane(0)) - delta).abs() < 0.01);
        }
        assert_ne!(pane(0)["space"]["x"], before["panes"][0]["space"]["x"]);
    }
    assert_eq!(state()["panes"].as_array().unwrap().len(), 7);
    assert_eq!(state()["tabs"].as_array().unwrap().len(), 3);
    let path = home.0.path().join("review.json");
    let mut broken: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    broken["panes"][1]["component"]["sources"] = json!([777]);
    fs::write(&path, serde_json::to_vec(&broken).unwrap()).unwrap();
    home.fails(&["snapshot", "import", "review.json", "bad"]);
    home.fails(&["snapshot", "restore", "bad"]);
}

#[test]
fn clipboard_menu_is_rejected_in_imported_snapshots() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    home.run(&["mode", "space", "--fit"]);
    home.run(&["snapshot", "save", "review", "--panes", "pane-1,pane-2"]);
    home.run(&["snapshot", "export", "review", "review.json"]);
    let path = home.0.path().join("review.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["panes"][1]["component"]["name"] = json!("clipboard");
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    home.fails(&["snapshot", "import", "review.json", "menu"]);
}

#[test]
fn importing_a_command_never_runs_it() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&[
        "run",
        "--resume",
        "--",
        "sh",
        "-c",
        "echo launched >> starts; sleep 40",
    ]);
    let starts = home.0.path().join("starts");
    until(|| starts.exists());
    home.run(&["mode", "space"]);
    home.run(&["snapshot", "save", "server"]);
    home.run(&["snapshot", "export", "server", "app.json"]);
    home.run(&["snapshot", "import", "app.json", "new"]);
    home.run(&["mode", "multiplexer"]);
    let id = home.run(&["snapshot", "restore", "new"])["panes"][0]
        .as_str()
        .unwrap()
        .to_owned();
    until(|| {
        home.run(&["capture", "-b", &id])["text"]
            .as_str()
            .unwrap()
            .contains("Run again?")
    });
    assert_eq!(fs::read_to_string(starts).unwrap(), "launched\n");
}

#[test]
fn shared_workflows_restore_settings_without_running_commands_or_replaying_output() {
    let home = Home::new();
    home.run(&["open", "work", "--size", "1920x1080"]);
    let key = |id: &str, key: &str| home.run(&["send", "-b", id, "--key", key]);
    let shows = |id: &str, needle: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .is_some_and(|s| s.contains(needle))
    };
    let launch = |name: &str, source: &str| home.run(&["component", "run", name, "--pane", source]);
    launch("watcher", "pane-1");
    for c in ["*", ".", "r", "s", "Enter"] {
        key("pane-2", c);
    }
    until(|| shows("pane-2", "Watching"));
    launch("runner", "pane-2");
    for c in ["t", "o", "u", "c", "h", "Space", "r", "a", "n", "ctrl+a"] {
        key("pane-3", c);
    }
    until(|| shows("pane-3", "Auto-run"));
    launch("prompt-builder", "pane-3");
    key("pane-4", "ctrl+t");
    until(|| shows("pane-4", "{{errors}}"));
    home.run(&["mode", "space", "--fit"]);
    home.run(&["snapshot", "save", "check"]);
    home.run(&["snapshot", "export", "check", "check.json"]);
    let path = home.0.path().join("check.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let config = |i: usize| &data["panes"][i]["component"]["config"];
    assert_eq!(config(1)["pattern"], "*.rs");
    assert_eq!(config(2)["command"], "touch ran");
    assert!(
        config(3)["template"]
            .as_str()
            .unwrap()
            .contains("{{errors}}")
    );
    // Imported files cannot opt into command execution.
    data["panes"][2]["component"]["config"]["auto_run"] = json!(true);
    data["panes"][2]["component"]["config"]["interval"] = json!(5);
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    home.run(&["snapshot", "import", "check.json", "team"]);
    home.run(&["close", "pane-3"]);
    let restored = home.run(&["snapshot", "restore", "team"]);
    let ids = &restored["panes"];
    let id = |i: usize| ids[i].as_str().unwrap();
    until(|| shows(id(1), "Watching") && shows(id(1), "*.rs"));
    until(|| shows(id(2), "touch ran") && shows(id(2), "Timer paused"));
    until(|| shows(id(3), "{{errors}}"));
    assert!(!shows(id(2), "Auto-run"));
    fs::write(home.0.path().join("new.rs"), "test").unwrap();
    until(|| shows(id(1), "new.rs"));
    assert!(!home.0.path().join("ran").exists());
    key(id(2), "Enter");
    until(|| home.0.path().join("ran").exists());

    data["panes"][2]["component"]["config"] = json!("x".repeat(16385));
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    home.fails(&["snapshot", "import", "check.json", "huge"]);
}

#[test]
fn unnamed_saves_get_distinct_workflow_names() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["mode", "space", "--fit"]);
    let save = || {
        home.run(&["snapshot", "save"])["name"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = save();
    let b = save();
    assert!(a.contains('-') && b.contains('-'));
    assert_ne!(a, b);
    assert_eq!(home.run(&["snapshot", "list"]).as_array().unwrap().len(), 2);
}

#[test]
fn restores_a_removed_remote_pane_without_its_neighbors_even_from_an_empty_desktop() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["-s", "work", "spawn"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    local(&["mode", "space"]);
    local(&["snapshot", "save", "one", "--panes", "pane-2"]);
    local(&["close", "pane-2"]);
    local(&["close", "pane-1"]);
    let restored = local(&["snapshot", "restore", "one"]);
    let id = restored["panes"][0].as_str().unwrap();
    assert_eq!(
        local(&["workspace", "imports"])[0]["panes"],
        json!({"pane-1": id})
    );
    assert_eq!(local(&["pane", "list"]).as_array().unwrap().len(), 1);
    home.run(&[
        "-s",
        "work",
        "send",
        "-b",
        "pane-1",
        "--submit",
        "echo REATTACHED",
    ]);
    until(|| {
        local(&["capture", "-b", id])["text"]
            .as_str()
            .unwrap_or_default()
            .contains("REATTACHED")
    });
}

#[test]
fn stale_remote_snapshot_fails_before_creating_any_panes_or_links() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    local(&["mode", "space"]);
    local(&["snapshot", "save", "gone", "--panes", "pane-1,pane-2"]);
    local(&["workspace", "disconnect", "local:work"]);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    let result = home
        .command(&["-s", "desk", "snapshot", "restore", "gone"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("local:work restarted"));
    assert_eq!(local(&["workspace", "imports"]), json!([]));
    assert_eq!(local(&["pane", "list"]).as_array().unwrap().len(), 1);
}

#[test]
fn closing_the_latest_snapshot_preserves_other_copies_and_the_remote_process() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let remote = || home.run(&["-s", "work", "pane", "inspect", "pane-1"])["pid"].clone();
    let pid = remote();
    assert!(pid.is_number());
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    local(&["mode", "space"]);
    local(&["snapshot", "save", "review", "--panes", "pane-1,pane-2"]);
    local(&["snapshot", "restore", "review"]);
    local(&["snapshot", "close", "review"]);
    let state = local(&["workspace", "snapshot"]);
    assert_eq!(state["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(state["tabs"][0]["panes"], json!(["pane-1", "pane-2"]));
    local(&["snapshot", "close", "review"]);
    assert_eq!(local(&["pane", "list"]), json!([]));
    assert_eq!(local(&["snapshot", "list"]), json!(["review"]));
    home.fails(&["-s", "desk", "snapshot", "close", "review"]);
    assert_eq!(
        local(&["snapshot", "restore", "review"])["panes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(remote(), pid);
}

#[test]
fn snapshot_close_leaves_unrelated_panes_and_the_saved_workflow() {
    let home = Home::new();
    home.run(&["open", "desk"]);
    home.run(&["spawn"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-2"]);
    home.run(&["mode", "space"]);
    home.run(&["snapshot", "save", "review", "--panes", "pane-2,pane-3"]);
    home.run(&["snapshot", "close", "review"]);
    let panes = home.run(&["pane", "list"]);
    assert_eq!(panes.as_array().unwrap().len(), 1);
    assert_eq!(panes[0]["id"], "pane-1");
    assert_eq!(
        home.run(&["snapshot", "restore", "review"])["panes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn restored_components_receive_live_state_from_reimported_remote_panes() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    local(&[
        "component",
        "run",
        "explorer",
        "--pane",
        "pane-1",
        "--scope",
        "workspace",
    ]);
    local(&["component", "connect", "pane-2", "pane-3"]);
    local(&["mode", "space"]);
    local(&["snapshot", "save", "review", "--panes", "pane-2,pane-3"]);
    local(&["snapshot", "close", "review"]);
    local(&["workspace", "disconnect", "local:work"]);
    let restored = local(&["snapshot", "restore", "review"]);
    let mirror = local(&["workspace", "imports"])[0]["panes"]["pane-1"].clone();
    let explorer = restored["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|id| **id != mirror)
        .unwrap()
        .as_str()
        .unwrap();
    home.run(&[
        "-s",
        "work",
        "component",
        "state",
        "pane-1",
        "file",
        "--text",
        "after-restore",
    ]);
    until(|| {
        local(&["component", "inputs", explorer])
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == mirror && i["state"]["file"] == "after-restore")
    });
}
