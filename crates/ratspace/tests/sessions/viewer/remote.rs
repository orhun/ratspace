use super::{Home, UnixStream, Value, Viewer, json, request, until};

#[test]
fn retry_shortcut_refreshes_a_stalled_link_without_replacing_the_shell() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = Home::new();
    let dir = home.0.path();
    let ssh = dir.join("ssh");
    // Keep the first bridge alive while making subsequent dials fail.
    fs::write(
        &ssh,
        "#!/bin/sh\n[ -f \"$HOME/offline\" ] && exit 1\nexec \"$TEST_RATSPACE\" bridge server\n",
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    home.run(&["open", "server"]);
    let info = home
        .command(&["open", "viewer"])
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .env("TEST_RATSPACE", env!("CARGO_BIN_EXE_ratspace"))
        .output()
        .unwrap();
    assert!(info.status.success());
    let viewer = Viewer::attach(&serde_json::from_slice(&info.stdout).unwrap());
    viewer.send(json!("Ready"));
    let local = |args: &[&str]| home.run(&[&["-s", "viewer"][..], args].concat());
    local(&["workspace", "import", "lab:server", "--pane", "pane-1"]);
    let screen = || {
        local(&["component", "inspect", "pane-2"])["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    home.run(&[
        "-s",
        "server",
        "send",
        "-b",
        "pane-1",
        "--submit",
        "export MARK=survived",
    ]);
    until(|| screen().contains("survived"));
    fs::write(dir.join("offline"), "").unwrap();
    viewer.shortcut(27, true); // Super+Shift+R
    until(|| screen().contains("Reconnecting"));
    assert!(screen().contains("Super+Shift+R"));
    assert_eq!(local(&["workspace", "imports"])[0]["connected"], false);
    fs::remove_file(dir.join("offline")).unwrap();
    viewer.shortcut(27, true);
    until(|| local(&["workspace", "imports"])[0]["connected"] == true);
    home.run(&[
        "-s",
        "server",
        "send",
        "-b",
        "pane-1",
        "--submit",
        "echo link-$MARK",
    ]);
    until(|| screen().contains("link-survived"));
    assert!(!screen().contains("Reconnecting"));
}

fn project(home: &Home, desktop: bool) -> Viewer {
    let info = home.run(&["open", "viewer"]);
    if desktop {
        home.run(&["-s", "viewer", "close", "pane-1"]);
    }
    request(
        UnixStream::connect(info["socket"].as_str().unwrap()).unwrap(),
        "workspace.import",
        &json!({"target":"local:server", "desktop":desktop}),
    )
    .unwrap();
    let viewer = Viewer::attach(&info);
    viewer.send(json!("Ready"));
    viewer
}

