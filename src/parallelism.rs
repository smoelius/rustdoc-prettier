use anyhow::{Error, Result, anyhow};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Condvar, Mutex},
};

use super::N_THREADS;

struct Parallelism {
    used: usize,
    error: Option<Error>,
}

static PARALLELISM: Mutex<Parallelism> = Mutex::new(Parallelism {
    used: 0,
    error: None,
});
static SLOT_AVAILABLE: Condvar = Condvar::new();

// Report failures where they occur, before scope joins the threads. Waiting for
// handles in scheduling order would delay cancellation behind unrelated work.
pub(super) fn run_or_cancel(f: impl FnOnce() -> Result<()>) {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => cancel(error),
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("unknown panic");
            cancel(anyhow!("thread panicked: {message}"));
        }
    }
}

pub(super) fn cancel(error: Error) {
    let mut state = PARALLELISM.lock().unwrap();
    if state.error.is_none() {
        state.error = Some(error);
        SLOT_AVAILABLE.notify_all();
    }
}

pub(super) fn cancelled() -> bool {
    PARALLELISM.lock().unwrap().error.is_some()
}

pub(super) fn take_error() -> Option<Error> {
    PARALLELISM.lock().unwrap().error.take()
}

#[cfg(test)]
pub(super) fn used_parallelism() -> usize {
    PARALLELISM.lock().unwrap().used
}

pub(super) fn reserve_slot() -> Option<DecrementUsedParallelism> {
    let n_threads = *N_THREADS;
    let mut state = SLOT_AVAILABLE
        .wait_while(PARALLELISM.lock().unwrap(), |state| {
            state.used >= n_threads && state.error.is_none()
        })
        .unwrap();
    if state.error.is_some() {
        return None;
    }
    state.used += 1;
    Some(DecrementUsedParallelism)
}

pub(super) struct DecrementUsedParallelism;

impl Drop for DecrementUsedParallelism {
    fn drop(&mut self) {
        let mut state = PARALLELISM.lock().unwrap();
        state.used -= 1;
        SLOT_AVAILABLE.notify_one();
    }
}
