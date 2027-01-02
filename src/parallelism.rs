use std::sync::{Condvar, Mutex};

use super::N_THREADS;

pub(super) static USED_SLOTS: Mutex<usize> = Mutex::new(0);
static SLOT_AVAILABLE: Condvar = Condvar::new();

pub(super) fn reserve_slot() -> Slot {
    let n_threads = *N_THREADS;
    let mut used = SLOT_AVAILABLE
        .wait_while(USED_SLOTS.lock().unwrap(), |used| *used >= n_threads)
        .unwrap();
    *used += 1;
    Slot
}

pub(super) struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        release_slot();
    }
}

fn release_slot() {
    let mut used = USED_SLOTS.lock().unwrap();
    *used -= 1;
    SLOT_AVAILABLE.notify_one();
}
