//! exec keeps our children, but std::process::Child cannot be rebuilt from a PID.
//! Only the private in-process handoff supplies these PIDs. Never read them from disk.
use portable_pty::{Child, ChildKiller, ExitStatus};
use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
use std::io;

#[derive(Clone, Debug)]
pub(super) struct Inherited {
    pid: Pid,
    status: Option<ExitStatus>,
}

impl Inherited {
    pub fn new(pid: u32) -> io::Result<Self> {
        let pid = Pid::from_raw(i32::try_from(pid).map_err(|_| io::ErrorKind::InvalidInput)?)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut child = Self { pid, status: None };
        child.try_wait()?; // verify this is still our child and cache any early exit
        Ok(child)
    }

    fn poll(&mut self, options: WaitOptions) -> io::Result<Option<ExitStatus>> {
        if self.status.is_none()
            && let Some((_, status)) = waitpid(Some(self.pid), options)?
        {
            self.status = Some(ExitStatus::with_exit_code(
                status.exit_status().unwrap_or(1) as u32,
            ));
        }
        Ok(self.status.clone())
    }
}

impl Child for Inherited {
    fn process_id(&self) -> Option<u32> {
        Some(self.pid.as_raw_nonzero().get() as u32)
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.poll(WaitOptions::NOHANG)
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        self.poll(WaitOptions::empty())?
            .ok_or_else(|| io::ErrorKind::WouldBlock.into())
    }
}

impl ChildKiller for Inherited {
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Hangup(self.status.is_none().then_some(self.pid)))
    }

    fn kill(&mut self) -> io::Result<()> {
        if self.try_wait()?.is_none() {
            kill_process(self.pid, Signal::HUP)?;
            for _ in 0..4 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if self.try_wait()?.is_some() {
                    return Ok(());
                }
            }
            kill_process(self.pid, Signal::KILL)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Hangup(Option<Pid>);

impl ChildKiller for Hangup {
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }

    fn kill(&mut self) -> io::Result<()> {
        if let Some(pid) = self.0 {
            kill_process(pid, Signal::HUP)?;
        }
        Ok(())
    }
}
