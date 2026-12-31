//! A local Codex TUI may own the rollout itself or share an app server with
//! other clients. Resuming a thread does not move its original dated log.
use super::{matching_log, open_logs, started};
use rusqlite::{Connection, OpenFlags};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const WAITING: &str = "Codex detected. Waiting for session data.";
const AMBIGUOUS: &str = "Multiple Codex sessions here. Resume by session ID to select one.";
type Match = Result<PathBuf, &'static str>;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Launch<'a> {
    New,
    Picker,
    Last,
    Explicit(&'a str),
}

impl<'a> Launch<'a> {
    fn from_args(args: &[&'a OsStr]) -> Self {
        let Some(i) = args.iter().position(|arg| *arg == "resume") else {
            return Self::New;
        };
        let args = &args[i + 1..];
        if args.contains(&OsStr::new("--last")) {
            return Self::Last;
        }
        let selector = args
            .iter()
            .filter_map(|s| s.to_str())
            .find(|s| uuid(s))
            .or_else(|| {
                args.first()?
                    .to_str()
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
            });
        selector.map_or(Self::Picker, Self::Explicit)
    }
}

pub(super) fn resolve(
    proc: &Path,
    home: &Path,
    args: &[&OsStr],
    footer: impl FnOnce() -> Option<String>,
) -> Match {
    let root = home.join("sessions");
    let direct = open_logs(proc, &root);
    if let [file] = direct.as_slice() {
        return Ok(file.clone());
    }
    let cwd = fs::read_link(proc.join("cwd")).ok();
    let dir = args
        .windows(2)
        .find(|a| a[0] == "--cd" || a[0] == "-C")
        .map(|a| Path::new(a[1]));
    let cwd = match (dir, cwd) {
        (Some(dir), _) if dir.is_absolute() => Some(dir.to_owned()),
        (Some(dir), Some(base)) => Some(base.join(dir).canonicalize().unwrap_or(base)),
        (_, cwd) => cwd,
    };
    let active = if direct.is_empty() {
        daemon_logs(home, &root)
    } else {
        direct
    };
    let launch = Launch::from_args(args);
    if launch == Launch::Picker
        && args.contains(&OsStr::new("--all"))
        && let Some(footer) = footer()
    {
        // The TUI keeps the launch directory even after switching projects.
        // Never pick the daemon's newest thread across unrelated projects.
        return selected_project(home, &footer, &active);
    }
    select(
        home,
        cwd.as_deref(),
        launch,
        &active,
        started(proc).ok_or(WAITING)?,
    )
}

/// A narrow Codex pane can include the padded border of an adjacent status column.
pub(crate) fn thread_title(text: &str) -> &str {
    text.split_once("    │")
        .map_or(text, |(title, _)| title)
        .trim()
}

/// Recognize the model, directory and optional thread name in a Codex status line.
pub(crate) fn footer(text: &str) -> Option<(&str, Option<&str>)> {
    text.lines().rev().take(4).find_map(|line| {
        let mut fields = line.trim().split(" · ");
        if !fields.next()?.get(..4)?.eq_ignore_ascii_case("gpt-") {
            return None;
        }
        let dir = fields.next()?;
        if dir != "~" && !dir.starts_with("~/") && !dir.starts_with('/') {
            return None;
        }
        Some((
            dir,
            fields.next().map(thread_title).filter(|s| !s.is_empty()),
        ))
    })
}

/// A footer is only a hint. Require an open rollout and a matching project
/// in Codex's own index, using the thread name to break ties.
fn selected_project(home: &Path, footer: &str, active: &[PathBuf]) -> Match {
    if active.is_empty() {
        return Err(WAITING);
    }
    let (dir, name) = self::footer(footer).ok_or(WAITING)?;
    let cwd = match dir.strip_prefix("~/") {
        Some(path) => dirs::home_dir().ok_or(WAITING)?.join(path),
        None if dir == "~" => dirs::home_dir().ok_or(WAITING)?,
        None if dir.starts_with('/') => PathBuf::from(dir),
        _ => return Err(WAITING),
    };
    let paths = indexed(home, Some(&cwd), None).ok_or(WAITING)?;
    let open = || paths.iter().filter(|path| active.contains(path));
    match unique(open()) {
        Ok(path) => path.ok_or(WAITING),
        Err(_) => {
            let name = name.ok_or(AMBIGUOUS)?;
            let named = indexed(home, None, Some(name)).ok_or(AMBIGUOUS)?;
            unique(open().filter(|path| named.contains(path)))?.ok_or(AMBIGUOUS)
        }
    }
}

fn daemon_logs(home: &Path, root: &Path) -> Vec<PathBuf> {
    let pid = fs::read(home.join("app-server-daemon/daemon.pid"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|json| json["pid"].as_u64());
    let Some(pid) = pid else { return Vec::new() };
    open_logs(Path::new(&format!("/proc/{pid}")), root)
}

fn session_db(home: &Path) -> Option<Connection> {
    let file = fs::read_dir(home)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name
                .to_str()?
                .strip_prefix("state_")?
                .strip_suffix(".sqlite")?
                .parse::<u32>()
                .ok()?;
            Some((version, entry.path()))
        })
        .max_by_key(|(version, _)| *version)?
        .1;
    let db = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    db.busy_timeout(Duration::from_millis(40)).ok()?;
    Some(db)
}

/// Only use an explicit thread name. The index's "title" can be the first prompt.
pub(crate) fn session_name(path: &Path) -> Option<String> {
    let home = path
        .ancestors()
        .find(|p| p.ends_with("sessions"))?
        .parent()?;
    let name: String = session_db(home)?
        .query_row(
            "SELECT name FROM threads WHERE rollout_path=?1",
            [path.to_str()?],
            |row| row.get(0),
        )
        .ok()?;
    let name = crate::notifications::clean(&name, 96);
    (!name.is_empty()).then_some(name)
}

// Only read routing metadata. Usage and models come from the selected log.
fn indexed(home: &Path, cwd: Option<&Path>, selector: Option<&str>) -> Option<Vec<PathBuf>> {
    let db = session_db(home)?;
    let (sql, value) = match selector {
        Some(id) if uuid(id) => ("SELECT rollout_path FROM threads WHERE id=?1", id),
        Some(name) => (
            "SELECT rollout_path FROM threads WHERE name=?1 AND archived=0",
            name,
        ),
        // A spawned subagent shares the working directory and can have its
        // own open rollout. It isn't a second interactive session. Older
        // versions of the index predate the thread_source column.
        None => (
            "SELECT rollout_path FROM threads WHERE cwd=?1 AND archived=0
             AND thread_source IS NOT 'subagent' ORDER BY updated_at DESC LIMIT 128",
            cwd?.to_str()?,
        ),
    };
    let mut statement = match db.prepare(sql) {
        Ok(statement) => statement,
        Err(_) if selector.is_none() => db
            .prepare(
                "SELECT rollout_path FROM threads WHERE cwd=?1 AND archived=0
                 ORDER BY updated_at DESC LIMIT 128",
            )
            .ok()?,
        Err(_) => return None,
    };
    let paths = statement
        .query_map([value], |row| row.get::<_, String>(0))
        .ok()?;
    let root = home.join("sessions");
    Some(
        paths
            .flatten()
            .map(PathBuf::from)
            .filter(|p| {
                p.starts_with(&root)
                    && p.extension() == Some(OsStr::new("jsonl"))
                    && !p.components().any(|c| c == std::path::Component::ParentDir)
            })
            .collect(),
    )
}

pub(super) fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn unique<'a>(
    mut paths: impl Iterator<Item = &'a PathBuf>,
) -> Result<Option<PathBuf>, &'static str> {
    let candidate = paths.next();
    if paths.next().is_some() {
        return Err(AMBIGUOUS);
    }
    Ok(candidate.cloned())
}

