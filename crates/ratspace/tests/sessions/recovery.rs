//! Exercise recovery in fresh hosts, including the loss of the runtime directory.
use super::{Home, client, until};
use serde_json::{Value, json};
use smithay::reexports::rustix::process::{Pid, Signal, kill_process};
use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::PathBuf,
};

impl Home {
    fn checkpoint(&self) -> PathBuf {
        self.0.path().join("state/ratspace/sessions/work.json")
    }

    fn send(&self, id: &str, text: &str) {
        self.run(&["-s", "work", "send", "-b", id, "--submit", text]);
    }

    fn captured(&self, id: &str) -> String {
        self.run(&["-s", "work", "capture", "-b", id])["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

#[test]
fn restores_layout_directories_and_connected_components_without_replaying_commands() {
    let home = Home::new();
    let dir = home.0.path().join("project");
    fs::create_dir(&dir).unwrap();
    let info = home.run(&["open", "work", "--size", "1280x720"]);
    home.send("pane-1", "cd project && echo $PWD; export SECRET=not-saved");
    until(|| home.captured("pane-1").contains(dir.to_str().unwrap()));
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    home.run(&["component", "run", "diff", "--pane", "pane-2"]);
    home.run(&["component", "connect", "pane-1", "pane-3"]);
    home.run(&[
        "run",
        "--label",
        "build",
        "--",
        "sh",
        "-c",
        "echo started >> runs; sleep 40",
    ]);
    until(|| home.0.path().join("runs").exists());
    home.run(&["pane", "focus", "pane-2"]);
    home.run(&["mode", "space", "--fit"]);
    let snapshot = || home.run(&["workspace", "snapshot"]);
    let before = snapshot();
    home.fails(&["session", "forget", "work"]);
    assert_eq!(
        home.run(&["session", "save", "work"]),
        json!({"saved":"work"})
    );
    assert_eq!(home.run(&["session", "saved"]), json!(["work"]));
    home.run(&["session", "stop", "work"]);
    let path = home.checkpoint();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let bytes = fs::read_to_string(&path).unwrap();
    for secret in ["not-saved", "echo started", "WAYLAND_DISPLAY", "pid\""] {
        assert!(!bytes.contains(secret), "{bytes}");
    }
    let restored = home.run(&["open", "work"]);
    assert_ne!(info["socket"], restored["socket"]);
    assert_eq!(restored["width"], 1280);
    until(|| snapshot()["panes"][2]["component_ready"] == true);
    let after = snapshot();
    assert_eq!(after["mode"], "space");
    assert_eq!(before["tabs"], after["tabs"]);
    assert_eq!(after["panes"].as_array().unwrap().len(), 4);
    for (a, b) in before["panes"]
        .as_array()
        .unwrap()
        .iter()
        .zip(after["panes"].as_array().unwrap())
    {
        assert_ne!(a["pid"], b["pid"]);
        for key in [
            "id",
            "tab",
            "component",
            "geometry",
            "source_panes",
            "scope",
            "label",
            "space",
            "active",
        ] {
            assert_eq!(a[key], b[key], "{key} in {}", a["id"]);
        }
    }
    home.send("pane-1", "pwd");
    until(|| home.captured("pane-1").contains(dir.to_str().unwrap()));
    assert_eq!(
        fs::read_to_string(home.0.path().join("runs")).unwrap(),
        "started\n"
    );
    home.run(&["session", "stop", "work"]);
    home.run(&["session", "forget", "work"]);
    assert_eq!(home.run(&["session", "saved"]), json!([]));
}

#[test]
fn autosave_survives_abrupt_exit_and_a_missing_working_directory() {
    let home = Home::new();
    let dir = home.0.path().join("scratch");
    fs::create_dir(&dir).unwrap();
    let info = home.run(&["open", "work"]);
    home.run(&["session", "save", "work"]);
    home.send("pane-1", "cd scratch");
    home.run(&["component", "run", "notifications", "--pane", "pane-1"]);
    until(|| {
        let data: Value = serde_json::from_slice(&fs::read(home.checkpoint()).unwrap()).unwrap();
        data["layout"]["panes"][0]["cwd"] == json!(dir)
            && data["layout"]["panes"][1]["component"]["name"] == "notifications"
    });
    kill_process(
        Pid::from_raw(info["pid"].as_i64().unwrap() as i32).unwrap(),
        Signal::KILL,
    )
    .unwrap();
    until(|| home.run(&["session", "list"]) == json!([]));
    fs::remove_dir(dir).unwrap();
    let new_runtime = home.0.path().join("new");
    fs::create_dir(&new_runtime).unwrap();
    let run = |args: &[&str]| {
        let output = home
            .command(args)
            .env("XDG_RUNTIME_DIR", &new_runtime)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    run(&["open", "work", "--size", "960x600"]);
    let panes = run(&["pane", "list"]);
    let size = run(&["session", "inspect", "work"]);
    run(&["session", "stop", "work"]);
    assert_eq!(panes[1]["component"], "notifications");
    assert_eq!(size["width"], 960);
}

#[test]
fn invalid_checkpoints_are_never_overwritten() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["session", "stop", "work"]);
    let path = home.checkpoint();
    let data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (pointer, value) in [
        ("/version", json!(99)),
        ("/layout/active_tab", json!(33)),
        ("/layout/panes/0/id", json!(99999999)),
        ("/size/0", json!(-1)),
    ] {
        let mut bad = data.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let bytes = serde_json::to_vec(&bad).unwrap();
        fs::write(&path, &bytes).unwrap();
        home.fails(&["open", "work"]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(home.run(&["session", "list"]), json!([]));
    }
    fs::write(&path, b"{").unwrap();
    home.fails(&["open", "work"]);
    home.run(&["session", "forget", "work"]);
    home.run(&["open", "work"]);
}

#[test]
fn command_restarts_require_confirmation_and_preserve_argument_boundaries() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let file = home.0.path().join("runs");
    let line = "first arg; $(touch unexpected)";
    home.run(&[
        "run",
        "--resume",
        "--label",
        "demo",
        "--",
        "sh",
        "-c",
        "echo \"$1\" >> runs; sleep 40",
        "demo",
        line,
    ]);
    until(|| file.exists());
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    until(|| home.captured("demo").contains("[y/N]"));
    assert_eq!(fs::read_to_string(&file).unwrap(), format!("{line}\n"));
    home.send("demo", "yes");
    until(|| fs::read_to_string(&file).unwrap().lines().count() == 2);
    assert!(!home.0.path().join("unexpected").exists());
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    until(|| home.captured("demo").contains("[y/N]"));
    home.send("demo", "n");
    until(|| home.run(&["pane", "inspect", "demo"])["command"].is_null());
    home.send("demo", "echo $((7*9))");
    until(|| home.captured("demo").contains("63"));
    home.run(&["session", "stop", "work"]);
    assert!(
        !fs::read_to_string(home.checkpoint())
            .unwrap()
            .contains("unexpected")
    );
    assert_eq!(fs::read_to_string(file).unwrap().lines().count(), 2);
}

#[test]
fn recognizes_active_agents_without_storing_their_original_arguments() {
    let home = Home::new();
    let id = "019414d1-cd86-733d-a8fe-a1e387a05bd0";
    let log_dir = home.0.path().join(".codex/sessions");
    fs::create_dir_all(&log_dir).unwrap();
    let log = log_dir.join(format!("rollout-2026-03-16-{id}.jsonl"));
    fs::write(&log, "private conversation").unwrap();
    std::os::unix::fs::symlink("/bin/sleep", home.0.path().join("codex")).unwrap();
    home.run(&["open", "work"]);
    home.send(
        "pane-1",
        &format!("exec 3<{}; exec ./codex 60", log.display()),
    );
    let pid = home.run(&["pane", "inspect", "pane-1"])["pid"]
        .as_u64()
        .unwrap();
    until(|| fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|s| s.trim() == "codex"));
    home.run(&["session", "stop", "work"]);
    let data = fs::read_to_string(home.checkpoint()).unwrap();
    assert!(!data.contains("private conversation"));
    assert!(!data.contains("exec ./codex"));
    assert_eq!(
        serde_json::from_str::<Value>(&data).unwrap()["layout"]["panes"][0]["resume"],
        json!(["codex", "resume", id])
    );
    home.run(&["open", "work"]);
    until(|| home.captured("pane-1").contains("[y/N]"));
    assert!(home.captured("pane-1").contains(id));
}

#[test]
fn external_component_requires_approval_and_reuses_its_connections() {
    use super::{UnixStream, request};
    let home = Home::new();
    let script = home.0.path().join("custom");
    let runs = home.0.path().join("runs");
    fs::write(
        &script,
        "#!/bin/sh\necho started >> runs\nexec \"$RATSPACE_BIN\" builtin activity\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let info = home.run(&["open", "work"]);
    let stream = UnixStream::connect(info["socket"].as_str().unwrap()).unwrap();
    request(
        stream,
        "component.open",
        &json!({"component":script,"id":"pane-1"}),
    )
    .unwrap();
    until(|| runs.exists());
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    let inspect = || home.run(&["component", "inspect", "pane-2"]);
    until(|| {
        inspect()["text"]
            .as_str()
            .is_some_and(|text| text.contains("Restart this component?"))
    });
    assert_eq!(fs::read_to_string(&runs).unwrap().lines().count(), 1);
    home.run(&["send", "-b", "pane-2", "--key", "y"]);
    until(|| fs::read_to_string(&runs).unwrap().lines().count() == 2);
    let restored = inspect();
    assert_eq!(restored["source_panes"], json!(["pane-1"]));
    assert_eq!(restored["component"], json!(script));
}

#[test]
fn unchanged_checkpoints_are_not_rewritten_and_two_hosts_cannot_save_the_same_name() {
    use std::os::unix::fs::MetadataExt;
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["session", "save", "work"]);
    let file = std::fs::File::open(home.checkpoint()).unwrap();
    home.run(&["session", "save", "work"]);
    assert_eq!(
        file.metadata().unwrap().ino(),
        home.checkpoint().metadata().unwrap().ino()
    );
    let other = home.0.path().join("other-login");
    fs::create_dir(&other).unwrap();
    for args in [&["open", "work"][..], &["session", "forget", "work"]] {
        assert!(
            !home
                .command(args)
                .env("XDG_RUNTIME_DIR", &other)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    home.run(&["session", "stop", "work"]);
    assert_eq!(
        file.metadata().unwrap().ino(),
        home.checkpoint().metadata().unwrap().ino()
    );
}

#[test]
fn tiled_split_invalidates_old_space_positions_even_across_a_restart() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["mode", "space"]);
    home.run(&["mode", "multiplexer"]);
    home.run(&["component", "run", "notifications", "--pane", "pane-1"]);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    home.run(&["mode", "space"]);
    let panes = home.run(&["pane", "list"]);
    let a = &panes[0]["space"];
    let b = &panes[1]["space"];
    assert!(
        a["x"].as_f64().unwrap() + a["width"].as_f64().unwrap() <= b["x"].as_f64().unwrap(),
        "{panes}"
    );
}

#[test]
fn a_cycle_in_saved_component_links_cannot_start_the_host() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    home.run(&["component", "run", "diff", "--pane", "pane-2"]);
    home.run(&["session", "stop", "work"]);
    let path = home.checkpoint();
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["layout"]["panes"][1]["component"]["sources"] = json!([2]);
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    home.fails(&["open", "work"]);
    assert_eq!(home.run(&["session", "list"]), json!([]));
}

