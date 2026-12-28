//! Exercise the native Settings, Screenshot, and PickColor D-Bus portal backend.
use super::{Home, Viewer, until};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader},
    os::unix::fs::FileExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
use zbus::{
    blocking::{Connection, Proxy, connection::Builder},
    zvariant::{ObjectPath, OwnedValue, Value as Variant},
};

const NAME: &str = "org.freedesktop.impl.portal.desktop.ratspace";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.impl.portal.Settings";
const SCREENSHOT: &str = "org.freedesktop.impl.portal.Screenshot";
const REQUEST: &str = "org.freedesktop.impl.portal.Request";
const APPEARANCE: &str = "org.freedesktop.appearance";

struct Bus(Child);

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn bus(home: &Home) -> Option<(Bus, String, Connection)> {
    let mut child = match Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .env("XDG_DATA_HOME", home.0.path())
        .env("XDG_DATA_DIRS", home.0.path())
        .arg(format!(
            "--address=unix:path={}/bus",
            home.0.path().display()
        ))
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(c) => Bus(c),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("{e}"),
    };
    let mut address = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().to_owned();
    let conn = Builder::address(address.as_str()).unwrap().build().unwrap();
    Some((child, address, conn))
}

fn attach_tty(info: &Value, width: i32, height: i32) -> (Viewer, File) {
    let viewer = Viewer::connect(info);
    assert_eq!(viewer.receive().0, json!({"Hello":1}));
    viewer.send(json!({"Resize":{"width":width,"height":height,"scale":1.0,"tty":true}}));
    let (msg, file) = viewer.receive();
    assert!(msg["Frame"].is_object());
    (viewer, file.unwrap())
}

fn open_clean_qt(home: &Home, args: &[&str]) -> Value {
    let output = home
        .command(args)
        .env_remove("QT_QPA_PLATFORMTHEME")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn wait_for_picker(viewer: &Viewer, screen: &File, width: usize) {
    let mut center = vec![0; width * 180 * 4];
    until(|| {
        viewer.send(json!("Ready"));
        loop {
            let msg = viewer.receive().0;
            if msg["Frame"].is_object() {
                break;
            }
        }
        screen
            .read_exact_at(&mut center, (width * 150 * 4) as u64)
            .unwrap();
        center
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 210 && p[1] > 145 && p[2] < 100)
    });
}

fn drain_until_frame(viewer: &Viewer) {
    viewer.send(json!("Ready"));
    loop {
        let msg = viewer.receive().0;
        if msg["Frame"].is_object() {
            return;
        }
    }
}

fn percent_decode_path(uri: &str) -> PathBuf {
    let rest = uri.strip_prefix("file://").expect("file:// URI");
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(String::from_utf8(out).unwrap())
}

