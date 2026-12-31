//! Share overlapping reads in this session. A filesystem lease also caps work
//! across independent session hosts. No workers stay alive between bursts.
use super::{Query, Reply, read};
use anyhow::{Result, ensure};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type Receiver = Box<dyn FnOnce(Result<Reply>) + Send>;

#[derive(PartialEq)]
struct Key(PathBuf, Query);

struct Job {
    key: Arc<Key>,
    receivers: Vec<Receiver>,
    deadline: Instant,
    started: bool,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    workers: usize,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    jobs: VecDeque::new(),
    workers: 0,
});

impl Queue {
    fn push(&mut self, key: Key, receiver: Receiver) -> Result<()> {
        ensure!(
            self.jobs.iter().map(|j| j.receivers.len()).sum::<usize>() < 64,
            "source read queue full"
        );
        if let Some(job) = self.jobs.iter_mut().find(|job| *job.key == key) {
            job.receivers.push(receiver);
        } else {
            self.jobs.push_back(Job {
                key: Arc::new(key),
                receivers: vec![receiver],
                deadline: Instant::now() + Duration::from_secs(8),
                started: false,
            });
        }
        Ok(())
    }

    fn next(&mut self) -> Option<(Arc<Key>, Instant)> {
        let job = self.jobs.iter_mut().find(|job| !job.started)?;
        job.started = true;
        Some((job.key.clone(), job.deadline))
    }
}

pub(super) fn schedule(
    dir: PathBuf,
    query: Query,
    receiver: impl FnOnce(Result<Reply>) + Send + 'static,
) -> Result<()> {
    let mut queue = QUEUE.lock().unwrap();
    queue.push(Key(dir, query), Box::new(receiver))?;
    if queue.workers < crate::session::SOURCE_LIMIT.min(queue.jobs.len()) {
        match std::thread::Builder::new()
            .name("component-read".into())
            .spawn(worker)
        {
            Ok(_) => queue.workers += 1,
            Err(e) if queue.workers == 0 => {
                queue.jobs.clear();
                return Err(e.into());
            }
            Err(_) => {} // An existing worker will drain the queue.
        }
    }
    Ok(())
}

fn worker() {
    loop {
        let (key, deadline) = {
            let mut queue = QUEUE.lock().unwrap();
            let Some(job) = queue.next() else {
                queue.workers -= 1;
                return;
            };
            job
        };
        let result =
            crate::session::source_slot(deadline).and_then(|_lease| read::run(&key.0, &key.1));
        let mut job = {
            let mut queue = QUEUE.lock().unwrap();
            let index = queue
                .jobs
                .iter()
                .position(|job| Arc::ptr_eq(&job.key, &key))
                .unwrap();
            queue.jobs.remove(index).unwrap()
        };
        let last = job.receivers.pop().unwrap();
        for send in job.receivers {
            send(
                result
                    .as_ref()
                    .map(|r| Reply(r.0.clone()))
                    .map_err(|e| anyhow::anyhow!("{e}")),
            );
        }
        last(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_duplicates_share_work_and_distinct_reads_keep_fifo_order() {
        let mut q = Queue::default();
        for path in ["one", "two", "three", "two"] {
            q.push(Key(path.into(), Query::GitStatus), Box::new(|_| {}))
                .unwrap();
        }
        assert_eq!(q.next().unwrap().0.0, PathBuf::from("one"));
        q.push(Key("one".into(), Query::GitStatus), Box::new(|_| {}))
            .unwrap();
        assert_eq!(q.jobs[0].receivers.len(), 2);
        assert_eq!(q.jobs[1].receivers.len(), 2);
        assert_eq!(q.next().unwrap().0.0, PathBuf::from("two"));
        assert_eq!(q.next().unwrap().0.0, PathBuf::from("three"));
        assert!(q.next().is_none());
    }
}
