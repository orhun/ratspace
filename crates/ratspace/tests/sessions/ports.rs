//! Exercise the real component processes, pane graph, CLI and subscription transport.
use super::{Home, request, until};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::net::UnixStream,
};

fn watch(info: &Value, id: &str, name: &str) -> (Value, BufReader<UnixStream>) {
    request(
        UnixStream::connect(info["socket"].as_str().unwrap()).unwrap(),
        "component.watch",
        &json!({"id":id, "name":name}),
    )
    .unwrap()
}

fn next(reader: &mut BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["method"], "component.message");
    value
}

#[test]
fn state_replays_on_connect_and_reload_and_clears_on_disconnect() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let path = home.0.path().join("notes.md");
    fs::write(&path, "Selection from a port").unwrap();
    let file = json!(path).to_string();
    let state = || {
        home.run(&[
            "component",
            "state",
            "pane-1",
            "file",
            "--text",
            path.to_str().unwrap(),
        ])
    };
    assert_eq!(state()["sequence"], 1);
    let (initial, mut watch) = watch(&info, "pane-1", "file");
    assert_eq!(initial["latest"]["data"], json!(path));
    let launch = || {
        home.run(&[
            "component",
            "run",
            "explorer",
            "--pane",
            "pane-1",
            "--scope",
            "workspace",
        ])
    };
    let preview = launch();
    let id = preview["id"].as_str().unwrap();
    let shows = |text: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(text)
    };
    until(|| shows("Selection from a port"));
    assert_eq!(state(), json!({"sequence":1,"delivered":0,"dropped":0}));
    assert_eq!(
        home.run(&["component", "inputs", id])[0]["state"]["file"],
        json!(path)
    );
    assert_eq!(launch()["reloaded"], true);
    until(|| shows("Selection from a port"));
    home.run(&["component", "disconnect", "pane-1", id]);
    until(|| !shows("Selection from a port"));
    home.run(&["component", "connect", "pane-1", id]);
    until(|| shows("Selection from a port"));
    home.fails(&["component", "state", "pane-1", "file", "false"]);
    home.fails(&["component", "signal", "pane-1", "file", &file]);
    home.fails(&["component", "stream", id, "undeclared", "1"]);
    home.run(&["component", "state", "pane-1", "file", r#""""#]);
    let update = next(&mut watch);
    assert_eq!(update["params"]["sequence"], 2);
    assert_eq!(update["params"]["data"], "");
    until(|| !shows("Selection from a port"));
}

#[test]
fn repeated_signals_and_ordered_streams_are_never_replayed() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let refresh = || home.run(&["component", "signal", "pane-1", "refresh"]);
    assert_eq!(refresh()["delivered"], 0);
    let preview = home.run(&["component", "run", "explorer"]);
    let id = preview["id"].as_str().unwrap();
    let ports = home.run(&["component", "ports", id]);
    assert!(
        ports["inputs"]
            .as_array()
            .unwrap()
            .contains(&json!({"kind":"signal","name":"refresh","type":"unit"}))
    );
    let (initial, mut signals) = watch(&info, "pane-1", "refresh");
    assert_eq!(initial["latest"], Value::Null);
    for sequence in 2..=3 {
        assert_eq!(refresh()["delivered"], 1);
        assert_eq!(next(&mut signals)["params"]["sequence"], sequence);
    }
    home.run(&[
        "component",
        "stream",
        "pane-1",
        "sample",
        "0",
        "--type",
        "u64",
    ]);
    let (initial, mut samples) = watch(&info, "pane-1", "sample");
    assert_eq!(initial["latest"], Value::Null);
    home.fails(&[
        "component",
        "stream",
        "pane-1",
        "sample",
        "[1,-1]",
        "--batch",
    ]);
    let batch = json!((1..=64).collect::<Vec<_>>()).to_string();
    let receipt = home.run(&["component", "stream", "pane-1", "sample", &batch, "--batch"]);
    assert_eq!(receipt["sequence"], 65);
    for n in 1..=64 {
        let event = next(&mut samples);
        assert_eq!(event["params"]["data"], n);
        assert_eq!(event["params"]["sequence"], n + 1);
    }
    assert_eq!(
        home.run(&["component", "ports", "pane-1"])["state"],
        json!({})
    );
    home.run(&["close", "pane-1"]);
    assert!(samples.fill_buf().unwrap().is_empty());
}

#[test]
fn terminal_output_is_opt_in_and_preserves_binary_bytes() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let (initial, mut reader) = watch(&info, "pane-1", "terminal.output");
    assert_eq!(initial["port"]["type"], "bytes");
    home.fails(&["component", "stream", "pane-1", "terminal.output", "1"]);
    home.run(&[
        "send",
        "-b",
        "pane-1",
        "--submit",
        r"printf 'HELLO\377WORLD'",
    ]);
    let mut bytes = vec![];
    while !bytes.windows(11).any(|s| s == b"HELLO\xffWORLD") {
        let sample = next(&mut reader);
        bytes.extend(
            STANDARD
                .decode(sample["params"]["data"].as_str().unwrap())
                .unwrap(),
        );
        assert!(bytes.len() < 64 * 1024);
    }
    assert_eq!(
        home.run(&["component", "ports", "pane-1"])["state"],
        json!({})
    );
}

