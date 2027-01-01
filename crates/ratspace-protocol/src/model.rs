//! IDs for panes are scoped to a host and a live session. Reconnects must
//! check generation before reusing IDs, even when the session name matches.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub host: String,
    pub generation: String,
    pub session: String,
    pub tabs: Vec<Tab>,
    pub panes: Vec<Pane>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    pub number: String,
    pub layout: String,
    pub panes: Vec<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: u64,
    pub title: String,
    pub component: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact: Option<String>,
    pub graphical: bool,
    pub sources: Vec<u64>,
    #[serde(default)]
    pub destination: Option<u64>,
    #[serde(default)]
    pub pane_scoped: bool,
    pub area: Area,
    pub space: Option<Area>,
    pub floating: bool,
    pub statuses: String,
    #[serde(default)]
    pub ports: String,
    #[serde(default)]
    pub approval: Option<(u64, String)>,
}

/// Requests operate on a host pane identified by the packet header.
/// Arbitrary executables and filesystem paths never cross this interface.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ComponentRequest {
    Open {
        token: u64,
        name: String,
    },
    Link {
        source: u64,
        connect: bool,
    },
    /// A zero packet pane selects the tab's active pane or the session default.
    Spawn {
        token: u64,
        tab: Option<String>,
        /// Requires SPAWN_HOME. Only the host resolves its home directory.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        home: bool,
    },
    /// Run argv directly in a fresh PTY. Never interpolate shell source.
    Program {
        token: u64,
        tab: Option<String>,
        argv: Vec<String>,
    },
    /// The host resolves the selection. The viewer cannot supply a path.
    SpawnExplorer {
        token: u64,
        tab: String,
    },
}

impl ComponentRequest {
    pub fn supported_by(&self, caps: u32) -> bool {
        let mut required = crate::COMPONENTS | crate::INPUT;
        if let Self::Spawn { home, .. } = self {
            required |= crate::SPAWN;
            if *home {
                required |= crate::SPAWN_HOME;
            }
        }
        if matches!(self, Self::Program { .. }) {
            required |= crate::SPAWN | crate::SPAWN_PROGRAM;
        }
        if matches!(self, Self::SpawnExplorer { .. }) {
            required |= crate::SPAWN | crate::SPAWN_EXPLORER;
        }
        caps & required == required
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ComponentReply {
    pub token: u64,
    pub result: Result<OpenedComponent, String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct OpenedComponent {
    pub id: u64,
    pub reloaded: bool,
}

#[test]
fn home_spawn_requires_host_support_and_existing_spawn_permissions() {
    use crate::{CAPABILITIES, COMPONENTS, INPUT, SPAWN, SPAWN_HOME};
    let spawn = |home| ComponentRequest::Spawn {
        token: 1,
        tab: Some("tab-1".into()),
        home,
    };
    assert!(spawn(false).supported_by(CAPABILITIES & !SPAWN_HOME));
    assert!(spawn(true).supported_by(CAPABILITIES));
    for required in [COMPONENTS, INPUT, SPAWN, SPAWN_HOME] {
        assert!(!spawn(true).supported_by(CAPABILITIES & !required));
    }
}

#[test]
fn explorer_spawn_requires_host_support_and_existing_spawn_permissions() {
    use crate::{CAPABILITIES, COMPONENTS, INPUT, SPAWN, SPAWN_EXPLORER};
    let request = ComponentRequest::SpawnExplorer {
        token: 1,
        tab: "tab-1".into(),
    };
    assert!(request.supported_by(CAPABILITIES));
    for required in [COMPONENTS, INPUT, SPAWN, SPAWN_EXPLORER] {
        assert!(!request.supported_by(CAPABILITIES & !required));
    }
}
