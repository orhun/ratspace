use super::super::{Config, load::DEFAULT_CONFIG};
use super::*;
use crossterm::event::{KeyCode::*, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use std::fs;

fn editor() -> Editor {
    Editor::new(Document::read("ratspace.toml".into(), None).unwrap())
}

fn key(app: &mut Editor, code: crossterm::event::KeyCode) {
    assert!(!app.key(KeyEvent::new(code, KeyModifiers::NONE)).unwrap());
}

#[test]
fn every_shipped_setting_is_reachable() {
    fn visit(item: &toml_edit::Item, section: &str, doc: &Document) {
        for (key, child) in item.as_table_like().unwrap().iter() {
            if child.is_table() {
                let path = if section.is_empty() {
                    key.into()
                } else {
                    format!("{section}.{key}")
                };
                visit(child, &path, doc);
            } else {
                let visible = TABS
                    .iter()
                    .flat_map(|(_, groups)| groups.iter())
                    .any(|(_, path)| *path == section);
                assert_eq!(
                    visible,
                    section != "spacelock" || cfg!(feature = "lock"),
                    "{section}"
                );
                assert!(
                    sections::fields(doc, section).contains(&key.to_string()),
                    "{section}.{key}"
                );
            }
        }
    }
    let app = editor();
    visit(app.doc.defaults.as_item(), "", &app.doc);
}

#[test]
fn presets_validate_and_ratspace_restores_exact_colors() {
    let mut app = editor();
    app.doc.draft = app.doc.defaults.clone();
    assert_eq!(app.presets.len(), 41);
    for idx in 1..app.presets.len() {
        let next = themes::apply(&app.doc, idx).unwrap();
        let config = Config::from_source(Some((app.doc.path.clone(), next.to_string()))).unwrap();
        crate::compositor::validate_settings(&config).unwrap();
        app.doc.draft = next;
    }
    let restored = themes::apply(&app.doc, 0).unwrap();
    assert_eq!(restored.to_string(), DEFAULT_CONFIG);
}

#[test]
fn saves_preserve_comments_sparse_overrides_and_each_previous_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("ratspace.toml");
    let original = "# my desktop\n[font]\nsize = 19 # keep this\n[spacelock]\nidle_seconds = 42\n[other]\nkey = 'test'\n";
    fs::write(&path, original).unwrap();
    let mut doc = Document::read(path.clone(), Some((path.clone(), original.into()))).unwrap();
    set(&mut doc.draft, "font", "size", Some(Value::from(20))).unwrap();
    let first = doc.save().unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert_eq!(saved, original.replace("19", "20"));
    set(
        &mut doc.draft,
        "theme.normal",
        "blue",
        Some(Value::from("#112233")),
    )
    .unwrap();
    let second = doc.save().unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(first).unwrap(), original);
    assert_eq!(fs::read_to_string(second).unwrap(), saved);
    fs::write(&path, "# external").unwrap();
    assert!(doc.save().is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "# external");
}

#[test]
fn validation_precedes_disk_changes_and_first_save_backs_up_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("ratspace.toml");
    let mut doc = Document::read(path.clone(), None).unwrap();
    set(&mut doc.draft, "font", "size", Some(Value::from(0))).unwrap();
    assert!(doc.save().is_err());
    assert!(!path.exists());
    set(&mut doc.draft, "font", "size", Some(Value::from(20))).unwrap();
    let backup = doc.save().unwrap();
    assert_eq!(fs::read_to_string(backup).unwrap(), DEFAULT_CONFIG);
    let valid = fs::read_to_string(&path).unwrap();
    doc.draft["bindings"] = doc.defaults["bindings"].clone();
    let keys = doc.draft["bindings"]["multiplexer"]["keys"]
        .as_array_mut()
        .unwrap();
    keys.push(keys.get(0).unwrap().clone());
    assert!(doc.save().is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), valid);
}

