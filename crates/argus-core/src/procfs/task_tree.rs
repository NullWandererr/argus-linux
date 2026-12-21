//! Descendants included in one confirmed end-tree action.
use super::{open_task, signal_task};
use crate::ProcessRow;
use std::{
    collections::{HashMap, HashSet},
    io,
    sync::Arc,
};

struct Target {
    pid: u32,
    key: Arc<str>,
    parent: Option<usize>,
}

pub struct TaskTree(Vec<Target>);

impl TaskTree {
    pub fn from_snapshot(rows: &[ProcessRow], pid: u32, key: &str) -> Option<Self> {
        let root = rows
            .iter()
            .find(|row| row.pid == pid && row.instance_key.as_deref() == Some(key))?;
        let mut children = HashMap::<u32, Vec<&ProcessRow>>::new();
        for row in rows {
            children.entry(row.ppid).or_default().push(row);
        }
        let mut seen = HashSet::from([pid]);
        let mut pending = vec![(root, None)];
        let mut targets = Vec::new();
        while let Some((row, parent)) = pending.pop() {
            let Some(key) = &row.instance_key else {
                continue;
            };
            let index = targets.len();
            targets.push(Target {
                pid: row.pid,
                key: key.clone(),
                parent,
            });
            for child in children.get(&row.pid).into_iter().flatten() {
                if child.create_time >= row.create_time && seen.insert(child.pid) {
                    pending.push((child, Some(index)));
                }
            }
        }
        Some(Self(targets))
    }

    pub fn descendants(&self) -> usize {
        self.0.len() - 1
    }

    /// Pin the confirmed instances and recheck each live parent edge before
    /// signalling any member. A missing root cancels the entire operation.
    pub fn request_end(&self) -> io::Result<(usize, usize)> {
        let root = &self.0[0];
        let mut handles = vec![Some(open_task(root.pid, &root.key)?.0)];
        for target in &self.0[1..] {
            let parent = target.parent.expect("non-root target");
            let fd = handles[parent].as_ref().and_then(|_| {
                let (fd, ppid) = open_task(target.pid, &target.key).ok()?;
                (ppid == self.0[parent].pid).then_some(fd)
            });
            handles.push(fd);
        }
        let sent = handles
            .iter()
            .rev()
            .flatten()
            .filter(|fd| signal_task(fd).is_ok())
            .count();
        Ok((sent, handles.len() - sent))
    }
}
