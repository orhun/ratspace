//! The SSH child only issues the invitation. Redeem it over the local P2P
//! control socket, without exposing it through the clipboard, argv or UI.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn pair_ssh(host: &str) -> Result<Value> {
    ensure!(
        host != "local" && !crate::p2p::paired(host)?,
        "Select an unpaired SSH host"
    );
    let mut command = ratspace_client::pairing_command(host)?;
    let ticket = invitation(&mut command, Duration::from_secs(30))?;
    Ok(crate::p2p::call(json!({"cmd":"join","ticket":ticket}))?.0)
}

fn invitation(command: &mut Command, timeout: Duration) -> Result<String> {
    const LIMIT: u64 = 16_384;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Start OpenSSH")?;
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = tx.send(out.take(LIMIT + 1).read_to_end(&mut bytes).map(|_| bytes));
    });
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<_> {
        let bytes = rx
            .recv_timeout(timeout)
            .context("SSH pairing timed out")??;
        ensure!(
            bytes.len() as u64 <= LIMIT,
            "Unexpected SSH pairing response"
        );
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            ensure!(Instant::now() < deadline, "SSH pairing timed out");
            std::thread::sleep(Duration::from_millis(20));
        };
        match status.code() {
            Some(0) => {}
            Some(127) => bail!("Install Ratspace on the SSH host first"),
            Some(255) => bail!("Verify the host key and sign in with SSH first"),
            _ => bail!("Check that the SSH host has Ratspace with P2P enabled"),
        }
        let reply: Value = serde_json::from_slice(&bytes)
            .ok()
            .context("Invalid SSH pairing response")?;
        let ticket = reply["invitation"]
            .as_str()
            .filter(|s| {
                s.strip_prefix("rs1-").is_some_and(|t| {
                    !t.is_empty()
                        && t.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                })
            })
            .context("Invalid SSH pairing response")?;
        Ok(ticket.to_owned())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_successful_bounded_reply_can_be_redeemed() {
        let run = |script: &str| {
            invitation(
                Command::new("sh").args(["-c", script]),
                Duration::from_secs(2),
            )
        };
        assert_eq!(
            run(r#"echo '{"invitation":"rs1-abc_DEF-123"}'"#).unwrap(),
            "rs1-abc_DEF-123"
        );
        for bad in [
            r#"echo '{"invitation":"rs1-secret"}';exit 1"#,
            "echo rs1-secret",
            "head -c 17000 /dev/zero",
            r#"echo '{"invitation":"rs1-"}'"#,
        ] {
            assert!(!run(bad).unwrap_err().to_string().contains("secret"));
        }
    }
    #[test]
    fn timeout_reaps_the_ssh_child() {
        assert!(
            invitation(
                Command::new("sh").args(["-c", "exec sleep 3"]),
                Duration::from_millis(40)
            )
            .is_err()
        );
    }
}
