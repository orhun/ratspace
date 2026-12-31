use super::{Home, UnixStream, Value, Viewer, client, json, until};
use wayland_client::protocol::wl_touch::Event;

fn attach(info: &Value, tty: bool) -> Viewer {
    let peer = Viewer::connect(info);
    assert_eq!(peer.receive().0, json!({"Hello":1}));
    peer.send(json!({"Resize":{"width":1280,"height":720,"scale":1.0,"tty":tty,"touch":true}}));
    assert_eq!(peer.receive().0, json!("TouchReady"));
    assert!(peer.receive().0["Frame"].is_object());
    peer.send(json!({"Touch":"Available"}));
    peer
}

impl Viewer {
    fn down(&self, id: i32, x: f64, y: f64) {
        self.send(json!({"Touch":{"Down":{"id":id,"at":[x,y],"time":100}}}));
    }
    fn motion(&self, id: i32, x: f64, y: f64) {
        self.send(json!({"Touch":{"Motion":{"id":id,"at":[x,y],"time":120}}}));
    }
    fn up(&self, id: i32) {
        self.send(json!({"Touch":{"Up":{"id":id,"time":140}}}));
    }
}

#[test]
fn taps_focus_but_cancel_and_scrolling_do_not_click() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []");
    let peer = attach(&home.run(&["open", "work"]), false);
    let active = || home.run(&["pane", "inspect"])["id"].clone();
    peer.shortcut(57, false);
    until(|| active() == "pane-2");
    home.run(&["send", "-b", "pane-1", "--submit", "seq 1 100"]);
    let first = || {
        home.run(&["capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .and_then(|line| line.trim().parse::<i32>().ok())
            .unwrap_or_default()
    };
    until(|| first() > 50);
    let initial = first();
    peer.down(3, 0.25, 0.25);
    peer.send(json!({"Touch":"Cancel"}));
    peer.up(3);
    peer.down(3, 0.25, 0.25);
    peer.motion(3, 0.85, 0.75);
    peer.up(3);
    until(|| first() < initial);
    assert_eq!(active(), "pane-2");
    peer.down(7, 0.25, 0.25);
    peer.motion(7, 0.251, 0.25);
    peer.up(7);
    until(|| active() == "pane-1");
    peer.down(8, 0.75, 0.25);
    peer.send(json!({"Focus":false}));
    peer.up(8);
    peer.send(json!({"Focus":true}));
    peer.shortcut(57, false);
    until(|| active() == "pane-3");
    assert_eq!(home.run(&["pane", "list"]).as_array().unwrap().len(), 3);
}

#[test]
fn mouse_clicks_resume_at_the_last_touch_position() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []");
    let peer = attach(&home.run(&["open", "work"]), true);
    let active = || home.run(&["pane", "inspect"])["id"].clone();
    let click = || {
        for pressed in [true, false] {
            peer.send(
                json!({"Pointer":{"Button":{"time":200,"data":{"code":272,"pressed":pressed}}}}),
            );
        }
    };
    peer.shortcut(57, false);
    until(|| active() == "pane-2");
    peer.send(json!({"Pointer":{"Motion":{"time":1,"data":[0.75,0.5]}}}));
    peer.down(1, 0.25, 0.5);
    peer.up(1);
    until(|| active() == "pane-1");
    home.run(&["pane", "focus", "pane-2"]);
    click();
    until(|| active() == "pane-1");

    // A scroll doesn't click, but moves the pointer through to its final position.
    peer.down(2, 0.25, 0.25);
    peer.motion(2, 0.75, 0.75);
    peer.up(2);
    click();
    until(|| active() == "pane-2");
}