#[test]
fn explorer_receives_selections_and_sends_refresh_signals() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let source = "pane-1";
    let explorer = home.run(&["component", "run", "explorer", "--pane", source]);
    let target = explorer["id"].as_str().unwrap();
    let path = home.0.path().join("notes.md");
    fs::write(&path, "Live selection").unwrap();
    let (initial, mut signals) = watch(&info, target, "refresh");
    assert!(initial["latest"].is_null());
    home.run(&[
        "component",
        "state",
        source,
        "file",
        &json!(path).to_string(),
    ]);
    until(|| {
        home.run(&["component", "inspect", target])["text"]
            .as_str()
            .unwrap()
            .contains("Live selection")
    });
    assert_eq!(
        home.run(&["component", "inputs", target])[0]["state"]["file"],
        json!(path)
    );
    home.run(&["send", "-b", target, "--key", "Esc"]);
    home.run(&["send", "-b", target, "--key", "r"]);
    assert_eq!(next(&mut signals)["params"]["port"]["kind"], "signal");
}

#[test]
fn a_new_component_process_cannot_inherit_the_previous_channel() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let original = home.run(&["component", "run", "explorer"]);
    let id = original["id"].as_str().unwrap();
    let (_, mut reader) = watch(&info, id, "file");
    let new = home.run(&["component", "run", "explorer", "--pane", id]);
    assert_ne!(original["pid"], new["pid"]);
    assert!(reader.fill_buf().unwrap().is_empty());
    let old = json!({"id":id,"pid":original["pid"],"name":"file","kind":"state","data":"stale"});
    let err = request(
        UnixStream::connect(info["socket"].as_str().unwrap()).unwrap(),
        "component.emit",
        &old,
    )
    .err()
    .unwrap();
    assert!(err.to_string().contains("replaced"));
}

#[test]
fn only_matching_links_receive_state_and_events_stay_private() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let preview = home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    let id = preview["id"].as_str().unwrap();
    let other = home.run(&["run", "--label", "worker", "--", "sh"]);
    let path = home.0.path().join("unshared.md");
    fs::write(&path, "Other pane").unwrap();
    let publish = || {
        home.run(&[
            "component",
            "state",
            "worker",
            "file",
            "--text",
            path.to_str().unwrap(),
        ])
    };
    assert_eq!(publish()["delivered"], 0);
    let inspect = || {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(!inspect().contains("Other pane"));
    // The name matches Explorer, but this port has an incompatible wire type.
    let wrong = home.run(&[
        "component",
        "state",
        "pane-1",
        "file",
        "--type",
        "json",
        "--text",
        "/private",
    ]);
    assert_eq!(wrong["delivered"], 0);
    assert!(
        !home
            .run(&["workspace", "snapshot"])
            .to_string()
            .contains("/private")
    );
    home.run(&["component", "connect", "worker", id]);
    until(|| inspect().contains("Other pane"));
    home.run(&["close", other["id"].as_str().unwrap()]);
    until(|| !inspect().contains("Other pane"));
    assert_eq!(
        home.run(&["component", "inputs", id])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn prompt_review_freezes_context_and_never_submits_the_draft() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let path = home.0.path().join("notes.md");
    fs::write(&path, "selected text").unwrap();
    home.run(&[
        "component",
        "state",
        "pane-1",
        "file",
        "--text",
        path.to_str().unwrap(),
    ]);
    home.run(&["send", "-b", "pane-1", "--submit", "echo TEST_OUTPUT"]);
    let prompt = home.run(&["component", "run", "prompt-builder", "--pane", "pane-1"]);
    let id = prompt["id"].as_str().unwrap();
    let key = |key| home.run(&["send", "-b", id, "--key", key]);
    let shows = |what: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(what)
    };
    key("x");
    key("Enter");
    until(|| shows("selected text") && shows("TEST_OUTPUT"));
    assert!(home.run(&["component", "ports", id])["state"]["prompt"].is_null());
    fs::write(&path, "changed after review").unwrap();
    key("Enter");
    until(|| shows("Pasted in "));
    let state = home.run(&["component", "ports", id]);
    let text = state["state"]["prompt"].as_str().unwrap();
    assert!(text.contains("selected text") && !text.contains("changed after review"));
    until(|| {
        home.run(&["capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .contains("selected text")
    });
}

#[test]
fn approval_decisions_are_one_shot_and_bound_to_a_live_requester() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let ask = || {
        home.command(&["ask", "--pane", "pane-1", "Apply patch?"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let pending = || home.run(&["pane", "inspect", "pane-1"])["approval"]["request"].as_u64();
    let child = ask();
    until(|| pending() == Some(1));
    let inbox = home.run(&["component", "run", "notifications", "--pane", "pane-1"]);
    let id = inbox["id"].as_str().unwrap();
    let shows = |what: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(what)
    };
    until(|| shows("Apply patch?"));
    let key = |key| home.run(&["send", "-b", id, "--key", key]);
    key("y");
    assert_eq!(pending(), Some(1));
    key("Enter");
    until(|| shows("y approve"));
    key("y");
    until(|| pending().is_none());
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["approved"],
        true
    );
    let next = ask();
    until(|| pending() == Some(2));
    home.fails(&["answer", "pane-1", "1", "approve"]);
    home.fails(&["answer", id, "2", "approve"]);
    home.run(&["answer", "pane-1", "2", "deny"]);
    assert!(!next.wait_with_output().unwrap().status.success());
    home.run(&["status", "--pane", "pane-1", "working", "Testing"]);
    let state = || home.run(&["component", "ports", "pane-1"])["state"]["program.status"].clone();
    let mut cancelled = ask();
    until(|| pending() == Some(3));
    assert_eq!(state()["kind"], "permission");
    cancelled.kill().unwrap();
    cancelled.wait().unwrap();
    until(|| pending().is_none() && state()["message"] == "Testing");
    home.fails(&["answer", "pane-1", "3", "approve"]);
}

#[test]
fn processes_and_ports_share_one_monitor_and_keep_scope() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let pane = home.run(&["component", "run", "processes", "--scope", "workspace"]);
    let id = pane["id"].as_str().unwrap();
    let shows = |what: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(what)
    };
    until(|| shows("Processes · Workspace"));
    home.run(&["send", "-b", id, "--key", "p"]);
    until(|| shows("Ports · Workspace"));
    home.run(&["send", "-b", id, "--key", "p"]);
    until(|| shows("Processes · Workspace"));
}