#[test]
fn restoring_sparse_ids_keeps_new_panes_in_creation_order() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["session", "stop", "work"]);
    let path = home.checkpoint();
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let layout = &mut data["layout"];
    layout["panes"][0]["id"] = json!(1_000_000);
    let tab = &mut layout["tabs"][0];
    tab["active_pane"] = json!(1_000_000);
    tab["layout"]["root"]["Pane"] = json!(1_000_000);
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    home.run(&["open", "work"]);
    assert_eq!(
        home.run(&["run", "--", "sleep", "60"])["id"],
        "pane-1000002"
    );
    let panes = home.run(&["pane", "list"]);
    assert_eq!(panes[0]["id"], "pane-1000001");
    assert_eq!(panes[1]["id"], "pane-1000002");
}

#[test]
fn explicit_resume_reuses_the_launch_directory_after_the_command_changes_directory() {
    let home = Home::new();
    let dir = home.0.path().join("child");
    fs::create_dir(&dir).unwrap();
    home.run(&["open", "work"]);
    home.run(&[
        "run",
        "--resume",
        "--label",
        "build",
        "--",
        "sh",
        "-c",
        "cd child && echo started >> runs && exec sleep 60",
    ]);
    let runs = dir.join("runs");
    until(|| runs.exists());
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    until(|| home.captured("build").contains("[y/N]"));
    home.send("build", "y");
    until(|| fs::read_to_string(&runs).unwrap().lines().count() == 2);
}