fn select(
    home: &Path,
    cwd: Option<&Path>,
    launch: Launch<'_>,
    active: &[PathBuf],
    since: SystemTime,
) -> Match {
    let root = home.join("sessions");
    if let Launch::Explicit(selector) = launch {
        // An explicit choice wins even if several clients share a directory,
        // or the resumed thread belongs to a different project.
        if uuid(selector) {
            let suffix = format!("-{selector}.jsonl");
            if let Some(path) = active.iter().find(|p| {
                p.file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|s| s.ends_with(&suffix))
            }) {
                return Ok(path.clone());
            }
        }
        if let Some(paths) = indexed(home, None, Some(selector))
            && let Some(path) = unique(paths.iter().filter(|path| path.is_file()))?
        {
            return Ok(path);
        }
        if uuid(selector) {
            return by_id(&root, selector, 3).ok_or(WAITING);
        }
    }

    let cwd = cwd.ok_or(WAITING)?;
    if let Some(paths) = indexed(home, Some(cwd), None)
        && !paths.is_empty()
    {
        // The current directory in the index can differ from session_meta.cwd
        // after a move. An open rollout can be idle for days after a resume.
        if let Some(path) = unique(paths.iter().filter(|path| active.contains(path)))? {
            return Ok(path);
        }
        // Some installations prevent reading daemon descriptors. A --last
        // launch explicitly selects the newest thread in this directory.
        if launch == Launch::Last
            && let Some(path) = paths.iter().find(|p| p.is_file())
        {
            return Ok(path.clone());
        }
        return unique(paths.iter().filter(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|time| time >= since))
        }))?
        .ok_or(WAITING);
    }

    // Older clients may have no database. Inspect open logs before scanning
    // recent writes so an old resumed log can still be matched.
    if let Some(path) = unique(active.iter().filter(|p| super::matches_cwd(p, cwd)))? {
        return Ok(path);
    }
    matching_log(&root, cwd, since, 3).ok_or(WAITING)
}

