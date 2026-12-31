//! Reads follow the linked pane. Never interpret a remote path on this machine.
use super::{Input, call, component_id};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io, os::unix::ffi::OsStrExt, path::PathBuf};

/// A bounded file read. Check `truncated` before using it as a complete file.
#[derive(Debug)]
pub struct FileContents {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// A repository-relative path and its two Git porcelain status codes.
#[derive(Debug)]
pub struct Change {
    pub path: PathBuf,
    pub index: char,
    pub worktree: char,
}

#[derive(Debug)]
pub struct GitStatus {
    pub changes: Vec<Change>,
    /// Only complete records are included when the host reaches its byte limit.
    pub truncated: bool,
}

pub struct Git<'a>(pub(super) &'a Input);

#[derive(Debug)]
pub struct Directory {
    pub entries: Vec<DirectoryEntry>,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct DirectoryEntry {
    pub name: std::ffi::OsString,
    pub kind: EntryKind,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Other,
}

impl Input {
    /// Read a regular file relative to this pane's current directory.
    /// Paths containing symlinks, absolute paths and parent traversal are rejected.
    pub fn read_file(&self, path: &str) -> io::Result<FileContents> {
        self.read(json!({"op":"read-file","path":path}))
    }

    /// List one directory. Use "." for the linked pane's current directory.
    pub fn read_dir(&self, path: &str) -> io::Result<Directory> {
        let data = self.read(json!({"op":"read-dir","path":path}))?;
        let entries = data
            .bytes
            .split_inclusive(|&b| b == 0)
            .filter_map(|record| {
                let [kind, name @ .., 0] = record else {
                    return None;
                };
                if name.is_empty() || name.contains(&b'/') || matches!(name, b"." | b"..") {
                    return None;
                }
                Some(DirectoryEntry {
                    name: std::ffi::OsStr::from_bytes(name).to_owned(),
                    kind: match kind {
                        b'f' => EntryKind::File,
                        b'd' => EntryKind::Directory,
                        _ => EntryKind::Other,
                    },
                })
            })
            .collect();
        Ok(Directory {
            entries,
            truncated: data.truncated,
        })
    }

    pub fn git(&self) -> Git<'_> {
        Git(self)
    }

    fn read(&self, query: Value) -> io::Result<FileContents> {
        #[derive(Deserialize)]
        struct Answer {
            bytes: String,
            truncated: bool,
        }
        let answer: Answer = serde_json::from_value(call(
            "component.source",
            &json!({
                "id": component_id()?, "source": self.id, "query": query
            }),
        )?)?;
        Ok(FileContents {
            bytes: STANDARD.decode(answer.bytes).map_err(io::Error::other)?,
            truncated: answer.truncated,
        })
    }
}

impl Git<'_> {
    /// Inspect tracked and untracked paths. Renames appear as deletion and addition.
    pub fn status(&self) -> io::Result<GitStatus> {
        let data = self.0.read(json!({"op":"git-status"}))?;
        Ok(status(&data.bytes, data.truncated))
    }
}

fn status(bytes: &[u8], truncated: bool) -> GitStatus {
    let changes = bytes
        .split_inclusive(|&b| b == 0)
        .filter_map(|entry| {
            let [index, worktree, b' ', path @ .., 0] = entry else {
                return None;
            };
            let path = PathBuf::from(std::ffi::OsStr::from_bytes(path));
            if path.as_os_str().is_empty()
                || !path
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                return None;
            }
            Some(Change {
                path,
                index: char::from(*index),
                worktree: char::from(*worktree),
            })
        })
        .collect();
    GitStatus { changes, truncated }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_complete_git_records_and_non_utf8_names() {
        let s = status(b" M file with space\0?? \xff\0?? ../escape\0?? cut", true);
        assert!(s.truncated);
        assert_eq!(s.changes.len(), 2);
        assert_eq!(s.changes[0].worktree, 'M');
        assert_eq!(s.changes[1].path.as_os_str().as_bytes(), &[255]);
    }
}
