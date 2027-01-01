use super::*;

fn send(encoder: &mut Encoder, frame: &Buffer, host: &mut Option<Buffer>) -> usize {
    let mut bytes = vec![];
    encoder.send(&mut bytes, &mut frame.clone()).unwrap();
    if !bytes.is_empty() {
        let update = read_frame(&mut &bytes[..], &mut vec![]).unwrap();
        update.apply(host).unwrap();
    }
    assert_eq!(host.as_ref(), Some(frame));
    bytes.len()
}

#[test]
fn unchanged_draw_is_silent_and_one_cell_is_bounded() {
    let mut encoder = Encoder::default();
    let mut host = None;
    let mut frame = Buffer::filled(Rect::new(0, 0, 120, 40), Cell::new("x"));
    let first = send(&mut encoder, &frame, &mut host);
    assert_eq!(send(&mut encoder, &frame, &mut host), 0);
    frame[(7, 9)].set_fg(Color::Blue);
    let delta = send(&mut encoder, &frame, &mut host);
    assert!(delta < 32 && delta * 100 < first);
}

#[test]
fn wide_glyphs_styles_and_erased_cells_round_trip() {
    let mut encoder = Encoder::default();
    let mut host = None;
    let mut frame = Buffer::empty(Rect::new(0, 0, 20, 2));
    frame.set_string(0, 0, "a界b👩‍🚀", Color::Green);
    for (x, color) in COLORS.iter().enumerate() {
        let cell = &mut frame[(x as u16, 1)];
        cell.fg = *color;
        cell.bg = Color::Rgb(45, 99, 231);
        cell.underline_color = Color::Indexed(120);
        cell.modifier = Modifier::BOLD;
    }
    send(&mut encoder, &frame, &mut host);
    frame.set_string(1, 0, "ab界", Color::Yellow);
    frame[(0, 1)].modifier = Modifier::empty();
    send(&mut encoder, &frame, &mut host);
    frame.reset();
    send(&mut encoder, &frame, &mut host);
}

#[test]
fn resize_resets_the_baseline_even_on_return_to_the_same_size() {
    let mut encoder = Encoder::default();
    let mut host = None;
    for width in [4, 1, 4] {
        let frame = Buffer::empty(Rect::new(0, 0, width, 3));
        assert!(send(&mut encoder, &frame, &mut host) > 0);
    }
}