#[test]
fn save_repairs_a_checkpoint_changed_outside_the_host() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["session", "save", "work"]);
    let path = home.checkpoint();
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, b"{}").unwrap();
    home.run(&["session", "save", "work"]);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn delete_validates_the_live_host_and_does_not_save_on_shutdown() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let socket = info["socket"].as_str().unwrap();
    let delete = |params| {
        super::request(
            super::UnixStream::connect(socket).unwrap(),
            "session.delete",
            &params,
        )
        .map(|r| r.0)
    };
    home.run(&["session", "save", "work"]);
    assert!(delete(json!({"name":"other","attached":false})).is_err());
    assert!(delete(json!({"name":"work"})).is_err());
    assert!(delete(json!({"name":"work","attached":true})).is_err());
    let path = home.checkpoint();
    assert!(path.exists());

    // A failed deletion must leave a usable host with a functioning writer.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let target = json!({"name":"work","attached":false});
    assert!(delete(target.clone()).is_err());
    fs::remove_dir(&path).unwrap();
    home.run(&["session", "save", "work"]);
    assert!(path.is_file());

    assert_eq!(delete(target).unwrap(), json!({"deleted":"work"}));
    until(|| home.run(&["session", "list"]) == json!([]));
    assert!(!path.exists());
    assert_eq!(home.run(&["session", "saved"]), json!([]));
    let fresh = home.run(&["session", "create", "work"]);
    assert_ne!(fresh["socket"], socket);
}