#[test]
fn preview_cancel_apply_and_undo_are_distinct() {
    let mut app = editor();
    for code in [Tab, Down, Char('1')] {
        key(&mut app, code);
    }
    assert!(!app.dirty);
    for code in [Tab, Down, Enter] {
        key(&mut app, code);
    }
    assert!(app.dirty);
    assert_eq!(
        app.doc.get("theme", "background").unwrap().as_str(),
        Some("#282828")
    );
    app.key(KeyEvent::new(Char('z'), KeyModifiers::CONTROL))
        .unwrap();
    assert!(!app.dirty);
    for code in [Char('1'), Enter, Down, Enter, Right, Esc] {
        key(&mut app, code);
    }
    assert!(!app.dirty);
    for code in [
        Enter,
        Char('a'),
        Char('b'),
        Char('c'),
        Char('d'),
        Char('e'),
        Char('f'),
        Enter,
    ] {
        key(&mut app, code);
    }
    assert_eq!(app.value().as_str(), Some("#abcdef"));
}

#[test]
fn layouts_clip_and_list_edits_work() {
    let mut app = editor();
    for tab in 0..TABS.len() {
        app.select(tab, 0).unwrap();
        for (w, h) in [(1, 1), (48, 12), (80, 24), (130, 42)] {
            app.draw(&mut Buffer::empty(Rect::new(0, 0, w, h)));
        }
    }
    for code in [
        Char('3'),
        Enter,
        Down,
        Enter,
        Char('n'),
        Char('c'),
        Char('p'),
        Char('u'),
        Enter,
    ] {
        key(&mut app, code);
    }
    assert_eq!(
        app.value()
            .as_array()
            .unwrap()
            .iter()
            .last()
            .unwrap()
            .as_str(),
        Some("cpu")
    );
    key(&mut app, Delete);
    assert_eq!(app.value().as_array().unwrap().len(), 4);
}

#[test]
fn recording_a_shortcut_preserves_the_action_and_takes_one_undo() {
    let mut app = editor();
    for code in [Char('5'), Enter, Down, Enter, Char('r'), Char('B')] {
        key(&mut app, code);
    }
    let value = app.value();
    let binding = value
        .as_array()
        .unwrap()
        .get(0)
        .unwrap()
        .as_inline_table()
        .unwrap();
    assert_eq!(binding.get("key").unwrap().as_str(), Some("b"));
    assert_eq!(binding.get("with").unwrap().as_str(), Some("shift"));
    assert_eq!(binding.get("action").unwrap().as_str(), Some("NewPane"));
    assert_eq!(app.history.len(), 1);
}

#[test]
fn personal_copy_preserves_system_wallpaper_location() {
    let doc = Document::read(
        "/user/ratspace.toml".into(),
        Some((
            "/system/ratspace.toml".into(),
            "theme.background_image = 'space.png'\ntheme.space.background_image = 'stars.png'"
                .to_string(),
        )),
    )
    .unwrap();
    assert_eq!(
        doc.get("theme", "background_image").unwrap().as_str(),
        Some("/system/space.png")
    );
    assert_eq!(
        doc.get("theme.space", "background_image").unwrap().as_str(),
        Some("/system/stars.png")
    );
}

#[test]
fn wallpaper_previews_follow_the_selected_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = editor();
    app.doc.path = dir.path().join("ratspace.toml");
    let area = Rect::new(0, 0, 80, 30);
    for (group, red) in [(1, 100), (3, 200)] {
        app.select(0, group).unwrap();
        assert!(app.fields.iter().any(|name| name == "background_image"));
        let name = format!("wallpaper-{red}.png");
        image::RgbImage::from_pixel(1, 1, image::Rgb([red, 30, 50]))
            .save(dir.path().join(&name))
            .unwrap();
        let section = app.section();
        document::set(
            &mut app.doc.draft,
            section,
            "background_image",
            Some(Value::from(name)),
        )
        .unwrap();
        let mut buf = Buffer::empty(area);
        app.desktop(&mut buf, area);
        assert_eq!(buf[(0, 4)].bg, ratatui::style::Color::Rgb(red, 30, 50));
    }
}

#[test]
fn preview_clicks_open_the_corresponding_settings() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut app = editor();
    for section in ["theme", "compositor.style", "spacebar.tabs", "theme.normal"] {
        app.draw(&mut Buffer::empty(Rect::new(0, 0, 110, 34)));
        let (r, _) = app
            .hits
            .iter()
            .find(|(_, hit)| matches!(hit,Target::Section(name) if *name==section))
            .unwrap();
        app.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: r.x,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        })
        .unwrap();
        assert_eq!(app.section(), section);
        assert!(app.focus == Focus::Fields);
    }
    assert!(!app.dirty);
}