#[test]
fn attached_numbered_tab_opens_and_closes_on_its_host() {
    for mode in ["multiplexer", "space"] {
        let home = Home::new();
        home.config("compositor.animations.enabled = false\nbar.command = []");
        home.run(&["open", "server"]);
        let viewer = project(&home, true);
        let state = |name| home.run(&["-s", name, "workspace", "snapshot"]);
        home.run(&["-s", "viewer", "mode", mode]);
        viewer.shortcut(13, false); // 4
        until(|| state("viewer")["tabs"][1]["number"] == "4");
        assert_eq!(state("server")["panes"].as_array().unwrap().len(), 1);
        viewer.shortcut(36, false); // Enter
        until(|| state("viewer")["panes"].as_array().unwrap().len() == 2);
        let local = state("viewer");
        assert_eq!(local["panes"][1]["remote"]["target"], "local:server");
        assert_eq!(local["tabs"][1]["number"], "4");
        assert_eq!(local["tabs"][1]["focused"], true);
        assert_eq!(state("server")["tabs"][1]["number"], "4");
        viewer.shortcut(57, false); // N
        until(|| state("viewer")["panes"].as_array().unwrap().len() == 3);
        assert_eq!(
            state("server")["tabs"][1]["panes"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        viewer.shortcut(24, false); // Q
        until(|| state("viewer")["panes"].as_array().unwrap().len() == 2);
        assert_eq!(state("server")["panes"].as_array().unwrap().len(), 2);
        viewer.shortcut(53, false); // X
        until(|| state("viewer")["tabs"].as_array().unwrap().len() == 1);
        assert_eq!(state("server")["tabs"].as_array().unwrap().len(), 1);
        viewer.shortcut(13, false); // 4
        viewer.shortcut(54, false); // C
        until(|| state("viewer")["panes"][1]["component"] == "picker");
        assert_eq!(
            state("viewer")["panes"][1]["remote"]["target"],
            "local:server"
        );
        assert_eq!(state("server")["tabs"][1]["number"], "4");

        viewer.key(37, true); // Ctrl
        viewer.shortcut(19, false); // 0 selects tab 20.
        viewer.key(37, false);
        until(|| state("viewer")["tabs"][2]["number"] == "20");
        viewer.shortcut(36, false); // Enter
        until(|| state("server")["tabs"][2]["number"] == "20");
        until(|| {
            state("viewer")["tabs"][2]["panes"]
                .as_array()
                .is_some_and(|p| p.len() == 1)
        });
    }
}

#[test]
fn imported_panes_keep_local_tab_and_close_controls() {
    let home = Home::new();
    home.run(&["open", "server"]);
    let viewer = project(&home, false);
    let state = || home.run(&["-s", "viewer", "workspace", "snapshot"]);
    viewer.shortcut(24, false); // Q
    viewer.key(27, true); // R removes only the mirror.
    viewer.key(27, false);
    until(|| state()["panes"].as_array().unwrap().len() == 1);
    viewer.shortcut(13, false);
    viewer.shortcut(36, false);
    until(|| state()["panes"].as_array().unwrap().len() == 2);
    assert!(state()["panes"][1]["remote"].is_null());
    assert_eq!(
        home.run(&["-s", "server", "pane", "list"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn remote_component_tracks_its_own_visible_cells() {
    for desktop in [true, false] {
        let home = Home::new();
        home.run(&["open", "server"]);
        let id = home.run(&["-s", "server", "component", "run", "costs"])["id"].clone();
        let viewer = project(&home, desktop);
        let check = |previous: Option<Value>| {
            let mut size = Value::Null;
            until(|| {
                let panes = home.run(&["-s", "viewer", "pane", "list"]);
                let Some(p) = panes
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["component"] == "costs")
                else {
                    return false;
                };
                let g = &p["geometry"];
                size = json!([
                    g["width"].as_u64().unwrap() - 2,
                    g["height"].as_u64().unwrap() - 2
                ]);
                let c = home.run(&["-s", "server", "component", "inspect", id.as_str().unwrap()]);
                previous.as_ref() != Some(&size)
                    && c["ready"] == true
                    && json!([c["cols"], c["rows"]]) == size
                    && p["component_ready"] == true
            });
            size
        };
        let small = check(None);
        viewer.send(json!({"Resize":{"width":1450,"height":920,"scale":1.0}}));
        // Release the previous frame before the compositor applies a new size.
        assert!(viewer.receive().0["Frame"].is_object());
        viewer.send(json!("Ready"));
        check(Some(small));
    }
}

#[test]
fn double_click_in_an_attached_space_creates_a_remote_shell() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []");
    home.run(&["open", "server"]);
    let viewer = project(&home, true);
    home.run(&["-s", "viewer", "mode", "space"]);
    viewer.send(json!({"Pointer":{"Motion":{"time":1,"data":[0.01,0.01]}}}));
    for pressed in [true, false, true, false] {
        viewer.send(json!({"Pointer":{"Button":{"time":2,"data":{"code":272,"pressed":pressed}}}}));
    }
    let panes = || home.run(&["-s", "viewer", "pane", "list"]);
    until(|| panes().as_array().unwrap().len() == 2);
    let panes = panes();
    assert_eq!(panes[1]["remote"]["target"], "local:server");
    // The click is above and to the left of the original pane. Its new
    // neighbor may overlap it, but must not jump to a free slot on the right.
    for axis in ["x", "y"] {
        assert!(
            panes[1]["space"][axis].as_f64().unwrap() < panes[0]["space"][axis].as_f64().unwrap(),
            "{panes}"
        );
    }
    assert_eq!(
        home.run(&["-s", "server", "pane", "list"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn costs_keep_updating_when_only_a_remote_viewer_sees_the_component() {
    let home = Home::new();
    let server = Viewer::attach(&home.run(&["open", "server"]));
    server.send(json!("Ready"));
    let host = |args: &[&str]| home.run(&[&["-s", "server"][..], args].concat());
    host(&["component", "run", "costs", "--pane", "pane-1"]);
    host(&["run", "--tab", "2", "--", "sh"]);
    host(&["tab", "focus", "2"]);
    home.run(&["open", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    local(&["workspace", "import", "local:server", "--pane", "pane-2"]);
    let view = || {
        local(&["component", "inspect", "pane-2"])["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    until(|| !view().trim().is_empty());
    for amount in ["1.25", "2.50"] {
        host(&[
            "cost",
            "report",
            "--agent-session",
            "review",
            "--usd",
            amount,
            "--pane",
            "pane-1",
        ]);
        until(|| view().contains(&format!("${amount}")));
        until(|| local(&["pane", "inspect", "pane-2"])["compact"] == format!("${amount}"));
    }
    assert_eq!(host(&["workspace", "snapshot"])["tabs"][1]["focused"], true);
}

#[test]
fn retry_keeps_a_full_attachment_controlling_the_restarted_server() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []");
    home.run(&["open", "server"]);
    let viewer = project(&home, true);
    let local = |args: &[&str]| home.run(&[&["-s", "viewer"][..], args].concat());
    home.run(&["session", "restart", "server"]);
    until(|| local(&["workspace", "imports"])[0]["connected"] == false);
    assert_eq!(local(&["retry", "local:server"])["replaced"], true);
    assert_eq!(local(&["workspace", "snapshot"])["mode"], "multiplexer");
    viewer.shortcut(57, false); // N
    until(|| {
        home.run(&["-s", "server", "pane", "list"])
            .as_array()
            .unwrap()
            .len()
            == 2
    });
    until(|| local(&["pane", "list"]).as_array().unwrap().len() == 2);
    for p in local(&["pane", "list"]).as_array().unwrap() {
        assert_eq!(p["remote"]["target"], "local:server");
    }
}

#[test]
fn remote_review_searches_host_history_and_keeps_the_pty_live() {
    for desktop in [false, true] {
        let home = Home::new();
        home.config(
            r#"compositor.animations.enabled = false
bar.command = []
env.EDITOR = "sh -c 'cp \"$1\" \"$HOME/reviewed\"; read -r line' sh""#,
        );
        home.run(&["open", "server"]);
        let viewer = project(&home, desktop);
        let capture = || {
            home.run(&["-s", "server", "capture", "-b", "pane-1"])["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        home.run(&[
            "-s",
            "server",
            "send",
            "-b",
            "pane-1",
            "--submit",
            "seq 501 650",
        ]);
        until(|| capture().contains("650\n"));
        let mirror = || {
            home.run(&["-s", "viewer", "capture", "-b", "pane-2"])["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        until(|| mirror().contains("650\n"));
        assert!(!mirror().contains("502\n"));
        let press = |code| {
            viewer.key(code, true);
            viewer.key(code, false);
        };
        let chord = |mod_key, code| {
            viewer.key(37, true);
            viewer.key(mod_key, true);
            press(code);
            viewer.key(mod_key, false);
            viewer.key(37, false);
        };
        chord(50, 65);
        // g /502 Enter v l l y, including keys typed before the round trip.
        for code in [42, 61, 14, 19, 11, 36, 55, 46, 46, 29] {
            press(code);
        }
        until(|| mirror().contains("502\n"));
        assert!(!capture().contains("502\n"));
        chord(50, 65);
        chord(64, 55);
        until(|| capture().trim_end().ends_with("502"));
        assert!(!capture().contains("vll"));
        viewer.shortcut(26, false);
        until(|| {
            std::fs::read_to_string(home.0.path().join("reviewed"))
                .is_ok_and(|s| s.lines().any(|l| l == "502"))
        });
        viewer.shortcut(24, false);
        press(38); // a, back in the same shell
        until(|| capture().trim_end().ends_with("502a"));
        std::fs::remove_file(home.0.path().join("reviewed")).unwrap();
        viewer.key(37, true);
        press(30); // Ctrl+U
        viewer.key(37, false);
        home.run(&[
            "-s",
            "server",
            "send",
            "-b",
            "pane-1",
            "--submit",
            r#"printf '\033[?1049h\033[H\033[2Jactive screen'; read -r line"#,
        ]);
        until(|| mirror().trim() == "active screen");
        viewer.shortcut(26, false);
        until(|| {
            std::fs::read_to_string(home.0.path().join("reviewed"))
                .is_ok_and(|s| s.lines().any(|l| l == "active screen"))
        });
    }
}

#[test]
fn attached_web_links_use_the_viewers_opener() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let home = Home::new();
    let dir = home.0.path();
    let opener = dir.join("xdg-open");
    fs::write(
        &opener,
        r#"#!/bin/sh
echo "$RATSPACE_PANE $1" >> "$HOME/opened"
"#,
    )
    .unwrap();
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
    home.config(&format!(
        "compositor.animations.enabled = false\nenv.PATH = '{0}:/usr/bin:/bin'",
        dir.display()
    ));
    home.run(&["open", "server"]);
    let viewer = project(&home, true);
    let output = concat!(
        r"printf '\033]8;;https://example.invalid/path\007'; ",
        r#"i=0; while [ "$i" -lt 800 ]; do printf link; i=$((i+1)); done; "#,
        r"printf '\033]8;;\007\nDONE\n'",
    );
    home.run(&["-s", "server", "send", "-b", "pane-1", "--submit", output]);
    until(|| {
        home.run(&["-s", "viewer", "capture", "-b", "pane-2"])["text"]
            .as_str()
            .unwrap()
            .contains("\nDONE")
    });
    for (n, mode) in ["multiplexer", "space"].into_iter().enumerate() {
        home.run(&["-s", "viewer", "mode", mode]);
        viewer.send(json!({"Pointer":{"Motion":{"time":1,"data":[0.5,0.5]}}}));
        viewer.key(50, true);
        for pressed in [true, false] {
            viewer.send(
                json!({"Pointer":{"Button":{"time":2,"data":{"code":272,"pressed":pressed}}}}),
            );
        }
        viewer.key(50, false);
        until(|| {
            fs::read_to_string(dir.join("opened")).unwrap_or_default()
                == "pane-2 https://example.invalid/path\n".repeat(n + 1)
        });
    }
}

#[test]
fn remotes_toggles_explorer_sharing_without_enabling_programmatic_reads() {
    use std::fs;
    let home = Home::new();
    home.config("# Keep this comment\n[components]\nremote_reads = [\"git-status\"]");
    let info = home.run(&["open", "work"]);
    let viewer = Viewer::attach(&info);
    viewer.send(json!("Ready"));
    let pane = home.run(&["component", "run", "remotes"]);
    let id = pane["id"].as_str().unwrap();
    let text = || {
        home.run(&["component", "inspect", id])["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    until(|| text().contains("n Add"));
    let tap = |key| {
        viewer.key(key, true);
        viewer.key(key, false);
    };
    let show = || {
        viewer.key(50, true);
        tap(41); // Shift+F
        viewer.key(50, false);
        until(|| text().contains("Esc Cancel"));
    };
    let config = home.0.path().join("ratspace/ratspace.toml");
    show();
    tap(9); // Escape
    until(|| !text().contains("Esc Cancel"));
    assert!(
        !fs::read_to_string(&config)
            .unwrap()
            .contains("explorer_drag")
    );
    for enabled in [false, true] {
        show();
        tap(36); // Enter
        until(|| text().contains(if enabled { "are on" } else { "are off" }));
        let saved = fs::read_to_string(&config).unwrap();
        assert!(saved.starts_with("# Keep this comment"));
        let data = saved.parse::<toml::Table>().unwrap();
        assert_eq!(data["components"]["explorer_drag"].as_bool(), Some(enabled));
        assert_eq!(
            data["components"]["remote_reads"].as_array().unwrap(),
            &[toml::Value::from("git-status")]
        );
    }
}

#[test]
fn explorer_drop_copies_the_pressed_file_between_hosts_in_either_direction() {
    use std::fs;
    for (reverse, to_explorer, blocked) in [
        (false, true, false),
        (true, true, false),
        (false, false, false),
        (true, false, false),
        (true, true, true),
    ] {
        let home = Home::new();
        home.config("compositor.animations.enabled = false\nfont.size = 16.0");
        if blocked {
            home.config("compositor.animations.enabled = false\nfont.size = 16.0\ncomponents.explorer_drag = false");
        }
        let dir = home.0.path();
        fs::create_dir(dir.join("drop")).unwrap();
        fs::write(dir.join("drop/a.txt"), b"selected").unwrap();
        fs::write(dir.join("drop/b.txt"), b"other").unwrap();
        home.run(&["open", "work"]);
        let info = home.run(&["open", "desk"]);
        let viewer = Viewer::attach(&info);
        viewer.send(json!("Ready"));
        let session = |name: &str, args: &[&str]| home.run(&[&["-s", name][..], args].concat());
        let desk = |args: &[&str]| session("desk", args);
        let source = if reverse { "work" } else { "desk" };
        session(
            source,
            &[
                "send",
                "-b",
                "pane-1",
                "--submit",
                "cd drop && touch ../ready",
            ],
        );
        until(|| dir.join("ready").is_file());
        session(
            source,
            &["component", "run", "explorer", "--pane", "pane-1"],
        );
        let receiver = if reverse { "desk" } else { "work" };
        if to_explorer {
            session(
                receiver,
                &["component", "run", "explorer", "--pane", "pane-1"],
            );
        }
        desk(&[
            "workspace",
            "import",
            "local:work",
            "--pane",
            if reverse || to_explorer {
                "pane-2"
            } else {
                "pane-1"
            },
        ]);
        let source_id = if reverse && to_explorer {
            "pane-3"
        } else {
            "pane-2"
        };
        let destination_id = if !reverse {
            "pane-3"
        } else if to_explorer {
            "pane-2"
        } else {
            "pane-1"
        };
        until(|| {
            desk(&["component", "inspect", source_id])["text"]
                .as_str()
                .unwrap_or_default()
                .contains("a.txt")
        });
        let snapshot = desk(&["workspace", "snapshot"]);
        let panes = snapshot["panes"].as_array().unwrap();
        let geometry = |id: &str| &panes.iter().find(|p| p["id"] == id).unwrap()["geometry"];
        let end = |origin: &str, size: &str| {
            panes
                .iter()
                .map(|p| {
                    let g = &p["geometry"];
                    g[origin].as_u64().unwrap() + g[size].as_u64().unwrap()
                })
                .max()
                .unwrap() as f64
        };
        let pointer = |id: &str, pressed: bool| {
            let g = geometry(id);
            let x = (g["x"].as_f64().unwrap() + 4.5) / end("x", "width");
            let y = (g["y"].as_f64().unwrap() + 2.5) / end("y", "height");
            viewer.send(json!({"Pointer":{"Motion":{"time":1,"data":[x,y]}}}));
            viewer.send(
                json!({"Pointer":{"Button":{"time":2,"data":{"pressed":pressed,"code":272}}}}),
            );
        };
        pointer(source_id, true);
        until(|| {
            session(source, &["component", "ports", "pane-2"])["state"]["drag-file"]["path"]
                == json!(dir.join("drop/a.txt"))
        });
        pointer(destination_id, false);
        if blocked {
            until(|| {
                super::notifications::list(&info)
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|n| {
                        n["summary"] == "Transfer failed"
                            && n["body"].as_str().unwrap().contains("Shift+F")
                    })
            });
            assert!(!dir.join("Downloads/Ratspace/a.txt").exists());
            continue;
        }
        until(|| {
            let notices = super::notifications::list(&info);
            let notices = notices.as_array().unwrap();
            assert!(
                !notices.iter().any(|n| n["summary"] == "Transfer failed"),
                "{notices:?}"
            );
            notices.iter().any(|n| n["summary"] == "File transferred")
        });
        let copy = dir.join("Downloads/Ratspace/a.txt");

        assert_eq!(fs::read(copy).unwrap(), b"selected");
        if to_explorer {
            continue;
        }
        until(|| {
            session(receiver, &["capture", "-b", "pane-1"])["text"]
                .as_str()
                .unwrap()
                .trim_end()
                .ends_with("a.txt")
        });
    }
}

#[test]
fn clipboard_shortcut_uses_the_attached_desktop_but_stays_local_for_imports() {
    for desktop in [false, true] {
        let home = Home::new();
        home.run(&["open", "server"]);
        let viewer = project(&home, desktop);
        let owner = if desktop { "server" } else { "viewer" };
        let panes = |name| home.run(&["-s", name, "pane", "list"]);
        viewer.shortcut(29, false); // Y
        let index = if desktop { 1 } else { 2 };
        until(|| panes("viewer")[index]["component"] == "clipboard");
        assert_eq!(panes("viewer")[index]["remote"].is_object(), desktop);
        let clipboard = panes(owner)[index]["id"].as_str().unwrap().to_owned();
        until(|| {
            home.run(&["-s", owner, "pane", "inspect", &clipboard])["component_ready"] == true
        });
        viewer.key(54, true); // c filters the list instead of collapsing the pane.
        viewer.key(54, false);
        until(|| {
            home.run(&["-s", owner, "component", "inspect", &clipboard])["text"]
                .as_str()
                .is_some_and(|s| s.contains("c▏"))
        });
        viewer.shortcut(29, false);
        until(|| panes("viewer").as_array().unwrap().len() == index);
        assert_eq!(panes("server").as_array().unwrap().len(), 1);
        if desktop {
            viewer.shortcut(13, false); // Empty tab 4
            viewer.shortcut(29, false);
            until(|| panes("server")[1]["component"] == "clipboard");
            assert_eq!(home.run(&["-s", "server", "tab", "list"])[1]["number"], "4");
        }
    }
}

#[test]
fn clipboard_selection_shares_only_the_chosen_copy_after_both_sides_opt_in() {
    let home = Home::new();
    // Separate databases stand in for two machines.
    home.config("clipboard.persist = true");
    let server = home.run(&["open", "server"]);
    home.config("clipboard.persist = false");
    let viewer = home.run(&["open", "viewer"]);
    let seed = |path: &str, values: &str| {
        let db = rusqlite::Connection::open(home.0.path().join(path)).unwrap();
        db.execute_batch(&format!(
            "INSERT INTO entries (text, lines, position) VALUES {values}"
        ))
        .unwrap();
    };
    seed(
        "state/ratspace/clipboard.db",
        "('private',1,1),('from server',1,2)",
    );
    seed(
        "ratspace/clipboard.db",
        "('from viewer',1,1),('local only',1,2)",
    );
    let call = |info: &Value, method, params| {
        let socket = UnixStream::connect(info["socket"].as_str().unwrap()).unwrap();
        request(socket, method, &params).unwrap().0
    };
    let list = |info| call(info, "clipboard.list", json!({}));
    let select = |info, id| call(info, "clipboard.select", json!({"id":id}));
    home.run(&["-s", "viewer", "workspace", "import", "local:server"]);
    home.run(&[
        "-s",
        "viewer",
        "workspace",
        "clipboard",
        "on",
        "--target",
        "local:server",
    ]);
    select(&server, "clip-1");
    until(|| list(&server)[0]["text"] == "private");
    home.run(&["-s", "server", "workspace", "clipboard", "on"]);
    let picker = home.run(&["-s", "viewer", "component", "run", "clipboard"]);
    let contents = || {
        home.run(&[
            "-s",
            "viewer",
            "component",
            "inspect",
            picker["id"].as_str().unwrap(),
        ])["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    until(|| contents().contains("local only"));
    let revision =
        call(&viewer, "clipboard.list", json!({"if_revision": null}))["revision"].clone();
    assert!(call(&viewer, "clipboard.list", json!({"if_revision": revision})).is_null());
    // Pairing invitations must stay private even with sync enabled in both directions.
    call(
        &viewer,
        "clipboard.copy",
        json!({"text":"rs1-viewer","invitation":true}),
    );
    select(&viewer, "clip-1");
    until(|| list(&server)[0]["text"] == "from viewer");
    call(
        &server,
        "clipboard.copy",
        json!({"text":"rs1-server","invitation":true}),
    );
    select(&server, "clip-2");
    until(|| list(&viewer)[0]["text"] == "from server");
    until(|| contents().contains("from server"));
    for (info, secret) in [(&server, "local only"), (&viewer, "private")] {
        let entries = list(info);
        assert_eq!(entries.as_array().unwrap().len(), 3);
        assert!(
            !entries
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["text"] == secret)
        );
    }
}

#[test]
fn emoji_inserts_into_an_import_without_sharing_the_clipboard() {
    let home = Home::new();
    home.run(&["open", "server"]);
    let viewer = project(&home, false);
    home.run(&["-s", "viewer", "pane", "focus", "pane-2"]);
    viewer.shortcut(60, false);
    until(|| home.run(&["-s", "viewer", "pane", "list"])[2]["component_ready"] == true);
    viewer.key(36, true);
    viewer.key(36, false);
    until(|| {
        home.run(&["-s", "server", "capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .contains("🐀")
    });
}

#[test]
fn explicit_paste_from_history_into_an_import_does_not_require_clipboard_sync() {
    let home = Home::new();
    home.config("clipboard.persist = true");
    home.run(&["open", "server"]);
    home.config("clipboard.persist = false");
    let viewer = project(&home, false);
    let local = rusqlite::Connection::open(home.0.path().join("ratspace/clipboard.db")).unwrap();
    local
        .execute_batch(
            "INSERT INTO entries (text, lines, position) VALUES ('clipboard-example',1,1)",
        )
        .unwrap();
    home.run(&["-s", "viewer", "pane", "focus", "pane-2"]);
    viewer.shortcut(29, false);
    until(|| home.run(&["-s", "viewer", "pane", "list"])[2]["component_ready"] == true);
    viewer.key(36, true); // Enter copies the entry and closes the picker.
    viewer.key(36, false);
    until(|| {
        let panes = home.run(&["-s", "viewer", "pane", "list"]);
        panes.as_array().unwrap().len() == 2 && panes[1]["focused"] == true
    });
    for key in [37, 64, 55] {
        viewer.key(key, true);
    }
    for key in [55, 64, 37] {
        viewer.key(key, false);
    }
    until(|| {
        home.run(&["-s", "server", "capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .contains("clipboard-example")
    });
    let host =
        rusqlite::Connection::open(home.0.path().join("state/ratspace/clipboard.db")).unwrap();
    assert_eq!(
        host.query_row("SELECT count(*) FROM entries", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn voice_and_quick_dictation_send_only_text_to_imported_and_attached_terminals() {
    for desktop in [false, true] {
        let home = Home::new();
        home.run(&["open", "server"]);
        home.config(
            r#"
            [voice]
            recorder = ["sh","-c","yes sound | head -c 16000; touch \"$HOME/live\"; sleep 30"]
            provider = ["printf", "draft"]
        "#,
        );
        let viewer = project(&home, desktop);
        let local = |args: &[&str]| home.run(&[&["-s", "viewer"][..], args].concat());
        local(&["pane", "focus", "pane-2"]);
        let remote = || {
            home.run(&["-s", "server", "capture", "-b", "pane-1"])["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        viewer.shortcut(55, false);
        until(|| home.0.path().join("live").exists());
        viewer.shortcut(55, false);
        until(|| remote().contains("draft"));
        if !desktop {
            let opened = local(&["component", "run", "voice", "--pane", "pane-2"]);
            let id = opened["id"].as_str().unwrap();
            local(&["component", "connect", id, "pane-2"]);
            for key in ["e", "x", "Enter", "Enter"] {
                local(&["send", "-b", id, "--key", key]);
            }
            until(|| remote().contains("draftx"));
        }
    }
}

fn remote_split(viewer: &Viewer, home: bool) {
    viewer.key(37, true); // Ctrl
    viewer.shortcut(57, home); // Super+N, add Shift for home
    viewer.key(37, false);
}

#[test]
fn remote_pane_shortcuts_follow_the_focused_shell_or_start_at_remote_home() {
    for mode in ["multiplexer", "space"] {
        let home = Home::new();
        home.config("compositor.animations.enabled = false\nbar.command = []\nfont.size = 14");
        home.run(&["open", "server"]);
        let host = |args: &[&str]| home.run(&[&["-s", "server"][..], args].concat());
        host(&[
            "send",
            "-b",
            "pane-1",
            "--submit",
            "mkdir project && cd project && touch ready",
        ]);
        until(|| home.0.path().join("project/ready").exists());
        // A different tab is active on the host. Only pane-1 is imported.
        host(&["spawn", "--tab", "2"]);
        let viewer = Viewer::attach(&home.run(&["open", "viewer"]));
        viewer.send(json!("Ready"));
        let local = |args: &[&str]| home.run(&[&["-s", "viewer"][..], args].concat());
        local(&["workspace", "import", "local:server", "--pane", "pane-1"]);
        local(&["mode", mode]);
        let imported = || local(&["workspace", "imports"])[0]["panes"].clone();
        for (shift, remote, command, marker) in [
            (false, "pane-3", "touch inherited", "project/inherited"),
            (true, "pane-4", "touch home-shell", "home-shell"),
        ] {
            remote_split(&viewer, shift);
            until(|| imported()[remote].is_string());
            let id = imported()[remote].as_str().unwrap().to_owned();
            until(|| local(&["pane", "inspect", &id])["focused"] == true);
            assert_eq!(
                host(&["pane", "inspect", remote])["tab"],
                host(&["pane", "inspect", "pane-1"])["tab"]
            );
            local(&["send", "-b", &id, "--submit", command]);
            until(|| home.0.path().join(marker).exists());
        }
        assert_eq!(imported().as_object().unwrap().len(), 3);
        assert!(imported()["pane-2"].is_null());
        viewer.shortcut(57, false); // Super+N still splits locally.
        until(|| local(&["pane", "list"]).as_array().unwrap().len() == 5);
        // A local pane cannot implicitly target the last remote or fall back to a local shell.
        remote_split(&viewer, false);
        remote_split(&viewer, true);
        viewer.shortcut(13, false);
        until(|| {
            local(&["tab", "list"])
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["focused"] == true && t["number"] == "4")
        });
        assert_eq!(local(&["pane", "list"]).as_array().unwrap().len(), 5);
        assert_eq!(host(&["pane", "list"]).as_array().unwrap().len(), 4);
    }
}

#[test]
fn remote_pane_shortcuts_also_split_a_fully_attached_desktop() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []\nfont.size = 14");
    home.run(&["open", "server"]);
    let viewer = project(&home, true);
    for (shift, count) in [(false, 2), (true, 3)] {
        remote_split(&viewer, shift);
        until(|| {
            home.run(&["-s", "viewer", "pane", "list"])
                .as_array()
                .unwrap()
                .len()
                == count
        });
        assert_eq!(
            home.run(&["-s", "server", "pane", "list"])
                .as_array()
                .unwrap()
                .len(),
            count
        );
    }
}

#[test]
fn remote_split_uses_focus_even_when_hosts_share_session_and_pane_names() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let (alpha, beta, desk) = (Home::new(), Home::new(), Home::new());
    for machine in [&alpha, &beta, &desk] {
        machine.config("compositor.animations.enabled = false\nbar.command = []\nfont.size = 14");
    }
    alpha.run(&["open", "work"]);
    beta.run(&["open", "work"]);
    // Real Ratspace bridges and isolated host registries, without a network dependency.
    let ssh = desk.0.path().join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
for arg do
    case "$arg" in
        alpha) export XDG_RUNTIME_DIR="$ALPHA" ;;
        beta) export XDG_RUNTIME_DIR="$BETA" ;;
    esac
done
exec "$TEST_RATSPACE" bridge work
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let info = desk
        .command(&["open", "viewer"])
        .env("PATH", format!("{}:/usr/bin:/bin", desk.0.path().display()))
        .env("TEST_RATSPACE", env!("CARGO_BIN_EXE_ratspace"))
        .env("ALPHA", alpha.0.path())
        .env("BETA", beta.0.path())
        .output()
        .unwrap();
    let viewer = Viewer::attach(&serde_json::from_slice(&info.stdout).unwrap());
    viewer.send(json!("Ready"));
    for target in ["alpha:work", "beta:work"] {
        desk.run(&["workspace", "import", target, "--pane", "pane-1"]);
    }
    for (target, host, shift) in [("alpha:work", &alpha, false), ("beta:work", &beta, true)] {
        let mapping = || {
            desk.run(&["workspace", "imports"])
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["target"] == target)
                .unwrap()["panes"]
                .clone()
        };
        desk.run(&["pane", "focus", mapping()["pane-1"].as_str().unwrap()]);
        remote_split(&viewer, shift);
        until(|| mapping()["pane-2"].is_string());
        assert_eq!(host.run(&["pane", "list"]).as_array().unwrap().len(), 2);
        let id = mapping()["pane-2"].as_str().unwrap().to_owned();
        until(|| desk.run(&["pane", "inspect", &id])["focused"] == true);
    }
    assert_eq!(alpha.run(&["pane", "list"]).as_array().unwrap().len(), 2);
}

#[test]
fn explorer_terminal_opens_in_the_selected_directory_on_its_own_host() {
    for (remote, mode) in [
        (false, "multiplexer"),
        (true, "multiplexer"),
        (true, "space"),
    ] {
        let home = Home::new();
        home.config("compositor.animations.enabled = false\nbar.command = []\nfont.size = 14");
        let project = home.0.path().join("project");
        let folder = project.join("selected folder");
        std::fs::create_dir_all(&folder).unwrap();
        let viewer = Viewer::attach(&home.run(&["open", "viewer"]));
        viewer.send(json!("Ready"));
        let local = |args: &[&str]| home.run(&[&["-s", "viewer"][..], args].concat());
        let host = |args: &[&str]| {
            home.run(&[&["-s", if remote { "server" } else { "viewer" }][..], args].concat())
        };
        if remote {
            home.run(&["open", "server"]);
        }
        host(&[
            "send",
            "-b",
            "pane-1",
            "--submit",
            "cd project && touch ready",
        ]);
        until(|| project.join("ready").exists());
        let source = if remote {
            local(&["workspace", "import", "local:server", "--pane", "pane-1"]);
            "pane-2"
        } else {
            "pane-1"
        };
        local(&["mode", mode]);
        let explorer = local(&["component", "run", "explorer", "--pane", source]);
        let id = explorer["id"].as_str().unwrap();
        until(|| {
            local(&["component", "inspect", id])["text"]
                .as_str()
                .is_some_and(|s| s.contains("selected folder"))
        });
        if remote {
            // A different tab is now active on the host. It must not be imported.
            host(&["spawn", "--tab", "2"]);
        }
        viewer.key(28, true); // t
        viewer.key(28, false);
        let shell = if remote { "pane-4" } else { "pane-3" };
        until(|| {
            local(&["pane", "list"])
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == shell && p["focused"] == true)
        });
        if remote {
            assert_eq!(
                local(&["workspace", "imports"])[0]["panes"]["pane-4"],
                shell
            );
            assert_eq!(
                host(&["pane", "inspect", shell])["tab"],
                host(&["pane", "inspect", "pane-1"])["tab"]
            );
        }
        local(&["send", "-b", shell, "--submit", "touch opened"]);
        until(|| folder.join("opened").exists());
    }
}
