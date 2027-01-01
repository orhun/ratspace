//! Only the per-user endpoint writes the trust store. Pairing never overwrites
//! a machine name with a different public key.
use anyhow::{Context, Result, ensure};
use iroh::{EndpointAddr, EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Write, os::unix::fs::DirBuilderExt, path::PathBuf};

pub(super) fn directory(runtime: bool) -> Result<PathBuf> {
    let base = if runtime {
        dirs::runtime_dir()
    } else {
        dirs::state_dir()
    }
    .context("no user runtime or state directory")?;
    let path = base.join("ratspace-p2p");
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&path)?;
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_dir()
            && meta.mode() & 0o077 == 0
            && meta.uid() == rustix::process::getuid().as_raw(),
        "unsafe P2P directory permissions"
    );
    Ok(path)
}

pub(super) fn identity() -> Result<SecretKey> {
    let root = directory(false)?;
    let path = root.join("identity");
    if path.try_exists()? {
        let bytes: [u8; 32] = fs::read(path)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid P2P identity"))?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    let mut file = tempfile::NamedTempFile::new_in(&root)?;
    file.write_all(&key.to_bytes())?;
    file.persist_noclobber(path)?;
    Ok(key)
}

use ratspace_client::peer::Device;

// Keep the legacy address format for mutual peers. Older hosts cannot
// misread a restricted record as a grant of inbound access.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Peer {
    Outbound { destination: EndpointAddr },
    Mutual(EndpointAddr),
}
impl Peer {
    pub fn inbound(&self) -> bool {
        matches!(self, Self::Mutual(_))
    }
    pub fn addr(&self) -> &EndpointAddr {
        match self {
            Self::Outbound { destination } => destination,
            Self::Mutual(a) => a,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Devices(pub BTreeMap<String, Peer>);

impl Devices {
    pub fn load() -> Result<Self> {
        let path = directory(false)?.join("devices.json");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    fn save(&self) -> Result<()> {
        let root = directory(false)?;
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        serde_json::to_writer(&mut file, self)?;
        file.persist(root.join("devices.json"))?;
        Ok(())
    }

    pub fn add(&mut self, device: Device, inbound: bool) -> Result<()> {
        ensure!(
            self.0
                .get(&device.name)
                .is_none_or(|a| a.addr().id == device.addr.id),
            "device name already in use"
        );
        let mut next = Self(self.0.clone());
        next.0.retain(|_, a| a.addr().id != device.addr.id);
        ensure!(
            self.0
                .values()
                .all(|p| p.addr().id != device.addr.id || p.inbound() == inbound),
            "revoke this device before changing its access"
        );
        next.0.insert(
            device.name,
            if inbound {
                Peer::Mutual(device.addr)
            } else {
                Peer::Outbound {
                    destination: device.addr,
                }
            },
        );
        next.save()?;
        *self = next;
        Ok(())
    }

    pub fn revoke(&mut self, name: &str) -> Result<EndpointId> {
        let mut next = Self(self.0.clone());
        let addr = next.0.remove(name).context("device not found")?;
        next.save()?;
        *self = next;
        Ok(addr.addr().id)
    }
}
