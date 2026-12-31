//! Lay out one line. Keep tabs centered as the side modules change.
//! All pointer targets come from the same clipped runs used for painting.
use super::{Action, Item, Model, Settings, Tone, config::rgb};
use anyhow::Result;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};
use ratatui_smithay::RatatuiSmithay;
use unicode_width::UnicodeWidthStr;

mod particles;
mod stars;
use stars::{Star, starfield};

#[derive(Clone, PartialEq)]
struct Run {
    item: Item,
    start: u16,
    end: u16,
}

fn runs(items: &[Item], available: u16, spacing: u16) -> Vec<Run> {
    let mut out = Vec::new();
    let mut x = 0u16;
    for item in items {
        let preview = if item.tiles.is_empty() { 0 } else { 3 };
        let count = (item.text.width().min(item.limit as usize) as u16) + preview;
        let width = count.min(available.saturating_sub(x));
        if width <= preview {
            break;
        }
        let mut item = item.clone();
        if item.text.width() > usize::from(width - preview) {
            let mut used = 0;
            let mut end = 0;
            for (i, c) in item.text.char_indices() {
                used += unicode_width::UnicodeWidthChar::width(c).unwrap_or_default();
                if used >= usize::from(width - preview) {
                    break;
                }
                end = i + c.len_utf8();
            }
            item.marker = None;
            item.text.truncate(end);
            item.text.push('…');
        }
        let next = x + width;
        out.push(Run {
            item,
            start: x,
            end: next,
        });
        x = next.saturating_add(spacing);
    }
    out
}

fn span(runs: &[Run]) -> u16 {
    runs.last().map_or(0, |r| r.end)
}

mod layout;
use layout::layout;

pub struct Painter {
    renderer: RatatuiSmithay,
    size: (u32, u32, i32),
    runs: Vec<Run>,
    cell: u32,
    tab_pad: u32,
    palette: [[u8; 3]; 6],
    stars: Vec<Star>,
    particles: particles::Particles,
}

impl Painter {
    pub fn new(cfg: &Settings, width: u32, height: u32, scale: i32) -> Result<Self> {
        let a = &cfg.theme;
        let bg = rgb(&a.background)?;
        let fg = rgb(&a.foreground)?;
        let mut renderer = RatatuiSmithay::new(
            width as i32,
            height as i32,
            a.font_size * scale as f32,
            &a.font,
            fg,
            bg,
        )?;
        let (cw, ch) = renderer.cell_pixel_size();
        renderer.resize(width as i32, ch as i32);
        Ok(Self {
            renderer,
            size: (width, height, scale),
            runs: vec![],
            cell: cw as u32,
            tab_pad: if a.spacing == 0 {
                0
            } else {
                (cw as u32 / 3).min(5 * scale as u32)
            },
            particles: Default::default(),
            stars: if a.stars {
                starfield(width, height, scale as u32)
            } else {
                vec![]
            },
            palette: [
                fg,
                rgb(&a.muted)?,
                rgb(&a.accent)?,
                rgb(&a.success)?,
                rgb(&a.warning)?,
                bg,
            ],
        })
    }

    pub fn matches(&self, w: u32, h: u32, scale: i32) -> bool {
        self.size == (w, h, scale)
    }

    pub(super) fn color(&self, tone: Tone) -> [u8; 3] {
        self.palette[match tone {
            Tone::Normal => 0,
            Tone::Muted => 1,
            Tone::Accent | Tone::Notice => 2,
            Tone::Success => 3,
            Tone::Warning => 4,
            Tone::Color(c) => return c,
        }]
    }

    fn tab_background(&self, item: &Item) -> Option<[u8; 3]> {
        if !matches!(item.action, Action::Api("tab.focus", _)) {
            return None;
        }
        let muted = self.color(Tone::Muted);
        let base = self.palette[5];
        Some(std::array::from_fn(|i| {
            ((u16::from(base[i]) * 9 + u16::from(muted[i])) / 10) as u8
        }))
    }

    fn run_at(&self, x: f64) -> Option<&Run> {
        let col = (x * f64::from(self.size.2) / f64::from(self.cell)).floor() as u16;
        self.runs.iter().find(|r| (r.start..r.end).contains(&col))
    }

