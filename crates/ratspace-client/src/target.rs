use anyhow::{Context, Result, ensure};
use std::str::FromStr;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub session: String,
}

pub fn valid_host(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
}

impl FromStr for Target {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let (host, name) = s.split_once(':').context("expected HOST:SESSION")?;
        ensure!(
            valid_host(host),
            "invalid host. Use an SSH config alias for custom addresses"
        );
        ensure!(
            name.len() <= 32
                && name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "invalid session name"
        );
        Ok(Self {
            host: host.to_string(),
            session: name.to_string(),
        })
    }
}
