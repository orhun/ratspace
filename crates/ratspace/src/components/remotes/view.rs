use super::*;
use ratatui::widgets::{Paragraph, Wrap};

impl Remotes {
    pub(super) fn draw(&mut self, buf: &mut Buffer) {
        self.add_button = Rect::default();
        self.new_pane_button = Rect::default();
        self.ssh_button = Rect::default();
        self.files_button = Rect::default();
        self.list = Rect::default();
        if buf.area.is_empty() {
            return;
        }
        let theme = &self.theme;
        theme.ui.sky(buf, self.tick);
        if let Some(editor) = &mut self.editor {
            editor.render(buf, theme, &self.message);
            return;
        }
        if let Some(ticket) = &self.ticket {
            ratatui::widgets::Clear.render(buf.area, buf);
            let copy = if !self.message.is_empty() {
                "Copy failed · y Retry"
            } else if self.copied {
                "Copied"
            } else {
                "y Copy"
            };
            Paragraph::new(format!(
                "One use · 5 minutes · {copy} · Esc to hide\n\nratspace join {ticket}"
            ))
            .style(Style::new().fg(theme.ui.text).bg(theme.ui.background()))
            .wrap(Wrap { trim: false })
            .render(buf.area, buf);
            return;
        }

        let current = self.rows.get(self.selected);
        let actions = self.actions(current);
        if let Some(offset) = &mut self.help_offset {
            let Panel { table, footer } =
                theme.panel(buf, "Remote shortcuts", 48, actions.len(), *offset, 3);
            *offset = (*offset).min(actions.len().saturating_sub(table.height.into()));
            for ((key, label), row) in actions.iter().skip(*offset).zip(table.rows()) {
                Line::from(vec![
                    format!("{key:>6}  ").fg(theme.accent),
                    (*label).fg(theme.ui.text),
                ])
                .render(row, buf);
            }
            super::super::scrollbar(buf, table, actions.len(), table.height.into(), *offset);
            let mut hints = Line::default();
            theme.hint(&mut hints, footer.width, "Esc", "Back");
            if actions.len() > usize::from(table.height) {
                theme.hint(&mut hints, footer.width, "↑↓", "Scroll");
            }
            hints.centered().render(footer, buf);
            return;
        }

        let Panel {
            mut table,
            mut footer,
        } = theme.panel(buf, "Remotes", 60, self.rows.len(), self.selected, 3);
        let toolbar = self.message.is_empty() && self.editing.is_none();
        if toolbar && table.y > 0 {
            self.draw_toolbar(buf, Rect::new(table.x, table.y - 1, table.width, 1));
        } else if toolbar
            && table.height >= 2
            && table.width >= 10
            && (table.height > 3 || current.is_none_or(|r| matches!(r.item, Item::Machine(_))))
        {
            self.draw_toolbar(buf, Rect::new(table.x, table.y, table.width, 1));
            table.y += 1;
            table.height -= 1;
        }
        let theme = &self.theme;
        if !self.message.is_empty() && self.editing.is_none() {
            let message = Paragraph::new(self.message.as_str())
                .wrap(Wrap { trim: true })
                .fg(theme.accent);
            let lines = message.line_count(footer.width);
            if lines > usize::from(buf.area.bottom().saturating_sub(table.y + 1)) {
                // In a short split even the whole picker may be smaller than the error.
                self.draw_detail(buf);
                return;
            }
            self.message_scroll = None;
            footer.height = lines as u16;
            footer.y = footer.y.min(buf.area.bottom() - footer.height);
            table.height = table.height.min(footer.y - table.y);
            ratatui::widgets::Clear.render(footer, buf);
            let message = if lines == 1 {
                message.centered()
            } else {
                message
            };
            message.bg(theme.ui.background()).render(footer, buf);
        }
        self.list = table;
        self.offset = self
            .offset
            .min(self.selected)
            .min(self.rows.len().saturating_sub(table.height.into()))
            .max((self.selected + 1).saturating_sub(table.height.into()));
        for (i, (r, row)) in self
            .rows
            .iter()
            .skip(self.offset)
            .zip(table.rows())
            .enumerate()
        {
            r.draw(buf, row, theme, i + self.offset == self.selected);
        }
        if self.rows.is_empty() {
            Line::from("No remotes yet")
                .fg(theme.ui.muted)
                .centered()
                .render(table, buf);
        }
        super::super::scrollbar(
            buf,
            table,
            self.rows.len(),
            table.height.into(),
            self.offset,
        );
        if let Some((key, text)) = &self.editing {
            let footer = if footer.is_empty() {
                Rect::new(table.x, table.bottom() - 1, table.width, 1)
            } else {
                footer
            };
            let label = match key {
                'o' => &format!("{} · Run ↑↓", self.launcher.target()),
                'n' if footer.width < 26 => "Host",
                'n' => "Host or host:session",
                'f' => "Local:remote port",
                's' => "Stop local port",
                '+' => "Paste invitation",
                'C' => "Host clipboard on/off",
                'g' => "Allow port (+) or deny (-)",
                _ => "Revoke device by name",
            };
            let value = if *key == '+' && !text.is_empty() {
                "••••"
            } else {
                text.as_str()
            };
            let prompt = Line::from(vec![
                format!("{label}  ").fg(theme.ui.muted),
                value.fg(theme.ui.text),
                "▌".fg(theme.accent),
            ]);
            let shift = prompt.width().saturating_sub(footer.width as usize);
            Paragraph::new(prompt)
                .scroll((0, shift as u16))
                .bg(theme.ui.selected)
                .render(footer, buf);
        } else if self.message.is_empty() {
            let mut hints = Line::default();
            for (key, action) in actions {
                if matches!(key, "n" | "S")
                    || (key == "F" && !self.files_button.is_empty())
                    || (key == "N" && !self.new_pane_button.is_empty())
                {
                    continue;
                }
                let key = if key == "Enter" && footer.width < 27 {
                    "↵"
                } else {
                    key
                };
                let action = if action == "Import tab" && footer.width < 22 {
                    "Import"
                } else {
                    action
                };
                let width = if hints.spans.is_empty() {
                    footer.width
                } else {
                    footer.width.saturating_sub(9)
                };
                theme.hint(&mut hints, width, key, action);
            }
            theme.hint(&mut hints, footer.width, "?", "More");
            hints.centered().render(footer, buf);
        }
    }

