//! Regenerate the docs with the real built-ins. Run from the repository root with
//! cargo test -p ratspace --test component_demos -- --ignored
#[path = "component_demos/fixture.rs"]
mod fixture;

use KeyCode::*;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{buffer::Buffer, style::Color};
use ratspace_component::protocol::{self, Request};
use serde_json::{Value, json};
use std::{fs, io::Write, process::Stdio, sync::mpsc, thread, time::Duration};

fn color(c: Color) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Reset => String::new(),
        Color::LightRed => "#f14c4c".into(),
        _ => panic!("unhandled component color {c:?}"),
    }
}

#[derive(Default)]
struct Book {
    styles: Vec<Value>,
    rows: Vec<Value>,
    frames: Value,
}

fn index(list: &mut Vec<Value>, v: Value) -> usize {
    if let Some(i) = list.iter().position(|x| *x == v) {
        return i;
    }
    list.push(v);
    list.len() - 1
}

impl Book {
    fn record(
        &mut self,
        workspace: &fixture::Workspace,
        name: &str,
        width: u16,
        height: u16,
        steps: &[(&str, &[KeyCode])],
    ) {
        let mut child = workspace
            .command(name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut scratch = vec![];
            while let Ok(update) = protocol::read_frame(&mut reader, &mut scratch) {
                if tx.send(update).is_err() {
                    break;
                }
            }
        });
        let mut grid = None;
        let mut image = None;
        let mut send = |event| {
            writeln!(
                child.stdin.as_mut().unwrap(),
                "{}",
                serde_json::to_string(&Request::Input(event)).unwrap()
            )
            .unwrap()
        };
        send(Event::Resize(width, height));
        for &(state, keys) in steps {
            if state == "passed" {
                fs::write(workspace.root.path().join("fixed"), "").unwrap()
            }
            for &key in keys {
                send(Event::Key(KeyEvent::new(key, KeyModifiers::empty())));
            }
            let mut timeout = 3000;
            // A live recording keeps sending level updates. Capture the first
            // complete transcript, without waiting for the meter to go idle.
            let waiting_for_voice = name == "voice" && matches!(state, "recording" | "review");
            while let Ok(mut update) = rx.recv_timeout(Duration::from_millis(timeout)) {
                if let Some(new) = update.image.take() {
                    if name == "notifications"
                        && let Some(im) = &new
                    {
                        let mut pixels = im.pixels.to_vec();
                        for pixel in pixels.as_chunks_mut::<4>().0 {
                            let alpha = u16::from(pixel[3]);
                            for c in &mut pixel[..3] {
                                if let Some(value) = (u16::from(*c) * 255).checked_div(alpha) {
                                    *c = value.min(255) as u8;
                                }
                            }
                        }
                        image::save_buffer(
                            format!("../../website/demo/banner-{width}.png"),
                            &pixels,
                            im.width.into(),
                            im.height.into(),
                            image::ColorType::Rgba8,
                        )
                        .unwrap();
                    }
                    image =
                        new.map(|im| json!([im.area.x, im.area.y, im.area.width, im.area.height]))
                }
                update.apply(&mut grid).unwrap();
                if waiting_for_voice {
                    let buf: &Buffer = grid.as_ref().unwrap();
                    let text: String = buf.content.iter().map(|c| c.symbol()).collect();
                    if state == "recording" && text.contains("Explain why") {
                        break;
                    }
                    if state == "review" && text.contains("Review before sending") {
                        break;
                    }
                    assert!(
                        !text.contains("failed") && !text.contains("Cancelled"),
                        "{text}"
                    );
                    timeout = 1000;
                    continue;
                }
                timeout = match name {
                    "watcher" => 500,
                    "runner" => 100,
                    "window-capture" | "remotes" => 350,
                    _ => 30,
                };
            }
            assert_ne!(timeout, 3000, "missing update for {name}/{state}");
            let buf: &Buffer = grid.as_ref().unwrap();
            let text: String = buf.content.iter().map(|c| c.symbol()).collect();
            if name == "voice" && matches!(state, "recording" | "review") {
                assert!(text.contains("Explain why"), "{text}");
            }
            assert!(!text.contains("invalid type"), "{name}/{state}: {text}");
            if name == "remotes" && state == "spawned" {
                assert!(
                    text.contains("✓ bash") && text.contains("Opened terminal"),
                    "{text}"
                );
            }
            if name == "remotes" && state == "linked" {
                assert!(
                    text.contains("✓ server logs") && text.contains("Imported"),
                    "{text}"
                );
            }
            if name == "notifications" {
                assert_eq!(image.is_some(), state == "settings", "{state}: {text}");
                if state == "quiet" {
                    assert!(text.contains("m Unmute"), "{text}");
                }
                if state == "filter" {
                    assert!(
                        text.contains("From Discord") && text.contains("Needs attention"),
                        "{text}"
                    );
                }
                if state == "filtered" {
                    assert!(
                        text.contains("Approval") && text.contains("Runner"),
                        "{text}"
                    );
                    assert!(
                        !text.contains("Discord") && !text.contains("Watcher"),
                        "{text}"
                    );
                }
            }
            if name == "window-capture" {
                assert!(image.is_some(), "{text}")
            }
            if name == "watcher" && state == "edit" {
                assert!(text.contains("3 matches"), "{text}")
            }
            let lines = buf
                .content
                .chunks_exact(width as usize)
                .map(|row| self.record_row(workspace, row))
                .collect::<Vec<_>>();
            self.frames[name][width.to_string()][state] = json!({"rows":lines,"image":image});
        }
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        workspace.stop_server(name);
    }

    // Intern complete rows and styles shared across states and breakpoints.
    fn record_row(
        &mut self,
        workspace: &fixture::Workspace,
        row: &[ratatui::buffer::Cell],
    ) -> usize {
        let mut runs = vec![];
        let mut x = 0;
        while x < row.len() {
            let cell = &row[x];
            let n = row[x..]
                .iter()
                .take_while(|c| c.style() == cell.style())
                .count();
            let text = workspace.normalize(row[x..x + n].iter().map(|c| c.symbol()).collect());

            let text = if cell.bg == Color::Rgb(17, 24, 39) || cell.bg == Color::Reset {
                text.trim_end()
            } else {
                &text
            };
            if !text.is_empty() {
                let style = index(
                    &mut self.styles,
                    json!([color(cell.fg), color(cell.bg), cell.modifier.bits()]),
                );
                runs.push(json!([x, style, text]));
            }
            x += n;
        }

        index(&mut self.rows, json!(runs))
    }
}

