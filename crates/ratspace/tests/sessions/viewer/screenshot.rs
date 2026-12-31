use super::{Home, Viewer, client, notifications, until};
use serde_json::{Value, json};
use std::{io::Read, os::unix::net::UnixStream, path::PathBuf, time::Duration};

const PRINT: u32 = 107;

fn capture(info: &Value, viewer: &Viewer) -> PathBuf {
    viewer.send(json!("Ready"));
    until(|| {
        notifications::list(info)[0]["summary"]
            .as_str()
            .is_some_and(|s| s.starts_with("Screenshot"))
    });
    let notification = &notifications::list(info)[0];
    assert_eq!(
        notification["summary"], "Screenshot saved and copied",
        "{notification}"
    );
    PathBuf::from(notification["body"].as_str().unwrap())
}

#[test]
fn print_saves_the_display_and_offers_the_same_png_to_wayland_apps() {
    let home = Home::new();
    let info = home.run(&["open", "work", "--size", "1280x720"]);
    let mut viewer = None;
    let mut expected = Vec::new();
    let pastes = client::exercise_paste(
        UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap(),
        |roundtrip| {
            let peer = viewer.insert(Viewer::attach(&info));
            peer.key(PRINT, true);
            peer.key(PRINT, false);
            let path = capture(&info, peer);
            assert!(path.starts_with(home.0.path().join("Pictures/Screenshots")));
            expected = std::fs::read(path).unwrap();
            let image = image::load_from_memory(&expected).unwrap().to_rgba8();
            assert_eq!(image.dimensions(), (800, 480));
            assert!(
                image.pixels().any(|pixel| pixel != image.get_pixel(0, 0)),
                "blank screenshot"
            );
            roundtrip();
            for _ in 0..2 {
                peer.key(37, true);
                peer.key(55, true);
                peer.key(55, false);
                peer.key(37, false);
            }
            until(|| roundtrip() == 2);
            roundtrip();
            peer.shortcut(25, false); // Close the test app.
        },
    );
    for mut stream in pastes {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert!(bytes == expected);
    }
}

#[test]
fn shift_print_cancels_mid_drag_then_captures_a_backwards_selection() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let viewer = Viewer::attach(&info);
    let select = || {
        viewer.key(50, true);
        viewer.key(PRINT, true);
        viewer.key(PRINT, false);
        viewer.key(50, false);
    };
    let pointer = |point: f64, pressed: bool| {
        viewer.send(json!({"Pointer":{"Motion":{"time":1,"data":[point,point]}}}));
        viewer.send(json!({"Pointer":{"Button":{"time":2,"data":{"pressed":pressed,"code":272}}}}));
    };
    select();
    pointer(0.1, true);
    viewer.key(9, true);
    viewer.key(9, false);
    pointer(0.9, false);
    select();
    pointer(0.75, true);
    pointer(0.25, false);
    let path = capture(&info, &viewer);
    assert_eq!(image::image_dimensions(&path).unwrap(), (400, 240));
    assert_eq!(path.parent().unwrap().read_dir().unwrap().count(), 1);
}

#[test]
fn super_print_captures_only_the_focused_split() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false");
    let info = home.run(&["open", "work"]);
    home.run(&["spawn"]);
    let viewer = Viewer::attach(&info);
    viewer.shortcut(PRINT, false);
    let (w, h) = image::image_dimensions(capture(&info, &viewer)).unwrap();
    assert!((360..=420).contains(&w) && h > 420, "{w}x{h}");
}

#[test]
fn custom_screenshot_key_works_in_space() {
    let home = Home::new();
    home.config(
        r#"compositor.animations.enabled = false
        [bindings.multiplexer]
        keys = [{ key = "F5", leader = false, action = "ScreenshotPane" }]"#,
    );
    let info = home.run(&["open", "work"]);
    let viewer = Viewer::attach(&info);
    home.run(&["mode", "space", "--fit"]);
    viewer.key(71, true);
    viewer.key(71, false);
    let (w, h) = image::image_dimensions(capture(&info, &viewer)).unwrap();
    assert!(w < 800 && h < 480, "{w}x{h}");
}

#[test]
fn pane_screenshot_clips_at_the_space_viewport() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false");
    let info = home.run(&["open", "work"]);
    let viewer = Viewer::attach(&info);
    home.run(&["mode", "space", "--fit"]);
    for _ in 0..3 {
        viewer.shortcut(114, false); // Pan right, leaving the left edge off-screen.
    }
    viewer.shortcut(PRINT, false);
    let (w, h) = image::image_dimensions(capture(&info, &viewer)).unwrap();
    assert!(w < 600 && h < 480, "{w}x{h}");
}

#[test]
fn pasting_a_screenshot_copies_pixels_to_the_imported_terminal_host_without_submitting() {
    let home = Home::new();
    home.config("compositor.animations.enabled = false");
    home.run(&["open", "work"]);
    let info = home.run(&["open", "desk"]);
    let desk = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let viewer = Viewer::attach(&info);
    desk(&["workspace", "import", "local:work"]);
    desk(&["pane", "focus", "pane-2"]);
    viewer.key(PRINT, true);
    viewer.key(PRINT, false);
    let png = capture(&info, &viewer);
    for key in [37, 64, 55] {
        viewer.key(key, true);
    }
    for key in [55, 64, 37] {
        viewer.key(key, false);
    }
    let path = home.0.path().join("Downloads/Ratspace/clipboard.png");
    until(|| path.is_file());
    assert_eq!(std::fs::read(path).unwrap(), std::fs::read(png).unwrap());
    until(|| {
        home.run(&["-s", "work", "capture", "-b", "pane-1"])["text"]
            .as_str()
            .unwrap()
            .replace('\n', "")
            .trim_end()
            .ends_with("clipboard.png")
    });
}

