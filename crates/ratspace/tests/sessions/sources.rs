use super::{Home, UnixStream, fs, json, request, until};
use std::os::unix::fs::PermissionsExt;

fn policy() -> String {
    let cat_path = crate::tool("cat");
    let sh_path = crate::tool("sh");
    let cat = cat_path.display();
    let sh = sh_path.display();
    format!(
        r#"
[components]
remote_reads = ["git-status", "read-file", "read-dir", "git-diff"]
[[components.commands]]
name = "cat"
executable = "{cat}"
args = ["only-here"]
[[components.commands]]
name = "cat"
executable = "{cat}"
args = ["large", "absent"]
[[components.commands]]
name = "slow"
executable = "{sh}"
args = ["-c", "echo $$; exec sleep 30"]
[[components.commands]]
name = "report"
executable = "{sh}"
args = ["-c", "head -c 8388609 /dev/zero; head -c 1048577 /dev/zero >&2; exit 7"]
"#
    )
}

// The test executable doubles as a real third-party component process so the
// host can check SO_PEERCRED without exposing a test-only API.
#[test]
fn probe() {
    let Ok(result) = std::env::var("RATSPACE_TEST_RESULT") else {
        return;
    };
    let inspect = || -> std::io::Result<String> {
        let input = ratspace_component::workspace::inputs()?.remove(0);
        let status = input.git().status()?;
        let file = input.read_file("only-here")?;
        assert!(!status.truncated && !file.truncated);
        assert!(
            status
                .changes
                .iter()
                .any(|c| c.path.to_str() == Some("only-here"))
        );
        assert!(input.read_file("../outside").is_err());
        assert!(input.exec("cat", ["../outside"]).is_err());
        assert!(input.read_dir("..").is_err());
        assert!(
            input
                .read_dir(".")?
                .entries
                .iter()
                .any(|e| e.name == "only-here")
        );
        let diff = input.git().diff()?;
        assert!(diff.status.success());
        assert!(String::from_utf8_lossy(&diff.stdout).contains("+new"));
        if file.bytes != b"desk" || result.ends_with("allowed") {
            let cat = input.exec("cat", ["only-here"])?;
            assert_eq!(cat.stdout, file.bytes);
            assert!(cat.status.success());
        } else {
            assert!(input.exec("cat", ["only-here"]).is_err());
        }
        if file.bytes == b"work" {
            // The first chunk must arrive before exit. The workspace must
            // still accept requests while the tool is running.
            let mut pid = None;
            let cancelled = input.exec_stream("slow", ["-c", "echo $$; exec sleep 30"], |chunk| {
                let ratspace_component::workspace::Chunk::Stdout(data) = chunk else {
                    panic!("unexpected stderr")
                };
                pid = Some(
                    std::str::from_utf8(data)
                        .unwrap()
                        .trim()
                        .parse::<u32>()
                        .unwrap(),
                );
                assert_eq!(input.read_file("only-here")?.bytes, file.bytes);
                Err(std::io::Error::other("stop"))
            });
            assert_eq!(cancelled.unwrap_err().to_string(), "stop");
            let path = std::path::PathBuf::from(format!("/proc/{}", pid.unwrap()));
            until(|| !path.exists());
            let report = input.exec(
                "report",
                [
                    "-c",
                    "head -c 8388609 /dev/zero; head -c 1048577 /dev/zero >&2; exit 7",
                ],
            )?;
            assert_eq!(report.status.code, Some(7));
            assert_eq!(report.stdout.len(), 8 * 1024 * 1024);
            assert_eq!(report.stderr.len(), 1024 * 1024);
            assert!(report.status.stdout_truncated && report.status.stderr_truncated);
            let start = std::sync::Barrier::new(12);
            std::thread::scope(|scope| {
                for n in 0..12 {
                    let start = &start;
                    let input = &input;
                    scope.spawn(move || {
                        start.wait();
                        let result = input.read_file(&format!("item-{}", n % 6)).unwrap();
                        assert_eq!(result.bytes, [n % 6]);
                    });
                }
            });
        }
        if matches!(file.bytes.as_slice(), b"p2p" | b"ssh") {
            use ratspace_component::workspace::Chunk;
            let mut size = 0;
            assert!(!input.read_file_stream("large", |chunk| {
                size += chunk.len();
                Ok(())
            })?);
            assert_eq!(size, ratspace_protocol::MAX_SOURCE + 10);
            let mut out = 0;
            let mut err = Vec::new();
            let exit = input.exec_stream("cat", ["large", "absent"], |chunk| {
                match chunk {
                    Chunk::Stdout(data) => out += data.len(),
                    Chunk::Stderr(data) => err.extend_from_slice(data),
                }
                Ok(())
            })?;
            assert!(!exit.success() && !err.is_empty());
            assert_eq!(out, size);
            let large = input.read_file("large")?;
            assert!(large.truncated);
            assert_eq!(large.bytes.len(), ratspace_protocol::MAX_SOURCE);
            assert_eq!(input.read_file("only-here")?.bytes, file.bytes);
        }
        Ok(String::from_utf8(file.bytes).unwrap())
    };
    fs::write(&result, inspect().unwrap_or_else(|e| e.to_string())).unwrap();
}

