use super::Shared;
use block2::RcBlock;
use dispatch2::{
    _dispatch_source_type_timer, DispatchObject, DispatchRetained, DispatchSource, DispatchTime,
    dispatch_source_timer_flags_t,
};
use std::{sync::Weak, time::Duration};

/// One reusable, one-shot wakeup source owned by the sampler thread.
pub(super) struct Deadline(DispatchRetained<DispatchSource>);

impl Deadline {
    pub(super) fn new<T: Send + Sync + 'static>(worker: Weak<Shared<T>>) -> Self {
        let wake = RcBlock::new(move || {
            if let Some(worker) = worker.upgrade() {
                // Synchronize with the transition from checking the deadline to
                // waiting, including a timer that fires before wait_timeout.
                let _state = worker.lock();
                worker.changed.notify_one();
            }
        });
        // SAFETY: libdispatch's timer descriptor takes a zero handle and timer
        // flags only. It copies the block, which owns just a thread-safe Weak.
        let source = unsafe {
            let timer = DispatchSource::new(
                (&raw const _dispatch_source_type_timer).cast_mut(),
                0,
                dispatch_source_timer_flags_t::DISPATCH_TIMER_STRICT.0 as usize,
                None,
            );
            timer.set_event_handler_with_block(RcBlock::as_ptr(&wake));
            timer
        };
        source.activate();
        Self(source)
    }

    pub(super) fn arm(&self, wait: Duration) {
        if let Ok(start) = DispatchTime::try_from(wait) {
            self.0.set_timer(start, u64::MAX, 0);
        }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
