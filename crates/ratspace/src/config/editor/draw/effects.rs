use super::{Editor, Palette, Target, line, row, window};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::Style,
    widgets::{Block, BorderType, Widget},
};

impl Editor {
    pub(super) fn effect_panel(&mut self, buf: &mut Buffer, area: Rect, p: Palette) {
        let list = self.effects.as_ref().unwrap();
        let style = Style::new().fg(p.text);
        let width = (area.width / 4).clamp(18, 25);
        let menu = Rect::new(area.x, area.y, width, area.height);
        let title = if self.name() == "animation" {
            " Animations "
        } else {
            " Shaders "
        };
        let frame = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style.fg(p.value))
            .title(title);
        let inner = frame.inner(menu);
        frame.render(menu, buf);
        self.page = usize::from(inner.height - 1);
        let top = window(list.cursor, list.names.len(), self.page);
        for (offset, i) in (top..list.names.len()).take(self.page).enumerate() {
            let r = row(inner, offset as u16);
            let checked = list.checked.contains(&i);
            let style = if list.cursor == i {
                style.bg(p.selected).fg(p.accent).bold()
            } else if checked {
                style.fg(p.value)
            } else {
                style
            };
            buf.set_style(r, style);
            line(
                buf,
                r,
                &format!("[{}] {}", if checked { "x" } else { " " }, list.names[i]),
                style,
            );
            self.hits.push((r, Target::Effect(i)));
        }
        if list.names.len() > self.page {
            let y = inner.y + ((self.page - 1) * list.cursor / (list.names.len() - 1)) as u16;
            buf[(menu.right() - 1, y)].set_symbol("┃").set_fg(p.accent);
        }
        let button = row(inner, self.page as u16);
        let apply = style.fg(p.bg).bg(p.accent).bold();
        buf.set_style(button, apply);
        line(
            buf,
            button,
            &format!(" Apply ({})", list.checked.len()),
            apply,
        );
        self.hits.push((button, Target::ApplyEffects));

        let display = Rect::new(
            menu.right() + 1,
            menu.y,
            area.width - width - 1,
            area.height,
        );
        let frame = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style.fg(p.muted))
            .title(" Live preview ");
        let inner = frame.inner(display);
        frame.render(display, buf);
        self.desktop(buf, inner);
    }
}