#[test]
fn rejects_partial_oversized_and_out_of_bounds_updates() {
    let mut bytes = vec![];
    Encoder::default()
        .send(
            &mut bytes,
            &mut Buffer::filled(Rect::new(0, 0, 1, 1), Cell::new("x")),
        )
        .unwrap();
    for end in 0..bytes.len() {
        assert!(read_frame(&mut &bytes[..end], &mut vec![]).is_err());
    }
    bytes[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(read_frame(&mut &bytes[..], &mut vec![]).is_err());
    assert!(read_frame(&mut &u32::MAX.to_le_bytes()[..], &mut vec![]).is_err());
    assert!(area(65535, 65535).is_err());
}

#[test]
fn delta_cannot_be_applied_to_an_unknown_or_wrong_sized_frame() {
    let mut encoder = Encoder::default();
    let mut frame = Buffer::empty(Rect::new(0, 0, 5, 2));
    encoder.send(&mut vec![], &mut frame.clone()).unwrap();
    frame.set_string(0, 0, "x", Color::Reset);
    let mut bytes = vec![];
    encoder.send(&mut bytes, &mut frame).unwrap();
    for mut baseline in [None, Some(Buffer::empty(Rect::new(0, 0, 2, 5)))] {
        let delta = read_frame(&mut &bytes[..], &mut vec![]).unwrap();
        assert!(delta.apply(&mut baseline).is_err());
    }
}

#[test]
fn raster_updates_are_bounded_and_only_sent_on_change() {
    let mut encoder = Encoder::default();
    let frame = Buffer::empty(Rect::new(0, 0, 10, 5));
    let image = Image {
        area: Rect::new(1, 1, 8, 3),
        width: 2,
        height: 1,
        pixels: vec![255; 8].into(),
    };
    let mut bytes = Vec::new();
    draw_image(image.clone());
    encoder.send(&mut bytes, &mut frame.clone()).unwrap();
    let decoded = read_frame(&mut &bytes[..], &mut vec![])
        .unwrap()
        .image
        .unwrap()
        .unwrap();
    assert_eq!(decoded.pixels, image.pixels);
    bytes.clear();
    draw_image(image.clone());
    encoder.send(&mut bytes, &mut frame.clone()).unwrap();
    assert!(bytes.is_empty());
    encoder.send(&mut bytes, &mut frame.clone()).unwrap();
    assert!(
        read_frame(&mut &bytes[..], &mut vec![])
            .unwrap()
            .image
            .unwrap()
            .is_none()
    );
    draw_image(Image { width: 3, ..image });
    assert!(encoder.send(&mut bytes, &mut frame.clone()).is_err());
}

#[test]
fn config_delta_is_independent_of_cells_and_can_be_cleared() {
    let mut encoder = Encoder::default();
    let mut host = None;
    let frame = Buffer::empty(Rect::new(0, 0, 10, 2));
    send(&mut encoder, &frame, &mut host);
    for value in [
        serde_json::json!({"pattern": "**/*.rs"}),
        serde_json::Value::Null,
    ] {
        encoder.set_config(value.clone());
        let mut bytes = vec![];
        encoder.send(&mut bytes, &mut frame.clone()).unwrap();
        let update = read_frame(&mut &bytes[..], &mut vec![]).unwrap();
        assert_eq!(update.config, Some(value.clone()));
        update.apply(&mut host).unwrap();
        encoder.set_config(value);
        assert_eq!(send(&mut encoder, &frame, &mut host), 0);
    }
}

#[test]
fn compact_is_an_independent_bounded_delta() {
    let mut enc = Encoder::default();
    let frame = Buffer::empty(Rect::new(0, 0, 2, 1));
    let mut send = |value| {
        let mut bytes = vec![];
        enc.set_compact(value);
        enc.send(&mut bytes, &mut frame.clone()).unwrap();
        if bytes.is_empty() {
            return None;
        }
        read_frame(&mut &bytes[..], &mut vec![]).unwrap().compact
    };
    assert_eq!(send(Some("one\ntwo".into())).as_deref(), Some("one two"));
    assert_eq!(send(Some("one two".into())), None);
    let bounded = send(Some("界".repeat(100))).unwrap();
    assert_eq!(bounded.len(), 159);
    assert_eq!(send(None).as_deref(), Some(""));
    assert_eq!(send(None), None);
}

#[test]
fn picture_patches_preserve_pixels_and_bound_weak_link_traffic() {
    let mut enc = Encoder::default();
    let area = Rect::new(0, 0, 128, 36);
    let mut grid = Buffer::empty(area);
    let mut base = None;
    let mut bytes = Vec::new();
    let mut total = 0;
    for n in 0..30 {
        let mut pixels = vec![200; 1280 * 720 * 4];
        pixels[1280 * 4 * 300 + n] = 1;
        draw_image(Image {
            area,
            width: 1280,
            height: 720,
            pixels: pixels.clone().into(),
        });
        bytes.clear();
        grid.resize(area);
        enc.send_frame(&mut bytes, &mut grid, true).unwrap();
        total += bytes.len();
        if n > 0 {
            assert!(bytes.len() < 5300);
            assert!(read_frame(&mut &bytes[..], &mut vec![]).is_err());
            let mut bad = bytes.clone();
            bad[21..25].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(read_picture(&mut &bad[..], &mut vec![], base.as_ref()).is_err());
        }
        let im = read_picture(&mut &bytes[..], &mut vec![], base.as_ref())
            .unwrap()
            .image
            .unwrap()
            .unwrap();
        assert_eq!(&*im.pixels, pixels);
        base = Some(im);
    }
    assert!(total < 4_000_000);
    eprintln!("30 picture frames {total} bytes before compression");
}
