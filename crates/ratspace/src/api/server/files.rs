//! Explicit file copies, independent of automatic clipboard text sharing.
mod wire;
use super::{Dispatch, Paste, Slot};
use crate::multiplexer::PaneId;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use smithay::reexports::calloop::channel::Sender;
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::AtomicUsize,
        mpsc::{self, SyncSender},
    },
    time::Duration,
};
pub(crate) use wire::serve;

static COPIES: AtomicUsize = AtomicUsize::new(0);

fn slot() -> Result<Slot> {
    Slot::acquire(&COPIES, 4).context("Too many active file transfers")
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum Selection {
    Relative(String),
    Explorer { row: u16 },
}

pub(crate) struct Request {
    pub pane: u64,
    pub generation: Option<String>,
    pub selection: Option<Selection>,
}

pub(crate) struct Host {
    pub key: String,
    pub generation: String,
    pub pane: u64,
    pub paired: bool,
    pub explorer: bool,
}

pub(crate) enum Target {
    Remote(Host),
    Local {
        id: PaneId,
        source: Option<PathBuf>,
        explorer: bool,
        app: Option<u64>,
    },
}

pub(crate) enum Event {
    Finished(PaneId, Result<PathBuf>),
    Resolve(Request, SyncSender<Result<Target>>),
    Deliver(
        PaneId,
        Option<u64>,
        String,
        Option<Paste>,
        SyncSender<Result<()>>,
    ),
}

fn ask<T>(tx: &Sender<Dispatch>, action: impl FnOnce(SyncSender<Result<T>>) -> Event) -> Result<T> {
    let (answer, rx) = mpsc::sync_channel(1);
    tx.send(Dispatch::Files(action(answer)))
        .map_err(|_| anyhow::anyhow!("workspace unavailable"))?;
    rx.recv_timeout(Duration::from_secs(5))?
}

fn filename(path: &Path) -> Result<String> {
    Ok(path
        .file_name()
        .and_then(|n| n.to_str())
        .context("missing UTF-8 filename")?
        .to_owned())
}

fn open(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOFOLLOW).bits() as i32)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    Ok(file)
}

struct Inbox {
    expected: u64,
    file: tempfile::NamedTempFile,
    path: PathBuf,
}

impl Inbox {
    fn new(name: &str, size: u64) -> Result<Self> {
        let root = dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|p| p.join("Downloads")))
            .context("missing downloads directory")?;
        Self::in_dir(&root.join("Ratspace"), name, size)
    }

    fn in_dir(dir: &Path, name: &str, size: u64) -> Result<Self> {
        ensure!(size <= 256 * 1024 * 1024, "file exceeds 256 MiB");
        ensure!(
            !name.is_empty()
                && !name.starts_with('.')
                && name.len() <= 255
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control),
            "unsafe filename"
        );
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "invalid transfer directory"
        );
        Ok(Self {
            expected: size,
            file: tempfile::NamedTempFile::new_in(dir)?,
            path: dir.join(name),
        })
    }

    fn finish(self) -> Result<PathBuf> {
        ensure!(
            self.file.as_file().metadata()?.len() == self.expected,
            "incomplete transfer"
        );
        let mut path = self.path.clone();
        let mut file = self.file;
        let mut attempt = 0;
        loop {
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    file = e.file;
                    attempt += 1;
                    ensure!(attempt <= 16, "file already exists");
                    // Preserve the extension even for 255-byte UTF-8 names.
                    let temp = filename(file.path())?;
                    let prefix = format!("{}-{attempt}-", temp.trim_start_matches('.'));
                    let name = filename(&self.path)?;
                    let skip =
                        name.ceil_char_boundary((name.len() + prefix.len()).saturating_sub(255));
                    path.set_file_name(format!("{prefix}{}", &name[skip..]));
                }
                Err(e) => return Err(e.error.into()),
            }
        }
    }
}

fn deliver(tx: &Sender<Dispatch>, id: PaneId, app: Option<u64>, path: &Path) -> Result<()> {
    let path = path.to_str().context("non-UTF-8 path")?;
    ensure!(!path.chars().any(char::is_control), "invalid path");
    let offer = app
        .map(|_| Paste::prepare(&serde_json::json!({"path":path})))
        .transpose()?;
    ask(tx, |reply| {
        Event::Deliver(id, app, shell_words::quote(path).into_owned(), offer, reply)
    })
}

