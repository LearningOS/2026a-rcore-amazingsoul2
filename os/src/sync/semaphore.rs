//! Semaphore

use crate::sync::{
    deadlock::{current_key, task_key},
    ResourceSnapshot, UPSafeCell,
};
use crate::task::{block_current_and_run_next, current_task, wakeup_task, TaskControlBlock};
use alloc::collections::BTreeMap;
use alloc::{collections::VecDeque, sync::Arc};

/// semaphore structure
pub struct Semaphore {
    /// semaphore inner
    pub inner: UPSafeCell<SemaphoreInner>,
}

pub struct SemaphoreInner {
    pub count: isize,
    owned: BTreeMap<usize, usize>,
    pub wait_queue: VecDeque<Arc<TaskControlBlock>>,
}

impl Semaphore {
    /// Create a new semaphore
    pub fn new(res_count: usize) -> Self {
        trace!("kernel: Semaphore::new");
        Self {
            inner: unsafe {
                UPSafeCell::new(SemaphoreInner {
                    count: res_count as isize,
                    owned: BTreeMap::new(),
                    wait_queue: VecDeque::new(),
                })
            },
        }
    }

    /// up operation of semaphore
    pub fn up(&self) {
        trace!("kernel: Semaphore::up");
        let mut inner = self.inner.exclusive_access();
        let key = current_key();
        if let Some(owned) = inner.owned.get_mut(&key) {
            *owned -= 1;
            if *owned == 0 {
                inner.owned.remove(&key);
            }
        }
        inner.count += 1;
        if let Some(task) = inner.wait_queue.pop_front() {
            *inner.owned.entry(task_key(&task)).or_insert(0) += 1;
            drop(inner);
            wakeup_task(task);
        }
    }

    /// down operation of semaphore
    pub fn down(&self) {
        trace!("kernel: Semaphore::down");
        let mut inner = self.inner.exclusive_access();
        inner.count -= 1;
        if inner.count < 0 {
            inner.wait_queue.push_back(current_task().unwrap());
            drop(inner);
            block_current_and_run_next();
        } else {
            *inner.owned.entry(current_key()).or_insert(0) += 1;
        }
    }

    pub(crate) fn snapshot(&self) -> ResourceSnapshot {
        let state = self.inner.exclusive_access();
        ResourceSnapshot {
            available: state.count.max(0) as usize,
            owned: state.owned.clone(),
            waiting: state.wait_queue.iter().map(task_key).collect(),
        }
    }
}