#[test]
fn native_multitouch_uses_surface_coordinates_and_cancels_on_focus_loss() {
    for tty in [true, false] {
        let home = Home::new();
        home.config("compositor.animations.enabled = false\nbar.command = []");
        let info = home.run(&["open", "work", "--size", "1280x720"]);
        let peer = attach(&info, tty);
        let frame = || {
            if tty {
                peer.send(json!({"Touch":"Frame"}))
            }
        };
        let events = client::exercise_touch(
            UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap(),
            || {
                peer.down(72, 0.5, 0.5);
                frame();
                peer.down(99, 0.75, 0.6);
                frame();
                peer.motion(72, 0.55, 0.5);
                frame();
                peer.up(99);
                frame();
                peer.send(json!({"Focus":false}));
                peer.send(json!({"Focus":true}));
                peer.up(72);
                peer.down(101, 0.5, 0.5);
                frame();
                peer.up(101);
                frame();
                peer.shortcut(25, false); // Close the app after all contacts.
            },
        );
        let downs: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::Down { id, x, y, .. } => Some((*id, *x, *y)),
                _ => None,
            })
            .collect();
        assert_eq!(downs.len(), 3, "{events:?}");
        assert!(
            (downs[0].1 - 640.).abs() < 5. && (downs[0].2 - 360.).abs() < 5.,
            "{events:?}"
        );
        assert_ne!(downs[0].0, downs[1].0);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Motion { id: 0, x, .. } if *x > 690.))
        );
        assert!(events.iter().any(|e| matches!(e, Event::Cancel)));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Event::Up { .. }))
                .count(),
            2
        );
        assert_eq!(
            events.iter().filter(|e| matches!(e, Event::Frame)).count(),
            6
        );
    }
}

#[test]
#[ignore = "requires a Wayland client with EGL, software rendering and an XCursor theme"]
fn nested_touch_reaches_both_halves_of_a_wide_window() {
    // Drive Winit through a real wl_touch seat on an outer Ratspace desktop.
    let home = Home::new();
    home.config(
        r#"
        compositor.animations.enabled = false
        bar.command = []
        bindings.multiplexer.keys = [{ key = "s", action = "SplitDown" }]
    "#,
    );
    let outer = home.run(&["open", "outer", "--size", "1280x720"]);
    let inner = home.run(&["open", "work"]);
    let peer = attach(&outer, false);
    let active = || home.run(&["-s", "work", "pane", "inspect"])["id"].clone();
    let first = Viewer::attach(&inner);
    first.shortcut(39, false);
    until(|| active() == "pane-2");
    drop(first);
    until(|| home.run(&["session", "inspect", "work"])["attached"] == false);
    let mut viewer = home
        .binary()
        .env(
            "WAYLAND_DISPLAY",
            outer["wayland_display"].as_str().unwrap(),
        )
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env_remove("SSH_TTY")
        .args(["attach", "work"])
        .spawn()
        .unwrap();
    until(|| home.run(&["-s", "outer", "app", "list"])[0]["focused"] == true);
    for (id, y, pane) in [(1, 0.25, "pane-1"), (2, 0.75, "pane-2")] {
        until(|| {
            peer.down(id, 0.50, y);
            peer.up(id);
            active() == pane
        });
    }
    // The bottom pane is empty here. Only the software cursor should
    // disturb the background around either contact, even after release.
    let cursors = || {
        let shot = home.run(&["-s", "outer", "screenshot", "app-1"]);
        let pixels = image::open(shot["path"].as_str().unwrap())
            .unwrap()
            .into_rgba8();
        let background = pixels.get_pixel(640, 540);
        [384, 896].map(|x| {
            (510..580).any(|y| (x - 30..x + 40).any(|i| pixels.get_pixel(i, y) != background))
        })
    };
    peer.down(3, 0.3, 0.75);
    until(|| cursors() == [true, false]);
    peer.motion(3, 0.7, 0.75);
    peer.up(3);
    until(|| cursors() == [false, true]);
    peer.send(json!({"Pointer":{"Motion":{"time":200,"data":[0.5,0.5]}}}));
    until(|| cursors() == [false, false]);
    home.run(&["detach", "work"]);
    assert!(viewer.wait().unwrap().success());
}