#[test]
fn same_sdk_reads_local_and_imported_inputs_with_owner_permission() {
    let home = Home::new();
    let dir = home.0.path();
    let config = dir.join("ratspace/ratspace.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    home.run(&["session", "create", "work"]);
    let info = home.run(&["session", "create", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    for name in ["work", "desk"] {
        home.run(&[
            "-s",
            name,
            "send",
            "-b",
            "pane-1",
            "--submit",
            &format!("mkdir {name} && cd {name} && git init -q && echo old >tracked && git add tracked && echo new >tracked && printf {name} >only-here"),
        ]);
        until(|| dir.join(name).join("only-here").is_file());
    }
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    let download = [
        "-s",
        "desk",
        "workspace",
        "receive",
        "only-here",
        "--pane",
        "pane-2",
    ];
    home.fails(&download);
    assert!(!dir.join("Downloads/Ratspace/only-here").exists());
    let probe = |name, pane| run_probe(dir, &info, name, pane);
    assert_eq!(probe("local-result", "pane-1"), "desk");
    let denied = probe("denied-result", "pane-2");
    assert!(denied.contains("remote_reads"), "{denied}");
    fs::write(&config, policy()).unwrap();
    home.run(&["-s", "work", "reload"]);
    local(&["reload"]);
    assert_eq!(probe("local-allowed", "pane-1"), "desk");
    let path = home.run(&download);
    assert_eq!(fs::read(path["path"].as_str().unwrap()).unwrap(), b"work");
    std::os::unix::fs::symlink("only-here", dir.join("work/link")).unwrap();
    let mut link = download;
    link[4] = "link";
    home.fails(&link);
    for n in 0..6 {
        fs::write(dir.join(format!("work/item-{n}")), [n]).unwrap();
    }
    assert_eq!(probe("remote-result", "pane-2"), "work");
}

#[test]
fn remote_launch_requires_a_host_approved_registration_and_never_sends_a_path() {
    let home = Home::new();
    let dir = home.0.path();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    let local = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let host = |args: &[&str]| home.run(&[&["-s", "work"][..], args].concat());
    host(&[
        "send",
        "-b",
        "pane-1",
        "--submit",
        "mkdir repo && cd repo && touch ready",
    ]);
    until(|| dir.join("repo/ready").is_file());
    local(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    let script = dir.join("report");
    fs::write(
        &script,
        "#!/bin/sh\npwd > where\nexec \"$RATSPACE_BIN\" builtin processes\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let config = dir.join("ratspace/ratspace.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let register = |placement: &str| {
        fs::write(
            &config,
            format!(
                "[components.registered.report]\nexecutable = '{}'\nplacement = '{placement}'\n",
                script.display()
            ),
        )
        .unwrap();
        host(&["reload"]);
    };
    let args = ["component", "run", "@report", "--pane", "pane-2"];
    register("local");
    home.fails(&[&["-s", "desk"][..], &args].concat());
    assert!(!dir.join("repo/where").exists());
    register("source");
    let opened = local(&args);
    assert_eq!(opened["remote"], "local:work");
    assert_eq!(opened["component"], "@report");
    assert_eq!(opened["ready"], true);
    assert_eq!(
        fs::read_to_string(dir.join("repo/where")).unwrap().trim(),
        dir.join("repo").to_str().unwrap()
    );
    assert!(
        host(&["component", "list"])
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "@report")
    );
    assert_eq!(local(&args)["id"], opened["id"]);
}

fn run_probe(dir: &std::path::Path, info: &serde_json::Value, name: &str, pane: &str) -> String {
    let script = dir.join(format!("probe-{name}"));
    let output = dir.join(name);
    // Keep the component pipe open on fd 3 without sending the test harness output to it.
    let binary = std::env::current_exe().unwrap();
    fs::write(&script, format!(
        "#!/bin/sh\nexport RATSPACE_TEST_RESULT='{}'\nexec '{}' --exact sources::probe 3>&1 >/dev/null\n",
        output.display(), binary.display()
    )).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = UnixStream::connect(info["socket"].as_str().unwrap()).unwrap();
    request(
        socket,
        "component.open",
        &json!({"component":script, "id":pane}),
    )
    .unwrap();
    until(|| fs::metadata(&output).is_ok_and(|m| m.len() > 0));
    fs::read_to_string(output).unwrap()
}

#[cfg(feature = "p2p")]
#[test]
fn paired_component_can_read_a_bounded_file_then_keep_using_the_session() {
    let server = Home::new();
    let viewer = Home::new();
    let _a = super::streams::peer(&server, "server");
    let _b = super::streams::peer(&viewer, "viewer");
    let invite = server.run(&["pair"]);
    viewer.run(&["join", invite["invitation"].as_str().unwrap()]);
    let dir = server.0.path();
    let config = dir.join("ratspace/ratspace.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, policy()).unwrap();
    server.run(&["session", "create", "work"]);
    server.run(&[
        "send",
        "-b",
        "pane-1",
        "--submit",
        "mkdir repo && cd repo && git init -q && echo old >tracked && git add tracked && echo new >tracked && printf p2p >only-here",
    ]);
    until(|| dir.join("repo/only-here").is_file());
    fs::write(
        dir.join("repo/large"),
        vec![7; ratspace_protocol::MAX_SOURCE + 10],
    )
    .unwrap();
    let info = viewer.run(&["session", "create", "desk"]);
    viewer.run(&["workspace", "import", "server:work", "--pane", "pane-1"]);
    assert_eq!(run_probe(viewer.0.path(), &info, "paired", "pane-2"), "p2p");
    transfer_files(&viewer);
    until(|| viewer.run(&["workspace", "imports"])[0]["latency_ms"].is_u64());
}

#[test]
fn streamed_queries_cross_the_ssh_stdio_bridge() {
    let home = Home::new();
    let dir = home.0.path();
    // Use the real bridge with a local stand-in for the SSH transport.
    let ssh = dir.join("ssh");
    fs::write(&ssh, "#!/bin/sh\nexec \"$TEST_RATSPACE\" bridge work\n").unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let config = dir.join("ratspace/ratspace.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, policy()).unwrap();
    home.run(&["session", "create", "work"]);
    home.run(&["send", "-b", "pane-1", "--submit",
        "mkdir repo && cd repo && git init -q && echo old >tracked && git add tracked && echo new >tracked && printf ssh >only-here"]);
    until(|| dir.join("repo/only-here").is_file());
    fs::write(
        dir.join("repo/large"),
        vec![7; ratspace_protocol::MAX_SOURCE + 10],
    )
    .unwrap();
    let desk = home
        .command(&["open", "desk"])
        .env("PATH", crate::path_with(dir))
        .env("TEST_RATSPACE", env!("CARGO_BIN_EXE_ratspace"))
        .output()
        .unwrap();
    assert!(desk.status.success());
    let info = serde_json::from_slice(&desk.stdout).unwrap();
    home.run(&[
        "-s",
        "desk",
        "workspace",
        "import",
        "lab:work",
        "--pane",
        "pane-1",
    ]);
    assert_eq!(run_probe(dir, &info, "via-bridge", "pane-2"), "ssh");
    transfer_files(&home);
    until(|| home.run(&["-s", "desk", "workspace", "imports"])[0]["latency_ms"].is_u64());
}

#[test]
fn every_builtin_draws_for_local_and_imported_terminals_without_sdk_grants() {
    let home = Home::new();
    home.run(&["session", "create", "work"]);
    home.run(&["session", "create", "desk"]);
    let desk = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    desk(&["workspace", "import", "local:work", "--pane", "pane-1"]);
    let catalog = desk(&["component", "list"]);
    let builtins = catalog.as_array().unwrap();
    assert!(!builtins.is_empty());
    for entry in builtins {
        let name = entry["name"].as_str().unwrap();
        for source in ["pane-1", "pane-2"] {
            let opened = desk(&["component", "run", name, "--pane", source]);
            let id = opened["id"].as_str().unwrap();
            assert_eq!(opened["source_pane"], source, "{name}");
            let local_tool = matches!(
                name,
                "picker"
                    | "clipboard"
                    | "emoji"
                    | "voice" // Capture audio on the viewer even for an imported shell.
                    | "notifications"
                    | "sessions"
                    | "remotes"
                    | "snapshots"
            );
            let remote = source == "pane-2" && !local_tool;
            assert_eq!(opened["remote"] == "local:work", remote, "{name}");
            until(|| {
                desk(&["component", "inspect", id])["text"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
            });
            if remote {
                let panes = home.run(&["-s", "work", "pane", "list"]);
                let tool = panes
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["component"] == name)
                    .unwrap();
                home.run(&["-s", "work", "close", tool["id"].as_str().unwrap()]);
            } else {
                desk(&["close", id]);
            }
            until(|| desk(&["pane", "list"]).as_array().unwrap().len() == 2);
        }
    }
}

fn transfer_files(home: &Home) {
    let source = home.0.path().join("photo 1.png");
    let bytes = (0..1_000_123).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    fs::write(&source, &bytes).unwrap();
    let send = home.run(&[
        "-s",
        "desk",
        "workspace",
        "send",
        source.to_str().unwrap(),
        "--pane",
        "pane-2",
    ]);
    assert_eq!(fs::read(send["path"].as_str().unwrap()).unwrap(), bytes);
    let received = home.run(&[
        "-s",
        "desk",
        "workspace",
        "receive",
        "large",
        "--pane",
        "pane-2",
    ]);
    assert_eq!(
        fs::read(received["path"].as_str().unwrap()).unwrap(),
        vec![7; ratspace_protocol::MAX_SOURCE + 10]
    );
    home.fails(&[
        "-s",
        "desk",
        "workspace",
        "receive",
        "../outside",
        "--pane",
        "pane-2",
    ]);
}

/// End-to-end companion to the packet benchmark. No SSH keys or external
/// relay required. Compare runs on the same machine and build profile.
#[cfg(feature = "p2p")]
#[test]
#[ignore = "P2P transfer and interactive latency benchmark"]
fn p2p_transfer_benchmark() {
    use std::{
        io::Read,
        thread,
        time::{Duration, Instant},
    };
    let server = Home::new();
    let viewer = Home::new();
    let _a = super::streams::peer(&server, "server");
    let _b = super::streams::peer(&viewer, "viewer");
    let invite = server.run(&["pair"]);
    viewer.run(&["join", invite["invitation"].as_str().unwrap()]);
    server.run(&["session", "create", "work"]);
    let info = viewer.run(&["session", "create", "desk"]);
    viewer.run(&["workspace", "import", "server:work"]);
    let socket = info["socket"].as_str().unwrap();
    let call = |method, params| {
        request(UnixStream::connect(socket).unwrap(), method, &params)
            .unwrap()
            .0
    };
    let echo = |index| {
        let marker = format!("input-{index:04}");
        let start = Instant::now();
        call(
            "pane.send",
            json!({"id":"pane-2","text":format!("echo {marker}"),"submit":true}),
        );
        loop {
            let frame = call("pane.capture", json!({"id":"pane-2"}));
            if frame["text"].as_str().unwrap().contains(&marker) {
                return start.elapsed();
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no echo for {marker}"
            );
            thread::sleep(Duration::from_millis(1));
        }
    };
    echo(0);
    let measure = |name, mut samples: Vec<Duration>| {
        samples.sort_unstable();
        let n = samples.len();
        println!(
            "{name}: {n} input-to-grid samples, median {:?}, p95 {:?}",
            samples[n / 2],
            samples[n * 95 / 100]
        );
    };
    measure("idle", (1..=20).map(echo).collect());
    let source = viewer.0.path().join("random.bin");
    let mut bytes = vec![0; 32 * 1024 * 1024];
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    fs::write(&source, &bytes).unwrap();
    thread::scope(|scope| {
        let copy = scope.spawn(|| {
            let start = Instant::now();
            let reply = call("workspace.send", json!({"id":"pane-2","path":source}));
            (reply, start.elapsed())
        });
        let mut times = Vec::new();
        while !copy.is_finished() || times.is_empty() {
            times.push(echo(21 + times.len()));
        }
        let (reply, elapsed) = copy.join().unwrap();
        measure("uploading", times);
        println!("32 MiB upload: {:.1} MiB/s", 32.0 / elapsed.as_secs_f64());
        assert!(fs::read(reply["path"].as_str().unwrap()).unwrap() == bytes);
    });
}