#[test]
fn failed_save_does_not_acknowledge_a_stop_or_lose_the_session() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    home.run(&["session", "save", "work"]);
    let path = home.checkpoint();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    home.fails(&["session", "save", "work"]);
    home.fails(&["session", "stop", "work"]);
    home.fails(&["session", "restart", "work"]);
    assert_eq!(
        home.run(&["session", "inspect", "work"])["pid"],
        info["pid"]
    );
    fs::remove_dir(&path).unwrap();
    home.run(&["session", "stop", "work"]);
    assert!(path.is_file());
}

#[test]
fn restores_component_dimensions_before_visiting_an_inactive_tab() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    let inspect = || home.run(&["component", "inspect", "pane-2"]);
    let before = inspect();
    assert!(before["cols"].as_u64().unwrap() > 1);
    home.run(&["run", "--", "sleep", "60"]);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    let restored = inspect();
    assert_eq!(restored["cols"], before["cols"]);
    assert_eq!(restored["rows"], before["rows"]);
}

#[test]
fn rename_preserves_live_endpoints_and_moves_the_saved_layout() {
    let home = Home::new();
    let work = home.run(&["open", "work"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    let panes = home.run(&["pane", "list"]);
    home.run(&["session", "save", "work"]);
    assert_eq!(
        home.run(&["session", "rename", "work", "orbit"]),
        json!({"name":"orbit"})
    );
    home.fails(&["session", "inspect", "work"]);
    let orbit = home.run(&["open", "orbit"]);
    for key in ["pid", "socket", "wayland_display"] {
        assert_eq!(orbit[key], work[key]);
    }
    let snapshot = home.run(&[
        "--socket",
        work["socket"].as_str().unwrap(),
        "workspace",
        "snapshot",
    ]);
    assert_eq!(snapshot["session"], "orbit");
    assert_eq!(snapshot["panes"][0]["pid"], panes[0]["pid"]);
    assert_eq!(home.run(&["session", "saved"]), json!(["orbit"]));
    home.run(&["session", "create", "work"]);
    home.fails(&["session", "rename", "work", "orbit"]);
    home.run(&["session", "stop", "work"]);
    home.fails(&["session", "rename", "orbit", "work"]);
    home.run(&["session", "stop", "orbit"]);
    home.fails(&["session", "rename", "orbit", "work"]);
    home.run(&["session", "rename", "orbit", "launch"]);
    assert_eq!(home.run(&["session", "saved"]), json!(["launch", "work"]));
    home.run(&["open", "launch"]);
    assert_eq!(home.run(&["pane", "list"])[1]["component"], "explorer");
}

#[test]
fn sticky_panes_share_one_process_and_restore_membership() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let state = || home.run(&["workspace", "snapshot"]);
    let original = state()["panes"][0]["pid"].clone();
    home.fails(&["pin", "pane-1", "--tabs", "0"]);
    home.run(&["pin", "pane-1", "--tabs", "1,3,3"]);
    assert_eq!(state()["tabs"].as_array().unwrap().len(), 2);
    home.run(&["tab", "focus", "3"]);
    assert_eq!(state()["panes"][0]["tab"], state()["tabs"][1]["id"]);
    assert_eq!(state()["panes"][0]["pid"], original);
    home.run(&["pin", "pane-1", "--all"]);
    home.run(&["run", "--tab", "4", "--", "sh"]);
    let before = state();
    assert_eq!(before["tabs"][2]["panes"].as_array().unwrap().len(), 2);
    assert_eq!(before["panes"].as_array().unwrap().len(), 2);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    assert_eq!(state()["tabs"], before["tabs"]);
    home.run(&["tab", "focus", "3"]);
    home.run(&["unpin", "pane-1"]);
    assert_eq!(
        state()["panes"][0]["tabs"],
        json!([before["tabs"][1]["id"]])
    );
    home.run(&["pin", "pane-1", "--all"]);
    home.run(&["close", "pane-1"]);
    until(|| state()["panes"].as_array().unwrap().len() == 1);
    assert_eq!(state()["tabs"].as_array().unwrap().len(), 1);
}

#[test]
fn snapshot_frames_survive_restart_and_follow_distinct_restored_panes() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["mode", "space"]);
    home.run(&["snapshot", "save", "review"]);
    home.run(&["snapshot", "restore", "review"]);
    let frames = || {
        home.run(&["session", "save", "work"]);
        let saved: Value = serde_json::from_slice(&fs::read(home.checkpoint()).unwrap()).unwrap();
        saved["space"]["frames"].clone()
    };
    let before = frames();
    assert_eq!(before.as_array().unwrap().len(), 2);
    assert_eq!(before[0]["name"], "review");
    assert_ne!(before[0]["panes"], before[1]["panes"]);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    assert_eq!(frames(), before);
    home.run(&["close", "pane-1"]);
    assert_eq!(frames(), json!([before[1]]));
    home.run(&["session", "stop", "work"]);
    home.run(&["snapshot", "delete", "review"]);
    home.run(&["open", "work"]);
    assert_eq!(frames(), Value::Null);
}