#[test]
fn send_paste_delivers_image_bytes_to_a_headless_wayland_client() {
    let home = Home::new();
    let info = home.run(&["open", "work", "--size", "1280x720"]);
    home.run(&["open", "desk"]);
    let path = home.0.path().join("input.png");
    image::RgbaImage::new(8, 8).save(&path).unwrap();
    let pastes = client::exercise_paste(
        UnixStream::connect(info["wayland_display"].as_str().unwrap()).unwrap(),
        |roundtrip| {
            home.run(&["-s", "desk", "workspace", "import", "local:work"]);
            for n in 1..=2 {
                home.run(&[
                    "-s",
                    "desk",
                    "workspace",
                    "send",
                    path.to_str().unwrap(),
                    "--pane",
                    "pane-2",
                    "--paste",
                ]);
                until(|| roundtrip() == n);
                roundtrip();
            }
            home.run(&["-s", "work", "close", "pane-1"]);
        },
    );
    let expected = std::fs::read(path).unwrap();
    for mut stream in pastes {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
    }
}

#[test]
fn cli_and_window_capture_export_the_exact_png_to_the_focused_nested_viewer() {
    let home = Home::new();
    let info = home.run(&["open", "work"]);
    let viewer = Viewer::connect(&info);
    assert_eq!(viewer.receive().0, json!({"Hello":1}));
    viewer.send(json!("Clipboard"));
    viewer.send(json!({"Focus":true}));
    viewer.send(json!({"Resize":{"width":800,"height":480,"scale":1.0,"image_paste":true}}));
    until(|| home.run(&["workspace", "snapshot"])["output"]["width"] == 800);
    let assert_copied = |path: &Value| {
        let mut actual = Vec::new();
        loop {
            let (msg, fd) = viewer.receive();
            if msg == "WriteClipboard" {
                let mut reader = UnixStream::from(std::os::fd::OwnedFd::from(fd.unwrap()));
                reader
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                reader.read_to_end(&mut actual).unwrap();
                break;
            }
        }
        assert_eq!(actual, std::fs::read(path.as_str().unwrap()).unwrap());
    };
    assert_copied(&home.run(&["screenshot", "pane-1"])["path"]);
    let capture = home.run(&["component", "run", "window-capture", "--pane", "pane-1"]);
    let id = capture["id"].as_str().unwrap();
    let path = || home.run(&["component", "ports", id])["state"]["screenshot"].clone();
    until(|| path().is_string());
    let first = path();
    assert_copied(&first);
    home.run(&["send", "-b", id, "--key", "r"]);
    home.run(&["send", "-b", id, "--key", "Enter"]);
    until(|| path() != first);
    assert_copied(&path());
}

#[test]
fn nested_viewer_can_supply_an_image_or_text_on_explicit_paste() {
    use std::io::Write;
    let home = Home::new();
    home.run(&["open", "work"]);
    let info = home.run(&["open", "desk"]);
    let desk = |args: &[&str]| home.run(&[&["-s", "desk"][..], args].concat());
    let viewer = Viewer::connect(&info);
    assert_eq!(viewer.receive().0, json!({"Hello":1}));
    viewer.send(json!("Clipboard"));
    viewer.send(json!({"Focus":true}));
    viewer.send(json!({"Resize":{"width":800,"height":480,"scale":1.0,"image_paste":true}}));
    desk(&["workspace", "import", "local:work"]);
    desk(&["pane", "focus", "pane-2"]);
    let png = home.0.path().join("input.png");
    image::RgbaImage::new(8, 8).save(&png).unwrap();
    let data = std::fs::read(png).unwrap();
    let request = || {
        for key in [37, 64, 55] {
            viewer.key(key, true);
        }
        for key in [55, 64, 37] {
            viewer.key(key, false);
        }
        loop {
            let (msg, fd) = viewer.receive();
            if msg == "ReadPaste" {
                break fd.unwrap();
            }
        }
    };
    // A clipboard provider can finish after the viewer has lost focus.
    let mut pending = request();
    viewer.send(json!({"Focus":false}));
    viewer.send(json!({"Resize":{"width":900,"height":480,"scale":1.0,"image_paste":true}}));
    viewer.send(json!("Ready"));
    until(|| desk(&["workspace", "snapshot"])["output"]["width"] == 900);
    pending.write_all(&data).unwrap();
    drop(pending);
    viewer.send(json!({"Focus":true}));
    for (bytes, expected) in [(&data[..], "clipboard.png"), (b"hello".as_slice(), "hello")] {
        request().write_all(bytes).unwrap();
        until(|| {
            home.run(&["-s", "work", "capture", "-b", "pane-1"])["text"]
                .as_str()
                .unwrap()
                .replace('\n', "")
                .trim_end()
                .ends_with(expected)
        });
    }
    assert_eq!(
        std::fs::read(home.0.path().join("Downloads/Ratspace/clipboard.png")).unwrap(),
        data
    );
    assert_eq!(
        home.0
            .path()
            .join("Downloads/Ratspace")
            .read_dir()
            .unwrap()
            .count(),
        1
    );
}
