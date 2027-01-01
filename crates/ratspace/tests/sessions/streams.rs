use super::Home;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratspace_client::{Change, Client, local};
use std::{path::Path, time::Duration};

#[test]
fn tui_forwards_shift_enter_separately_from_enter() {
    let home = Home::new();
    home.run(&["open", "inner"]);
    home.run(&["open", "outer"]);
    // Request extended keys like Codex does, then read the exact bytes from the PTY.
    home.run(&[
        "-s", "inner", "send", "-b", "pane-1", "--submit",
        r#"stty raw -echo; printf '\033[>7u%s%s' key ready; dd bs=1 count=8 of="$HOME/keys" 2>/dev/null"#,
    ]);
    home.run(&[
        "-s",
        "outer",
        "send",
        "-b",
        "pane-1",
        "--submit",
        r#""$RATSPACE_BIN" attach --tui inner"#,
    ]);
    super::until(|| {
        home.run(&["-s", "outer", "capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .contains("keyready")
    });
    for key in ["Shift+Enter", "Enter"] {
        home.run(&["-s", "outer", "send", "-b", "pane-1", "--key", key]);
    }
    let keys = home.0.path().join("keys");
    super::until(|| std::fs::metadata(&keys).is_ok_and(|f| f.len() == 8));
    assert_eq!(std::fs::read(keys).unwrap(), b"\x1b[13;2u\r");
}

fn connect(info: &serde_json::Value) -> Client {
    let mut c =
        Client::connect(local(Path::new(info["socket"].as_str().unwrap())).unwrap()).unwrap();
    c.socket()
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let Change::Workspace(w) = c.receive().unwrap() else {
        panic!("missing workspace")
    };
    assert_eq!(w.session, "streams");
    assert_eq!(w.tabs[0].panes, [1]);
    assert!(!w.generation.is_empty());
    c.sender.subscribe(vec![1], 120, 60).unwrap();
    c
}

fn next(c: &mut Client, b: &mut Option<ratatui::buffer::Buffer>) {
    loop {
        if let Change::Grid(1, update) = c.receive().unwrap() {
            update.apply(b).unwrap();
            return;
        }
    }
}

#[test]
fn an_empty_viewer_can_start_one_shell_without_a_pane_subscription() {
    let home = Home::new();
    let info = home.run(&["open", "streams"]);
    for action in ["split", "tab"] {
        let panes = home.run(&["pane", "list"]);
        home.run(&["close", panes[0]["id"].as_str().unwrap()]);
        super::until(|| home.run(&["workspace", "snapshot"])["mode"] == "splash");
        let mut client =
            Client::connect(local(Path::new(info["socket"].as_str().unwrap())).unwrap()).unwrap();
        client
            .socket()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert!(matches!(client.receive().unwrap(), Change::Workspace(w) if w.panes.is_empty()));
        for _ in 0..2 {
            client
                .sender
                .send(ratspace_protocol::Kind::Action, 0, action)
                .unwrap();
        }
        super::until(|| home.run(&["workspace", "snapshot"])["mode"] == "multiplexer");
        let panes = home.run(&["pane", "list"]);
        assert_eq!(panes.as_array().unwrap().len(), 1);
        assert!(panes[0]["command"].is_null());
    }
}

#[test]
fn remote_splits_keep_the_requested_direction_on_the_host() {
    let home = Home::new();
    let client = connect(&home.run(&["open", "streams"]));
    let panes = || home.run(&["pane", "list"]);
    for (action, count) in [("split-down", 2), ("split-right", 3)] {
        client
            .sender
            .send(ratspace_protocol::Kind::Action, 1, action)
            .unwrap();
        super::until(|| panes().as_array().unwrap().len() == count);
    }
    let panes = panes();
    let origin = &panes[0]["geometry"];
    let below = &panes[1]["geometry"];
    let right = &panes[2]["geometry"];
    assert_eq!(below["y"], origin["height"]);
    assert_eq!(below["x"], origin["x"]);
    assert_eq!(right["x"], origin["width"]);
    assert_eq!(right["y"], origin["y"]);
}

#[test]
fn the_focused_import_controls_the_grid_until_it_unsubscribes() {
    let home = Home::new();
    let info = home.run(&["open", "streams"]);
    let first = connect(&info);
    let mut second = connect(&info);
    let tx = second.sender.clone();
    let mut grid = None;
    let mut wait_for_grid = |cols, rows| loop {
        next(&mut second, &mut grid);
        second.sender.ack(1).unwrap();
        let area = grid.as_ref().unwrap().area;
        if (area.width, area.height) == (cols, rows) {
            break;
        }
    };
    // The first viewer never acknowledges its frame. It can still control
    // the PTY without blocking delivery of resized grids to the other viewer.
    tx.input(1, &Event::Resize(72, 18)).unwrap();
    wait_for_grid(72, 18);
    first.sender.input(1, &Event::Resize(101, 28)).unwrap();
    first.sender.input(1, &Event::FocusGained).unwrap();
    wait_for_grid(101, 28);
    first.sender.subscribe(vec![], 120, 60).unwrap();
    wait_for_grid(72, 18);
}

#[test]
fn stalled_viewer_does_not_block_input_or_other_subscribers() {
    let home = Home::new();
    let info = home.run(&["session", "create", "streams", "--size", "1280x720"]);
    let mut first = connect(&info);
    let mut second = connect(&info);
    let (mut a, mut b) = (None, None);
    // The PTY can echo keystrokes before the shell has even drawn its
    // prompt. Do not compare two different stages of shell startup.
    for (client, grid) in [(&mut first, &mut a), (&mut second, &mut b)] {
        loop {
            next(client, grid);
            if grid
                .as_ref()
                .unwrap()
                .content
                .iter()
                .any(|cell| !cell.symbol().trim().is_empty())
            {
                break;
            }
            client.sender.ack(1).unwrap();
        }
    }
    second.sender.ack(1).unwrap();
    for (client, ch) in [(first.sender.clone(), 'x'), (second.sender.clone(), 'y')] {
        client
            .input(
                1,
                &Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            )
            .unwrap();
        loop {
            next(&mut second, &mut b);
            second.sender.ack(1).unwrap();
            if b.as_ref()
                .unwrap()
                .content
                .iter()
                .any(|cell| cell.symbol() == ch.to_string())
            {
                break;
            }
        }
    }
    first.sender.ack(1).unwrap();
    next(&mut first, &mut a);
    assert_eq!(a, b);
    drop(first);
    drop(second);
    home.run(&["session", "stop", "streams"]);
}

#[test]
fn graphical_preview_is_downsampled_and_accepts_input() {
    let home = Home::new();
    let info = home.run(&["session", "create", "streams", "--size", "1280x720"]);
    let mut viewer = connect(&info);
    let mut grid = None;
    next(&mut viewer, &mut grid);
    viewer.sender.ack(1).unwrap();
    let socket =
        std::os::unix::net::UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap();
    let keys = super::client::exercise_with_buffer(socket, (320, 160), |roundtrip| {
        loop {
            if let Change::Grid(1, update) = viewer.receive().unwrap() {
                viewer.sender.ack(1).unwrap();
                if let Some(Some(image)) = update.image {
                    assert!(image.width <= 120 && image.height <= 60);
                    break;
                }
            }
        }
        viewer
            .sender
            .input(
                1,
                &Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(80));
        roundtrip();
        viewer.sender.close(1).unwrap();
    });
    assert!(keys.windows(2).any(|p| p == [45, 45]), "{keys:?}");
    home.run(&["session", "stop", "streams"]);
}

#[test]
fn import_shows_the_ssh_failure_instead_of_a_short_read() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = Home::new();
    let ssh = home.0.path().join("ssh");
    fs::write(
        &ssh,
        "#!/bin/sh\necho 'Permission denied (publickey).' >&2\nexit 255\n",
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let desk = home
        .command(&["session", "create", "desk"])
        .env("PATH", format!("{}:/usr/bin:/bin", home.0.path().display()))
        .output()
        .unwrap();
    assert!(
        desk.status.success(),
        "{}",
        String::from_utf8_lossy(&desk.stderr)
    );
    let attempt = || {
        let out = home
            .command(&["-s", "desk", "workspace", "import", "lab:work"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        String::from_utf8(out.stderr).unwrap()
    };
    let message = attempt();
    assert!(
        message.contains("SSH connection to lab:work") && message.contains("Permission denied"),
        "{message}"
    );
    assert!(!message.contains("fill whole buffer"));
    assert_eq!(
        message.contains("lab isn't paired for P2P"),
        cfg!(feature = "p2p")
    );
    assert_eq!(message.contains("ratspace pair"), cfg!(feature = "p2p"));
    fs::write(&ssh, "#!/bin/sh\nexit 1\n").unwrap();
    let message = attempt();
    assert!(
        message.contains("closed before the session handshake"),
        "{message}"
    );
    assert_eq!(message.contains("ratspace pair"), cfg!(feature = "p2p"));
    fs::write(ssh, "#!/bin/sh\necho RATSPACE_MISSING >&2\nexit 127\n").unwrap();
    let message = attempt();
    assert!(
        message.contains("Ratspace was not found on lab"),
        "{message}"
    );
    assert!(!message.contains("ratspace pair"));
}

#[test]
fn reciprocal_imports_do_not_reexport_or_close_the_original() {
    let home = Home::new();
    for name in ["bee", "laptop"] {
        home.run(&["session", "create", name]);
    }
    home.fails(&["-s", "bee", "workspace", "import", "local:bee"]);
    for (name, target) in [("bee", "local:laptop"), ("laptop", "local:bee")] {
        let v = home.run(&["-s", name, "workspace", "import", target]);
        assert_eq!(v["panes"], 1, "{v}");
        home.fails(&["-s", name, "workspace", "import", target]);
    }
    for (name, target) in [("bee", "local:laptop"), ("laptop", "local:bee")] {
        let v = home.run(&["-s", name, "workspace", "snapshot"]);
        assert_eq!(v["tabs"].as_array().unwrap().len(), 2, "{v}");
        let remote = v["panes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["remote"]["target"] == target)
            .unwrap();
        assert_eq!(remote["remote"]["connected"], true);
        let id = remote["id"].as_str().unwrap();
        home.run(&[
            "-s",
            name,
            "send",
            "-b",
            id,
            "echo projected-input",
            "--submit",
        ]);
        super::until(|| {
            home.run(&["-s", name, "capture", "-b", id])["text"]
                .as_str()
                .unwrap()
                .contains("projected-input")
        });
        home.run(&["-s", name, "workspace", "disconnect", target]);
        let v = home.run(&["-s", name, "workspace", "snapshot"]);
        assert_eq!(v["panes"].as_array().unwrap().len(), 1, "{v}");
    }
}

#[cfg(feature = "p2p")]
pub(super) struct Service(std::process::Child);

#[cfg(feature = "p2p")]
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(feature = "p2p")]
pub(super) fn peer(home: &Home, host: &str) -> Service {
    let service = Service(
        home.command(&["peer-host"])
            .env("RATSPACE_DEVICE_NAME", host)
            .env("RATSPACE_P2P_DIRECT_ONLY", "1")
            .spawn()
            .unwrap(),
    );
    super::until(|| home.0.path().join("ratspace-p2p/control.sock").exists());
    service
}

#[test]
#[cfg(feature = "p2p")]
fn pairing_one_way_denies_reverse_sessions_and_port_grants() {
    let a = Home::new();
    let b = Home::new();
    let _a = peer(&a, "server");
    let _b = peer(&b, "viewer");
    let ticket = a.run(&["pair"]);
    b.run(&["join", "--one-way", ticket["invitation"].as_str().unwrap()]);
    assert_eq!(b.run(&["devices"])[0]["inbound"], false);
    b.run(&["remotes", "server"]);
    a.fails(&["remotes", "viewer"]);
    b.fails(&["allow-port", "server", "8000"]);
}

#[test]
#[cfg(feature = "p2p")]
fn pairing_is_single_use_and_revocation_disconnects_live_import() {
    let a = Home::new();
    let b = Home::new();
    let _a = peer(&a, "bee");
    let _b = peer(&b, "laptop");
    let invite = a.run(&["pair"]);
    let ticket = invite["invitation"].as_str().unwrap();
    b.run(&["join", ticket]);
    b.fails(&["join", ticket]);
    assert_eq!(a.run(&["devices"])[0]["name"], "laptop");
    let paired = b.run(&["devices"]);
    assert_eq!(paired[0]["name"], "bee");
    assert_eq!(b.run(&["remotes"])[0]["device_id"], paired[0]["id"]);

    // Matching SSH aliases keep both transports. An SSH entry alone is not trust.
    std::fs::create_dir_all(b.0.path().join(".ssh")).unwrap();
    std::fs::write(b.0.path().join(".ssh/config"), "Host alpha bee *\n").unwrap();
    let hosts = b.run(&["remotes"]);
    assert_eq!(hosts.as_array().unwrap().len(), 2);
    assert_eq!(hosts[0]["paired"], false);
    assert_eq!(hosts[1]["paired"], true);
    assert_eq!(hosts[1]["transport"], "p2p");
    assert_eq!(hosts[1]["ssh"], true);
    let output = b.binary().arg("remotes").output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("P2P + SSH"), "{text}");
    assert!(text.find("bee").unwrap() < text.find("alpha").unwrap());
    assert!(!text.contains('\x1b'));
    b.run(&["session", "create", "desk"]);
    b.run(&["-s", "desk", "workspace", "import", "bee:work"]);
    b.run(&[
        "-s",
        "desk",
        "send",
        "-b",
        "pane-2",
        "echo through-peer",
        "--submit",
    ]);
    super::until(|| {
        b.run(&["-s", "desk", "capture", "-b", "pane-2"])["text"]
            .as_str()
            .unwrap()
            .contains("through-peer")
    });
    let inbox = b.run(&[
        "-s",
        "desk",
        "component",
        "run",
        "notifications",
        "--pane",
        "pane-2",
    ]);
    let inbox = inbox["id"].as_str().unwrap();
    b.run(&[
        "-s",
        "desk",
        "send",
        "-b",
        "pane-2",
        "--submit",
        r#"printf '\033]9;Turn finished\007'"#,
    ]);
    super::until(|| {
        b.run(&["-s", "desk", "component", "inspect", inbox])["text"]
            .as_str()
            .unwrap_or("")
            .contains("Turn finished")
    });
    let costs = b.run(&[
        "-s",
        "desk",
        "component",
        "run",
        "costs",
        "--pane",
        "pane-2",
    ]);
    assert_eq!(costs["remote"], "bee:work");
    assert_eq!(costs["source_pane"], "pane-2");
    assert_eq!(costs["ready"], true);
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
    };
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = http.local_addr().unwrap().port().to_string();
    let local = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    b.run(&[
        "-s",
        "desk",
        "workspace",
        "forward",
        "bee:work",
        &port,
        "--local",
        &local,
    ]);
    let read = || {
        let mut client = TcpStream::connect(format!("127.0.0.1:{local}")).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        client.write_all(b"ping").unwrap();
        let mut buf = [0; 4];
        client.read_exact(&mut buf).map(|_| buf)
    };
    assert!(read().is_err(), "no port access before a grant");
    a.run(&["allow-port", "laptop", &port]);
    std::thread::spawn(move || {
        let (mut client, _) = http.accept().unwrap();
        let mut buf = [0; 4];
        client.read_exact(&mut buf).unwrap();
        client.write_all(&buf).unwrap();
    });
    assert_eq!(read().unwrap(), *b"ping");
    a.run(&["allow-port", "laptop", &port, "--remove"]);
    assert!(read().is_err(), "removed grant still permits new tunnels");
    assert_eq!(
        b.run(&["-s", "desk", "workspace", "imports"])[0]["connected"],
        true
    );
    b.run(&[
        "-s",
        "desk",
        "workspace",
        "forward",
        "bee:work",
        &port,
        "--local",
        &local,
        "--stop",
    ]);
    a.run(&["devices", "--revoke", "laptop"]);
    super::until(|| b.run(&["-s", "desk", "workspace", "imports"])[0]["connected"] == false);
    assert_eq!(a.run(&["devices"]), serde_json::json!([]));
    let out = b.command(&["remotes", "bee"]).output().unwrap();
    assert!(!out.status.success());
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(message.contains("Pair the devices again"), "{message}");
}

#[test]
fn remote_state_replays_and_updates_an_existing_local_component() {
    let home = Home::new();
    home.run(&["session", "create", "a"]);
    home.run(&["session", "create", "b"]);
    let publish = |file: &str| {
        home.run(&[
            "-s",
            "a",
            "component",
            "state",
            "pane-1",
            "file",
            "--text",
            file,
        ])
    };
    publish("first");
    home.run(&["-s", "b", "workspace", "import", "local:a"]);
    let explorer = home.run(&[
        "-s",
        "b",
        "component",
        "run",
        "explorer",
        "--pane",
        "pane-1",
        "--scope",
        "workspace",
    ]);
    let id = explorer["id"].as_str().unwrap();
    home.run(&["-s", "b", "component", "connect", "pane-2", id]);
    let check = |value: &str| {
        super::until(|| {
            home.run(&["-s", "b", "component", "inputs", id])
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["state"]["file"] == value)
        })
    };
    check("first");
    let inputs: Vec<ratspace_component::workspace::Input> =
        serde_json::from_value(home.run(&["-s", "b", "component", "inputs", id])).unwrap();
    let input = inputs.iter().find(|i| i.id == "pane-2").unwrap();
    assert!(input.is_terminal());
    let origin = input.remote.as_ref().unwrap();
    assert_eq!(origin.target, "local:a");
    assert_eq!(origin.pane, "pane-1");
    publish("second");
    check("second");
}

#[test]
fn snapshot_reuses_live_mirrors_and_reconnects_after_disconnect() {
    let home = Home::new();
    home.run(&["session", "create", "a"]);
    home.run(&["session", "create", "b"]);
    let run = |args: &[&str]| home.run(&[&["-s", "b"][..], args].concat());
    run(&["workspace", "import", "local:a"]);
    run(&["mode", "space", "--fit"]);
    run(&["snapshot", "save", "shared", "--panes", "pane-1,pane-2"]);
    let ids = run(&["snapshot", "restore", "shared"]);
    assert!(
        ids["panes"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("pane-2"))
    );
    run(&["workspace", "disconnect", "local:a"]);
    run(&["snapshot", "export", "shared", "copy.json"]);
    run(&["snapshot", "import", "copy.json", "untrusted"]);
    home.fails(&["-s", "b", "snapshot", "restore", "untrusted"]);
    assert!(
        run(&["workspace", "imports"])
            .as_array()
            .unwrap()
            .is_empty()
    );
    let restored = run(&["snapshot", "restore", "shared"]);
    let imports = run(&["workspace", "imports"]);
    assert_eq!(imports[0]["connected"], true);
    assert_eq!(imports[0]["all"], false);
    let mirror = &imports[0]["panes"]["pane-1"];
    assert_ne!(mirror, "pane-2");
    assert!(restored["panes"].as_array().unwrap().contains(mirror));
    assert_eq!(
        home.run(&["-s", "a", "pane", "list"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn offscreen_import_forwards_status_and_answers_only_the_current_request() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    home.run(&["-s", "desk", "workspace", "import", "local:work"]);
    home.run(&["-s", "desk", "pane", "focus", "pane-1"]);
    home.run(&[
        "-s", "work", "status", "--pane", "pane-1", "working", "Building",
    ]);
    let child = home
        .command(&["-s", "work", "ask", "--pane", "pane-1", "Run tests?"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let inspect = || home.run(&["-s", "desk", "pane", "inspect", "pane-2"]);
    super::until(|| {
        let p = inspect();
        p["approval"]["question"] == "Run tests?" && p["statuses"][0]["message"] == "Building"
    });
    let answer = ["-s", "desk", "answer", "pane-2", "1", "approve"];
    home.fails(&["-s", "desk", "answer", "pane-2", "2", "approve"]);
    home.run(&answer);
    super::until(|| inspect()["approval"].is_null());
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()["approved"],
        true
    );
    home.fails(&answer);
}

#[test]
fn import_summary_points_to_the_local_tabs_and_json_remains_opt_in() {
    let home = Home::new();
    home.run(&["open", "desk"]);
    home.run(&["open", "work"]);
    home.run(&["-s", "work", "run", "--tab", "2", "--", "sh"]);
    let import = |args: &[&str]| {
        let output = home
            .binary()
            .args(["-s", "desk", "workspace", "import", "local:work"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(
        import(&["--pane", "pane-1"]),
        "Imported 1 pane from local:work into local tab 1.\n"
    );
    let tab: serde_json::Value = serde_json::from_str(&import(&["--tab", "1", "--json"])).unwrap();
    assert_eq!(tab["target"], "local:work");
    assert_eq!(tab["tabs"], 1);
    assert_eq!(tab["panes"], 1);
    assert_eq!(tab["local_tabs"], serde_json::json!(["2"]));
    assert_eq!(
        import(&[]),
        "Imported 2 panes from local:work into local tabs 2 and 3.\n"
    );
}

#[test]
fn selective_import_uses_one_connection_and_follows_tab_membership() {
    let home = Home::new();
    home.run(&["session", "create", "desk"]);
    home.run(&["session", "create", "work"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let host = |args: &[&str]| home.run(&[&["-s", "work"][..], args].concat());
    let spawn = |tab: &str, name: &str| host(&["run", "--tab", tab, "--label", name, "--", "sh"]);
    spawn("2", "build");
    spawn("2", "logs");
    let list = local(&["workspace", "browse", "local:work"]);
    let tab = &list["tabs"][1];
    let tab_id = tab["id"].as_str().unwrap();
    let pane = tab["panes"][0]["id"].as_str().unwrap();
    assert_eq!(tab["panes"].as_array().unwrap().len(), 2);
    assert_eq!(local(&["workspace", "imports"]), serde_json::json!([]));
    home.fails(&[
        "-s",
        "desk",
        "workspace",
        "import",
        "local:work",
        "--tab",
        "99",
    ]);
    assert_eq!(local(&["workspace", "imports"]), serde_json::json!([]));
    let import =
        |args: &[&str]| local(&[&["workspace", "import", "local:work"][..], args].concat());
    import(&["--pane", pane]);
    let snapshot = || local(&["workspace", "snapshot"]);
    let start = snapshot();
    assert_eq!(start["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(start["panes"].as_array().unwrap().len(), 2);
    let links = || local(&["workspace", "imports"]);
    let id = links()[0]["panes"][pane].clone();
    assert!(id.is_string());
    import(&["--tab", tab_id]);
    let next = snapshot();
    assert_eq!(next["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(next["tabs"][1]["panes"].as_array().unwrap().len(), 2);
    assert_eq!(links()[0]["panes"][pane], id);
    spawn("1", "unrelated");
    spawn("2", "tests");
    let count = || snapshot()["panes"].as_array().unwrap().len();
    super::until(|| count() == 4);
    host(&["move", "tests", "--tab", "1"]);
    super::until(|| count() == 3);
    host(&["move", "tests", "--tab", "2"]);
    super::until(|| count() == 4);
    import(&[]);
    assert_eq!(count(), 6);
    assert_eq!(links().as_array().unwrap().len(), 1);
    local(&["workspace", "disconnect", "local:work"]);
    assert_eq!(count(), 1);
    assert_eq!(host(&["pane", "list"]).as_array().unwrap().len(), 5);
}

#[test]
fn remote_focus_reaches_programs_that_request_it() {
    let home = Home::new();
    let info = home.run(&["session", "create", "streams"]);
    let viewer = connect(&info);
    home.run(&["send","-b","pane-1","--submit",r#"stty raw -echo; printf '\033[?1004h'; dd bs=1 count=9 of=focus 2>/dev/null; printf '\033[?1004l'; stty sane"#]);
    let read = || std::fs::read(home.0.path().join("focus")).unwrap_or_default();
    super::until(|| read() == b"\x1b[O");
    viewer.sender.input(1, &Event::FocusGained).unwrap();
    super::until(|| read() == b"\x1b[O\x1b[I");
    viewer.sender.subscribe(vec![], 120, 60).unwrap();
    super::until(|| read() == b"\x1b[O\x1b[I\x1b[O");
}

#[test]
fn selective_import_launches_components_at_source_and_keeps_notifications_local() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let host = |args: &[&str]| home.run(&[&["-s", "work"][..], args].concat());
    host(&[
        "send",
        "-b",
        "pane-1",
        "--submit",
        "mkdir remote-project && cd remote-project && touch only-on-server.txt && echo ready-now",
    ]);
    super::until(|| {
        home.0
            .path()
            .join("remote-project/only-on-server.txt")
            .exists()
    });
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    let open = |name: &str, source: &str| local(&["component", "run", name, "--pane", source]);
    let first = open("explorer", "pane-2");
    let id = first["id"].as_str().unwrap();
    assert_eq!(first["source_pane"], "pane-2");
    assert_eq!(first["remote"], "local:work");
    super::until(|| {
        local(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap_or("")
            .contains("only-on-server.txt")
    });
    assert_eq!(host(&["pane", "list"])[1]["component"], "explorer");
    let again = open("explorer", "pane-2");
    assert_eq!(again["id"], id);
    assert_eq!(again["reloaded"], true);
    let picker = open("picker", "pane-2");
    let processes = local(&[
        "component",
        "run",
        "processes",
        "--pane",
        picker["id"].as_str().unwrap(),
        "--popup",
    ]);
    assert_eq!(
        local(&["pane", "inspect", processes["id"].as_str().unwrap()])["floating"],
        true
    );
    assert_eq!(processes["remote"], "local:work");
    assert_eq!(processes["source_pane"], "pane-2");
    let notifications = open("notifications", "pane-2");
    assert!(notifications["pid"].is_number());
    assert_eq!(notifications["source_pane"], "pane-2");
    assert_eq!(host(&["pane", "list"]).as_array().unwrap().len(), 3);
    assert!(
        !local(&["pane", "list"])
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["component"] == "picker")
    );
}

#[test]
fn remote_component_connections_change_the_owner_graph() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let host = |args: &[&str]| home.run(&[&["-s", "work"][..], args].concat());
    local(&["workspace", "import", "local:work"]);
    let open = |name: &str| local(&["component", "run", name, "--pane", "pane-2"]);
    let explorer = open("explorer");
    let prompt = open("prompt-builder");
    let a = explorer["id"].as_str().unwrap();
    let b = prompt["id"].as_str().unwrap();
    let graph = |has: bool| {
        super::until(|| {
            host(&["pane", "inspect", "pane-3"])["source_panes"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("pane-2"))
                == has
                && local(&["pane", "inspect", b])["source_panes"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!(a))
                    == has
        });
    };
    local(&["component", "connect", a, b]);
    graph(true);
    local(&["component", "disconnect", a, b]);
    graph(false);
    local(&["component", "connect", a, "pane-2"]);
    super::until(|| {
        host(&["pane", "inspect", "pane-2"])["destination"]["pane"] == "pane-1"
            && local(&["pane", "inspect", a])["destination"]["pane"] == "pane-2"
    });
    local(&["component", "disconnect", a, "pane-2"]);
    super::until(|| {
        host(&["pane", "inspect", "pane-2"])["destination"].is_null()
            && local(&["pane", "inspect", a])["destination"].is_null()
    });
}

#[test]
fn the_active_viewer_sizes_sibling_components_even_with_a_newer_mirror() {
    let home = Home::new();
    let info = home.run(&["open", "streams"]);
    let id = home.run(&["component", "run", "costs"])["id"].clone();
    assert_eq!(id, "pane-2");
    let viewer = |cols| {
        let mut c =
            Client::connect(local(Path::new(info["socket"].as_str().unwrap())).unwrap()).unwrap();
        assert!(matches!(c.receive().unwrap(), Change::Workspace(_)));
        c.sender.subscribe(vec![1, 2], 120, 60).unwrap();
        c.sender.input(2, &Event::Resize(cols, 24)).unwrap();
        c
    };
    let ready = |cols: u16| {
        super::until(|| {
            let c = home.run(&["component", "inspect", "pane-2"]);
            c["cols"] == cols && c["rows"] == 24 && c["ready"] == true
        });
    };
    let desk = viewer(100);
    ready(100);
    let other = viewer(60);
    ready(60);
    desk.sender.input(1, &Event::FocusGained).unwrap();
    ready(100);
    other.sender.input(2, &Event::FocusGained).unwrap();
    ready(60);
    other.sender.subscribe(vec![], 120, 60).unwrap();
    ready(100);
}

#[test]
fn imported_costs_follow_codex_resume_all_outside_the_launch_directory() {
    use std::{fs, io::Write};
    let home = Home::new();
    let root = home.0.path();
    let codex = root.join(".codex");
    fs::create_dir_all(codex.join("app-server-daemon")).unwrap();
    fs::create_dir_all(codex.join("sessions")).unwrap();
    fs::write(
        codex.join("app-server-daemon/daemon.pid"),
        format!(r#"{{"pid":{}}}"#, std::process::id()),
    )
    .unwrap();
    // Only the shared daemon (this test) has the live rollout open.
    let path = codex.join("sessions/rollout-test.jsonl");
    let mut log = fs::File::create(&path).unwrap();
    writeln!(
        log,
        r#"{{"type":"turn_context","payload":{{"model":"gpt-5.4"}}}}"#
    )
    .unwrap();
    let report = |log: &mut fs::File, n| {
        writeln!(
            log,
            "{}",
            serde_json::json!({"type":"token_usage_record","payload":{
                "thread_token_usage":{"input_tokens":n, "output_tokens":11}
            }})
        )
        .unwrap();
    };
    report(&mut log, 1234);
    let db = rusqlite::Connection::open(codex.join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE threads(cwd TEXT, rollout_path TEXT, archived INTEGER, updated_at INTEGER, name TEXT)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO threads VALUES(?1,?2,0,1,'demo')",
        [
            root.join("project").to_str().unwrap(),
            path.to_str().unwrap(),
        ],
    )
    .unwrap();
    std::os::unix::fs::symlink("/bin/sh", root.join("codex")).unwrap();
    home.run(&["open", "work"]);
    home.run(&["open", "desk"]);
    // Keep the shell alive as "codex" instead of letting it exec sleep.
    let command = r#"exec ./codex -c 'printf "\033[2J\033[999;1HGPT-6 high · ~/project · demo"; sleep 30; :' resume --all"#;
    home.run(&["-s", "work", "send", "-b", "pane-1", "--submit", command]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    let costs = local(&["component", "run", "costs", "--pane", "pane-2"]);
    assert_eq!(costs["remote"], "local:work");
    let view = || {
        local(&["component", "inspect", costs["id"].as_str().unwrap()])["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    super::until(|| view().contains("1.23K") && view().contains("test  demo"));
    report(&mut log, 5678);
    super::until(|| view().contains("5.68K"));
}

#[test]
fn retry_reimports_only_selected_panes_after_a_restart() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["-s", "work", "spawn"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let link = || local(&["workspace", "imports"])[0].clone();
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    local(&["workspace", "clipboard", "on", "--target", "local:work"]);
    let before = link();
    assert_eq!(before["clipboard"], true);
    home.fails(&["-s", "desk", "retry", "local:work"]);
    home.run(&["session", "stop", "work"]);
    super::until(|| link()["connected"] == false);
    home.fails(&["-s", "desk", "retry"]);
    assert_eq!(link()["panes"], before["panes"]);
    let host = home.run(&["open", "work"]);
    let result = local(&["retry"]);
    assert_eq!(result["target"], "local:work");
    assert_eq!(result["replaced"], true);
    let after = link();
    assert_eq!(after["connected"], true);
    assert_eq!(after["clipboard"], false);
    assert_eq!(after["panes"].as_object().unwrap().len(), 1);
    let id = after["panes"]["pane-1"].as_str().unwrap();
    assert_ne!(before["panes"]["pane-1"], id);
    assert_eq!(local(&["pane", "list"]).as_array().unwrap().len(), 2);
    assert_eq!(
        home.run(&["session", "inspect", "work"])["pid"],
        host["pid"]
    );
    home.run(&[
        "-s",
        "work",
        "status",
        "--pane",
        "pane-1",
        "working",
        "Reconnected",
    ]);
    super::until(|| local(&["pane", "inspect", id])["statuses"][0]["message"] == "Reconnected");
}

#[test]
fn retry_requires_a_target_when_multiple_workspaces_are_offline() {
    let home = Home::new();
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    for name in ["work", "other"] {
        home.run(&["open", name]);
        local(&["workspace", "import", &format!("local:{name}")]);
        home.run(&["session", "restart", name]);
    }
    let links = || local(&["workspace", "imports"]);
    super::until(|| {
        links()
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["connected"] == false)
    });
    home.fails(&["-s", "desk", "retry"]);
    home.fails(&["-s", "desk", "retry", "local:unknown"]);
    let result = local(&["workspace", "retry", "local:work"]);
    assert_eq!(result["replaced"], true);
    for link in links().as_array().unwrap() {
        assert_eq!(link["connected"], link["target"] == "local:work");
    }
}

#[test]
fn restart_preserves_selected_imports_and_local_ids() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["-s", "work", "spawn"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:work", "--pane", "pane-2"]);
    local(&["workspace", "clipboard", "on", "--target", "local:work"]);
    let before = local(&["workspace", "imports"])[0].clone();
    local(&["mode", "space", "--fit"]);
    home.run(&["session", "restart", "desk"]);
    super::until(|| local(&["workspace", "imports"])[0]["connected"] == true);
    let after = local(&["workspace", "imports"])[0].clone();
    assert_eq!(before["panes"], after["panes"]);
    assert_eq!(after["clipboard"], false);
    assert_eq!(local(&["workspace", "snapshot"])["mode"], "space");
    home.run(&["session", "stop", "work"]);
    home.run(&["session", "restart", "desk"]);
    let link = || local(&["workspace", "imports"])[0].clone();
    assert_eq!(link()["panes"], before["panes"]);
    assert_eq!(link()["connected"], false);
    home.run(&["open", "work"]);
    local(&["retry"]);
    assert_eq!(link()["connected"], true);
}

#[test]
fn upgrade_both_hosts_keeps_remote_shell_and_component_connected() {
    let home = Home::new();
    home.run(&["open", "work"]);
    home.run(&["-s", "work", "spawn"]);
    home.run(&[
        "-s",
        "work",
        "component",
        "run",
        "costs",
        "--pane",
        "pane-2",
    ]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:work", "--pane", "pane-2"]);
    local(&["workspace", "import", "local:work", "--pane", "pane-3"]);
    let imports = || local(&["workspace", "imports"])[0].clone();
    let before = imports();
    let orig = home.run(&["-s", "work", "pane", "inspect", "pane-2"]);
    home.run(&["session", "upgrade", "work"]);
    home.run(&["session", "upgrade", "desk"]);
    super::until(|| imports()["connected"] == true);
    assert_eq!(before["panes"], imports()["panes"]);
    let shell = before["panes"]["pane-2"].as_str().unwrap();
    let costs = before["panes"]["pane-3"].as_str().unwrap();
    super::until(|| {
        local(&["pane", "inspect", costs])["source_panes"] == serde_json::json!([shell])
    });
    assert_eq!(
        orig["pid"],
        home.run(&["-s", "work", "pane", "inspect", "pane-2"])["pid"]
    );
    home.run(&[
        "-s",
        "work",
        "status",
        "--pane",
        "pane-2",
        "working",
        "after upgrade",
    ]);
    super::until(|| {
        local(&["pane", "inspect", shell])["statuses"][0]["message"] == "after upgrade"
    });
}

#[test]
fn remote_spawn_runs_program_arguments_literally_on_the_host() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    let created = home.run(&[
        "-s",
        "desk",
        "workspace",
        "spawn",
        "local:work",
        "--",
        "sh",
        "-c",
        "echo \"$1\" > output; read x",
        "tool",
        "$(touch unsafe)",
    ]);
    assert_eq!(created["remote_pane"], "pane-2");
    super::until(|| home.0.path().join("output").exists());
    assert_eq!(
        std::fs::read_to_string(home.0.path().join("output")).unwrap(),
        "$(touch unsafe)\n"
    );
    assert!(!home.0.path().join("unsafe").exists());
}

#[test]
fn remote_spawn_imports_only_the_new_shell_and_preserves_its_directory() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let host = |args: &[&str]| home.run(&[&["-s", "work"][..], args].concat());
    host(&[
        "send",
        "-b",
        "pane-1",
        "--submit",
        "mkdir project && cd project && touch ready",
    ]);
    super::until(|| home.0.path().join("project/ready").exists());
    host(&["spawn", "--tab", "2"]);
    let spawn = ["-s", "desk", "workspace", "spawn", "local:work"];
    home.fails(&[&spawn[..], &["--tab", "99"]].concat());
    home.fails(&[&spawn[..], &["--pane", "pane-99"]].concat());
    assert_eq!(local(&["workspace", "imports"]), serde_json::json!([]));
    let created = local(&["workspace", "spawn", "local:work", "--pane", "pane-1"]);
    assert_eq!(created["remote_pane"], "pane-3");
    let id = created["id"].as_str().unwrap();
    let local_panes = local(&["pane", "list"]);
    assert_eq!(local_panes.as_array().unwrap().len(), 2);
    assert_eq!(local(&["pane", "inspect", id])["focused"], true);
    assert_eq!(
        local(&["workspace", "imports"])[0]["panes"],
        serde_json::json!({"pane-3":id})
    );
    assert_eq!(
        host(&["pane", "inspect", "pane-3"])["tab"],
        host(&["pane", "inspect", "pane-1"])["tab"]
    );
    local(&["send", "-b", id, "--submit", "touch new-shell"]);
    super::until(|| home.0.path().join("project/new-shell").exists());

    let second = local(&["workspace", "spawn", "local:work", "--tab", "2"]);
    assert_eq!(second["remote_pane"], "pane-4");
    assert_eq!(
        host(&["pane", "inspect", "pane-4"])["tab"],
        host(&["pane", "inspect", "pane-2"])["tab"]
    );
    assert_eq!(
        local(&["workspace", "imports"]).as_array().unwrap().len(),
        1
    );
    assert_eq!(local(&["pane", "list"]).as_array().unwrap().len(), 3);

    local(&["workspace", "import", "local:work"]);
    let third = local(&["workspace", "spawn", "local:work"]);
    assert_eq!(third["remote_pane"], "pane-5");
    assert_eq!(
        local(&["pane", "inspect", third["id"].as_str().unwrap()])["focused"],
        true
    );
    assert_eq!(local(&["pane", "list"]).as_array().unwrap().len(), 6);
}

#[test]
fn remote_spawn_recovers_an_empty_session() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    home.run(&["-s", "work", "close", "pane-1"]);
    super::until(|| home.run(&["-s", "work", "pane", "list"]) == serde_json::json!([]));
    let created = home.run(&["-s", "desk", "workspace", "spawn", "local:work"]);
    assert_eq!(created["target"], "local:work");
    let host = home.run(&["-s", "work", "pane", "list"]);
    assert_eq!(host.as_array().unwrap().len(), 1);
    assert_eq!(host[0]["id"], created["remote_pane"]);
}

#[test]
fn persistent_viewers_leave_room_for_control_calls() {
    let home = Home::new();
    let info = home.run(&["open", "streams"]);
    let viewers: Vec<_> = (0..16).map(|_| connect(&info)).collect();
    let socket = Path::new(info["socket"].as_str().unwrap());
    assert!(Client::connect(local(socket).unwrap()).is_err());
    assert_eq!(home.run(&["pane", "list"])[0]["id"], "pane-1");
    drop(viewers);
}

/// Exercise real PTY echo and frame acknowledgements over a constrained ordered
/// transport. No privileges or changes to the host network are needed.
#[test]
#[ignore = "wall clock network benchmark"]
fn constrained_link_echo() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        thread,
        time::Instant,
    };
    let home = Home::new();
    let info = home.run(&["open", "streams"]);
    let server = local(Path::new(info["socket"].as_str().unwrap())).unwrap();
    let (client, proxy) = UnixStream::pair().unwrap();
    let relay = |mut from: UnixStream, mut to: UnixStream| {
        thread::spawn(move || {
            let mut buf = [0; 8192];
            for i in 0.. {
                let Ok(n @ 1..) = from.read(&mut buf) else {
                    break;
                };
                // 1 Mbit/s, 40 ms per leg, jitter and periodic retransmission stalls.
                let delay = [35, 40, 45, 38, 42][i % 5] + if i % 17 == 16 { 120 } else { 0 };
                thread::sleep(Duration::from_micros(delay * 1000 + n as u64 * 8));
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = to.shutdown(std::net::Shutdown::Write);
        })
    };
    let _up = relay(proxy.try_clone().unwrap(), server.try_clone().unwrap());
    let _down = relay(server, proxy);
    let mut viewer = Client::connect(client).unwrap();
    viewer
        .socket()
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    viewer.sender.subscribe(vec![1], 120, 60).unwrap();
    let mut grid = None;
    next(&mut viewer, &mut grid);
    let mut times = vec![];
    for i in 1..=24 {
        viewer.sender.ack(1).unwrap();
        let start = Instant::now();
        viewer
            .sender
            .input(
                1,
                &Event::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)),
            )
            .unwrap();
        loop {
            next(&mut viewer, &mut grid);
            if grid
                .as_ref()
                .unwrap()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
                .contains(&"z".repeat(i))
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(3));
            viewer.sender.ack(1).unwrap();
        }
        times.push(start.elapsed());
    }
    times.sort();
    println!(
        "constrained echo median {:?}, p95 {:?}",
        times[12], times[22]
    );
}
