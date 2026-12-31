//! The bundled panel is the only publisher. Its stdout is a private pipe,
//! independent of the public workspace API and third-party layer surfaces.
use super::State;
use anyhow::{Result, anyhow};
use smithay::reexports::calloop::{LoopHandle, RegistrationToken, channel};
use spacebar::Widget;
use std::{
    io::{BufRead, BufReader, Read},
    process::ChildStdout,
};

pub(super) struct Feed {
    handle: LoopHandle<'static, State>,
    token: RegistrationToken,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.handle.remove(self.token);
    }
}

impl Feed {
    pub(super) fn listen(handle: &LoopHandle<'static, State>, pipe: ChildStdout) -> Result<Self> {
        let (tx, rx) = channel::sync_channel(4);
        std::thread::Builder::new()
            .name("spacebar-outputs".into())
            .spawn(move || {
                let mut reader = BufReader::new(pipe);
                let mut line = Vec::new();
                while let Ok(n) = reader
                    .by_ref()
                    .take(4 * 1024 * 1024)
                    .read_until(b'\n', &mut line)
                {
                    if n == 0 || line.last() != Some(&b'\n') {
                        break;
                    }
                    if let Ok(items) = serde_json::from_slice::<Vec<Widget>>(&line)
                        && tx.send(items).is_err()
                    {
                        break;
                    }
                    line.clear();
                }
            })?;
        let token = handle
            .insert_source(rx, |event, _, state| match event {
                channel::Event::Msg(items) => state.update_widgets(items),
                channel::Event::Closed => state.update_widgets(vec![]),
            })
            .map_err(|e| anyhow!("watch spacebar outputs: {e:?}"))?;
        Ok(Self {
            handle: handle.clone(),
            token,
        })
    }
}