#[test]
fn rust_saves_run_once_and_publish_output_and_activity() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let root = home.0.path();
    fs::write(root.join(".gitignore"), "ignored.rs\n").unwrap();
    fs::write(
        root.join("test"),
        "echo ran >> runs\necho ok\necho mismatch >&2\nexit 1\n",
    )
    .unwrap();
    let launch = |name: &str, source: &str| {
        home.run(&["component", "run", name, "--pane", source])["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let key = |id: &str, key: &str| home.run(&["send", "-b", id, "--key", key]);
    let shows = |id: &str, needle: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(needle)
    };
    let watch = launch("watcher", "pane-1");
    until(|| shows(&watch, "**/*"));
    key(&watch, "Backspace");
    until(|| shows(&watch, "▏All files") && !shows(&watch, "**/*"));
    key(&watch, "x");
    until(|| shows(&watch, "x▏"));
    key(&watch, "Backspace");
    until(|| shows(&watch, "▏All files"));
    for c in ["*", "*", "/", "*", ".", "r", "s"] {
        key(&watch, c);
    }
    until(|| shows(&watch, "matches"));
    key(&watch, "Enter");
    until(|| shows(&watch, "Watching"));
    let runner = launch("runner", &watch);
    for c in ["s", "h", "Space", "t", "e", "s", "t"] {
        key(&runner, c);
    }
    key(&runner, "ctrl+a");
    until(|| shows(&runner, "Auto-run ·"));
    fs::write(root.join("ignored.rs"), "ignored").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(450));
    assert!(!root.join("runs").exists());
    for i in 0..5 {
        fs::write(root.join("lib.rs"), format!("{i}")).unwrap();
    }
    until(|| shows(&runner, "Exit 1"));
    let ports = home.run(&["component", "ports", &runner]);
    assert_eq!(ports["state"]["errors"], "Exit 1\nok\nmismatch");
    assert_eq!(ports["state"]["latest"], "ok\n");
    let activity = launch("notifications", &runner);
    until(|| shows(&activity, "Runner"));
    let prompt = launch("prompt-builder", &runner);
    key(&prompt, "ctrl+t");
    until(|| shows(&prompt, "Review"));
    for _ in 0..8 {
        key(&prompt, "Down");
    }
    until(|| shows(&prompt, "mismatch"));
    assert!(home.run(&["component", "ports", &prompt])["state"]["prompt"].is_null());
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(fs::read_to_string(root.join("runs")).unwrap(), "ran\n");
}

#[test]
fn closing_runner_reaps_its_command() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let root = home.0.path();
    fs::write(root.join("test"), "echo $$ > pid\nexec sleep 30\n").unwrap();
    let runner = home.run(&["component", "run", "runner", "--pane", "pane-1"]);
    let id = runner["id"].as_str().unwrap();
    for c in ["s", "h", "Space", "t", "e", "s", "t", "Enter"] {
        home.run(&["send", "-b", id, "--key", c]);
    }
    until(|| root.join("pid").exists());
    let pid = fs::read_to_string(root.join("pid")).unwrap();
    let process = std::path::PathBuf::from("/proc").join(pid.trim());
    assert!(process.exists());
    home.run(&["close", id]);
    until(|| !process.exists());
}