    fn ssh_label(&self) -> &'static str {
        if self.show_ssh {
            "Hide SSH"
        } else {
            "Show SSH"
        }
    }

    fn draw_toolbar(&mut self, buf: &mut Buffer, area: Rect) {
        let mut line = Line::default();
        let mut button = |key, label: &'static str| {
            let before = line.width();
            self.theme.hint(&mut line, area.width, key, label);
            if line.width() == before {
                return Rect::default();
            }
            let width = label.len() as u16 + 2;
            Rect::new(area.x + line.width() as u16 - width, area.y, width, 1)
        };
        let add = if area.width < 25 { "Add" } else { "Add remote" };
        self.add_button = button("n", add);
        if self.can_spawn() {
            self.new_pane_button = button("N", "New pane");
        }
        let label = if area.width < 16 || (!self.new_pane_button.is_empty() && area.width < 38) {
            "SSH"
        } else {
            self.ssh_label()
        };
        self.ssh_button = button("S", label);
        self.files_button = button("F", "Files");
        line.render(area, buf);
    }

    fn draw_detail(&mut self, buf: &mut Buffer) {
        let area = buf.area;
        ratatui::widgets::Clear.render(area, buf);
        buf.set_style(area, Style::new().bg(self.theme.ui.background()));
        let mut body = area;
        if area.height >= 3 {
            body.height -= 1;
            let footer = Rect::new(area.x, body.bottom(), area.width, 1);
            let mut hints = Line::default();
            self.theme.hint(&mut hints, footer.width, "↑↓", "Scroll");
            self.theme.hint(&mut hints, footer.width, "Esc", "Back");
            hints.centered().render(footer, buf);
        }
        let message = Paragraph::new(self.message.as_str()).wrap(Wrap { trim: true });
        if message.line_count(body.width) > usize::from(body.height) && body.width > 1 {
            body.width -= 1;
        }
        let count = message.line_count(body.width);
        let max = count
            .saturating_sub(body.height.into())
            .min(u16::MAX as usize) as u16;
        let offset = self.message_scroll.unwrap_or_default().min(max);
        self.message_scroll = Some(offset);
        message
            .scroll((offset, 0))
            .fg(self.theme.accent)
            .render(body, buf);
        if area.width > 1 {
            let track = Rect {
                height: body.height,
                ..area
            };
            super::super::scrollbar(buf, track, count, body.height.into(), offset.into());
        }
    }

    fn can_spawn(&self) -> bool {
        self.rows.get(self.selected).is_some_and(|row| {
            !matches!(row.item, Item::Machine(_))
                && connection(&self.imports, &row.target)["connected"] != false
        })
    }

    fn actions(&self, current: Option<&Row>) -> Vec<(&'static str, &'static str)> {
        let link = current
            .map(|r| connection(&self.imports, &r.target))
            .unwrap_or(&Value::Null);
        let local = current.is_some_and(|row| row.host() == "local");
        let mut keys = Vec::with_capacity(16);
        match current.map(|r| &r.item) {
            Some(Item::Machine(paired)) => {
                keys.push(("Enter", "Sessions"));
                if cfg!(feature = "p2p") && !local && !paired {
                    keys.push(("P", "Pair securely via SSH"));
                }
            }
            Some(Item::Session) if link["connected"] == false => keys.push(("r", "Retry")),
            Some(Item::Session) => keys.extend([
                ("Enter", "Tabs"),
                ("i", "Import workspace"),
                ("a", if local { "Switch" } else { "Attach" }),
            ]),
            Some(Item::Tab(_)) => keys.extend([
                ("i", "Import tab"),
                ("Enter", "Panes"),
                ("w", "Import workspace"),
            ]),
            Some(Item::Pane(id)) => {
                let action = if link["panes"][id].is_string() {
                    "Focus pane"
                } else {
                    "Import pane"
                };
                keys.extend([("Enter", action), ("w", "Import workspace")]);
            }
            None => (),
        }
        if self.can_spawn() {
            keys.insert(1, ("N", "New pane"));
            keys.insert(1, ("o", "Run app"));
        }
        if current.is_some() {
            keys.push(("e", "Edit"));
        }
        keys.extend([("n", "Add remote"), ("S", self.ssh_label())]);
        if current.is_some_and(|row| self.can_forget(row)) {
            keys.push(("Del", "Forget host"));
        }
        if cfg!(feature = "p2p") {
            keys.extend([("p", "Pair"), ("+", "Join")]);
            if matches!(current.map(|r| &r.item), Some(Item::Machine(true))) {
                keys.extend([("g", "Grant port"), ("x", "Revoke")]);
            }
        }
        if matches!(current.map(|r| &r.item), Some(Item::Session)) && !link.is_null() {
            keys.extend([("d", "Disconnect"), ("y", "Clipboard")]);
            if !local {
                keys.extend([("f", "Forward port"), ("s", "Stop forwarding")]);
            }
        }
        if link["connected"] != false {
            keys.push(("r", "Refresh"));
        }
        keys.push(("F", "Explorer drags from this machine"));
        keys.push(("C", "Host clipboard"));
        if current.is_some() {
            keys.extend([("←→", "Fold / expand"), ("↑↓", "Select")]);
        }
        keys
    }
}