#[test]
fn clipboard_menu_is_not_saved_with_the_session() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "clipboard", "--pane", "pane-1"]);
    let panes = || home.run(&["pane", "list"]).as_array().unwrap().len();
    assert_eq!(panes(), 2);
    home.run(&["session", "save", "work"]);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    assert_eq!(panes(), 1);
}

#[test]
fn program_resume_is_private_and_requires_confirmation() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.fails(&["status", "--pane", "pane-1", "working", "--resume", "echo"]);
    home.run(&[
        "status",
        "--pane",
        "pane-1",
        "working",
        "--session-id",
        "run-42",
        "--resume",
        "touch",
        "private-recipe",
    ]);
    home.run(&[
        "status",
        "--pane",
        "pane-1",
        "blocked",
        "--session-id",
        "run-42",
    ]);
    for view in [
        home.run(&["workspace", "snapshot"]),
        home.run(&["component", "ports", "pane-1"]),
    ] {
        assert!(!view.to_string().contains("private-recipe"));
    }
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    until(|| home.captured("pane-1").contains("[y/N]"));
    assert!(!home.0.path().join("private-recipe").exists());
    home.send("pane-1", "y");
    until(|| home.0.path().join("private-recipe").exists());
}

#[test]
fn restart_replaces_only_the_named_host_and_restores_its_layout() {
    let home = Home::new();
    let before = home.run(&["open", "work", "--size", "1280x720"]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    home.run(&["mode", "space", "--fit"]);
    let other = home.run(&["open", "other"]);
    let after = home.run(&["session", "restart", "work"]);
    assert_eq!(after["name"], "work");
    assert_ne!(before["pid"], after["pid"]);
    assert_ne!(before["socket"], after["socket"]);
    assert_eq!(after["attached"], false);
    assert_eq!(after["width"], 1280);
    assert_eq!(after["height"], 720);
    assert_eq!(
        home.run(&["session", "inspect", "work"])["pid"],
        after["pid"]
    );
    assert_eq!(
        home.run(&["session", "inspect", "other"])["pid"],
        other["pid"]
    );
    let snapshot = home.run(&["-s", "work", "workspace", "snapshot"]);
    assert_eq!(snapshot["mode"], "space");
    assert_eq!(snapshot["panes"][1]["component"], "explorer");
    assert_eq!(snapshot["panes"][1]["source_panes"], json!(["pane-1"]));
}

#[test]
fn restart_rejects_missing_sessions_and_bad_config_before_stopping() {
    let home = Home::new();
    home.fails(&["session", "restart", "missing"]);
    assert_eq!(home.run(&["session", "list"]), json!([]));
    let before = home.run(&["open", "work"]);
    home.config("[font");
    home.fails(&["session", "restart", "work"]);
    home.config("");
    assert_eq!(
        home.run(&["session", "inspect", "work"])["pid"],
        before["pid"]
    );
}

#[test]
fn restart_survives_the_calling_pane_closing() {
    let home = Home::new();
    let before = home.run(&["open", "work"]);
    home.send("pane-1", r#""$RATSPACE_BIN" session restart work"#);
    until(|| {
        home.run(&["session", "list"])
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "work" && s["pid"] != before["pid"])
    });
    home.send("pane-1", "echo restart-$((30 + 12))");
    until(|| home.captured("pane-1").contains("restart-42"));
}

#[test]
fn upgrade_lists_wayland_clients_and_gracefully_closes_only_windows() {
    let home = Home::new();
    let info = home.run(&["open", "work", "--size", "1280x720"]);
    let shell = home.run(&["pane", "list"])[0]["pid"].clone();
    let mut upgrade = None;
    client::exercise(
        UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap(),
        || {
            let blocked = home
                .command(&["session", "upgrade", "work"])
                .output()
                .unwrap();
            let message = String::from_utf8_lossy(&blocked.stderr);
            assert!(!blocked.status.success());
            assert!(
                message.contains(&format!("PID {}", std::process::id())),
                "{message}"
            );
            assert!(message.contains("--close-apps"), "{message}");
            assert_eq!(home.run(&["app", "list"]).as_array().unwrap().len(), 1);
            home.config("[font");
            home.fails(&["session", "upgrade", "work", "--close-apps"]);
            home.config("");
            upgrade = Some(
                home.command(&["session", "upgrade", "work", "--close-apps"])
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
        },
    );
    let result = upgrade.unwrap().wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["terminals"],
        1
    );
    assert_eq!(home.run(&["app", "list"]), json!([]));
    assert_eq!(home.run(&["pane", "list"])[0]["pid"], shell);
    home.send("pane-1", "echo live-$((6*7))");
    until(|| home.captured("pane-1").contains("live-42"));
}

#[test]
fn upgrade_requires_opt_in_to_disconnect_unknown_background_clients() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let socket = UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap();
    let client = wayland_client::Connection::from_socket(socket).unwrap();
    client.roundtrip().unwrap();
    home.fails(&["session", "upgrade", "work"]);
    let upgraded = home.run(&["session", "upgrade", "work", "--close-apps"]);
    assert_eq!(upgraded["terminals"], 1);
    assert_eq!(
        home.run(&["session", "inspect", "work"])["pid"],
        info["pid"]
    );
}