#[test]
fn terminal_screenshot_is_private_and_contains_the_rendered_grid() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["send", "-b", "pane-1", "--submit", "echo SCREENSHOT"]);
    until(|| {
        home.run(&["capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .contains("SCREENSHOT")
    });
    let result = home.run(&["screenshot", "pane-1"]);
    let path = result["path"].as_str().unwrap();
    let image = image::open(path).unwrap().to_rgba8();
    assert!(image.width() > 200 && image.height() > 100);
    assert!(image.pixels().any(|pixel| pixel != image.get_pixel(0, 0)));
    assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
}

#[test]
fn capture_follows_one_component_including_its_image_layer() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let show = |name: &str, color| {
        let path = home.0.path().join(name);
        image::RgbImage::from_pixel(32, 24, image::Rgb(color))
            .save(&path)
            .unwrap();
        home.run(&[
            "component",
            "state",
            "pane-1",
            "file",
            "--text",
            path.to_str().unwrap(),
        ]);
    };
    let red = [255, 0, 0];
    let green = [0, 255, 0];
    show("red.png", red);
    let explorer = home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    let source = explorer["id"].as_str().unwrap();
    until(|| {
        home.run(&["component", "inspect", source])["text"]
            .as_str()
            .is_some_and(|s| s.contains("red.png"))
    });
    let capture = home.run(&["component", "run", "window-capture", "--pane", source]);
    let id = capture["id"].as_str().unwrap();
    let state = || home.run(&["component", "ports", id])["state"]["screenshot"].clone();
    let check = |file: &Value, color| {
        let image = image::open(file.as_str().unwrap()).unwrap().into_rgb8();
        assert!(image.pixels().any(|pixel| pixel.0 == color));
        assert_ne!(image.get_pixel(0, 0).0, color);
    };
    until(|| state().is_string());
    let first = state();
    check(&first, red);
    check(&home.run(&["screenshot", source])["path"], red);
    home.run(&["send", "-b", id, "--key", "a"]);
    until(|| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .is_some_and(|s| s.contains("Auto-capture"))
    });
    show("green.png", green);
    until(|| state() != first);
    check(&state(), green);
}

#[test]
fn workspace_capture_cycles_over_components_but_never_itself() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "watcher", "--pane", "pane-1"]);
    let capture = home.run(&[
        "component",
        "run",
        "window-capture",
        "--pane",
        "pane-1",
        "--scope",
        "workspace",
    ]);
    let id = capture["id"].as_str().unwrap();
    let title = || {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    until(|| !title().is_empty());
    let first = title();
    home.run(&["send", "-b", id, "--key", "Tab"]);
    until(|| title().starts_with("Watcher"));
    home.run(&["send", "-b", id, "--key", "Enter"]);
    until(|| home.run(&["component", "ports", id])["state"]["screenshot"].is_string());
    home.run(&["send", "-b", id, "--key", "Tab"]);
    until(|| title() == first);
}