#[test]
fn editing_a_commented_shortcut_keeps_its_comment_and_neighbors() {
    let mut app = editor();
    let source = "[bindings.multiplexer]\nkeys = [\n  # primary\n  { key = 'n', action = 'NewPane' },\n  { key = 'q', action = 'ClosePane' },\n]\n";
    app.doc.draft = source.parse().unwrap();
    for code in [Char('5'), Enter, Down, Enter, Enter] {
        key(&mut app, code);
    }
    let edit = app.edit.as_mut().unwrap();
    edit.insert("{ key = 'b', action = 'NewPane' }");
    key(&mut app, Enter);
    assert_eq!(app.doc.draft.to_string(), source.replace("'n'", "'b'"));
}

#[test]
fn saves_follow_personal_dotfile_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("ratspace.toml");
    let target = tmp.path().join("dotfiles.toml");
    fs::write(&target, "# dotfiles\n").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let mut doc = Document::read(
        path.clone(),
        Some((path.clone(), fs::read_to_string(&target).unwrap())),
    )
    .unwrap();
    set(&mut doc.draft, "font", "size", Some(Value::from(20))).unwrap();
    doc.save().unwrap();
    assert!(path.is_symlink());
    assert!(fs::read_to_string(target).unwrap().contains("size = 20"));
}

#[test]
fn editor_and_desktop_follow_the_preview_before_applying() {
    use ratatui::style::Color;
    let mut app = editor();
    for code in [Tab, Down] {
        key(&mut app, code);
    }
    let render = |app: &mut Editor| {
        let mut buf = Buffer::empty(Rect::new(0, 0, 110, 34));
        app.draw(&mut buf);
        let panes = app
            .hits
            .iter()
            .filter_map(|(area, hit)| {
                matches!(hit, Target::Section("compositor.style")).then_some(*area)
            })
            .collect::<Vec<_>>();
        let [left, right] = panes[..] else {
            panic!("missing panes");
        };
        assert_eq!(buf[(0, 0)].bg, Color::Rgb(40, 40, 40));
        assert_eq!(buf[(left.x, left.y + 1)].fg, Color::Rgb(250, 189, 47));
        assert_ne!(buf[(left.x + 1, left.y)].bg, buf[(right.x + 1, right.y)].bg);
        assert!(
            buf.content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
                .contains("Live preview")
        );
    };
    render(&mut app);
    assert!(!app.dirty);
    key(&mut app, Enter);
    render(&mut app);
    key(&mut app, Char('1'));
    render(&mut app);
    assert_eq!(
        app.doc
            .get("compositor.style", "active_border_color")
            .unwrap()
            .as_str(),
        Some("#fabd2f")
    );
}