#[test]
fn upgrade_keeps_children_grids_and_an_interactive_foreground_job() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    home.send(
        "pane-1",
        "export X=879; echo initial-$X; read next; echo received-$next-$X",
    );
    until(|| home.captured("pane-1").contains("initial-879"));
    home.run(&["spawn"]);
    home.run(&[
        "component",
        "run",
        "explorer",
        "--pane",
        "pane-2",
        "--popup",
    ]);
    home.run(&["mode", "space", "--fit"]);
    let snapshot = || home.run(&["workspace", "snapshot"]);
    let before = snapshot();
    for _ in 0..2 {
        let reply = home.run(&["session", "upgrade", "work"]);
        assert_eq!(reply["terminals"], 2);
        assert_eq!(home.run(&["session", "inspect", "work"]), info);
        let after = snapshot();
        assert_eq!(before["tabs"], after["tabs"]);
        for i in 0..2 {
            assert_eq!(before["panes"][i]["pid"], after["panes"][i]["pid"]);
        }
        assert_eq!(after["mode"], "space");
        assert_eq!(after["panes"][2]["source_panes"], json!(["pane-2"]));
        assert_eq!(after["panes"][2]["floating"], true);
        assert!(home.captured("pane-1").contains("initial-879"));
    }
    home.send("pane-1", "hello");
    until(|| home.captured("pane-1").contains("received-hello-879"));
    home.send("pane-2", "echo ping-$((40+2))");
    until(|| home.captured("pane-2").contains("ping-42"));
    home.run(&["session", "save", "work"]);
    assert!(
        !fs::read_to_string(home.checkpoint())
            .unwrap()
            .contains("initial-879")
    );
}