    pub(super) fn place_outputs(&self, outputs: &mut [super::Widget]) {
        let pixel = |col: u16| (u32::from(col) * self.cell).div_ceil(self.size.2 as u32);
        for run in &self.runs {
            if let Ok(i) = outputs.binary_search_by(|o| o.name.cmp(&run.item.key)) {
                outputs[i].range = Some([pixel(run.start), pixel(run.end)]);
            }
        }
    }

    pub fn hit(&self, x: f64) -> Action {
        self.run_at(x)
            .map_or(Action::None, |r| r.item.action.clone())
    }

    pub fn preview(&self, x: f64) -> Option<(i32, std::sync::Arc<super::preview::Preview>)> {
        let r = self.run_at(x)?;
        let mid = (u32::from(r.start) + u32::from(r.end)) * self.cell / 2;
        Some((mid as i32 / self.size.2, r.item.preview.clone()?))
    }

    pub fn update(&mut self, settings: &Settings, model: &Model) -> Result<Option<(i32, i32)>> {
        let (cols, _) = self.renderer.cell_size();
        let gap =
            (u32::from(settings.theme.spacing) * self.size.2 as u32).div_ceil(self.cell) as u16;
        let next = layout(cols, gap, settings, model);
        // Preview-only changes (like a new sample at the same percentage)
        // update the hit targets without invalidating the bar's pixels.
        for (old, new) in self.runs.iter_mut().zip(&next) {
            old.item.preview.clone_from(&new.item.preview);
        }
        if next == self.runs {
            return Ok(None);
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, cols, 1));
        for run in &next {
            let [r, g, b] = self.color(run.item.tone);
            if let Some([r, g, b]) = self.tab_background(&run.item) {
                buf.set_style(
                    Rect::new(run.start, 0, run.end - run.start, 1),
                    Style::default().bg(Color::Rgb(r, g, b)),
                );
            }
            buf.set_stringn(
                run.start,
                0,
                &run.item.text,
                usize::from(run.end - run.start),
                Style::default().fg(Color::Rgb(r, g, b)),
            );
            if let Some(tone) = run.item.marker {
                let [r, g, b] = self.color(tone);
                buf[(run.start + run.item.text.width() as u16 - 1, 0)].set_fg(Color::Rgb(r, g, b));
            }
        }
        self.renderer.draw(&buf, &[0], None)?;
        let mut left = cols;
        let mut right = 0;
        for (one, two) in [(&next, &self.runs), (&self.runs, &next)] {
            for run in one.iter().filter(|r| !two.contains(r)) {
                left = left.min(run.start.saturating_sub(2));
                right = right.max(run.end.saturating_add(2).min(cols));
            }
        }
        if settings.theme.particles {
            self.particles
                .update(&self.runs, &next, self.cell, std::time::Instant::now());
        }
        self.runs = next;
        Ok(Some((
            (left as u32 * self.cell) as i32,
            ((right - left) as u32 * self.cell) as i32,
        )))
    }

    pub fn animating(&self) -> bool {
        self.particles.active()
    }

    pub fn paint_particles(&mut self, canvas: &mut [u8]) -> Option<(i32, i32)> {
        if !self.animating() {
            return None;
        }
        self.particles.paint(
            canvas,
            self.size,
            self.color(Tone::Accent),
            std::time::Instant::now(),
        )
    }

    // Fade only the cached notice pixels. No reshaping the bar at frame rate.
    pub fn fade_notice(&self, canvas: &mut [u8], opacity: u8) -> Option<(i32, i32)> {
        let run = self.runs.iter().find(|r| r.item.tone == Tone::Notice)?;
        let x = usize::from(run.start) * self.cell as usize;
        let width = (usize::from(run.end - run.start) * self.cell as usize)
            .min((self.size.0 as usize).saturating_sub(x));
        let [r, g, b] = self.palette[5];
        let a = u16::from(opacity);
        for row in canvas.chunks_exact_mut(self.size.0 as usize * 4) {
            for pixel in row[x * 4..(x + width) * 4].chunks_exact_mut(4) {
                for (value, bg) in pixel.iter_mut().zip([b, g, r]) {
                    *value = ((u16::from(*value) * a + u16::from(bg) * (255 - a)) / 255) as u8;
                }
            }
        }
        Some((x as i32, width as i32))
    }

    /// Return the horizontal span of the animated indicators and stars, if any.
    pub fn paint(&self, canvas: &mut [u8], tick: u32) -> Option<(i32, i32)> {
        let (w, h, scale) = self.size;
        let [r, g, b] = self.palette[5];
        for pixel in canvas.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[b, g, r, 255]);
        }
        let mut pixels = self.renderer.pixels().clone();
        let _ = pixels.render().draw(|bytes| {
            if self.runs.is_empty() {
                return Ok(vec![]);
            }
            let stride = w as usize * 4;
            let rows = bytes.len() / stride;
            let offset = (h as usize).saturating_sub(rows) / 2 * stride;
            let skip = rows.saturating_sub(h as usize) / 2 * stride;
            for (dst, src) in canvas[offset..]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(bytes[skip..].as_chunks::<4>().0)
            {
                dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
            }
            Ok::<_, std::convert::Infallible>(vec![])
        });
        let unit = scale as u32;
        // A star never touches a label. Its position is stable across partial repaints.
        let mut first = w;
        let mut last = 0;
        let mut runs = self.runs.iter().peekable();
        for star in &self.stars {
            while runs
                .peek()
                .is_some_and(|r| u32::from(r.end) * self.cell + 5 * unit <= star.x)
            {
                runs.next();
            }
            if runs
                .peek()
                .is_some_and(|r| u32::from(r.start) * self.cell <= star.x + 5 * unit)
            {
                continue;
            }
            star.paint(canvas, w, unit, tick, self.color(Tone::Muted));
            first = first.min(star.x - 2 * unit);
            last = star.x + 3 * unit;
        }
        let mut previous = None;
        for run in &self.runs {
            let item = &run.item;
            let left = run.start as u32 * self.cell;
            let right = run.end as u32 * self.cell;
            let mut rect = |x: u32, y: u32, width: u32, height: u32, tone| {
                let [r, g, b] = self.color(tone);
                for row in y..(y + height).min(h) {
                    for col in x..(x + width).min(w) {
                        let start = ((row * w + col) * 4) as usize;
                        canvas[start..start + 4].copy_from_slice(&[b, g, r, 255]);
                    }
                }
            };
            if let Some(bg) = self.tab_background(item) {
                let pad = self.tab_pad;
                let height = (self.renderer.cell_pixel_size().1 as u32).min(h);
                let top = (h - height) / 2;
                rect(
                    left.saturating_sub(pad),
                    top,
                    pad.min(left),
                    height,
                    Tone::Color(bg),
                );
                rect(right, top, pad, height, Tone::Color(bg));
            }
            if let Some(end) = previous
                && left > end
                && left - end <= self.cell * 3
            {
                let x = end + (left - end) / 2;
                rect(x, h / 3, unit, h / 3, Tone::Muted);
            }
            previous = Some(right);
            if let Some(meter) = item.battery
                && meter.column + 2 <= run.end - run.start
                && self.cell >= 7 * unit
                && h >= 12 * unit
            {
                let x = left + u32::from(meter.column) * self.cell;
                let width = self.cell * 2 - 3 * unit;
                let height = (h / 2).min(width * 2 / 3).max(9 * unit);
                let top = (h - height) / 2;
                let pad = 3 * unit;
                let edge = 2 * unit;
                rect(x, top, width, height, item.tone);
                rect(
                    x + width + unit,
                    top + height / 3,
                    edge,
                    height / 3,
                    item.tone,
                );
                rect(
                    x + edge,
                    top + edge,
                    width - 2 * edge,
                    height - 2 * edge,
                    Tone::Color(self.palette[5]),
                );
                let fill = (width - 2 * pad) * u32::from(meter.percent) / 100;
                rect(x + pad, top + pad, fill, height - 2 * pad, item.tone);
            }
            // The working dot shares the star clock and never reshapes the text.
            if let Some(tone) = item.marker
                && item.text.ends_with(' ')
            {
                let cx = left + self.cell * item.text.width() as u32 - self.cell / 2;
                let cy = h / 2;
                let radius = (self.cell / 4).min(cy).max(1);
                let strength = [255, 215, 160, 115, 160, 215][tick as usize % 6];
                let rgb = self
                    .color(tone)
                    .map(|c| (u32::from(c) * strength / 255) as u8);
                for dy in 0..radius {
                    let dx = (radius * radius - dy * dy).isqrt();
                    rect(
                        cx.saturating_sub(dx),
                        cy.saturating_sub(dy),
                        dx * 2,
                        1,
                        Tone::Color(rgb),
                    );
                    rect(cx.saturating_sub(dx), cy + dy, dx * 2, 1, Tone::Color(rgb));
                }
                first = first.min(left);
                last = last.max(right);
            }
            if item.recent_output {
                let size = (3 * unit).min(self.cell);
                rect(
                    left + (self.cell - size) / 2,
                    h.saturating_sub(size + unit),
                    size,
                    size,
                    Tone::Success,
                );
            }
            if item.selected {
                rect(
                    left,
                    h.saturating_sub(2 * unit),
                    right - left,
                    2 * unit,
                    item.tone,
                );
            }
            if let Some(progress) = item.progress {
                rect(
                    left,
                    h.saturating_sub(unit),
                    (right - left) * u32::from(progress) / 100,
                    unit,
                    Tone::Success,
                );
            }
            if !item.tiles.is_empty() {
                let width = self.cell * 2;
                let height = (width * 2 / 3).min(h * 2 / 3);
                for tile in &item.tiles {
                    let [x, y, tw, th] = tile.bounds;
                    let px = |f: f64| (f * f64::from(width)).round() as u32;
                    let py = |f: f64| (f * f64::from(height)).round() as u32;
                    rect(
                        right - width + px(x).min(width - 1),
                        (h - height) / 2 + py(y),
                        px(x + tw).saturating_sub(px(x) + unit).max(1),
                        py(y + th).saturating_sub(py(y) + unit).max(1),
                        tile.tone,
                    );
                }
            }
        }
        (first < last).then(|| (first as i32, (last - first) as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_workspace_keeps_live_actions_and_full_widget_outputs() {
        let cfg = Settings::default();
        let mut model = Model::default();
        model.update(crate::Update::Workspace(serde_json::json!({
            "session": "main",
            "tabs": [
                {"id":"tab-1","number":"1","panes":["a"]},
                {"id":"tab-2","number":"2","panes":["b","c"],"focused":true},
                {"id":"tab-3","number":"3","panes":["d","e"]},
                {"id":"tab-8","number":"8","panes":[]}
            ],
            "panes":[
                {"id":"a","title":"host:work · Codex · Ratspace development           │  changes video",
                 "remote":{"target":"host:work","planet":"◉"},"statuses":[{"app":"codex","state":"working"}]},
                {"id":"b","component":"costs","compact":"≈ $3801.90"},
                {"id":"c","component":"watcher","compact":"Watching · 2 recent"},
                {"id":"d","component":"runner","compact":"Runner · Exit 0 · 0.17s"},
                {"id":"e","component":"window-capture","compact":"Captured · Documentation — Browser"}
            ]
        })), &cfg);
        let full = layout(210, 2, &cfg, &model);
        let labels: Vec<_> = full.iter().take(7).map(|r| r.item.text.as_str()).collect();
        assert_eq!(
            labels,
            [
                "main",
                "◉ host:work",
                "Ratspace development",
                "≈ $3801.90",
                "Watch 2",
                "Run ✓",
                "Capture ✓"
            ]
        );
        let narrow = layout(162, 2, &cfg, &model);
        assert!(narrow[2].item.text.ends_with('…'));
        assert!(
            matches!(narrow[2].item.preview.as_deref(), Some(crate::preview::Preview::Detail(_, title)) if title == "Ratspace development")
        );
        assert_eq!(narrow[6].item.text, "Capture ✓");
        assert!(
            matches!(&narrow[6].item.action, Action::Api("component.popup", params) if params["id"] == "e")
        );
        assert!(
            matches!(narrow[6].item.preview.as_deref(), Some(crate::preview::Preview::Detail(_, title)) if title == "Captured · Documentation — Browser")
        );
        let outputs = model.outputs(&cfg, None);
        let runner = outputs.iter().find(|w| w.name == "live.d").unwrap();
        assert_eq!(runner.text, "Runner · Exit 0 · 0.17s");
        assert_eq!(runner.value, runner.text);
    }

    #[test]
    fn background_output_marks_only_the_inactive_tab_without_shifting_labels() {
        let cfg = Settings::default();
        let mut model = Model::default();
        model.update(
            crate::Update::Workspace(serde_json::json!({
                "tabs":[{"id":"tab-7","number":"1","focused":true},{"id":"tab-2","number":"10"}]
            })),
            &cfg,
        );
        let before = layout(120, 1, &cfg, &model);
        model.panel.output = vec![2, 7];
        let after = layout(120, 1, &cfg, &model);
        assert!(!after[0].item.recent_output);
        assert!(after[1].item.recent_output);
        assert_eq!(span(&before), span(&after));
        model.panel.output.clear();
        assert!(!layout(120, 1, &cfg, &model)[1].item.recent_output);
    }

    #[test]
    fn workspace_details_and_modes_leave_the_clock_in_place() {
        let cfg = Settings::default();
        let mut model = Model::default();
        model.update(crate::Update::Workspace(serde_json::json!({
            "mode":"space","session":"work",
            "tabs":[{"id":"a","number":"1","focused":true,"layout":"split","panes":["a"]}],
            "panes":[{"id":"a","title":"vim","active":true,"statuses":[{"state":"working","message":"Testing"}]}]
        })), &cfg);
        for (name, text) in [
            ("clock", "29-12-2026 13:24:52"),
            ("disk", "/ 50G free"),
            ("battery", "▰ 87%"),
        ] {
            model
                .modules
                .insert(name.into(), vec![Item::new(text, Tone::Normal)]);
        }
        let status = |items: &[Run]| {
            items
                .iter()
                .filter(|r| {
                    [
                        "29-12-2026 13:24:52",
                        "13:24:52",
                        "13:24",
                        "/ 50G free",
                        "▰ 87%",
                    ]
                    .contains(&r.item.text.as_str())
                })
                .map(|r| (r.start, r.item.text.clone()))
                .collect::<Vec<_>>()
        };
        for cols in 16..180 {
            model.panel = Default::default();
            let normal = layout(cols, 2, &cfg, &model);
            model.panel.leader = true;
            assert!(normal == layout(cols, 2, &cfg, &model));
            model.panel.notice = Some("Resize".into());
            let details = layout(cols, 2, &cfg, &model);
            assert_eq!(status(&normal), status(&details));
            let tab = |items: &[Run]| items.iter().find(|r| r.item.selected).unwrap().start;
            assert_eq!(tab(&normal), tab(&details));
            assert!(tab(&normal).abs_diff(cols / 2) <= 3);
            let clock = normal.last().unwrap().item.text.as_str();
            match cols {
                16 => assert_eq!(clock, "13:24"),
                32 => assert_eq!(clock, "13:24:52"),
                48.. => assert_eq!(clock, "29-12-2026 13:24:52"),
                _ => assert!(matches!(
                    clock,
                    "13:24" | "13:24:52" | "29-12-2026 13:24:52"
                )),
            }
            assert!(details.windows(2).all(|p| p[0].end <= p[1].start));
            if cols >= 100 {
                for label in ["Resize ✦", "Testing"] {
                    assert!(details.iter().any(|r| r.item.text == label), "{label}");
                }
            }
        }
    }

    #[test]
    fn narrow_panels_keep_the_active_tab_visible() {
        let cfg = Settings::default();
        let mut model = Model::default();
        let tabs = (1..=9)
            .map(|id| {
                let mut item = Item::new(id.to_string(), Tone::Normal);
                item.tiles = [0., 0.5]
                    .map(|x| crate::Tile {
                        bounds: [x, 0., 0.5, 1.],
                        tone: Tone::Muted,
                    })
                    .to_vec();
                item.selected = id == 8;
                item
            })
            .collect();
        model.modules.insert("tabs".into(), tabs);
        model
            .modules
            .insert("clock".into(), vec![Item::new("10:42", Tone::Normal)]);
        for cols in 1..60 {
            let entries = layout(cols, 2, &cfg, &model);
            assert!(
                entries
                    .iter()
                    .any(|r| r.item.selected && r.item.text == "8")
            );
        }
    }

    #[test]
    fn approval_stays_clickable_when_live_summaries_fill_the_center() {
        let cfg = Settings {
            center: vec!["live".into(), "activity".into()],
            left: vec![],
            ..Settings::default()
        };
        let mut model = Model::default();
        model.update(
            crate::Update::Workspace(serde_json::json!({
                "panes":[
                    {"id":"a","component":"costs","compact":"$1234.56"},
                    {"id":"b","component":"watcher","compact":"Watching · 12 recent"},
                    {"id":"c","approval":{"question":"Run tests?"}}
                ]
            })),
            &cfg,
        );
        let narrow = layout(20, 1, &cfg, &model);
        assert!(narrow.iter().any(|r| r.item.text == "Run tests?"
            && matches!(&r.item.action, Action::Api("pane.focus", v) if v["id"] == "c")));
        let wide = layout(120, 1, &cfg, &model);
        assert_eq!(wide[0].item.text, "$1234.56");
        assert!(wide.iter().any(|r| r.item.text == "Run tests?"));
    }

    #[test]
    fn compact_bar_shortens_the_clock_to_keep_network_or_cpu_visible() {
        let cfg = Settings::default();
        let mut model = Model::default();
        for (name, text) in [
            ("network", "↗ 192.168.10.13"),
            ("disk", "/ 57G free"),
            ("memory", "▥ 8.6G"),
            ("volume", "♫ 41%"),
            ("battery", "   89%"),
            ("clock", "29-12-2026 13:24:52"),
            ("tabs", "1"),
        ] {
            model
                .modules
                .insert(name.into(), vec![Item::new(text, Tone::Normal)]);
        }
        let compact = layout(88, 1, &cfg, &model);
        assert!(compact.iter().any(|r| r.item.text == "↗ 192.168.10.13"));
        assert_eq!(compact.last().unwrap().item.text, "13:24:52");
        let wide = layout(180, 1, &cfg, &model);
        assert_eq!(wide.last().unwrap().item.text, "29-12-2026 13:24:52");

        model
            .modules
            .insert("cpu".into(), vec![Item::new("CPU 100%", Tone::Normal)]);
        let compact = layout(88, 3, &cfg, &model);
        assert!(compact.iter().any(|r| r.item.text == "CPU 100%"));
        assert_eq!(compact.last().unwrap().item.text, "13:24:52");
        let wide = layout(210, 3, &cfg, &model);
        assert_eq!(wide.len(), 8);
        assert_eq!(wide.last().unwrap().item.text, "29-12-2026 13:24:52");

        model.modules.remove("network");
        assert!(layout(88, 3, &cfg, &model) == compact);
    }

    #[test]
    fn compact_bar_keeps_both_radio_launchers_clickable() {
        let cfg = Settings::default();
        let mut model = Model::default();
        for (name, text) in [
            ("tabs", "1"),
            ("network", "↗ 192.168.10.13"),
            ("bluetooth", "BT"),
            ("cpu", "CPU 10%"),
            ("volume", "♪ 41%"),
            ("battery", "   89%"),
            ("clock", "29-12-2026 13:24:52"),
        ] {
            model.update(
                crate::Update::Module(name.into(), Some(Item::new(text, Tone::Normal))),
                &cfg,
            );
        }
        let runs = layout(92, 2, &cfg, &model);
        for text in ["Net", "BT"] {
            assert!(runs.iter().any(
                |r| r.item.text == text && matches!(r.item.action, Action::Api("pane.run", _))
            ));
        }
    }

    #[test]
    fn small_screens_keep_clock_and_never_overlap() {
        let settings = Settings::default();
        let mut model = Model::default();
        for (name, text) in [
            ("tabs", "1"),
            ("session", "some-long-session"),
            ("clock", "13:42"),
            ("activity", "74%  Running tests"),
            ("network", "eth0"),
        ] {
            model
                .modules
                .insert(name.into(), vec![Item::new(text, Tone::Normal)]);
        }
        for width in 1..160 {
            let items = layout(width, 2, &settings, &model);
            assert!(items.windows(2).all(|p| p[0].end <= p[1].start));
            assert!(
                items
                    .iter()
                    .all(|i| i.end <= width && i.item.text.width() <= usize::from(i.end - i.start))
            );
            if width > 10 {
                assert_eq!(items.last().unwrap().item.text, "13:42");
            }
        }
    }
}
