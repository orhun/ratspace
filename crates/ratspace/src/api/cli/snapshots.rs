use crate::session::{Name, snapshots};
use anyhow::Result;
use clap::Subcommand;
use serde_json::json;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(crate) enum Action {
    /// List this user's saved workflows.
    List,
    /// Save a set of panes from Space. Defaults to the active tab.
    Save {
        /// Leave blank to generate a name.
        name: Option<Name>,
        #[arg(long, value_delimiter = ',')]
        panes: Vec<String>,
    },
    /// Launch a fresh copy in a new tab.
    Restore { name: Name },
    /// Close the most recently opened group without deleting the snapshot.
    Close { name: Name },
    /// Copy an existing snapshot under a new name.
    Duplicate { name: Name, copy: Name },
    /// Import a shared JSON file without launching it.
    Import {
        file: PathBuf,
        name: Name,
        /// Allow restoring this file to connect to the hosts it names.
        #[arg(long)]
        trust_remotes: bool,
    },
    /// Write a shareable JSON file without overwriting anything.
    Export { name: Name, file: PathBuf },
    /// Delete a saved snapshot without closing any panes.
    Delete { name: Name },
}

impl Action {
    pub(super) fn manage(
        self,
        json: bool,
        session: Option<Name>,
        socket: Option<PathBuf>,
    ) -> Result<()> {
        // Use the live host for mutations so it updates snapshot frames and
        // notifications. The snapshot library also works offline.
        let host = || {
            if session.is_some() || socket.is_some() {
                super::connect(session, socket).map(Some)
            } else {
                Ok(super::discover_socket().ok())
            }
        };
        match self {
            Self::List => {
                let names = snapshots::list()?;
                if json {
                    println!("{}", serde_json::to_string(&names)?);
                } else {
                    for name in names {
                        println!("{name}");
                    }
                }
                return Ok(());
            }
            Self::Import {
                file,
                name,
                trust_remotes,
            } => {
                let mut workflow = snapshots::read(&file)?;
                // Never trust a flag supplied by someone else's JSON file.
                workflow.manual_import = !trust_remotes && workflow.remotes().next().is_some();
                snapshots::save(&name, &workflow)?;
            }
            Self::Export { name, file } => snapshots::write(&file, &snapshots::load(&name)?)?,
            Self::Duplicate { name, copy } => {
                if let Some(stream) = host()? {
                    super::request(
                        stream,
                        "snapshot.duplicate",
                        &json!({"name": name, "copy": copy}),
                    )?;
                } else {
                    snapshots::save(&copy, &snapshots::load(&name)?)?;
                }
            }
            Self::Delete { name } => {
                if let Some(stream) = host()? {
                    super::request(stream, "snapshot.delete", &json!({"name": name}))?;
                } else {
                    snapshots::remove(&name)?;
                }
            }
            Self::Restore { .. } | Self::Close { .. } | Self::Save { .. } => unreachable!(),
        }
        if json {
            println!("true");
        }
        Ok(())
    }
}
