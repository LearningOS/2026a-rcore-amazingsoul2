//! Resource snapshots for detecting cycles among blocked threads.

use crate::task::{current_task, TaskControlBlock};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    vec::Vec,
};

pub(crate) fn task_key(task: &Arc<TaskControlBlock>) -> usize {
    Arc::as_ptr(task) as usize
}

pub(crate) fn current_key() -> usize {
    task_key(&current_task().unwrap())
}

/// Current state of one mutex or semaphore.
#[derive(Default)]
pub struct ResourceSnapshot {
    pub(crate) available: usize,
    pub(crate) owned: BTreeMap<usize, usize>,
    pub(crate) waiting: Vec<usize>,
}

pub(crate) fn would_deadlock(
    mut resources: Vec<ResourceSnapshot>,
    id: usize,
    requester: usize,
) -> bool {
    if resources[id].available > 0 {
        return false;
    }
    resources[id].waiting.push(requester);
    let mut unfinished = BTreeSet::new();
    for resource in &resources {
        unfinished.extend(resource.owned.keys().copied());
        unfinished.extend(resource.waiting.iter().copied());
    }
    loop {
        let runnable = unfinished.iter().copied().find(|task| {
            resources
                .iter()
                .all(|res| res.available > 0 || !res.waiting.contains(task))
        });
        let Some(task) = runnable else { break };
        unfinished.remove(&task);
        for resource in &mut resources {
            resource.available += resource.owned.get(&task).copied().unwrap_or(0);
        }
    }
    unfinished.contains(&requester)
}
