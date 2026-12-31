//! org.freedesktop.impl.portal.FileChooser backed by Ratspace's Explorer dialog pane.
use super::{
    Event, PortalRequest, RESPONSE_CANCELLED, RESPONSE_OK, RESPONSE_OTHER, RequestTracker, file_uri,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};
use zbus::{
    fdo,
    zvariant::{OwnedObjectPath, OwnedValue, Structure, Value},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ChooserKind {
    Open,
    OpenDirectory,
    Save,
    SaveFiles,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileFilter {
    pub name: String,
    /// `(0, glob)` or `(1, mime)` pairs per org.freedesktop.portal.FileChooser.
    pub rules: Vec<(u32, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileChooserRequest {
    pub kind: ChooserKind,
    pub title: String,
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub current_folder: Option<PathBuf>,
    pub current_name: Option<String>,
    pub save_files: Vec<String>,
    pub filters: Vec<FileFilter>,
    pub current_filter: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileChooserResponse {
    pub paths: Vec<PathBuf>,
    pub filter: Option<usize>,
}

pub(crate) enum FileChooserReply {
    Selected {
        paths: Vec<PathBuf>,
        filter: Option<FileFilter>,
    },
    Cancelled,
    Failed,
}

pub(super) struct FileChooser {
    tracker: RequestTracker,
}

impl FileChooser {
    pub(super) fn new(tracker: RequestTracker) -> Self {
        Self { tracker }
    }

    async fn run(
        &self,
        handle: OwnedObjectPath,
        parent_window: &str,
        request: FileChooserRequest,
        server: &zbus::ObjectServer,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let Some((id, cancelled)) = self.tracker.register(server, &handle).await else {
            return Ok((RESPONSE_OTHER, HashMap::new()));
        };
        let (tx, rx) = async_channel::bounded(1);
        if !self.tracker.send(Event::FileChooser {
            id,
            parent_window: parent_window.to_owned(),
            request,
            cancelled,
            reply: tx,
        }) {
            let _ = server.remove::<PortalRequest, _>(&handle).await;
            return Ok((RESPONSE_OTHER, HashMap::new()));
        }
        let reply = rx.recv().await;
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        match reply {
            Ok(FileChooserReply::Selected { paths, filter }) => {
                let uris: Vec<String> = paths
                    .iter()
                    .filter(|p| p.is_absolute())
                    .map(|p| file_uri(p))
                    .collect();
                if uris.is_empty() {
                    return Ok((RESPONSE_CANCELLED, HashMap::new()));
                }
                let mut results = HashMap::new();
                let Ok(uri_val) = Value::from(uris).try_to_owned() else {
                    return Ok((RESPONSE_OTHER, HashMap::new()));
                };
                results.insert("uris".into(), uri_val);
                if let Some(filter) = filter
                    && let Ok(val) = filter_value(filter)
                {
                    results.insert("current_filter".into(), val);
                }
                Ok((RESPONSE_OK, results))
            }
            Ok(FileChooserReply::Cancelled) | Err(_) => Ok((RESPONSE_CANCELLED, HashMap::new())),
            Ok(FileChooserReply::Failed) => Ok((RESPONSE_OTHER, HashMap::new())),
        }
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let request = parse_open_options(title, &options);
        self.run(handle, parent_window, request, server).await
    }

    async fn save_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let request = parse_save_options(title, &options);
        self.run(handle, parent_window, request, server).await
    }

    async fn save_files(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let Some(request) = parse_save_files_options(title, &options) else {
            return Ok((RESPONSE_OTHER, HashMap::new()));
        };
        self.run(handle, parent_window, request, server).await
    }
}

fn filter_value(filter: FileFilter) -> zbus::zvariant::Result<OwnedValue> {
    Value::Structure(Structure::from((filter.name, filter.rules))).try_to_owned()
}

fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn option_bool(options: &HashMap<String, OwnedValue>, key: &str) -> bool {
    options
        .get(key)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

fn option_string(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let s = String::try_from(options.get(key)?.try_clone().ok()?).ok()?;
    (!s.is_empty()).then_some(s)
}

fn decode_c_path(bytes: &[u8]) -> Option<PathBuf> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let slice = &bytes[..end];
    if slice.is_empty() {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(slice)))
}

fn option_path(options: &HashMap<String, OwnedValue>, key: &str) -> Option<PathBuf> {
    let bytes = Vec::<u8>::try_from(options.get(key)?.try_clone().ok()?).ok()?;
    decode_c_path(&bytes)
}

fn parse_filter_tuple(val: OwnedValue) -> Option<FileFilter> {
    let (name, rules): (String, Vec<(u32, String)>) = val.try_into().ok()?;
    Some(FileFilter { name, rules })
}

fn parse_filters(options: &HashMap<String, OwnedValue>) -> (Vec<FileFilter>, Option<usize>) {
    let mut filters: Vec<FileFilter> = options
        .get("filters")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<(String, Vec<(u32, String)>)>::try_from(v).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|(name, rules)| FileFilter { name, rules })
        .collect();
    let current = options
        .get("current_filter")
        .and_then(|v| v.try_clone().ok())
        .and_then(parse_filter_tuple);
    let current_index = match current {
        Some(wanted) => {
            if let Some(idx) = filters.iter().position(|f| f == &wanted) {
                Some(idx)
            } else if filters.is_empty() {
                filters.push(wanted);
                Some(0)
            } else {
                Some(0)
            }
        }
        None => (!filters.is_empty()).then_some(0),
    };
    (filters, current_index)
}

fn sanitize_filename(path: &Path) -> Option<String> {
    let mut components = path.components();
    let Component::Normal(name) = components.next()? else {
        return None;
    };
    if components.next().is_some() {
        return None;
    }
    let name = name.to_str()?;
    (path.as_os_str() == name && !name.contains('\0')).then(|| name.to_owned())
}

fn parse_open_options(title: &str, options: &HashMap<String, OwnedValue>) -> FileChooserRequest {
    let directory = option_bool(options, "directory");
    let multiple = option_bool(options, "multiple");
    let accept_label = option_string(options, "accept_label").map(|s| strip_mnemonic(&s));
    let current_folder = option_path(options, "current_folder");
    let (filters, current_filter) = parse_filters(options);
    FileChooserRequest {
        kind: if directory {
            ChooserKind::OpenDirectory
        } else {
            ChooserKind::Open
        },
        title: if title.is_empty() {
            if directory {
                "Select Folder".into()
            } else {
                "Open File".into()
            }
        } else {
            title.to_owned()
        },
        accept_label,
        multiple,
        current_folder,
        current_name: None,
        save_files: Vec::new(),
        filters,
        current_filter,
    }
}

fn parse_save_options(title: &str, options: &HashMap<String, OwnedValue>) -> FileChooserRequest {
    let accept_label = option_string(options, "accept_label").map(|s| strip_mnemonic(&s));
    let mut current_folder = option_path(options, "current_folder");
    let mut current_name =
        option_string(options, "current_name").and_then(|name| sanitize_filename(Path::new(&name)));
    if let Some(file) = option_path(options, "current_file") {
        if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
            current_folder = Some(parent.to_owned());
        }
        if current_name.is_none()
            && let Some(name) = file.file_name().and_then(OsStr::to_str)
        {
            current_name = Some(name.to_owned());
        }
    }
    let (filters, current_filter) = parse_filters(options);
    FileChooserRequest {
        kind: ChooserKind::Save,
        title: if title.is_empty() {
            "Save File".into()
        } else {
            title.to_owned()
        },
        accept_label,
        multiple: false,
        current_folder,
        current_name,
        save_files: Vec::new(),
        filters,
        current_filter,
    }
}

fn parse_save_files_options(
    title: &str,
    options: &HashMap<String, OwnedValue>,
) -> Option<FileChooserRequest> {
    let accept_label = option_string(options, "accept_label").map(|s| strip_mnemonic(&s));
    let current_folder = option_path(options, "current_folder");
    // The response must have exactly one URI per input, in the same order.
    // Reject a malformed batch before opening a dialog instead of dropping entries.
    let files = Vec::<Vec<u8>>::try_from(options.get("files")?.try_clone().ok()?).ok()?;
    if files.is_empty() {
        return None;
    }
    let save_files = files
        .iter()
        .map(|raw| {
            let name = raw.strip_suffix(&[0])?;
            sanitize_filename(Path::new(OsStr::from_bytes(name)))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(FileChooserRequest {
        kind: ChooserKind::SaveFiles,
        title: if title.is_empty() {
            "Save Files".into()
        } else {
            title.to_owned()
        },
        accept_label,
        multiple: false,
        current_folder,
        current_name: None,
        save_files,
        filters: Vec::new(),
        current_filter: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_save_and_save_files_options_safely() {
        assert_eq!(strip_mnemonic("_Open"), "Open");
        assert_eq!(strip_mnemonic("Save__As _Now"), "Save_As Now");

        let filters = Value::from(vec![
            ("Images".to_owned(), vec![(0u32, "*.png".to_owned())]),
            ("Text".to_owned(), vec![(1u32, "text/plain".to_owned())]),
        ])
        .try_to_owned()
        .unwrap();
        let current = Value::Structure(Structure::from((
            "Text".to_owned(),
            vec![(1u32, "text/plain".to_owned())],
        )))
        .try_to_owned()
        .unwrap();
        let options = HashMap::from([
            ("multiple".into(), OwnedValue::from(true)),
            ("directory".into(), OwnedValue::from(false)),
            (
                "accept_label".into(),
                Value::from("_Choose").try_to_owned().unwrap(),
            ),
            (
                "current_folder".into(),
                Value::from(b"/tmp/work\0".to_vec()).try_to_owned().unwrap(),
            ),
            ("filters".into(), filters),
            ("current_filter".into(), current),
        ]);
        let open = parse_open_options("Pick", &options);
        assert_eq!(open.kind, ChooserKind::Open);
        assert!(open.multiple);
        assert_eq!(open.accept_label.as_deref(), Some("Choose"));
        assert_eq!(open.current_folder, Some(PathBuf::from("/tmp/work")));
        assert_eq!(open.filters.len(), 2);
        assert_eq!(open.current_filter, Some(1));

        let save_opts = HashMap::from([(
            "current_file".into(),
            Value::from(b"/tmp/dir/report.txt\0".to_vec())
                .try_to_owned()
                .unwrap(),
        )]);
        let save = parse_save_options("", &save_opts);
        assert_eq!(save.kind, ChooserKind::Save);
        assert_eq!(save.title, "Save File");
        assert_eq!(save.current_folder, Some(PathBuf::from("/tmp/dir")));
        assert_eq!(save.current_name.as_deref(), Some("report.txt"));

        let save_files_opts = HashMap::from([(
            "files".into(),
            Value::from(vec![
                b"ok.txt\0".to_vec(),
                b"../escape.txt\0".to_vec(),
                b"sub/bad.txt\0".to_vec(),
                b"good.png\0".to_vec(),
            ])
            .try_to_owned()
            .unwrap(),
        )]);
        assert!(parse_save_files_options("Batch", &save_files_opts).is_none());
        for files in [
            vec![],
            vec![b"../escape\0".to_vec()],
            vec![b"/absolute\0".to_vec()],
            vec![b"bad\0suffix\0".to_vec()],
            vec![b"dir/\0".to_vec()],
            vec![b"\0".to_vec()],
        ] {
            let opts =
                HashMap::from([("files".into(), Value::from(files).try_to_owned().unwrap())]);
            assert!(parse_save_files_options("Batch", &opts).is_none());
        }

        let roundtrip = filter_value(open.filters[0].clone()).unwrap();
        assert_eq!(parse_filter_tuple(roundtrip), Some(open.filters[0].clone()));
    }
}