#[test]
fn capture_signals_require_opt_in_and_region_is_shared_only_after_confirmation() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let id = home.run(&["component", "run", "window-capture", "--pane", "pane-1"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let key = |key: &str| home.run(&["send", "-b", &id, "--key", key]);
    let state = || home.run(&["component", "ports", &id])["state"]["screenshot"].clone();
    let signal = || home.run(&["component", "signal", "pane-1", "capture"]);
    until(|| state().is_string());
    let first = state();
    signal();
    key("r");
    until(|| {
        home.run(&["component", "inspect", &id])["text"]
            .as_str()
            .unwrap()
            .contains("Choose the area")
    });
    assert_eq!(state(), first);
    key("Enter");
    until(|| state() != first);
    let crop = state();
    home.run(&["mode", "space"]);
    key("a");
    until(|| {
        home.run(&["component", "inspect", &id])["text"]
            .as_str()
            .unwrap()
            .contains("Auto-capture")
    });
    signal();
    until(|| state() != crop);
    let whole = state();
    assert!(
        image::image_dimensions(whole.as_str().unwrap()).unwrap().0
            > image::image_dimensions(crop.as_str().unwrap()).unwrap().0
    );
    let preview = home.run(&["component", "run", "explorer", "--pane", &id]);
    until(|| {
        home.run(&["component", "inspect", preview["id"].as_str().unwrap()])["text"]
            .as_str()
            .unwrap()
            .contains(".png")
    });
}

#[test]
fn diff_pins_text_and_tracks_second_file_across_live_edits() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let state =
        |id: &str, port: &str, s: &str| home.run(&["component", "state", id, port, "--text", s]);
    state("pane-1", "text", "before");
    let diff = home.run(&["component", "run", "diff", "--pane", "pane-1"]);
    let id = diff["id"].as_str().unwrap();
    let patch = || {
        home.run(&["component", "ports", id])["state"]["diff"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let pin = || home.run(&["send", "-b", id, "--key", "b"]);
    pin();
    until(|| patch() == "No changes");
    state("pane-1", "text", "after");
    until(|| patch().contains("-before") && patch().contains("+after"));
    let preview = home.run(&["component", "run", "explorer", "--pane", id]);
    until(|| {
        home.run(&["component", "inspect", preview["id"].as_str().unwrap()])["text"]
            .as_str()
            .unwrap()
            .contains("+after")
    });
    pin();
    let file = home.0.path().join("first");
    let other = home.0.path().join("second");
    fs::write(&file, "first\n").unwrap();
    fs::write(&other, "second\n").unwrap();
    state("pane-1", "file", file.to_str().unwrap());
    let source = home.run(&["run", "--", "sleep", "30"]);
    let source = source["id"].as_str().unwrap();
    state(source, "file", other.to_str().unwrap());
    home.run(&["component", "connect", source, id]);
    until(|| patch().contains("-first") && patch().contains("+second"));
    fs::write(&other, "third\n").unwrap();
    until(|| patch().contains("+third"));
}

#[test]
fn watcher_follows_shell_and_runner_requires_confirmation_in_new_directory() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let root = home.0.path();
    let next = root.join("project");
    fs::create_dir(&next).unwrap();
    let watch = home.run(&["component", "run", "watcher", "--pane", "pane-1"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let key = |id: &str, key: &str| home.run(&["send", "-b", id, "--key", key]);
    let shows = |id: &str, needle: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(needle)
    };
    for c in ["*", "*", "/", "*", ".", "r", "s"] {
        key(&watch, c);
    }
    until(|| shows(&watch, "matches"));
    key(&watch, "Enter");
    until(|| shows(&watch, "Watching"));
    let runner = home.run(&["component", "run", "runner", "--pane", &watch])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for c in ["p", "w", "d", "ctrl+a"] {
        key(&runner, c);
    }
    until(|| shows(&runner, "Auto-run ·"));
    home.run(&["send", "-b", "pane-1", "--submit", "cd project"]);
    until(|| home.run(&["component", "ports", &watch])["state"]["root"] == json!(next));
    until(|| shows(&runner, "Directory changed") && !shows(&runner, "Auto-run ·"));
    fs::create_dir(next.join("src")).unwrap();
    fs::write(next.join("src/main.rs"), "").unwrap();
    until(|| shows(&watch, "src/main.rs"));
    assert!(home.run(&["component", "ports", &runner])["state"]["latest"].is_null());
    key(&runner, "Enter");
    until(|| {
        home.run(&["component", "ports", &runner])["state"]["latest"]
            == format!("{}\n", next.display())
    });
}

#[test]
fn runner_coalesces_signals_and_streams_each_pipe_before_exit() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let root = home.0.path();
    fs::write(
        root.join("test"),
        "echo ran >> runs\necho out\necho err >&2\nwhile [ ! -f done ]; do sleep 0.05; done\n",
    )
    .unwrap();
    let runner = home.run(&["component", "run", "runner", "--pane", "pane-1"]);
    let id = runner["id"].as_str().unwrap();
    let send = || home.run(&["component", "signal", "pane-1", "run"]);
    let shows = |needle: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(needle)
    };
    let (_, mut output) = watch(&info, id, "stdout");
    let (_, mut error) = watch(&info, id, "stderr");
    for reader in [&output, &error] {
        reader
            .get_ref()
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
    }
    for c in ["s", "h", "Space", "t", "e", "s", "t"] {
        home.run(&["send", "-b", id, "--key", c]);
    }
    send();
    home.run(&["send", "-b", id, "--key", "ctrl+a"]);
    until(|| shows("Auto-run ·"));
    assert!(!root.join("runs").exists());
    send();
    assert_eq!(next(&mut output)["params"]["data"], "out\n");
    assert_eq!(next(&mut error)["params"]["data"], "err\n");
    for _ in 0..5 {
        send();
    }
    until(|| shows("Queued"));
    fs::write(root.join("done"), "").unwrap();
    until(|| shows("Exit 0"));
    assert_eq!(fs::read_to_string(root.join("runs")).unwrap(), "ran\nran\n");
}