fn mouse(app: &mut Editor, kind: crossterm::event::MouseEventKind, column: u16, row: u16) {
    app.mouse(crossterm::event::MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
    .unwrap();
}

#[test]
fn drag_previews_then_commits_a_single_change() {
    use crossterm::event::{MouseButton::Left as Button, MouseEventKind::*};
    let mut app = editor();
    app.select(3, 1).unwrap();
    let mut buf = Buffer::empty(Rect::new(0, 0, 120, 30));
    app.draw(&mut buf);
    let r = app
        .hits
        .iter()
        .find(|(_, target)| matches!(target, Target::Slider(1, _)))
        .unwrap()
        .0;
    mouse(&mut app, Down(Button), r.x, r.y);
    assert_eq!(app.numeric("pointer", "touchpad_acceleration"), Some(-1.));
    mouse(&mut app, Drag(Button), r.right() - 1, r.y);
    assert_eq!(app.numeric("pointer", "touchpad_acceleration"), Some(1.));
    assert!(!app.dirty);
    mouse(&mut app, Up(Button), r.right() + 5, r.y);
    assert_eq!(app.value().as_float(), Some(1.));
    assert_eq!(app.history.len(), 1);
    app.key(KeyEvent::new(Char('z'), KeyModifiers::CONTROL))
        .unwrap();
    assert_eq!(app.value().as_float(), Some(0.3));
    assert!(!app.dirty);
}

#[test]
fn picker_previews_swatches_and_channels_without_writing_until_enter() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let mut app = editor();
    for code in [Enter, Down, Enter] {
        key(&mut app, code);
    }
    let before = app.value();
    for (w, h) in [(48, 12), (48, 16), (70, 20), (80, 24), (120, 30)] {
        app.draw(&mut Buffer::empty(Rect::new(0, 0, w, h)));
        assert_eq!(
            app.hits
                .iter()
                .filter(|(_, t)| matches!(t, Target::Swatch(_)))
                .count(),
            16
        );
    }
    let blue = themes::swatches(&app.doc)[5];
    let (r, _) = *app
        .hits
        .iter()
        .find(|(_, t)| matches!(t,Target::Swatch(rgb) if rgb==&blue))
        .unwrap();
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), r.x, r.y);
    assert_eq!(
        app.color("compositor.style", "active_border_color"),
        ratatui::style::Color::Rgb(blue[0], blue[1], blue[2])
    );
    let r = app
        .hits
        .iter()
        .find(|(_, t)| matches!(t, Target::Channel(1)))
        .unwrap()
        .0;
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), r.x, r.y);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), r.x, r.y);
    assert_eq!(
        themes::rgb(&app.edit.as_ref().unwrap().text),
        Some([blue[0], 0, blue[2]])
    );
    key(&mut app, Esc);
    assert_eq!(app.value().as_str(), before.as_str());
    assert!(!app.dirty);
    for code in [Enter, Tab, Enter] {
        key(&mut app, code);
    }
    assert_eq!(app.value().as_str(), Some("#011627"));
}