fn by_id(dir: &Path, id: &str, depth: u8) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if depth == 0 && kind.is_file() && entry.file_name().to_string_lossy().ends_with(&suffix) {
            return Some(entry.path());
        }
        if depth > 0
            && kind.is_dir()
            && let Some(path) = by_id(&entry.path(), id, depth - 1)
        {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "01234567-abcd-0000-0000-0123456789ab";
    const SECOND: &str = "12345678-abcd-0000-0000-0123456789ab";

    fn add(home: &Path, id: &str, name: &str, updated: i64) -> PathBuf {
        let day = home.join("sessions/2025/01/01");
        fs::create_dir_all(&day).unwrap();
        let log = day.join(format!("rollout-2025-01-01T10-00-00-{id}.jsonl"));
        fs::write(&log, r#"{"type":"session_meta","payload":{"cwd":"/old"}}"#).unwrap();
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS threads (id TEXT, name TEXT, cwd TEXT, rollout_path TEXT, archived INTEGER, updated_at INTEGER)").unwrap();
        db.execute(
            "INSERT INTO threads VALUES (?1,?2,'/work',?3,0,?4)",
            rusqlite::params![id, name, log.to_str().unwrap(), updated],
        )
        .unwrap();
        log
    }

    #[test]
    fn picker_follows_an_old_open_thread_after_changing_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let first = add(home, ID, "first", 1);
        let second = add(home, SECOND, "second", 2);
        assert_eq!(session_name(&first).as_deref(), Some("first"));
        assert_eq!(session_name(&second).as_deref(), Some("second"));
        let cwd = Some(Path::new("/work"));
        let since = SystemTime::now() + Duration::from_secs(60);
        let active = std::slice::from_ref(&first);
        assert_eq!(
            select(home, cwd, Launch::Picker, active, since),
            Ok(first.clone())
        );
        assert_eq!(
            select(home, cwd, Launch::Last, &[], since),
            Ok(second.clone())
        );
        assert_eq!(select(home, cwd, Launch::New, &[], since), Err(WAITING));
        assert_eq!(
            select(home, cwd, Launch::New, active, SystemTime::UNIX_EPOCH),
            Ok(first.clone())
        );
        assert_eq!(
            select(home, cwd, Launch::Picker, &[first, second], since),
            Err(AMBIGUOUS)
        );
    }

    #[test]
    fn a_spawned_subagent_does_not_make_the_picker_ambiguous() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let parent = add(home, ID, "parent", 1);
        let child = add(home, SECOND, "child", 2);
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute_batch(
            "ALTER TABLE threads ADD COLUMN thread_source TEXT;
             UPDATE threads SET thread_source='subagent' WHERE name='child';",
        )
        .unwrap();
        assert_eq!(
            select(
                home,
                Some(Path::new("/work")),
                Launch::Picker,
                &[parent.clone(), child],
                SystemTime::now()
            ),
            Ok(parent)
        );
    }

    #[test]
    fn explicit_ids_and_names_override_working_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let file = add(home, ID, "ship", 1);
        let other = add(home, SECOND, "unrelated", 2);
        for selector in [ID, "ship"] {
            assert_eq!(
                select(
                    home,
                    None,
                    Launch::Explicit(selector),
                    std::slice::from_ref(&other),
                    SystemTime::now()
                ),
                Ok(file.clone())
            );
        }
        fs::remove_file(home.join("state_5.sqlite")).unwrap();
        assert_eq!(
            select(home, None, Launch::Explicit(ID), &[], SystemTime::now()),
            Ok(file)
        );
    }

    #[test]
    fn all_projects_picker_requires_an_open_rollout_for_the_visible_project() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let a = add(home, ID, "first", 1);
        let b = add(home, SECOND, "second", 2);
        let footer = "  GPT-6.3-Astra high · /work · first  \n";
        let both = [a.clone(), b.clone()];
        assert_eq!(selected_project(home, footer, &both), Ok(a.clone()));
        assert_eq!(
            selected_project(home, "GPT-6 high · /work", &both),
            Err(AMBIGUOUS)
        );
        assert_eq!(
            selected_project(home, "GPT-6 high · /elsewhere", &both),
            Err(WAITING)
        );
        assert_eq!(selected_project(home, footer, &[]), Err(WAITING));
        assert_eq!(
            selected_project(home, "some text · /work", &[a]),
            Err(WAITING)
        );
    }

    #[test]
    fn detects_launch_syntax() {
        let args = |items: &[&'static str]| {
            Launch::from_args(&items.iter().copied().map(OsStr::new).collect::<Vec<_>>())
        };
        assert_eq!(args(&[]), Launch::New);
        assert_eq!(args(&["-C", "/work", "resume", "--all"]), Launch::Picker);
        assert_eq!(args(&["resume", "--last"]), Launch::Last);
        assert_eq!(args(&["resume", "--all", ID]), Launch::Explicit(ID));
        assert_eq!(args(&["resume", "ship"]), Launch::Explicit("ship"));
    }
}