#[test]
fn settings_portal_tracks_theme_reload_qt_env_and_tty_lifecycle() {
    let home = Home::new();
    let Some((_bus, _addr, conn)) = bus(&home) else {
        return;
    };
    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).unwrap();
    let work = open_clean_qt(&home, &["open", "work", "--size", "800x480"]);
    let other = open_clean_qt(&home, &["open", "other", "--size", "800x480"]);

    // Headless sessions never export QT_QPA_PLATFORMTHEME=xdgdesktopportal.
    let headless_qt = home.run(&[
        "-s",
        "work",
        "run",
        "--",
        "sh",
        "-c",
        "printf 'qt=%s\\n' \"$QT_QPA_PLATFORMTHEME\"; sleep 5",
    ]);
    let headless_id = headless_qt["id"].as_str().unwrap();
    until(|| {
        home.run(&["-s", "work", "capture", "-b", headless_id])["text"]
            .as_str()
            .unwrap()
            .contains("qt=")
    });
    assert!(
        !home.run(&["-s", "work", "capture", "-b", headless_id])["text"]
            .as_str()
            .unwrap()
            .contains("xdgdesktopportal")
    );
    home.run(&["-s", "work", "close", headless_id]);

    // Nested viewers must never claim the TTY portal bus name.
    let nested = Viewer::attach(&work);
    assert!(!dbus.name_has_owner(NAME.try_into().unwrap()).unwrap());
    drop(nested);
    until(|| home.run(&["-s", "work", "workspace", "snapshot"])["output"]["attached"] == false);

    let (viewer, _screen) = attach_tty(&work, 800, 480);
    let proxy = Proxy::new(&conn, NAME, PATH, SETTINGS).unwrap();
    until(|| {
        proxy
            .call::<_, _, OwnedValue>("ReadOne", &(APPEARANCE, "color-scheme"))
            .ok()
            .and_then(|v| u32::try_from(v).ok())
            == Some(1)
    });

    assert_eq!(proxy.get_property::<u32>("version").unwrap(), 2);
    let read_scheme: OwnedValue = proxy.call("Read", &(APPEARANCE, "color-scheme")).unwrap();
    assert_eq!(u32::try_from(read_scheme).unwrap(), 1);
    let contrast: OwnedValue = proxy.call("ReadOne", &(APPEARANCE, "contrast")).unwrap();
    assert_eq!(u32::try_from(contrast).unwrap(), 0);
    let accent: OwnedValue = proxy
        .call("ReadOne", &(APPEARANCE, "accent-color"))
        .unwrap();
    let accent: (f64, f64, f64) = accent.try_into().unwrap();
    assert!((accent.0 - 0x74 as f64 / 255.0).abs() < 1e-6);
    assert!((accent.1 - 0x87 as f64 / 255.0).abs() < 1e-6);
    assert!((accent.2 - 0x9a as f64 / 255.0).abs() < 1e-6);

    let matched: HashMap<String, HashMap<String, OwnedValue>> = proxy
        .call("ReadAll", &(vec!["org.freedesktop.*"],))
        .unwrap();
    assert!(matched.contains_key(APPEARANCE));
    assert_eq!(matched[APPEARANCE].len(), 3);
    let empty: HashMap<String, HashMap<String, OwnedValue>> =
        proxy.call("ReadAll", &(vec!["org.gnome.*"],)).unwrap();
    assert!(empty.is_empty());

    let missing = proxy.call::<_, _, OwnedValue>("ReadOne", &(APPEARANCE, "unknown"));
    assert!(missing.is_err());

    // Once the TTY portal is active, newly spawned panes default QT_QPA_PLATFORMTHEME.
    let tty_qt = home.run(&[
        "-s",
        "work",
        "run",
        "--",
        "sh",
        "-c",
        "printf 'qt=%s\\n' \"$QT_QPA_PLATFORMTHEME\"; sleep 5",
    ]);
    let tty_id = tty_qt["id"].as_str().unwrap();
    until(|| {
        home.run(&["-s", "work", "capture", "-b", tty_id])["text"]
            .as_str()
            .unwrap()
            .contains("qt=xdgdesktopportal")
    });
    home.run(&["-s", "work", "close", tty_id]);

    // Subscribe to SettingChanged signals, then reload with a light theme and custom Qt theme.
    let signals = proxy.receive_signal("SettingChanged").unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for event in signals {
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    home.config(
        "[bar]\ncommand = []\n[env]\nQT_QPA_PLATFORMTHEME = \"qt6ct\"\n\
         [compositor.style]\nactive_border_color = \"#1e66f5\"\n\
         [theme]\nbackground = \"#eff1f5\"\n",
    );
    home.run(&["-s", "work", "reload"]);

    let mut changed = HashMap::new();
    for _ in 0..2 {
        let msg = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let (ns, key, val): (String, String, OwnedValue) = msg.body().deserialize().unwrap();
        assert_eq!(ns, APPEARANCE);
        changed.insert(key, val);
    }
    assert_eq!(
        u32::try_from(changed.remove("color-scheme").unwrap()).unwrap(),
        2
    );
    let new_accent: (f64, f64, f64) = changed.remove("accent-color").unwrap().try_into().unwrap();
    assert!((new_accent.0 - 0x1e as f64 / 255.0).abs() < 1e-6);
    assert!((new_accent.1 - 0x66 as f64 / 255.0).abs() < 1e-6);
    assert!((new_accent.2 - 0xf5 as f64 / 255.0).abs() < 1e-6);

    let scheme_after: OwnedValue = proxy
        .call("ReadOne", &(APPEARANCE, "color-scheme"))
        .unwrap();
    assert_eq!(u32::try_from(scheme_after).unwrap(), 2);

    // Explicit [env] QT_QPA_PLATFORMTHEME overrides the automatic TTY default.
    let custom_qt = home.run(&[
        "-s",
        "work",
        "run",
        "--",
        "sh",
        "-c",
        "printf 'qt=%s\\n' \"$QT_QPA_PLATFORMTHEME\"; sleep 5",
    ]);
    let custom_id = custom_qt["id"].as_str().unwrap();
    until(|| {
        home.run(&["-s", "work", "capture", "-b", custom_id])["text"]
            .as_str()
            .unwrap()
            .contains("qt=qt6ct")
    });
    home.run(&["-s", "work", "close", custom_id]);

    // Switching TTY viewers transfers ownership cleanly, and detaching releases the name.
    let owners = || {
        dbus.list_queued_owners(NAME.try_into().unwrap())
            .unwrap_or_default()
    };
    let (other_viewer, _other_screen) = attach_tty(&other, 800, 480);
    until(|| owners().len() == 2);
    drop(viewer);
    until(|| owners().len() == 1);
    let transferred: OwnedValue = proxy
        .call("ReadOne", &(APPEARANCE, "color-scheme"))
        .unwrap();
    assert_eq!(u32::try_from(transferred).unwrap(), 1);
    drop(other_viewer);
    until(|| !dbus.name_has_owner(NAME.try_into().unwrap()).unwrap());
}

