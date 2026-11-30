//! Mutex (spin-like and blocking(sleep))

use super::{
    deadlock::{current_key, task_key},
    ResourceSnapshot, UPSafeCell,
};
use crate::task::TaskControlBlock;
use crate::task::{block_current_and_run_next, suspend_current_and_run_next};
use crate::task::{current_task, wakeup_task};
use alloc::{collections::BTreeSet, vec::Vec};
use alloc::{collections::VecDeque, sync::Arc};

/// Mutex trait
pub trait Mutex: Sync + Send {
    /// Lock the mutex
    fn lock(&self);
    /// Unlock the mutex
    fn unlock(&self);
    /// Describe active owners and waiters for deadlock detection.
    fn snapshot(&self) -> ResourceSnapshot;
}

/// Spinlock Mutex struct
pub struct MutexSpin {
    state: UPSafeCell<(Option<usize>, BTreeSet<usize>)>,
}

impl MutexSpin {
    /// Create a new spinlock mutex
    pub fn new() -> Self {
        Self {
            state: unsafe { UPSafeCell::new((None, BTreeSet::new())) },
        }
    }
}

impl Mutex for MutexSpin {
    /// Lock the spinlock mutex
    fn lock(&self) {
        trace!("kernel: MutexSpin::lock");
        let key = current_key();
        loop {
            let mut state = self.state.exclusive_access();
            if state.0.is_none() {
                state.1.remove(&key);
                state.0 = Some(key);
                return;
            }
            state.1.insert(key);
            drop(state);
            suspend_current_and_run_next();
        }
    }

    fn unlock(&self) {
        trace!("kernel: MutexSpin::unlock");
        self.state.exclusive_access().0 = None;
    }

    fn snapshot(&self) -> ResourceSnapshot {
        let state = self.state.exclusive_access();
        snapshot(state.0, state.1.iter().copied().collect())
    }
}

fn snapshot(owner: Option<usize>, waiting: Vec<usize>) -> ResourceSnapshot {
    ResourceSnapshot {
        available: usize::from(owner.is_none()),
        owned: owner.into_iter().map(|task| (task, 1)).collect(),
        waiting,
    }
}

/// Blocking Mutex struct
pub struct MutexBlocking {
    inner: UPSafeCell<MutexBlockingInner>,
}

pub struct MutexBlockingInner {
    owner: Option<usize>,
    wait_queue: VecDeque<Arc<TaskControlBlock>>,
}

impl MutexBlocking {
    /// Create a new blocking mutex
    pub fn new() -> Self {
        trace!("kernel: MutexBlocking::new");
        Self {
            inner: unsafe {
                UPSafeCell::new(MutexBlockingInner {
                    owner: None,
                    wait_queue: VecDeque::new(),
                })
            },
        }
    }
}

impl Mutex for MutexBlocking {
    /// lock the blocking mutex
    fn lock(&self) {
        trace!("kernel: MutexBlocking::lock");
        let mut mutex_inner = self.inner.exclusive_access();
        if mutex_inner.owner.is_some() {
            mutex_inner.wait_queue.push_back(current_task().unwrap());
            drop(mutex_inner);
            block_current_and_run_next();
        } else {
            mutex_inner.owner = Some(current_key());
        }
    }

    /// unlock the blocking mutex
    fn unlock(&self) {
        trace!("kernel: MutexBlocking::unlock");
        let mut mutex_inner = self.inner.exclusive_access();
        assert!(mutex_inner.owner.is_some());
        let waking_task = mutex_inner.wait_queue.pop_front();
        mutex_inner.owner = waking_task.as_ref().map(task_key);
        drop(mutex_inner);
        if let Some(task) = waking_task {
            wakeup_task(task);
        }
    }

    fn snapshot(&self) -> ResourceSnapshot {
        let state = self.inner.exclusive_access();
        snapshot(state.owner, state.wait_queue.iter().map(task_key).collect())
    }
}
