//! Keep the selected destination fixed while typing. Never persist arguments.
use super::*;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Launcher {
    params: Value,
    recent: Vec<String>,
    index: usize,
}

fn path() -> Option<PathBuf> {
    Some(dirs::state_dir()?.join("ratspace/remotes/apps.json"))
}
type Usage = Vec<(String, String, u32)>;

fn history() -> Usage {
    path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn remember(target: &str, app: &str) -> Result<()> {
    // Only keep simple executable names. Paths can contain private information.
    if app.len() > 96
        || !app
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Ok(());
    }
    let path = path().context("No state directory")?;
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let mut list = history();
    let mut count = 1;
    list.retain(|(host, program, n)| {
        if host == target && program == app {
            count = n.saturating_add(1);
            false
        } else {
            true
        }
    });
    list.insert(0, (target.to_owned(), app.to_owned(), count));
    list.truncate(64);
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut temp, &list)?;
    temp.persist(path)?;
    Ok(())
}

impl Launcher {
    pub fn new(params: Value) -> Self {
        let mut list = history();
        list.retain(|(host, _, _)| host == &params["target"]);
        list.sort_by_key(|(_, _, count)| std::cmp::Reverse(*count));
        let recent = list.into_iter().map(|(_, app, _)| app).collect();
        Self {
            params,
            recent,
            index: 0,
        }
    }
    pub fn target(&self) -> &str {
        self.params["target"].as_str().unwrap_or_default()
    }
    pub fn cycle(&mut self, text: &mut String, up: bool) {
        let size = self.recent.len() + 1;
        self.index = (self.index + if up { 1 } else { size - 1 }) % size;
        *text = self
            .recent
            .get(self.index.wrapping_sub(1))
            .cloned()
            .unwrap_or_default();
    }
}

impl Remotes {
    pub(super) fn launch(&mut self, command: &str) -> Result<()> {
        let argv = shell_words::split(command)?;
        let app = argv
            .first()
            .context("Type a program, for example firefox")?
            .clone();
        let target = self.launcher.target().to_owned();
        let mut params = self.launcher.params.clone();
        params["argv"] = json!(argv);
        self.message = format!("Opening {app} on {target}…");
        self.request(move || {
            let result = workspace::call("workspace.spawn", &params)?;
            let _ = remember(&target, &app);
            Ok(result)
        });
        Ok(())
    }
}

#[test]
fn launcher_cycles_only_explicitly_selected_programs() {
    let mut l = Launcher {
        recent: vec!["firefox".into(), "foot".into()],
        ..Default::default()
    };
    let mut t = String::new();
    l.cycle(&mut t, true);
    assert_eq!(t, "firefox");
    l.cycle(&mut t, true);
    assert_eq!(t, "foot");
    l.cycle(&mut t, false);
    assert_eq!(t, "firefox");
    l.cycle(&mut t, false);
    assert!(t.is_empty());
}