#[test]
fn screenshot_and_pick_color_portals_capture_pixels_and_honor_cancellation() {
    let home = Home::new();
    home.config(
        "[bar]\ncommand = []\n[compositor.animations]\nenabled = false\n\
         [theme]\nbackground = \"#123456\"\n",
    );
    let Some((_bus, addr, conn)) = bus(&home) else {
        return;
    };
    let info = open_clean_qt(&home, &["open", "shot", "--size", "800x480"]);
    let (viewer, screen) = attach_tty(&info, 800, 480);
    let settings = Proxy::new(&conn, NAME, PATH, SETTINGS).unwrap();
    until(|| {
        settings
            .call::<_, _, OwnedValue>("ReadOne", &(APPEARANCE, "color-scheme"))
            .is_ok()
    });

    // 1. Screenshot with interactive=false still requires picker confirmation and captures a clean region.
    let call_addr = addr.clone();
    let shot_call = thread::spawn(move || {
        let conn = Builder::address(call_addr.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = Proxy::new(&conn, NAME, PATH, SCREENSHOT).unwrap();
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/t/s1").unwrap();
        let options = HashMap::from([("interactive", Variant::Bool(false))]);
        proxy
            .call::<_, _, (u32, HashMap<String, OwnedValue>)>(
                "Screenshot",
                &(handle, "org.example.App", "", options),
            )
            .unwrap()
    });
    wait_for_picker(&viewer, &screen, 800);
    // Select "Draw a region" (Up wraps to last item) then Enter.
    for key in [111, 36] {
        viewer.key(key, true);
        viewer.key(key, false);
    }
    for (point, pressed) in [(0.75, true), (0.25, false)] {
        viewer.send(json!({"Pointer":{"Motion":{"time":1,"data":[point,point]}}}));
        viewer.send(json!({"Pointer":{"Button":{"time":2,"data":{"pressed":pressed,"code":272}}}}));
    }
    // Acknowledge the previous frame so the clean post-picker frame is presented and captured.
    drain_until_frame(&viewer);
    let (response, results) = shot_call.join().unwrap();
    assert_eq!(response, 0);
    let uri = String::try_from(results.get("uri").unwrap().clone()).unwrap();
    let path = percent_decode_path(&uri);
    let image = image::open(&path).unwrap().to_rgba8();
    assert_eq!(image.dimensions(), (400, 240));
    // Verify background pixels are captured and neither picker gold nor yellow outline leaked into the PNG.
    assert!(
        image
            .pixels()
            .any(|p| p.0[0] == 0x12 && p.0[1] == 0x34 && p.0[2] == 0x56)
    );
    assert!(
        !image
            .pixels()
            .any(|p| p.0[0] > 240 && p.0[1] > 180 && p.0[2] < 80)
    );

    // 2. Esc cancels an active Screenshot picker with response == 1.
    let call_addr = addr.clone();
    let esc_call = thread::spawn(move || {
        let conn = Builder::address(call_addr.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = Proxy::new(&conn, NAME, PATH, SCREENSHOT).unwrap();
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/t/s2").unwrap();
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        proxy
            .call::<_, _, (u32, HashMap<String, OwnedValue>)>(
                "Screenshot",
                &(handle, "", "", options),
            )
            .unwrap()
    });
    wait_for_picker(&viewer, &screen, 800);
    viewer.key(9, true);
    viewer.key(9, false);
    let (response, results) = esc_call.join().unwrap();
    assert_eq!(response, 1);
    assert!(results.is_empty());

    // 3. org.freedesktop.impl.portal.Request.Close cancels an active Screenshot picker.
    let close_path = "/org/freedesktop/portal/desktop/request/t/s3";
    let call_addr = addr.clone();
    let close_call = thread::spawn(move || {
        let conn = Builder::address(call_addr.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = Proxy::new(&conn, NAME, PATH, SCREENSHOT).unwrap();
        let handle = ObjectPath::try_from(close_path).unwrap();
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        proxy
            .call::<_, _, (u32, HashMap<String, OwnedValue>)>(
                "Screenshot",
                &(handle, "", "", options),
            )
            .unwrap()
    });
    wait_for_picker(&viewer, &screen, 800);
    let req_proxy = Proxy::new(&conn, NAME, close_path, REQUEST).unwrap();
    req_proxy.call::<_, _, ()>("Close", &()).unwrap();
    let (response, results) = close_call.join().unwrap();
    assert_eq!(response, 1);
    assert!(results.is_empty());

    // 4. PickColor switches cursor to crosshair, reads the clicked pixel, and honors Esc.
    drain_until_frame(&viewer);
    let call_addr = addr.clone();
    let color_call = thread::spawn(move || {
        let conn = Builder::address(call_addr.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = Proxy::new(&conn, NAME, PATH, SCREENSHOT).unwrap();
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/t/c1").unwrap();
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        proxy
            .call::<_, _, (u32, HashMap<String, OwnedValue>)>(
                "PickColor",
                &(handle, "", "", options),
            )
            .unwrap()
    });
    loop {
        let msg = viewer.receive().0;
        if msg["Cursor"] == "crosshair" {
            break;
        }
        if msg["Frame"].is_object() {
            viewer.send(json!("Ready"));
        }
    }
    viewer.send(json!({"Pointer":{"Motion":{"time":3,"data":[0.5,0.5]}}}));
    for pressed in [true, false] {
        viewer.send(json!({"Pointer":{"Button":{"time":4,"data":{"pressed":pressed,"code":272}}}}));
    }
    let (response, results) = color_call.join().unwrap();
    assert_eq!(response, 0);
    let color: (f64, f64, f64) = results.get("color").unwrap().clone().try_into().unwrap();
    let mut pixel = [0u8; 4];
    screen
        .read_exact_at(&mut pixel, ((240 * 800 + 400) * 4) as u64)
        .unwrap();
    assert!((color.0 - f64::from(pixel[0]) / 255.0).abs() < 1e-6);
    assert!((color.1 - f64::from(pixel[1]) / 255.0).abs() < 1e-6);
    assert!((color.2 - f64::from(pixel[2]) / 255.0).abs() < 1e-6);

    // 4b. Esc cancels an active PickColor interaction with response == 1.
    let call_addr = addr.clone();
    let color_esc = thread::spawn(move || {
        let conn = Builder::address(call_addr.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = Proxy::new(&conn, NAME, PATH, SCREENSHOT).unwrap();
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/t/c2").unwrap();
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        proxy
            .call::<_, _, (u32, HashMap<String, OwnedValue>)>(
                "PickColor",
                &(handle, "", "", options),
            )
            .unwrap()
    });
    loop {
        let msg = viewer.receive().0;
        if msg["Cursor"] == "crosshair" {
            break;
        }
        if msg["Frame"].is_object() {
            viewer.send(json!("Ready"));
        }
    }
    viewer.key(9, true);
    viewer.key(9, false);
    let (response, results) = color_esc.join().unwrap();
    assert_eq!(response, 1);
    assert!(results.is_empty());

    // 5. Detaching the viewer cancels an active Screenshot picker with response == 1.
    let call_addr = addr.clone();
    let detach_call = thread::spawn(move || {
        let conn = Builder::address(call_addr.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = Proxy::new(&conn, NAME, PATH, SCREENSHOT).unwrap();
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/t/s4").unwrap();
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        proxy
            .call::<_, _, (u32, HashMap<String, OwnedValue>)>(
                "Screenshot",
                &(handle, "", "", options),
            )
            .unwrap()
    });
    wait_for_picker(&viewer, &screen, 800);
    drop(viewer);
    let (response, results) = detach_call.join().unwrap();
    assert_eq!(response, 1);
    assert!(results.is_empty());
}