#[test]
fn pinch_and_pan_space_without_opening_a_pane_or_resizing_the_app() {
    use std::os::unix::fs::FileExt;
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []");
    let info = home.run(&["open", "work", "--size", "1280x720"]);
    let peer = Viewer::connect(&info);
    assert_eq!(peer.receive().0, json!({"Hello":1}));
    peer.send(json!({"Resize":{"width":1280,"height":720,"scale":1.0,"touch":true}}));
    assert_eq!(peer.receive().0, json!("TouchReady"));
    let frame = peer.receive().1.unwrap();
    home.run(&["mode", "space"]);
    client::exercise_with_buffer(
        UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap(),
        (64, 64),
        |size| {
            let original = size();
            // The test surface is black on a non-black starfield.
            let bounds = || {
                peer.send(json!("Ready"));
                assert!(peer.receive().0["Frame"].is_object());
                let mut row = [0; 1280 * 4];
                frame.read_exact_at(&mut row, 1280 * 360 * 4).unwrap();
                let mut pixels = row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p[..3] == [0, 0, 0])
                    .map(|(i, _)| i);
                (pixels.next().unwrap(), pixels.next_back().unwrap())
            };
            let (left, right) = bounds();
            peer.down(1, 0.02, 0.5);
            peer.down(2, 0.98, 0.5);
            peer.motion(1, 0.24, 0.5);
            peer.motion(2, 0.76, 0.5);
            peer.up(1);
            peer.up(2);
            let mut before = 0;
            until(|| {
                let (a, b) = bounds();
                before = a;
                b - a < (right - left) * 3 / 4
            });
            peer.down(3, 0.02, 0.5);
            peer.motion(3, 0.22, 0.5);
            peer.up(3);
            until(|| bounds().0 > before + 120);
            assert_eq!(size(), original);
            assert_eq!(home.run(&["pane", "list"]).as_array().unwrap().len(), 1);
            home.run(&["close", "pane-1"]);
        },
    );
}

#[test]
fn splash_tap_opens_a_terminal_but_cancel_does_not() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    home.run(&["close", "pane-1"]);
    let snapshot = || home.run(&["workspace", "snapshot"]);
    until(|| snapshot()["mode"] == "splash");
    let peer = attach(&info, false);
    peer.down(1, 0.5, 0.5);
    peer.send(json!({"Touch":"Cancel"}));
    peer.up(1);
    peer.down(2, 0.5, 0.5);
    peer.up(2);
    until(|| snapshot()["mode"] == "multiplexer");
    assert_eq!(snapshot()["panes"].as_array().unwrap().len(), 1);
}

#[test]
fn touch_drag_swaps_panes_by_header_and_taps_the_bar() {
    let home = Home::new();
    home.config("compositor.animations.enabled=false\nspacebar.left=[]\nspacebar.right=[]\nspacebar.theme.stars=false\nspacebar.center=['costs']");
    let peer = attach(&home.run(&["open", "work"]), false);
    peer.send(json!("Ready"));
    let panes = || home.run(&["pane", "list"]);
    until(|| panes()[0]["geometry"]["y"].as_u64().unwrap() > 0);
    peer.shortcut(57, false);
    until(|| panes()[1]["focused"] == true);
    let first_x = || {
        home.run(&["pane", "inspect", "pane-1"])["geometry"]["x"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(first_x(), 0);
    peer.down(1, 0.25, 0.09);
    peer.motion(1, 0.75, 0.50);
    peer.up(1);
    until(|| first_x() > 0);
    peer.down(2, 0.50, 0.025);
    peer.up(2);
    until(|| panes()[2]["component"] == "costs");
}

#[test]
fn double_tap_in_space_allows_finger_drift_but_not_a_drag() {
    let home = Home::new();
    home.config("compositor.animations.enabled=false\nbar.command=[]");
    let peer = attach(&home.run(&["open", "work"]), false);
    home.run(&["mode", "space"]);
    let count = || home.run(&["pane", "list"]).as_array().unwrap().len();
    peer.down(1, 0.02, 0.02);
    peer.up(1);
    peer.down(2, 0.02, 0.02);
    peer.motion(2, 0.2, 0.02);
    peer.up(2);
    // The two taps land 13 pixels apart, outside the mouse double-click radius.
    peer.down(3, 0.02, 0.02);
    peer.up(3);
    peer.down(4, 0.03, 0.02);
    peer.up(4);
    until(|| count() == 2);
    peer.send(json!("Ready"));
    assert!(peer.receive().0["Frame"].is_object());
    assert_eq!(count(), 2);
}

#[test]
fn tapping_a_window_jump_tile_selects_another_tab_and_touch_interrupts_a_tour() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false\nbar.command = []\nfont.size = 20.0");
    let peer = attach(&home.run(&["open", "work"]), false);
    let active = || home.run(&["pane", "inspect"])["id"].clone();
    peer.shortcut(28, false); // Super+T
    until(|| active() == "pane-2");
    peer.shortcut(44, false); // Super+J
    peer.down(1, 0.42, 0.5);
    peer.up(1);
    until(|| active() == "pane-1");
    home.run(&["mode", "space"]);
    home.run(&["tour", "start", "--loop"]);
    peer.down(2, 0.35, 0.4);
    until(|| home.run(&["tour", "status"])["running"] == false);
    peer.up(2);
}
