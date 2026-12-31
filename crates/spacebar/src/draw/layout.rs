use super::{Action, Item, Model, Run, Settings, Tone, runs, span};
use unicode_width::UnicodeWidthStr;

fn width(items: &[Item], gap: u16) -> usize {
    items
        .iter()
        .map(|item| {
            item.text.width().min(item.limit.into()) + if item.tiles.is_empty() { 0 } else { 3 }
        })
        .sum::<usize>()
        + items.len().saturating_sub(1) * usize::from(gap)
}

fn fit(mut items: Vec<Item>, room: u16, gap: u16) -> Vec<Run> {
    // Give live components room before clipping their results mid-word.
    // Approvals and blocked tasks keep their priority over ordinary readings.
    if let Some(i) = items
        .iter()
        .position(|item| item.key == "activity" && !item.urgent)
        && i + 1 < items.len()
    {
        let excess = width(&items, gap).saturating_sub(usize::from(room));
        let activity = &mut items[i];
        let current = activity.text.width().min(usize::from(activity.limit));
        activity.limit = activity
            .limit
            .min(current.saturating_sub(excess).max(12) as u16);
    }
    // Drop single-pane miniatures first, then scroll to the selected tab.
    for limit in [1, usize::MAX] {
        if width(&items, gap) <= room.into() {
            break;
        }
        for item in &mut items {
            if item.tiles.len() <= limit {
                item.tiles.clear();
            }
        }
    }
    let focus = items
        .iter()
        .position(|i| i.selected)
        .or_else(|| items.iter().position(|i| i.urgent));
    let mut start = 0;
    if let Some(i) = focus {
        let mut required = width(&items[..=i], gap);
        while required > room.into() && start < i {
            required -= width(&items[start..=start], gap) + usize::from(gap);
            start += 1;
        }
    }
    runs(&items[start..], room, gap)
}

fn right_edge(
    settings: &Settings,
    model: &Model,
    mut items: Vec<Item>,
    room: u16,
    gap: u16,
) -> Vec<Run> {
    let module = |name: &str| model.modules.get(name).and_then(|v| v.first());
    let clock = module("clock");
    let default_clock = matches!(
        settings.clock.format.as_str(),
        crate::config::DEFAULT_CLOCK | "%a %d %b  %H:%M"
    );
    let network = module("network");
    let cpu = module("cpu");
    let keep = |item: &Item| item.key == "network" || Some(item) == network || Some(item) == cpu;
    if items.iter().any(keep) {
        for name in ["disk", "memory"] {
            if width(&items, gap) <= room.into() {
                break;
            }
            if let Some(i) = items.iter().position(|i| Some(i) == module(name)) {
                items.remove(i);
            }
        }
    }
    while items.len() > 1 {
        let needed = width(&items, gap);
        if needed <= room.into() {
            break;
        }
        // A shorter clock can keep the CPU reading visible even when the
        // address didn't fit. Never shorten a user-defined clock format.
        if default_clock
            && items.iter().any(keep)
            && let Some(last) = items.last_mut()
            && Some(&*last) == clock
            && let Some((date, time)) = last.text.rsplit_once(' ')
            && needed.saturating_sub(date.width() + 1) <= usize::from(room)
        {
            last.text = time.to_owned();
            break;
        }
        // Preserve the launcher on small screens. Its preview still has the address.
        if items[0].key == "network" && items[0].text.width() > 3 && items[0].action != Action::None
        {
            items[0].text = "Net".into();
            continue;
        }
        items.remove(0);
    }
    if width(&items, gap) > room.into()
        && default_clock
        && let [item] = items.as_mut_slice()
        && clock == Some(&*item)
        && let Some((_, time)) = item.text.rsplit_once(' ')
    {
        item.text = if room < 8 {
            time.get(..5).unwrap_or(time)
        } else {
            time
        }
        .to_owned();
    }
    runs(&items, room, gap)
}

fn offset(group: &mut [Run], x: u16) {
    for run in group {
        run.start += x;
        run.end += x;
    }
}

pub(super) fn layout(cols: u16, gap: u16, settings: &Settings, model: &Model) -> Vec<Run> {
    let edge = u16::from(cols >= 8);
    let inner = cols - 2 * edge;
    let mut left = model.items(&settings.left);
    let center = model.items(&settings.center);
    let right = model.items(&settings.right);
    if model.panel.leader {
        let mut details = model.items(&settings.details);
        details.retain(|i| {
            !left.contains(i)
                && !center.contains(i)
                && !right.contains(i)
                && model
                    .panel
                    .notice
                    .as_ref()
                    .is_none_or(|n| !n.eq_ignore_ascii_case(&i.text))
        });
        left.extend(details);
    }

    // Center tabs independently of changing telemetry, task labels and modes.
    let budget = if left.is_empty() && right.is_empty() {
        inner
    } else {
        (inner / 2).max(1).min(inner)
    };
    let mut middle = fit(center, budget, gap);
    let mut x = (cols - span(&middle)) / 2;
    let mut room = if middle.is_empty() {
        if left.is_empty() {
            inner
        } else {
            inner.saturating_sub((inner / 2).clamp(2, 44))
        }
    } else {
        (cols - edge - x - span(&middle)).saturating_sub(gap)
    };
    // On a very narrow panel let a short clock borrow a few columns.
    if !middle.is_empty() && room < 5 && !right.is_empty() && inner >= span(&middle) + gap + 5 {
        x -= 5 - room;
        room = 5;
    }
    let mut end = right_edge(settings, model, right, room, gap);
    let right_x = cols - edge - span(&end);
    offset(&mut end, right_x);
    let free_end = right_x.saturating_sub(if end.is_empty() { 0 } else { gap });
    offset(&mut middle, x);
    let mut left_end = if middle.is_empty() {
        free_end
    } else {
        x.saturating_sub(gap)
    };
    if let Some(label) = &model.panel.notice {
        let notice = Item::new(format!("{label} ✦"), Tone::Notice);
        let len = notice.text.width() as u16;
        let after = span(&middle) + gap;
        if !middle.is_empty() && free_end.saturating_sub(after) >= len {
            middle.push(Run {
                item: notice,
                start: after,
                end: after + len,
            });
        } else if left_end >= edge + len && !left.iter().any(|i| i.selected) {
            middle.insert(
                0,
                Run {
                    item: notice,
                    start: left_end - len,
                    end: left_end,
                },
            );
            left_end = left_end.saturating_sub(len + gap);
        } else {
            let at = left
                .iter()
                .rposition(|i| matches!(i.action, Action::Api("tab.focus", _)))
                .map_or(0, |i| i + 1);
            left.insert(at, notice);
        }
    }
    let mut result = fit(left, left_end.saturating_sub(edge), gap);
    offset(&mut result, edge);
    result.extend(middle);
    result.extend(end);
    result
}