#[test]
fn upgrade_bad_config_resumes_the_original_reader() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let pid = home.run(&["pane", "list"])[0]["pid"].clone();
    home.config("[font");
    home.fails(&["session", "upgrade", "work"]);
    home.config("bindings.multiplexer.leader = 'not-a-leader'");
    home.fails(&["session", "upgrade", "work"]);
    home.config("");
    assert_eq!(pid, home.run(&["pane", "list"])[0]["pid"]);
    home.send("pane-1", "echo still-$((30+12))");
    until(|| home.captured("pane-1").contains("still-42"));
}

#[test]
fn upgrade_from_inside_the_session_keeps_labeled_jobs_and_their_exit_codes() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&[
        "run",
        "--label",
        "job",
        "--",
        "sh",
        "-c",
        "read x; echo got-$x; exit 17",
    ]);
    home.send(
        "pane-1",
        r#""$RATSPACE_BIN" session upgrade work && echo inside-$((40+2)) && touch upgraded"#,
    );
    let flag = home.0.path().join("upgraded");
    // Avoid polling a socket while exec is replacing the listener.
    // The calling shell writes the marker after the upgrade responds.
    until(|| flag.exists());
    until(|| home.captured("pane-1").contains("inside-42"));
    home.send("job", "rat");
    let result = home
        .command(&["wait", "job", "--timeout", "5"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(17));
    assert!(home.captured("job").contains("got-rat"));
}

#[test]
fn upgrade_empty_session_stays_on_the_splash_and_does_not_reuse_pane_ids() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["close", "pane-1"]);
    until(|| home.run(&["workspace", "snapshot"])["mode"] == "splash");
    until(|| {
        home.command(&["session", "upgrade", "work"])
            .output()
            .unwrap()
            .status
            .success()
    });
    assert_eq!(home.run(&["workspace", "snapshot"])["mode"], "splash");
    home.run(&["spawn"]);
    assert_eq!(home.run(&["pane", "list"])[0]["id"], "pane-2");
}

#[test]
fn bookmarks_restore_the_camera_without_opening_more_panes() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.fails(&["bookmark", "save", "code"]);
    home.run(&["mode", "space"]);
    home.run(&["bookmark", "save", "code", "--color", "mint"]);
    home.fails(&["bookmark", "save", "code"]);
    let list = || home.run(&["bookmark", "list"]);
    let saved = list();
    assert_eq!(saved[0]["color"], "mint");
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    assert_eq!(list(), saved);
    home.run(&["bookmark", "go", "code"]);
    assert_eq!(home.run(&["pane", "list"]).as_array().unwrap().len(), 1);
    home.run(&["bookmark", "delete", "code"]);
    assert_eq!(list(), json!([]));
    home.fails(&["bookmark", "go", "code"]);
}
