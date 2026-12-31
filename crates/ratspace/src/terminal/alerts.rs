//! Turn PTY events into notifications before mirroring them to remote viewers.
use super::{
    Terminal, selection,
    status::{Report, State},
};
use crate::notifications::{Notification, appearance::Kind, clean};

impl Notification {
    pub(crate) fn program(report: Report, fallback: &str) -> Self {
        let (summary, kind) = match report.state {
            State::Blocked => ("Needs attention", Kind::Warning),
            State::Error => ("Task failed", Kind::Alert),
            _ => ("Task finished", Kind::Success),
        };
        let mut body = report.title.unwrap_or_default();
        if let Some(message) = report.message.filter(|s| !s.is_empty() && *s != body) {
            if !body.is_empty() {
                body.push_str(" · ");
            }
            body.push_str(&message);
        }
        Notification {
            app: clean(report.app.as_deref().unwrap_or(fallback), 80),
            summary: summary.into(),
            body: clean(&body, 1024),
            kind,
            ..Default::default()
        }
    }
}

impl Terminal {
    /// Read only the live footer. A viewer can be scrolled into older output.
    pub(crate) fn codex_session(&self) -> Option<String> {
        let screen = self.screen();
        let mut line = String::new();
        for row in screen
            .rows()
            .rev()
            .take(usize::from(screen.window().rows()).min(4))
        {
            line.clear();
            selection::append_row(&mut line, row, 512, |_, _| true);
            if let Some((_, name)) = crate::agent::codex_footer(&line) {
                return name.map(|title| clean(title, 96));
            }
        }
        None
    }

    fn program_alert(&self, mut report: Report) -> Notification {
        if report
            .app
            .as_deref()
            .is_some_and(|app| app.eq_ignore_ascii_case("codex"))
        {
            report.app = Some("Codex".into());
            report.title = report.title.or_else(|| self.codex_session());
        }
        Notification::program(report, "")
    }

    pub(crate) fn take_alerts(&mut self, focused: bool, streaming: bool) -> Vec<Notification> {
        let program = self.statuses.take_program_notice();
        let bell = std::mem::take(&mut self.alerts.bell);
        let mut messages = std::mem::take(&mut self.alerts.messages);
        if !messages.is_empty() {
            // Explicit OSC notifications take precedence over status transitions.
            if self.statuses.codex_active() {
                for message in &mut messages {
                    message.app = "Codex".into();
                    if message.body.is_empty() {
                        message.body = self.codex_session().unwrap_or_default();
                    }
                }
            }
            return messages;
        }
        if let Some(report) = program
            && (streaming || !focused)
        {
            messages.push(self.program_alert(*report));
        } else if bell
            && !focused
            && self
                .alerts
                .last_bell
                .is_none_or(|t| t.elapsed().as_secs() >= 2)
            // Codex rings a second bell, sometimes in a different PTY read.
            && !self.statuses.codex_active()
        {
            self.alerts.last_bell = Some(std::time::Instant::now());
            messages.push(Notification {
                summary: "Terminal bell".into(),
                ..Default::default()
            });
        }
        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_codex_threads_updates_status_without_finishing_a_task() {
        let mut t = Terminal::new(80, 8).unwrap();
        for (focused, streaming) in [(false, false), (true, true)] {
            t.process_output(b"\x1b]7501;state=working:app=codex\x1b\\")
                .unwrap();
            assert!(t.take_alerts(focused, streaming).is_empty());
            t.process_output(b"\x1b]7501;state=idle:app=codex\x1b\\")
                .unwrap();
            assert!(t.take_alerts(focused, streaming).is_empty());
            assert_eq!(t.statuses.current().unwrap().state, State::Idle);
        }
        t.process_output(b"\x1b]7501;state=error:app=codex\x07")
            .unwrap();
        assert_eq!(t.take_alerts(false, false)[0].summary, "Task failed");
    }

    #[test]
    fn other_programs_can_still_signal_completion_by_returning_to_idle() {
        let mut t = Terminal::new(80, 8).unwrap();
        t.process_output(
            b"\x1b]7501;app=build:state=working\x07\x1b]7501;app=build:state=idle\x07",
        )
        .unwrap();
        assert_eq!(t.take_alerts(false, false)[0].summary, "Task finished");
    }

    #[test]
    fn codex_completion_uses_the_named_thread_and_suppresses_the_extra_bell() {
        let mut t = Terminal::new(100, 8).unwrap();
        t.process_output("first prompt\r\n\x1b[8;1HGPT-6 high · ~/ratspace · Ratspace development · Main [default]".as_bytes()).unwrap();
        t.process_output(b"\x1b]7501;app=codex:state=working\x07")
            .unwrap();
        assert!(t.take_alerts(false, false).is_empty());
        t.process_output(b"\x07").unwrap();
        assert!(t.take_alerts(false, false).is_empty());
        t.process_output(b"\x1b]7501;app=codex:state=done\x07\x1b]7501;app=codex:state=idle\x07")
            .unwrap();
        let notices = t.take_alerts(false, false);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].app, "Codex");
        assert_eq!(notices[0].summary, "Task finished");
        assert_eq!(notices[0].body, "Ratspace development");
        assert_eq!(notices[0].kind, Kind::Success);
        t.process_output(b"\x07").unwrap();
        assert!(t.take_alerts(false, false).is_empty());
        t.process_output(b"\x1b]133;A\x07\x07").unwrap();
        assert_eq!(t.take_alerts(false, false)[0].summary, "Terminal bell");
    }

    #[test]
    fn preserve_program_title_and_completion_message_across_reads() {
        let mut t = Terminal::new(60, 8).unwrap();
        t.process_output(b"\x1b]7501;app=build:state=working:title=VGVzdHM=\x07")
            .unwrap();
        assert!(t.take_alerts(true, true).is_empty());
        t.process_output(b"\x1b]7501;app=build:state=done:msg=MTIgcGFzc2Vk\x07")
            .unwrap();
        let messages = t.take_alerts(true, true);
        assert_eq!(messages[0].app, "build");
        assert_eq!(messages[0].body, "Tests · 12 passed");
    }
}
