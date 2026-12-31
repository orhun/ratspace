//! Keep the user's TOML (including comments and unknown keys) separate from inherited values.
use super::super::{
    Config,
    load::{CONFIG_FILE, DEFAULT_CONFIG},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile};
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

pub(super) struct Document {
    pub path: PathBuf,
    pub draft: DocumentMut,
    pub defaults: DocumentMut,
    pub panel: DocumentMut,
    original: Option<String>,
    baseline: String,
}

pub(super) fn table<'a>(doc: &'a DocumentMut, section: &str) -> Option<&'a dyn TableLike> {
    section
        .split('.')
        .try_fold(doc.as_item(), |item, part| item.get(part))?
        .as_table_like()
}

pub(super) fn set(
    doc: &mut DocumentMut,
    section: &str,
    key: &str,
    value: Option<Value>,
) -> Result<()> {
    let mut group = doc.as_table_mut() as &mut dyn TableLike;
    for part in section.split('.') {
        if !group.contains_key(part) {
            if value.is_none() {
                return Ok(());
            }
            let mut child = Table::new();
            child.set_implicit(true);
            group.insert(part, Item::Table(child));
        }
        group = group
            .get_mut(part)
            .and_then(Item::as_table_like_mut)
            .with_context(|| format!("{section} must be a table"))?;
    }
    if let Some(mut value) = value {
        if let Some(field) = group.get_mut(key) {
            if let Some(old) = field.as_value() {
                *value.decor_mut() = old.decor().clone();
            }
            *field = Item::Value(value);
        } else {
            group.insert(key, Item::Value(value));
        }
    } else {
        group.remove(key);
    }
    Ok(())
}

impl Document {
    pub fn open() -> Result<Self> {
        let root = dirs::config_dir()
            .filter(|dir| dir.is_absolute())
            .context("no user configuration directory")?;
        let standalone = root.join("spacebar/config.toml");
        let mut doc = Self::read(
            root.join(CONFIG_FILE),
            Config::read_source(Config::search_dirs())?,
        )?;
        // Spacebar loads this layer between the bundled defaults and ratspace.toml.
        match fs::read_to_string(&standalone) {
            Ok(source) => {
                let panel = source
                    .parse::<DocumentMut>()
                    .with_context(|| format!("parse {}", standalone.display()))?;
                doc.panel["spacebar"] = panel.into_item();
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(doc)
    }

    pub(super) fn read(path: PathBuf, source: Option<(PathBuf, String)>) -> Result<Self> {
        let (origin, text) = source.unwrap_or_default();
        let mut draft = text
            .parse::<DocumentMut>()
            .with_context(|| format!("parse {}", origin.display()))?;
        let original = (origin == path).then_some(text);
        // A system configuration becomes a personal copy. Keep relative wallpaper paths working.
        if original.is_none()
            && let Some(dir) = origin.parent()
        {
            for section in ["theme", "theme.space"] {
                if let Some(image) = table(&draft, section)
                    .and_then(|t| t.get("background_image"))
                    .and_then(Item::as_str)
                    && !Path::new(image).is_absolute()
                    && !image.starts_with("~/")
                {
                    let path = dir.join(image);
                    set(
                        &mut draft,
                        section,
                        "background_image",
                        Some(Value::from(path.to_string_lossy().as_ref())),
                    )?;
                }
            }
        }
        Ok(Self {
            path,
            baseline: draft.to_string(),
            draft,
            defaults: DEFAULT_CONFIG.parse()?,
            panel: DocumentMut::new(),
            original,
        })
    }

    pub fn dirty(&self) -> bool {
        self.baseline != self.draft.to_string()
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&Item> {
        [&self.draft, &self.panel, &self.defaults]
            .into_iter()
            .find_map(|doc| table(doc, section)?.get(key))
    }

    pub fn save(&mut self) -> Result<PathBuf> {
        let text = self.draft.to_string();
        let config = Config::from_source(Some((self.path.clone(), text.clone())))?;
        crate::compositor::validate_settings(&config)?;
        let dir = self.path.parent().context("missing config directory")?;
        fs::create_dir_all(dir)?;
        let target = match self.path.canonicalize() {
            Ok(path) => path,
            Err(e) if e.kind() == ErrorKind::NotFound && !self.path.is_symlink() => {
                self.path.clone()
            }
            Err(e) => return Err(e.into()),
        };
        let mut next = NamedTempFile::new_in(target.parent().context("invalid config path")?)?;
        next.write_all(text.as_bytes())?;
        next.as_file().sync_all()?;
        let current = match fs::read_to_string(&target) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            current == self.original,
            "Config changed on disk. Reopen the editor before saving."
        );
        let backups = dir.join("backups");
        fs::create_dir_all(&backups)?;
        let stamp = chrono::Local::now()
            .format("ratspace-%Y%m%d-%H%M%S-")
            .to_string();
        let mut backup = Builder::new()
            .prefix(&stamp)
            .suffix(".toml")
            .tempfile_in(backups)?;
        let previous = current.as_deref().unwrap_or(if self.baseline.is_empty() {
            DEFAULT_CONFIG
        } else {
            &self.baseline
        });
        backup.write_all(previous.as_bytes())?;
        backup.as_file().sync_all()?;
        let (_, path) = backup.keep()?;
        if current.is_some() {
            next.persist(target)?;
        } else {
            next.persist_noclobber(target)?;
        }
        self.original = Some(text.clone());
        self.baseline = text;
        Ok(path)
    }
}