#[test]
#[ignore = "writes the interactive documentation examples"]
fn render_examples() {
    let mut book = Book::default();
    for width in [72, 38] {
        let w = fixture::Workspace::new();
        let mut record = |name, height, steps: &[(&str, &[KeyCode])]| {
            book.record(&w, name, width, height, steps)
        };
        record(
            "watcher",
            9,
            &[
                ("edit", &"**/*.rs".chars().map(Char).collect::<Vec<_>>()),
                ("watch", &[Enter]),
            ],
        );
        record(
            "runner",
            10,
            &[
                ("edit", &[Tab]),
                ("failed", &[Enter]),
                ("auto", &[Char('a')]),
                ("passed", &[Enter]),
                ("history", &[Char('h')]),
                ("success", &[Char('h'), Char('a')]),
            ],
        );
        record(
            "window-capture",
            15,
            &[
                ("capture", &[]),
                ("auto", &[Char('a')]),
                ("region", &[Char('r')]),
            ],
        );
        record(
            "prompt-builder",
            12,
            &[
                (
                    "review",
                    &"Fix this failing test. {{errors}}"
                        .chars()
                        .map(Char)
                        .collect::<Vec<_>>(),
                ),
                ("paste", &[Enter]),
                ("edit", &[Enter, Esc]),
                ("help", &[F(1)]),
                ("more", &[Down; 9]),
            ],
        );
        record(
            "notifications",
            17,
            &[
                ("quiet", &[Char('m')]),
                ("filter", &[Char('m'), Char('f')]),
                ("attention", &[Down]),
                ("filtered", &[Enter]),
                ("list", &[Esc]),
                ("settings", &[Char('s')]),
                ("muted", &[Right]),
                ("review", &[Esc, Enter]),
                ("accepted", &[Char('y')]),
            ],
        );
        record(
            "notifications",
            12,
            &[
                ("selected", &[Down, Down]),
                ("desktop", &[Enter]),
                ("second", &[Right]),
                ("dismissed", &[Char('d')]),
            ],
        );
        record(
            "diff",
            16,
            &[
                ("patch", &[]),
                ("tree", &[Char('C')]),
                ("second", &[Down]),
                ("next", &[Char('d')]),
            ],
        );
        record(
            "explorer",
            11,
            &[
                ("files", &[]),
                ("src", &[Enter]),
                ("next", &[Left, Down]),
                ("cargo", &[Enter]),
                ("readme", &[Esc, Down]),
                ("preview", &[Enter]),
                ("recent", &[Esc, Char('s')]),
            ],
        );
        record(
            "worktrees",
            9,
            &[("main", &[]), ("fix", &[Down]), ("review", &[Down])],
        );
        record("processes", 6, &[("tasks", &[]), ("ports", &[Char('p')])]);
        record("costs", 13, &[("pane", &[]), ("workspace", &[Tab])]);
        record(
            "snapshots",
            6,
            &[
                ("checks", &[]),
                ("copy-checks", &[Char('d')]),
                ("close-checks", &[Esc, Char('x')]),
                ("delete-checks", &[Esc, Delete]),
                ("docs", &[Esc, Down]),
                ("copy-docs", &[Char('d')]),
                ("close-docs", &[Esc, Char('x')]),
                ("delete-docs", &[Esc, Delete]),
                ("review", &[Esc, Down]),
                ("copy-review", &[Char('d')]),
                ("close-review", &[Esc, Char('x')]),
                ("delete-review", &[Esc, Delete]),
            ],
        );
        record(
            "sessions",
            if width == 38 { 12 } else { 18 },
            &[
                ("list", &[]),
                ("rename", &[F(2)]),
                ("next", &[Esc, Down]),
                ("rename-next", &[F(2)]),
                ("saved", &[Esc, Down]),
                ("new", &[Char('n')]),
            ],
        );
        record(
            "clipboard",
            6,
            &[
                ("test", &[]),
                ("url", &[Down]),
                ("code", &[Down]),
                ("build", &[Down]),
                (
                    "search",
                    &"build cargo".chars().map(Char).collect::<Vec<_>>(),
                ),
                ("deleted", &[Delete]),
            ],
        );
        record(
            "remotes",
            if width == 38 { 14 } else { 22 },
            &[
                ("online", &[]),
                ("tabs", &[Enter]),
                ("panes", &[Enter]),
                ("logs", &[Down]),
                ("spawned", &[Char('N')]),
            ],
        );
        record(
            "remotes",
            if width == 38 { 14 } else { 22 },
            &[
                ("online", &[]),
                ("add", &[Char('n'), Char('l'), Char('a'), Char('b')]),
                ("tabs", &[Esc, Enter]),
                ("panes", &[Enter]),
                ("logs", &[Down]),
                ("linked", &[Enter]),
                (
                    "edit",
                    &[
                        Char('e'),
                        Char('O'),
                        Char('r'),
                        Char('b'),
                        Char('i'),
                        Char('t'),
                        Right,
                    ],
                ),
                ("named", &[Enter]),
            ],
        );
    }
    for width in [72, 38] {
        book.record(
            &fixture::Workspace::new(),
            "emoji",
            width,
            9,
            &[
                ("rat", &[]),
                ("galaxy", &[Down]),
                ("cheese", &[Down]),
                ("thumb", &[Down]),
                ("kaomoji", &[Right]),
                ("flip", &[Down]),
                ("restore", &[Down]),
                ("unicode", &[Right]),
                ("diamond", &[Down]),
                ("star", &[Down]),
                (
                    "nerd",
                    &std::iter::once(Right)
                        .chain("oct zap".chars().map(Char))
                        .collect::<Vec<_>>(),
                ),
                (
                    "search",
                    &std::iter::once(Right)
                        .chain([Backspace; 7])
                        .chain("yellow circle".chars().map(Char))
                        .collect::<Vec<_>>(),
                ),
            ],
        );
    }
    for width in [72, 38] {
        let w = fixture::Workspace::new();
        // Demo audio and transcript are local fixtures. Never access a real microphone.
        use std::os::unix::fs::PermissionsExt;
        let engine = w.root.path().join("whisper-cli");
        fs::write(
            &engine,
            "#!/bin/sh\nprintf 'Explain why the session expires too early.'\n",
        )
        .unwrap();
        fs::set_permissions(engine, fs::Permissions::from_mode(0o700)).unwrap();
        let config = w.root.path().join(".config/ratspace");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("ratspace.toml"),
            r#"
            [voice]
            recorder = ["sh", "-c", "for x in 0 3 6 1 7 5 2 4; do head -c 12000 /dev/zero | tr '\\000' \\\\0${x}0; sleep 0.1; done; sleep 10"]
            provider = ["whisper-cli"]
        "#,
        )
        .unwrap();
        book.record(
            &w,
            "voice",
            width,
            11,
            &[
                ("ready", &[]),
                ("recording", &[Char(' ')]),
                ("review", &[Char(' ')]),
                ("edit", &[Char('e')]),
                ("sent", &[Enter, Enter]),
            ],
        );
    }
    let mut out = Vec::new();
    writeln!(out, "{{\"styles\":{},", json!(book.styles)).unwrap();
    let rows = book
        .rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join(",\n");
    writeln!(out, "\"rows\":[\n{rows}\n],").unwrap();
    writeln!(out, "\"frames\":{}}}", book.frames).unwrap();
    assert!(!String::from_utf8_lossy(&out).contains("/tmp/"));
    fs::write("../../website/demo/component-frames.json", out).unwrap();
}