#[test]
fn numeric_values_and_comments_have_separate_cells_and_colors() {
    let mut app = editor();
    app.select(3, 1).unwrap();
    let mut buf = Buffer::empty(Rect::new(0, 0, 140, 28));
    app.draw(&mut buf);
    let y = app
        .hits
        .iter()
        .find(|(_, t)| matches!(t, Target::Row(1)))
        .unwrap()
        .0
        .y;
    let text = (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect::<String>();
    assert!(text.contains("0.3 "));
    assert!(!text.contains("0.3 #"));
    let x = text.find("# from").unwrap();
    let col = unicode_width::UnicodeWidthStr::width(&text[..x]) as u16;
    assert_ne!(buf[(col, y)].fg, buf[(col, y + 1)].fg);
    for code in [
        Enter,
        Down,
        Enter,
        Char('-'),
        Char('0'),
        Char('.'),
        Char('5'),
    ] {
        key(&mut app, code);
    }
    let mut buf = Buffer::empty(buf.area);
    app.draw(&mut buf);
    assert!(
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
            .contains("-0.5")
    );
    key(&mut app, Enter);
    assert_eq!(app.value().as_float(), Some(-0.5));
}

#[cfg(feature = "lock")]
#[test]
fn screen_lock_position_cycles_through_the_supported_anchors() {
    let mut app = editor();
    for code in [End, Enter, Down, Down, Down] {
        key(&mut app, code);
    }
    assert_eq!(app.name(), "position");
    let positions = sections::choices("spacelock", "position");
    assert_eq!(app.value().as_str(), Some("center"));
    for expected in positions.iter().cycle().skip(1).take(positions.len()) {
        key(&mut app, Enter);
        assert_eq!(app.value().as_str(), Some(expected.as_str()));
        let parsed =
            Config::from_source(Some((app.doc.path.clone(), app.doc.draft.to_string()))).unwrap();
        assert_eq!(
            parsed.spacelock.position,
            Editor::lock_config(&app.doc).position
        );
    }
}

#[cfg(feature = "lock")]
#[test]
fn lock_effect_settings_accept_names_or_nonempty_lists() {
    let parse = |s: &str| toml::from_str::<spacelock::Config>(s);
    let list = parse("animation = ['saturn','eclipse']\nshader = 'solar'").unwrap();
    assert_eq!(
        list.animation,
        [spacelock::Animation::Saturn, spacelock::Animation::Eclipse]
    );
    assert_eq!(list.shader, [spacelock::Shader::Solar]);
    for source in [
        "animation=[]",
        "shader=['solar','solar']",
        "shader=['random','moonlight']",
        "animation=['unknown']",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[cfg(feature = "lock")]
#[test]
fn effect_checklists_preview_cancel_apply_and_undo_as_one_edit() {
    let mut app = editor();
    for code in [End, Enter, Down, Enter, Down, Char(' '), Down, Char(' ')] {
        key(&mut app, code);
    }
    assert_eq!(app.name(), "animation");
    assert_eq!(app.effects.as_ref().unwrap().checked, [1, 2]);
    assert!(!app.dirty);
    key(&mut app, Esc);
    assert_eq!(app.value().as_str(), Some("random"));
    for code in [Enter, Down, Char(' '), Down, Char(' '), Enter] {
        key(&mut app, code);
    }
    assert_eq!(app.history.len(), 1);
    let parsed =
        Config::from_source(Some((app.doc.path.clone(), app.doc.draft.to_string()))).unwrap();
    assert_eq!(
        parsed.spacelock.animation,
        [spacelock::Animation::Saturn, spacelock::Animation::Eclipse]
    );
    for code in [Enter, Home, Char(' '), Enter] {
        key(&mut app, code);
    }
    assert_eq!(app.value().as_str(), Some("random"));
    app.key(KeyEvent::new(Char('z'), KeyModifiers::CONTROL))
        .unwrap();
    key(&mut app, Enter);
    assert_eq!(app.effects.as_ref().unwrap().checked, [1, 2]);
    for code in [Char(' '), Down, Char(' '), Enter] {
        key(&mut app, code);
    }
    assert_eq!(app.value().as_str(), Some("random"));
}

#[cfg(feature = "lock")]
#[test]
fn shader_checklist_fits_small_windows_and_accepts_mouse_input() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let mut app = editor();
    for code in [End, Enter, Down, Down, Enter] {
        key(&mut app, code);
    }
    assert_eq!(app.name(), "shader");
    for (w, h) in [(48, 12), (80, 24), (120, 35)] {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        app.draw(&mut buf);
        assert!(
            app.hits
                .iter()
                .any(|(_, t)| matches!(t, Target::ApplyEffects))
        );
    }
    for button in [false, true] {
        let hit = app
            .hits
            .iter()
            .find(|(_, t)| {
                matches!(
                    (button, t),
                    (false, Target::Effect(1)) | (true, Target::ApplyEffects)
                )
            })
            .unwrap()
            .0;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            hit.x,
            hit.y,
        );
    }
    assert_eq!(app.value().as_str(), Some("moonlight"));
    assert!(app.effects.is_none());
}

#[cfg(feature = "lock")]
#[test]
fn saving_inside_a_lock_checklist_keeps_favorites_and_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ratspace.toml");
    let text = "[spacelock]\nshader = 'solar' # lettering\n";
    fs::write(&path, text).unwrap();
    let mut app =
        Editor::new(Document::read(path.clone(), Some((path.clone(), text.into()))).unwrap());
    key(&mut app, End);
    key(&mut app, Enter);
    app.field = app.fields.iter().position(|k| k == "shader").unwrap();
    for code in [Enter, Up, Char(' ')] {
        key(&mut app, code);
    }
    app.accept_effects().unwrap();
    app.doc.save().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# lettering"));
    let cfg = Config::from_source(Some((path, text))).unwrap();
    assert_eq!(
        cfg.spacelock.shader,
        [spacelock::Shader::Stardust, spacelock::Shader::Solar]
    );
}

#[test]
fn pointer_controls_cycle_profiles_and_bound_the_hover_delay() {
    let mut app = editor();
    app.select(3, 1).unwrap();
    key(&mut app, Enter);
    app.field = app
        .fields
        .iter()
        .position(|k| k == "mouse_acceleration_profile")
        .unwrap();
    assert_eq!(app.value().as_str(), Some("adaptive"));
    key(&mut app, Enter);
    assert_eq!(app.value().as_str(), Some("flat"));
    key(&mut app, Enter);
    assert_eq!(app.value().as_str(), Some("adaptive"));
    let delay = app.slider("hover_focus_delay_ms").unwrap();
    assert_eq!(delay.at(0.).as_integer(), Some(0));
    assert_eq!(delay.at(1.).as_integer(), Some(5000));
}
