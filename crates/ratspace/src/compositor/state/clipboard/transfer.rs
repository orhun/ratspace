//! Run clipboard I/O off the compositor thread. A client can take time to
//! respond and may itself need the Wayland event loop to make progress.
use super::{Message, PaneId, SharedHistory};
use copypasta::ClipboardProvider;
use smithay::reexports::{
    calloop::channel,
    rustix::{
        event::{PollFd, PollFlags, poll},
        fs::{OFlags, fcntl_getfl, fcntl_setfl},
    },
};
use std::{
    borrow::Cow,
    fs::File,
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(2);

pub(super) enum Input {
    Host,
    Client(UnixStream),
    Text(Arc<str>),
    Bytes(Arc<[u8]>),
}

pub(super) enum Destination {
    Host,
    Client(OwnedFd),
    Terminal(PaneId, u64),
    PasteClient(OwnedFd),
    Paste(PaneId, u64),
    Image(PaneId, u64),
    Capture { export: bool, share: Option<u64> },
}

enum Job {
    Install(Box<dyn ClipboardProvider>),
    Transfer(Input, Destination),
}

pub(super) struct Worker {
    sender: channel::Sender<Message>,
    jobs: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn new(
        sender: channel::Sender<Message>,
        history: Option<SharedHistory>,
    ) -> io::Result<Self> {
        let (jobs, receiver) = mpsc::sync_channel(16);
        let messages = sender.clone();
        let thread = thread::Builder::new()
            .name("ratspace-clipboard".into())
            .spawn(move || {
                let mut host: Option<Box<dyn ClipboardProvider>> = None;
                for job in receiver {
                    let (input, destination) = match job {
                        Job::Install(provider) => {
                            host = Some(provider);
                            continue;
                        }
                        Job::Transfer(input, destination) => (input, destination),
                    };
                    if let Destination::PasteClient(fd) = destination {
                        // Only the explicit paste shortcut can ask the outer desktop for an image.
                        // Ordinary clipboard reads and sharing remain text only.
                        let text = host.as_mut().and_then(|host| host.get_contents().ok());
                        if let Some(text) = text.filter(|t| !t.is_empty()) {
                            if text.len() <= MAX_BYTES {
                                let _ = write_client(fd, text.as_bytes());
                            }
                        } else if let Ok(png) = desktop_png() {
                            let _ = write_client(fd, &png);
                        }
                        continue;
                    }
                    if let Destination::Paste(id, generation) | Destination::Image(id, generation) =
                        destination
                    {
                        if let Input::Client(reader) = input {
                            let _ = messages.send(read_paste(
                                reader,
                                id,
                                generation,
                                matches!(destination, Destination::Paste(..)),
                            ));
                        }
                        continue;
                    }
                    let text = match input {
                        Input::Host => host
                            .as_mut()
                            .and_then(|host| host.get_contents().ok())
                            .map(Cow::Owned),
                        Input::Client(reader) if matches!(destination, Destination::Host) => {
                            // Only the focused viewer bridge accepts mixed text/PNG writes.
                            let Ok(data) = read_bytes(reader, 64 * 1024 * 1024) else {
                                continue;
                            };
                            if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                                desktop_copy_png(&data);
                                continue;
                            }
                            String::from_utf8(data).ok().map(Cow::Owned)
                        }
                        Input::Client(reader) => read_client(reader).ok().map(Cow::Owned),
                        Input::Bytes(bytes) => {
                            if let Destination::Client(fd) = destination {
                                let _ = write_client(fd, &bytes);
                            } else if matches!(destination, Destination::Host) {
                                desktop_copy_png(&bytes);
                            }
                            continue;
                        }
                        Input::Text(ref text) => {
                            if let Destination::Client(fd) = destination {
                                let _ = write_client(fd, text.as_bytes());
                                continue;
                            }
                            Some(Cow::Borrowed(text.as_ref()))
                        }
                    };
                    let Some(text) = text.filter(|text| text.len() <= MAX_BYTES) else {
                        continue;
                    };
                    match destination {
                        Destination::Image(..)
                        | Destination::Paste(..)
                        | Destination::PasteClient(_) => unreachable!(),
                        Destination::Host => {
                            if let Some(host) = host.as_mut() {
                                let _ = host.set_contents(text.into_owned());
                            }
                        }
                        Destination::Capture { export, share } => {
                            if let Some(generation) = share {
                                let _ = messages
                                    .send(Message::Share(generation, Arc::from(text.as_ref())));
                            }
                            if let Some(host) = host.as_mut().filter(|_| export) {
                                let _ = host.set_contents(text.to_string());
                            }
                            if let Some(history) = &history
                                && let Err(error) = history.lock().unwrap().record(&text)
                            {
                                eprintln!("ratspace: cannot save clipboard history: {error}");
                                let _ = messages.send(Message::NotSaved(error.to_string()));
                            }
                        }
                        Destination::Terminal(id, generation) => {
                            let _ =
                                messages.send(Message::Paste(id, generation, text.into_owned()));
                        }
                        Destination::Client(fd) => {
                            let _ = write_client(fd, text.as_bytes());
                        }
                    }
                }
            })?;
        Ok(Self {
            sender,
            jobs: Some(jobs),
            thread: Some(thread),
        })
    }

    pub(super) fn install(&self, provider: Box<dyn ClipboardProvider>) {
        let _ = self.jobs.as_ref().unwrap().try_send(Job::Install(provider));
    }

    pub(super) fn transfer(&self, input: Input, destination: Destination) {
        let jobs = self.jobs.as_ref().unwrap();
        let is_copy = matches!(destination, Destination::Capture { .. });
        if let Err(error) = jobs.try_send(Job::Transfer(input, destination)) {
            eprintln!("ratspace: clipboard copy or paste was dropped: {error}");
            if is_copy {
                let reason = "Too many copies and pastes at once";
                let _ = self.sender.send(Message::NotSaved(reason.into()));
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_paste(reader: UnixStream, id: PaneId, generation: u64, from_viewer: bool) -> Message {
    // Native selections have an image MIME type. A nested viewer returns a
    // PNG or plain UTF-8. A PNG signature can never prefix valid UTF-8.
    match read_bytes(reader, 16 * 1024 * 1024) {
        Ok(data) if from_viewer && !data.starts_with(b"\x89PNG\r\n\x1a\n") => {
            if data.len() > MAX_BYTES {
                return Message::Image(
                    id,
                    generation,
                    Err(io::Error::from(io::ErrorKind::FileTooLarge).into()),
                );
            }
            Message::Paste(id, generation, String::from_utf8(data).unwrap_or_default())
        }
        Ok(data) => Message::Image(id, generation, Ok(data.into())),
        Err(error) => Message::Image(id, generation, Err(error.into())),
    }
}

// Like desktop_png, this runs on the clipboard worker of the nested window,
// never on a remote peer or directly on the TTY.
fn desktop_copy_png(bytes: &[u8]) {
    use std::process::{Command, Stdio};
    let mut command = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let mut cmd = Command::new("wl-copy");
        cmd.args(["--type", "image/png"]);
        cmd
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard", "-t", "image/png", "-i"]);
        cmd
    };
    let Ok((reader, writer)) = UnixStream::pair() else {
        return;
    };
    let Ok(mut child) = command
        .stdin(OwnedFd::from(reader))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    drop(command);
    if write_client(writer.into(), bytes).is_err() {
        let _ = child.kill();
    }
    let deadline = Instant::now() + TIMEOUT;
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

// copypasta only exposes text. Ask the outer display for PNG data on demand,
// never at startup or while updating another client's clipboard selection.
fn desktop_png() -> io::Result<Vec<u8>> {
    use std::process::{Command, Stdio};
    let (reader, writer) = UnixStream::pair()?;
    let mut command = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let mut cmd = Command::new("wl-paste");
        cmd.args(["--no-newline", "--type", "image/png"]);
        cmd
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard", "-t", "image/png", "-o"]);
        cmd
    };
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(OwnedFd::from(writer))
        .spawn()?;
    drop(command);
    let bytes = read_bytes(reader, 16 * 1024 * 1024);
    let _ = child.kill();
    let _ = child.wait();
    bytes.and_then(|data| {
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            Ok(data)
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    })
}

pub(super) fn read_client(reader: UnixStream) -> io::Result<String> {
    String::from_utf8(read_bytes(reader, MAX_BYTES)?).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn read_bytes(mut reader: UnixStream, limit: usize) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + TIMEOUT;
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        reader.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    Ok(bytes)
}

pub(super) fn write_client(fd: OwnedFd, mut data: &[u8]) -> io::Result<()> {
    fcntl_setfl(&fd, fcntl_getfl(&fd)? | OFlags::NONBLOCK)?;
    let mut file = File::from(fd);
    let deadline = Instant::now() + TIMEOUT;
    while !data.is_empty() {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match file.write(data) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let timeout = deadline
                    .saturating_duration_since(Instant::now())
                    .try_into()
                    .unwrap();
                poll(&mut [PollFd::new(&file, PollFlags::OUT)], Some(&timeout))?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::History;
    use super::*;
    use std::{error::Error, sync::Mutex};

    struct FakeHost(mpsc::Sender<String>);

    impl ClipboardProvider for FakeHost {
        fn get_contents(&mut self) -> Result<String, Box<dyn Error + Send + Sync>> {
            Ok(String::new())
        }

        fn set_contents(&mut self, text: String) -> Result<(), Box<dyn Error + Send + Sync>> {
            Ok(self.0.send(text)?)
        }
    }

    #[test]
    fn capture_records_every_text_but_exports_only_when_asked() {
        let root = tempfile::tempdir().unwrap();
        let history = History::open(Some(&root.path().join("clipboard.db")), 100).unwrap();
        let history = Arc::new(Mutex::new(history));
        let (sender, messages) = channel::channel();
        let (host, exported) = mpsc::channel();
        let worker = Worker::new(sender, Some(history.clone())).unwrap();
        worker.install(Box::new(FakeHost(host)));
        for (text, export) in [("private", false), ("shared", true)] {
            let (reader, writer) = UnixStream::pair().unwrap();
            write_client(writer.into(), text.as_bytes()).unwrap();
            worker.transfer(
                Input::Client(reader),
                Destination::Capture {
                    export,
                    share: export.then_some(42),
                },
            );
        }
        worker.transfer(
            Input::Text("terminal".into()),
            Destination::Capture {
                export: true,
                share: None,
            },
        );
        drop(worker);
        assert!(matches!(messages.try_recv(), Ok(Message::Share(42, text)) if &*text == "shared"));
        assert!(messages.try_recv().is_err());
        let recorded = history.lock().unwrap().list().unwrap();
        let recorded: Vec<_> = recorded.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(recorded, ["terminal", "shared", "private"]);
        assert_eq!(exported.iter().collect::<Vec<_>>(), ["shared", "terminal"]);
    }

    #[test]
    fn client_transfer_preserves_unicode_across_chunks() {
        let text = "a鼠🌌".repeat(100_000);
        let source = text.clone();
        let (reader, writer) = UnixStream::pair().unwrap();
        let send = thread::spawn(move || write_client(writer.into(), source.as_bytes()));
        assert_eq!(read_client(reader).unwrap(), text);
        send.join().unwrap().unwrap();
    }
}