pub(crate) fn handle(req: &crate::api::Request, tx: &Sender<Dispatch>) -> Result<PathBuf> {
    let _slot = slot()?;
    let pane = req
        .numeric_id("pane")
        .map_err(|e| anyhow::anyhow!(e.message))?;
    let target = ask(tx, |reply| {
        Event::Resolve(
            Request {
                pane,
                generation: None,
                selection: None,
            },
            reply,
        )
    })?;
    let Target::Remote(host) = target else {
        anyhow::bail!("select an imported pane")
    };
    let path = req.params["path"].as_str().context("missing file path")?;
    if req.method == "workspace.receive" {
        return host.get(Selection::Relative(path.into()));
    }
    let path = Path::new(path);
    ensure!(path.is_absolute(), "use an absolute source path");
    let file = open(path)?;
    host.put(
        filename(path)?,
        file.metadata()?.len(),
        file,
        req.params["paste"] == true,
    )
}

pub(crate) enum Payload {
    Path(PathBuf),
    Explorer(Host, u16),
    Image(std::sync::Arc<[u8]>),
}

pub(crate) fn start(
    tx: Sender<Dispatch>,
    pane: PaneId,
    target: Target,
    payload: Payload,
) -> Result<()> {
    let permit = slot()?;
    std::thread::Builder::new()
        .name("file-transfer".into())
        .spawn(move || {
            let _permit = permit;
            let result = copy(&tx, target, payload);
            let _ = tx.send(Dispatch::Files(Event::Finished(pane, result)));
        })?;
    Ok(())
}

fn copy(tx: &Sender<Dispatch>, target: Target, payload: Payload) -> Result<PathBuf> {
    use std::io::Write;
    let path = match payload {
        // Remote downloads and images already land in the inbox. A local
        // Explorer drop needs its own copy, even on the same machine.
        Payload::Path(path) if matches!(target, Target::Local { explorer: true, .. }) => {
            use std::io::Read;
            let file = open(&path)?;
            let size = file.metadata()?.len();
            let mut sink = Inbox::new(&filename(&path)?, size)?;
            std::io::copy(&mut file.take(size + 1), &mut sink.file)?;
            return sink.finish();
        }
        Payload::Path(path) => path,
        Payload::Explorer(host, row) => host.get(Selection::Explorer { row }).map_err(|error| {
            // Older hosts used the same permission for gestures and arbitrary paths.
            if error.to_string() == "Enable read-file in components.remote_reads on the source host"
            {
                anyhow::anyhow!(
                    "Update Ratspace on {} to drag files without granting general file access.",
                    host.key
                )
            } else {
                anyhow::anyhow!("{}: {error}", host.key)
            }
        })?,
        Payload::Image(bytes) => {
            ensure!(
                bytes.len() <= 16 * 1024 * 1024,
                "clipboard image exceeds 16 MiB"
            );
            let name = match image::guess_format(&bytes)? {
                image::ImageFormat::Png => "clipboard.png",
                image::ImageFormat::Jpeg => "clipboard.jpg",
                image::ImageFormat::WebP => "clipboard.webp",
                _ => anyhow::bail!("unsupported clipboard image"),
            };
            let size = bytes.len() as u64;
            if let Target::Remote(host) = target {
                return host.put(name.into(), size, &bytes[..], !host.explorer);
            }
            let mut sink = Inbox::new(name, size)?;
            sink.file.write_all(&bytes)?;
            sink.finish()?
        }
    };
    match target {
        Target::Local { explorer: true, .. } => Ok(path),
        Target::Local { id, app, .. } => {
            deliver(tx, id, app, &path)?;
            Ok(path)
        }
        Target::Remote(host) => {
            let file = open(&path)?;
            host.put(
                filename(&path)?,
                file.metadata()?.len(),
                file,
                !host.explorer,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn inbox_never_overwrites_or_publishes_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let create = |name| Inbox::in_dir(dir.path(), name, 3);
        for name in ["..", "../a", "/etc/passwd", "a/b", "a\nb", ".profile", ""] {
            assert!(create(name).is_err());
        }
        assert!(create("incomplete").unwrap().finish().is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let mut first = create("photo.png").unwrap();
        first.file.write_all(b"one").unwrap();
        let a = first.finish().unwrap();
        let mut second = create("photo.png").unwrap();
        second.file.write_all(b"two").unwrap();
        let b = second.finish().unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read(a).unwrap(), b"one");
        assert_eq!(fs::read(b).unwrap(), b"two");
    }

    #[test]
    fn repeated_long_unicode_names_keep_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("{}abc.png", "🐀".repeat(62));
        assert_eq!(name.len(), 255);
        for _ in 0..3 {
            let path = Inbox::in_dir(dir.path(), &name, 0)
                .unwrap()
                .finish()
                .unwrap();
            assert_eq!(path.extension().unwrap(), "png");
            assert!(path.file_name().unwrap().to_str().unwrap().len() <= 255);
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 3);
    }
}
