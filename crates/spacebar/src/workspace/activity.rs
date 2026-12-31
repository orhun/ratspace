//! Activity answers "what is happening now?". Tabs retain the outcome,
//! and Notifications owns the history and completion alerts.
use super::{Item, Tone, Value, action, list, remote_color};

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn detail<'a>(pane: &'a Value, status: &'a Value) -> Option<&'a str> {
    task_label(
        text(&status["app"]),
        text(&status["message"]),
        text(&status["title"]),
        text(&pane["label"]),
        text(&pane["title"]).unwrap_or_default(),
        pane["remote"].is_object(),
    )
}

/// Use the same task description for the panel and keyboard navigation.
pub fn task_label<'a>(
    app: Option<&str>,
    message: Option<&'a str>,
    title: Option<&'a str>,
    label: Option<&'a str>,
    pane_title: &'a str,
    remote: bool,
) -> Option<&'a str> {
    let app = app.unwrap_or_default().trim();
    let useful = |s: &&str| {
        !s.eq_ignore_ascii_case(app)
            && !s.eq_ignore_ascii_case("working")
            && !s.eq_ignore_ascii_case("running")
    };
    [message, title, label]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .find(useful)
        .or_else(|| {
            // Pane titles can include a thread name, e.g. "Codex · Fix search".
            // Avoid copying an arbitrary window title, command or working directory.
            let title = pane_title.trim();
            let title = if remote {
                title.split_once(" · ")?.1
            } else {
                title
            };
            let (program, task) = title.split_once(" · ")?;
            // A captured Codex footer can include padding and the next TUI column.
            let task = if program.eq_ignore_ascii_case("codex") {
                task.split_once("    │").map_or(task, |(title, _)| title)
            } else {
                task
            }
            .trim();
            (program.eq_ignore_ascii_case(app)
                && !task.is_empty()
                && !task.starts_with(['~', '/'])
                && useful(&task))
            .then_some(task)
        })
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    #[default]
    Quiet,
    Task,
    Progress,
    Blocked,
    Approval,
}

#[derive(Default)]
pub(super) struct Activity {
    rank: Priority,
    item: Option<Item>,
}

impl Activity {
    pub(super) fn observe(&mut self, pane: &Value, id: &str, runner_summary: bool) {
        if let Some(question) = text(&pane["approval"]["question"]) {
            self.select(Priority::Approval, pane, id, question, None);
            return;
        }
        for status in list(&pane["statuses"]).iter().rev() {
            match status["state"].as_str() {
                Some("blocked") if self.rank < Priority::Blocked => {
                    let request = match status["kind"].as_str() {
                        Some("permission") => "Permission",
                        Some("auth") => "Sign in",
                        Some("question") => "Reply",
                        _ => "Needs attention",
                    };
                    let description = detail(pane, status).or_else(|| text(&status["app"]));
                    let label = description
                        .map_or_else(|| request.to_owned(), |d| format!("{request} · {d}"));
                    self.select(Priority::Blocked, pane, id, &label, None);
                }
                Some("working") if self.rank < Priority::Progress && !runner_summary => {
                    let progress = status["progress"].as_u64().map(|n| n.min(100) as u8);
                    let label = detail(pane, status);
                    if let Some(percent) = progress {
                        let job = label.or_else(|| text(&status["app"])).unwrap_or("Working");
                        self.select(Priority::Progress, pane, id, job, Some(percent));
                    } else if let Some(job) = label {
                        self.select(Priority::Task, pane, id, job, None);
                    }
                }
                _ => {}
            }
        }
    }

    fn select(
        &mut self,
        rank: Priority,
        pane: &Value,
        id: &str,
        label: &str,
        progress: Option<u8>,
    ) {
        if rank <= self.rank {
            return;
        }
        let mut line = String::with_capacity(label.len().min(512));
        if let Some(percent) = progress {
            line.push_str(&format!("{percent}%"));
        }
        for word in label.split_whitespace() {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        let remote = &pane["remote"];
        let tone = if rank >= Priority::Blocked {
            Tone::Accent
        } else {
            remote_color(remote).map_or(Tone::Normal, Tone::Color)
        };
        let mut item = Item::new(line, tone).click(action("pane.focus", id));
        item.urgent = rank >= Priority::Blocked;
        item.progress = progress;
        self.item = Some(item);
        self.rank = rank;
    }

    pub(super) fn into_item(self, limit: u16, previews: bool) -> Option<Item> {
        let mut item = self.item?;
        if previews {
            let name = match self.rank {
                Priority::Approval => "Approval requested",
                Priority::Blocked => "Needs attention",
                _ => "In progress",
            };
            item.preview = Some(super::Preview::Detail(name.into(), item.text.clone()).into());
        }
        item.limit = limit;
        Some(item)
    }
}