#[test]
fn disconnected_costs_waits_for_a_source_after_restore() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "costs", "--pane", "pane-1"]);
    home.run(&["component", "disconnect", "pane-1", "pane-2"]);
    home.run(&["session", "stop", "work"]);
    home.run(&["open", "work"]);
    let inspect = || home.run(&["component", "inspect", "pane-2"]);
    until(|| {
        inspect()["text"]
            .as_str()
            .is_some_and(|s| s.contains("Connect a pane"))
    });
    assert_eq!(inspect()["scope"], "pane");
    assert_eq!(inspect()["source_panes"], json!([]));
    home.run(&[
        "-s",
        "work",
        "cost",
        "report",
        "--agent-session",
        "review",
        "--usd",
        "1.25",
        "--pane",
        "pane-1",
    ]);
    assert_eq!(home.run(&["component", "inputs", "pane-2"]), json!([]));
    home.run(&["component", "connect", "pane-1", "pane-2"]);
    until(|| {
        inspect()["text"]
            .as_str()
            .is_some_and(|s| s.contains("$1.25"))
    });
}

#[test]
fn prompt_auto_publish_waits_for_a_variable_and_submits_only_once() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let prompt = home.run(&["component", "run", "prompt-builder", "--pane", "pane-1"]);
    let id = prompt["id"].as_str().unwrap();
    let key = |key: &str| home.run(&["send", "-b", id, "--key", key]);
    for c in "echo {{text}}".chars() {
        let ch = c.to_string();
        key(if c == ' ' { "Space" } else { &ch });
    }
    let waiting = || {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains("Waiting for text")
    };
    until(waiting);
    key("Enter");
    until(waiting);
    key("ctrl+p");
    let publish = |s: &str| home.run(&["component", "state", "pane-1", "text", "--text", s]);
    publish("one >> sent");
    let sent = home.0.path().join("sent");
    until(|| fs::read_to_string(&sent).is_ok_and(|s| s == "one\n"));
    publish("two >> sent");
    until(|| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains("two")
    });
    assert_eq!(fs::read_to_string(sent).unwrap().lines().count(), 1);
}

#[test]
fn capture_follows_terminal_changes_only_after_opt_in() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let capture = home.run(&["component", "run", "window-capture", "--pane", "pane-1"]);
    let id = capture["id"].as_str().unwrap();
    let state = || home.run(&["component", "ports", id])["state"]["screenshot"].clone();
    until(|| state().is_string());
    let first = state();
    home.run(&["send", "-b", id, "--key", "a"]);
    home.run(&["send", "-b", "pane-1", "--submit", "echo capture-me"]);
    until(|| state() != first);
}

#[test]
fn program_ports_replay_state_and_deliver_one_shot_attention() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let (initial, mut attention) = watch(&info, "pane-1", "program.attention");
    assert!(initial["latest"].is_null());
    let blocked = || {
        home.run(&[
            "status",
            "--pane",
            "pane-1",
            "blocked",
            "Continue?",
            "--session-id",
            "demo",
            "--kind",
            "question",
        ])
    };
    assert_eq!(blocked()["changed"], true);
    assert_eq!(blocked()["changed"], false);
    assert_eq!(next(&mut attention)["params"]["data"]["kind"], "question");
    let (snapshot, mut status) = watch(&info, "pane-1", "program.status");
    assert_eq!(snapshot["latest"]["data"]["session_id"], "demo");
    assert!(watch(&info, "pane-1", "program.attention").0["latest"].is_null());
    let (_, mut done) = watch(&info, "pane-1", "program.completed");
    home.run(&["status", "--pane", "pane-1", "done", "Complete"]);
    assert_eq!(next(&mut done)["params"]["data"]["message"], "Complete");
    assert_eq!(next(&mut status)["params"]["data"]["state"], "done");
    home.run(&["status", "--pane", "pane-1", "clear"]);
    assert!(next(&mut status)["params"]["data"].is_null());
    home.run(&[
        "cost",
        "report",
        "--pane",
        "pane-1",
        "--session-id",
        "demo",
        "--usd",
        "0.125",
    ]);
    let usage = watch(&info, "pane-1", "program.usage").0;
    assert_eq!(usage["latest"]["data"]["usd_micros"], 125000);
    home.fails(&["component", "signal", "pane-1", "program.attention", "true"]);
    home.run(&[
        "send",
        "-b",
        "pane-1",
        "--submit",
        r"printf '\033]7501;state=error\007\033]7501;state=done\007'",
    ]);
    assert_eq!(next(&mut attention)["params"]["data"]["state"], "error");
    assert_eq!(next(&mut done)["params"]["sequence"], 2);
}