impl Row {
    fn draw(&self, buf: &mut Buffer, row: Rect, theme: &PickerTheme, active: bool) {
        let muted = theme.ui.muted;
        let color = self.accent.fg();
        let machine = matches!(self.item, Item::Machine(_));
        let mut line = Line::default();
        if active {
            buf.set_style(row, Style::new().bg(theme.ui.selected));
        }
        if row.width >= 26 {
            line.push_span(if active { " ▸ " } else { "   " }.fg(theme.accent));
        }
        if row.width >= 16 {
            line.push_span(self.prefix.as_str().fg(muted));
        }
        if !matches!(self.item, Item::Pane(_)) {
            line.push_span(if self.expanded { "▾ " } else { "▸ " }.fg(color));
        }
        if machine {
            line.push_span(format!("{} ", self.accent.planet().symbol).fg(color));
        }
        let label = self.label.as_str();
        line.push_span(if active {
            label.fg(theme.accent).bold()
        } else if machine {
            label.fg(color).bold()
        } else {
            label.fg(theme.ui.text)
        });

        let mut fields = self.detail.split(" · ");
        let kind = fields.next().unwrap_or_default();
        let mut name = row;
        if row.width >= 30 && !kind.is_empty() && line.width() + 14 <= usize::from(row.width) {
            name.width -= 14;
            let status = Rect::new(name.right() + 1, row.y, 12, 1);
            let dot = match self.item {
                Item::Session if kind == "online" => "● ".fg(theme.available),
                Item::Session if kind == "offline" => "○ ".fg(muted),
                _ => "  ".fg(muted),
            };
            Line::from(vec![
                dot,
                kind.fg(if active { theme.ui.text } else { muted }),
            ])
            .render(status, buf);
        }
        for detail in fields {
            if line.width() + 2 + ratatui::text::Span::raw(detail).width() > usize::from(name.width)
            {
                break;
            }
            line.push_span("  ");
            line.push_span(detail.fg(muted));
        }
        line.render(name, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyModifiers, MouseEvent};

    fn tree() -> Remotes {
        let mut ui = Remotes::default();
        ui.tree.hosts.insert("server".into());
        ui.tree.open.insert("server:work".into());
        ui.tree.catalogs.insert(
            "server:work".into(),
            json!({"tabs":[{"id":"tab-1","number":"1","panes":[
                {"id":"pane-1","title":"logs","kind":"terminal"}
            ]}]}),
        );
        ui.imports = json!([{"target":"server:work","connected":true,"panes":{"pane-1":"pane-3"}}]);
        ui.rebuild();
        ui
    }

    fn render(ui: &mut Remotes, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        ui.draw(&mut buf);
        buf.content.iter().map(|cell| cell.symbol()).collect()
    }

    #[cfg(feature = "p2p")]
    #[test]
    fn ssh_pairing_requires_explicit_confirmation_and_a_remote_machine() {
        let mut ui = tree();
        ui.selected = 0;
        assert!(
            ui.actions(ui.rows.first())
                .iter()
                .any(|(key, _)| *key == "P")
        );
        ui.key(KeyCode::Char('P')).unwrap();
        assert_eq!(ui.pairing.as_deref(), Some("server"));
        assert!(render(&mut ui, 54, 16).contains("Pair securely"));
        ui.key(KeyCode::Enter).unwrap();
        assert!(!ui.pending && ui.pairing.is_some());
        ui.key(KeyCode::Esc).unwrap();
        assert!(ui.pairing.is_none());
        ui.tree.devices.insert("server".into(), "p2p".into());
        ui.rebuild();
        ui.key(KeyCode::Char('P')).unwrap();
        assert!(ui.pairing.is_none());
    }

    #[test]
    fn invitation_offers_copy_and_join_accepts_the_copied_line() {
        let mut ui = tree();
        ui.complete(Ok(Reply::Data(json!({"invitation":"rs1-abc"}))));
        let frame = render(&mut ui, 80, 8);
        assert!(frame.contains("y Copy") && frame.contains("ratspace join rs1-abc"));
        ui.copied = true;
        assert!(render(&mut ui, 80, 8).contains("Copied"));
        ui.message = "Clipboard unavailable".into();
        assert!(render(&mut ui, 80, 8).contains("Copy failed"));
        let invalid = "ratspace join rs1-abc extra";
        assert_eq!(super::super::invitation(invalid), invalid);
        for text in ["rs1-abc", " rs1-abc\n", "ratspace join rs1-abc"] {
            assert_eq!(super::super::invitation(text), "rs1-abc");
        }
    }

    #[test]
    fn installation_requires_explicit_confirmation_even_in_a_short_split() {
        let mut ui = tree();
        ui.complete(Ok(Reply::Missing(Install {
            host: "user@lab".into(),
            target: None,
        })));
        let frame = render(&mut ui, 54, 16);
        assert!(frame.contains("user@lab") && frame.contains("y Install"));
        ui.key(KeyCode::Enter).unwrap();
        assert!(!ui.pending && ui.install.is_some());
        render(&mut ui, 16, 4);
        ui.key(KeyCode::Down).unwrap();
        assert_eq!(ui.message_scroll, Some(1));
        ui.key(KeyCode::Esc).unwrap();
        assert!(ui.message.is_empty() && ui.install.is_none() && !ui.pending);
    }

    #[test]
    fn add_and_ssh_actions_are_visible_and_clickable_without_hosts() {
        let mut ui = Remotes::default();
        for width in [38, 80] {
            let frame = render(&mut ui, width, 16);
            assert!(frame.contains("n Add remote") && frame.contains("S Show SSH"));
            assert_eq!(
                frame
                    .chars()
                    .nth(usize::from(ui.add_button.y * width + ui.add_button.x)),
                Some('n')
            );
            assert!(ui.event(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: ui.add_button.x + 2,
                row: ui.add_button.y,
                modifiers: KeyModifiers::NONE,
            })));
            assert_eq!(ui.editing, Some(('n', String::new())));
            ui.key(KeyCode::Esc).unwrap();
        }
    }

    #[test]
    fn new_pane_button_tracks_live_tree_selections() {
        let mut ui = tree();
        render(&mut ui, 38, 16);
        assert!(ui.new_pane_button.is_empty());
        for selected in 1..=3 {
            ui.selected = selected;
            for width in [24, 38, 80] {
                let frame = render(&mut ui, width, 16);
                let button = ui.new_pane_button;
                let label: String = frame
                    .chars()
                    .skip(usize::from(button.y * width + button.x))
                    .take(button.width.into())
                    .collect();
                assert_eq!(label, "N New pane");
                assert!(!button.intersects(ui.add_button));
                assert!(!button.intersects(ui.ssh_button));
            }
        }
        let click = |kind, x, y| {
            Event::Mouse(MouseEvent {
                kind,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            })
        };
        let button = ui.new_pane_button;
        ui.event(click(
            MouseEventKind::Down(MouseButton::Left),
            button.x,
            button.y,
        ));
        assert!(ui.new_pane_pressed && !ui.pending);
        ui.event(click(MouseEventKind::Up(MouseButton::Left), 0, 0));
        assert!(!ui.new_pane_pressed && !ui.pending);
        ui.imports[0]["connected"] = json!(false);
        render(&mut ui, 38, 16);
        assert!(ui.new_pane_button.is_empty());
        assert!(ui.spawn_params().is_err());
    }

    #[test]
    fn long_errors_wrap_and_scroll_to_the_last_word_in_tiny_splits() {
        let mut ui = tree();
        ui.message = "Could not list sessions. Check the SSH connection to server".into();
        let frame = render(&mut ui, 26, 14);
        assert!(
            frame.contains("Could not") && frame.contains("to server"),
            "{frame}"
        );
        assert!(ui.message_scroll.is_none());
        let frame = render(&mut ui, 12, 3);
        assert!(frame.contains("Could not"));
        for _ in 0..10 {
            ui.key(KeyCode::Down).unwrap();
        }
        assert!(render(&mut ui, 12, 3).contains("server"));
        ui.key(KeyCode::Esc).unwrap();
        assert!(ui.message.is_empty());
        assert_eq!(ui.selected, 0);
    }

    #[test]
    fn short_splits_keep_the_selected_pane_action() {
        let mut ui = tree();
        ui.selected = 3;
        let frame = render(&mut ui, 32, 5);
        assert!(
            frame.contains("Focus pane") && frame.contains("Add remote"),
            "{frame}"
        );
    }

    #[test]
    fn imported_name_fits_beside_scrollbar_in_a_small_split() {
        let mut ui = tree();
        ui.selected = 3;
        let mut buf = Buffer::empty(Rect::new(0, 0, 8, 4));
        ui.draw(&mut buf);
        let last = (0..8).map(|x| buf[(x, 2)].symbol()).collect::<String>();
        assert!(last.starts_with("✓ logs"), "{last}");
    }

    #[test]
    fn centered_picker_keeps_mouse_targets_and_selection_after_help() {
        let mut ui = tree();
        let mut buf = Buffer::empty(Rect::new(0, 0, 92, 28));
        ui.draw(&mut buf);
        assert!(ui.list.x > 0 && ui.list.y > 0);
        let click = |x, y| {
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            })
        };
        let (x, y) = (ui.list.x, ui.list.y + 3);
        assert!(!ui.event(click(x - 1, y)));
        assert!(ui.event(click(x + 12, y)));
        assert_eq!(ui.selected, 3);
        ui.key(KeyCode::Char('?')).unwrap();
        ui.draw(&mut buf);
        assert!(!ui.event(click(x + 12, y)));
        ui.key(KeyCode::Esc).unwrap();
        assert_eq!(ui.selected, 3);
        ui.draw(&mut buf);
        assert_eq!(buf[(x + 1, y)].symbol(), "▸");
        assert_eq!(buf[(x + 1, y)].bg, ui.theme.ui.selected);
    }
}
