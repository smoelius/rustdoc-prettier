use std::sync::{Condvar, Mutex};

use super::N_THREADS;

pub(super) static USED_PARALLELISM: Mutex<usize> = Mutex::new(0);
static USED_PARALLELISM_CONDVAR: Condvar = Condvar::new();

pub(super) fn reserve_slot() -> DecrementUsedParallelism {
    let n_threads = *N_THREADS;
    let mut used = USED_PARALLELISM_CONDVAR
        .wait_while(USED_PARALLELISM.lock().unwrap(), |used| *used >= n_threads)
        .unwrap();
    *used += 1;
    DecrementUsedParallelism
}

pub(super) struct DecrementUsedParallelism;

impl Drop for DecrementUsedParallelism {
    fn drop(&mut self) {
        decrement_used_parallelism();
    }
}

fn decrement_used_parallelism() {
    let mut used_parallelism = USED_PARALLELISM.lock().unwrap();
    *used_parallelism -= 1;
    USED_PARALLELISM_CONDVAR.notify_one();
}