#[test]
fn output_links_are_not_inputs_and_rewiring_revokes_the_previous_target() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let capture = home.run(&["component", "run", "window-capture", "--pane", "pane-1"]);
    let id = capture["id"].as_str().unwrap();
    for _ in 0..2 {
        home.run(&["run", "--tab", "1", "--", "cat"]);
    }
    let route = || home.run(&["component", "ports", id])["destination"].clone();
    let text = |pane: &str| {
        home.run(&["capture", "-b", pane])["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for pane in ["pane-3", "pane-4"] {
        home.run(&["component", "connect", id, pane]);
        assert_eq!(route()["pane"], pane);
        until(|| text(pane).contains(".png"));
        let inputs = home.run(&["component", "inputs", id]);
        assert_eq!(inputs.as_array().unwrap().len(), 1);
        assert_eq!(inputs[0]["id"], "pane-1");
    }
    let old = text("pane-3");
    let send = |pane: &str| {
        request(
            UnixStream::connect(info["socket"].as_str().unwrap()).unwrap(),
            "pane.send",
            &json!({"id":pane,"output_from":id,"paste":true,"text":"stale"}),
        )
    };
    assert!(send("pane-3").is_err());
    home.run(&["component", "disconnect", id, "pane-4"]);
    assert!(route().is_null());
    assert!(send("pane-4").is_err());
    assert_eq!(text("pane-3"), old);
    home.fails(&["component", "connect", "pane-1", "pane-4"]);
}

#[test]
fn explorer_pastes_the_current_selection_only_on_request() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let path = home.0.path().join("notes.md");
    fs::write(&path, "hello").unwrap();
    home.run(&[
        "component",
        "state",
        "pane-1",
        "file",
        "--text",
        path.to_str().unwrap(),
    ]);
    home.run(&["component", "run", "explorer", "--pane", "pane-1"]);
    home.run(&["run", "--tab", "1", "--", "cat"]);
    home.run(&["component", "connect", "pane-2", "pane-3"]);
    until(|| home.run(&["component", "ports", "pane-2"])["state"]["file"] == json!(path));
    let text = || {
        home.run(&["capture", "-b", "pane-3"])["text"]
            .as_str()
            .unwrap()
            .replace('\n', "")
    };
    assert!(text().is_empty());
    home.run(&["send", "-b", "pane-2", "--key", "ctrl+y"]);
    until(|| text() == path.to_str().unwrap());
}

#[test]
fn prompt_output_takes_priority_over_the_source_terminal() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["component", "run", "prompt-builder", "--pane", "pane-1"]);
    home.run(&["run", "--tab", "1", "--", "cat"]);
    home.run(&["component", "connect", "pane-2", "pane-3"]);
    let key = |key: &str| home.run(&["send", "-b", "pane-2", "--key", key]);
    let view = || {
        home.run(&["component", "inspect", "pane-2"])["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    until(|| view().contains("Connected terminal"));
    let text = |pane: &str| {
        home.run(&["capture", "-b", pane])["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for letter in ["w", "o", "r", "k"] {
        key(letter);
    }
    key("Enter");
    until(|| view().contains("paste"));
    assert!(text("pane-3").is_empty());
    key("Enter");
    until(|| text("pane-3").contains("work"));
    assert!(!text("pane-1").contains("work"));
}

#[test]
fn runner_chains_require_auto_run_and_a_successful_exit() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let second = home.run(&["spawn"]);
    let open = |pane| {
        home.run(&["component", "run", "runner", "--pane", pane])["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = open("pane-1");
    let b = open(second["id"].as_str().unwrap());
    home.run(&["component", "connect", &a, &b]);
    let key = |id: &str, k| home.run(&["send", "-b", id, "--key", k]);
    let latest = |id: &str| home.run(&["component", "ports", id])["state"]["latest"].clone();
    for k in ["s", "h", "Space", "a"] {
        key(&a, k);
    }
    for k in ["s", "h", "Space", "b"] {
        key(&b, k);
    }
    let dir = home.0.path();
    fs::write(dir.join("b"), "echo ran >> log; echo done").unwrap();
    let (_, mut exits) = watch(&info, &a, "exit");
    exits
        .get_ref()
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut run = |cmd, expected| {
        fs::write(dir.join("a"), cmd).unwrap();
        key(&a, "Enter");
        assert_eq!(next(&mut exits)["params"]["data"], expected);
    };
    run("echo manual", 0);
    key(&b, "ctrl+a");
    run("echo failed; exit 1", 1);
    assert!(!dir.join("log").exists());
    run("echo passed", 0);
    until(|| latest(&b) == "done\n");
    assert_eq!(fs::read_to_string(dir.join("log")).unwrap(), "ran\n");
}

#[test]
fn project_views_receive_save_and_exit_signals() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let open = |name| {
        home.run(&["component", "run", name, "--pane", "pane-1"])["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let explorer = open("explorer");
    open("diff");
    open("worktrees");
    fs::write(home.0.path().join("report.txt"), "Build report").unwrap();
    let save = home.run(&[
        "component",
        "signal",
        "pane-1",
        "changed",
        r#"["report.txt"]"#,
    ]);
    assert_eq!(save["delivered"], 3);
    until(|| {
        home.run(&["component", "inspect", &explorer])["text"]
            .as_str()
            .unwrap()
            .contains("report.txt")
    });
    let exit = home.run(&[
        "component",
        "signal",
        "pane-1",
        "exit",
        "1",
        "--type",
        "i64",
    ]);
    assert_eq!(exit["delivered"], 3);
}

#[test]
fn diff_compares_published_prompts() {
    let home = Home::new();
    home.run(&["open", "work"]);
    let pane = home.run(&["component", "run", "diff", "--pane", "pane-1"]);
    let diff = pane["id"].as_str().unwrap();
    let send = |prompt| home.run(&["component", "state", "pane-1", "prompt", "--text", prompt]);
    assert_eq!(send("original")["delivered"], 1);
    let patch = || {
        home.run(&["component", "ports", diff])["state"]["diff"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    home.run(&["send", "-b", diff, "--key", "b"]);
    until(|| patch() == "No changes");
    send("reviewed");
    until(|| patch().contains("-original") && patch().contains("+reviewed"));
}

#[test]
fn voice_controls_partials_review_and_read_aloud() {
    let home = Home::new();
    home.config(
        r#"
        [voice]
        languages = ["en", "de"]
        recorder = ["sh","-c","yes voice | head -c 100000; sleep 30"]
        provider = ["printf", "hello {language}"]
        reader = ["sh", "-c", "cat > \"$HOME/read-back\""]
    "#,
    );
    let info = home.run(&["open", "work"]);
    let id = "pane-2";
    home.run(&["component", "run", "voice", "--pane", "pane-1"]);
    let key = |k| home.run(&["send", "-b", id, "--key", k]);
    let state = || home.run(&["component", "ports", id])["state"].clone();
    let signal = |kind| home.run(&["component", "signal", "pane-1", kind]);
    let shows = |s: &str| {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap()
            .contains(s)
    };
    until(|| state()["recording"] == false);
    signal("record");
    key("l");
    until(|| shows("de"));
    assert_eq!(state()["recording"], false);
    key("r");
    until(|| shows("Linked recording on"));
    signal("record");
    until(|| state()["recording"] == true);
    signal("cancel");
    until(|| state()["recording"] == false);
    let (_, mut reader) = watch(&info, id, "partial");
    reader
        .get_ref()
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    signal("record");
    until(|| state()["recording"] == true);
    assert_eq!(next(&mut reader)["params"]["data"], "hello de");
    signal("stop");
    until(|| shows("Review before sending"));
    assert!(state()["text"].is_null());
    let prompt = home.run(&["component", "run", "prompt-builder", "--pane", id]);
    for k in ["e", "x", "Enter", "Enter"] {
        key(k);
    }
    until(|| state()["text"] == "hello dex");
    let prompt = prompt["id"].as_str().unwrap();
    until(|| {
        home.run(&["component", "inspect", prompt])["text"]
            .as_str()
            .unwrap()
            .contains("{{text}}")
    });
    for k in ["x", "Enter", "Enter"] {
        home.run(&["send", "-b", prompt, "--key", k]);
    }
    until(|| {
        home.run(&["component", "ports", prompt])["state"]["prompt"]
            .as_str()
            .is_some_and(|s| s.contains("hello dex"))
    });
    home.run(&["send", "-b", "pane-1", "read this"]);
    key("s");
    until(|| {
        fs::read_to_string(home.0.path().join("read-back")).is_ok_and(|s| s.contains("read this"))
    });
}

#[test]
fn voice_selects_a_microphone_and_only_auto_publishes_final_text() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let dir = home.0.path();
    for (name, script) in [
        (
            "pw-dump",
            r#"echo '[{"info":{"props":{"media.class":"Audio/Source","node.name":"mic.usb","node.description":"Studio mic"}}}]'"#,
        ),
        (
            "pw-record",
            r#"echo "$@" > "$HOME/target"; yes voice | head -c 16000; sleep 30"#,
        ),
    ] {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    home.config(&format!(
        r#"
        font.size = 16
        env.PATH = "{}:/usr/bin:/bin"
        [voice]
        provider = ["printf", "spoken words"]
    "#,
        dir.display()
    ));
    home.run(&["open", "work"]);
    home.run(&["component", "run", "voice", "--pane", "pane-1"]);
    let key = |k| home.run(&["send", "-b", "pane-2", "--key", k]);
    let shows = |s: &str| {
        home.run(&["component", "inspect", "pane-2"])["text"]
            .as_str()
            .unwrap()
            .contains(s)
    };
    let state = || home.run(&["component", "ports", "pane-2"])["state"].clone();
    key("?");
    until(|| shows("Voice shortcuts"));
    key("Esc");
    key("m");
    until(|| shows("Studio mic"));
    key("Down");
    key("Enter");
    until(|| shows("Microphone · Studio mic"));
    assert!(!dir.join("target").exists());
    key("a");
    until(|| shows("Auto-publish on"));
    key("Space");
    until(|| shows("spoken words"));
    assert!(
        fs::read_to_string(dir.join("target"))
            .unwrap()
            .contains("--target=mic.usb")
    );
    assert!(state()["text"].is_null());
    key("Space");
    until(|| state()["text"] == "spoken words");
    key("Esc");
    until(|| shows("Auto-publish off"));
}
