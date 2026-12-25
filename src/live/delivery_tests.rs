use super::*;
#[cfg(debug_assertions)]
#[path = "delivery_tests/diagnosis.rs"]
mod diagnosis;
use crate::dashboard_model::{DashboardStream, ProducerFrame, Resource};
use mactivity::metrics::{Missing, Observation};
use std::{
    future::Future,
    pin::pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::Wake,
};

#[derive(Default)]
struct Signals(AtomicUsize);
impl Wake for Signals {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
fn sample(stamp: Stamp) -> SharedSample {
    Arc::new(DashboardStream::default().present(ProducerFrame::new(stamp)))
}
fn take(mailbox: &Mailbox, now: Instant) -> LiveUpdate {
    let waker = Waker::from(Arc::new(Signals::default()));
    match mailbox.poll_next(now, &mut Context::from_waker(&waker)) {
        Poll::Ready(Some(update)) => update,
        Poll::Ready(None) => panic!("delivery closed before the expected update"),
        Poll::Pending => panic!("a completed update was not delivered"),
    }
}

#[test]
fn publication_wakes_a_parked_future_and_coalesces_to_the_latest_sample() {
    let mailbox = Arc::new(Mailbox::default());
    let mut updates = Updates {
        mailbox: Arc::clone(&mailbox),
    };
    let signals = Arc::new(Signals::default());
    let waker = Waker::from(Arc::clone(&signals));
    let mut cx = Context::from_waker(&waker);
    let at = Instant::now();
    {
        let mut next = pin!(updates.next());
        assert!(next.as_mut().poll(&mut cx).is_pending());
        for second in 0..3 {
            let stamp = Stamp {
                at: at + Duration::from_secs(second),
                epoch: 0,
            };
            mailbox.publish(stamp, sample(stamp));
        }
        assert_eq!(signals.0.load(Ordering::SeqCst), 1);
        let Poll::Ready(Some(update)) = next.as_mut().poll(&mut cx) else {
            panic!("the producer did not wake and complete the receive future");
        };
        assert_eq!(
            update
                .sample()
                .unwrap()
                .as_ref()
                .as_ref()
                .unwrap()
                .stamp()
                .at,
            at + Duration::from_secs(2)
        );
    }
    assert!(pin!(updates.next()).as_mut().poll(&mut cx).is_pending());
}

#[test]
fn publication_before_subscription_is_delivered_once_without_a_lost_wake() {
    let mailbox = Mailbox::default();
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let snapshot = sample(stamp);
    mailbox.publish(stamp, Arc::clone(&snapshot));
    let update = take(&mailbox, stamp.at);
    assert!(Arc::ptr_eq(update.sample().unwrap(), &snapshot));
    let waker = Waker::from(Arc::new(Signals::default()));
    assert!(
        mailbox
            .poll_next(stamp.at, &mut Context::from_waker(&waker))
            .is_pending()
    );
}

#[test]
fn replacing_undelivered_samples_releases_old_projections_and_keeps_borrowers_immutable() {
    let mailbox = Mailbox::default();
    let first = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let older = sample(first);
    let weak = Arc::downgrade(&older);
    mailbox.publish(first, Arc::clone(&older));
    let second = Stamp {
        at: first.at + Duration::from_secs(1),
        epoch: 0,
    };
    let newer = sample(second);
    mailbox.publish(second, Arc::clone(&newer));
    assert_eq!(Arc::strong_count(&older), 1);
    let old_sample = older.as_ref().as_ref().unwrap();
    assert_eq!(old_sample.stamp(), first);
    assert_eq!(
        old_sample.ring(Resource::Cpu).value(),
        Observation::Missing(Missing::Pending)
    );
    drop(older);
    assert!(weak.upgrade().is_none());
    assert!(Arc::ptr_eq(
        take(&mailbox, second.at).sample().unwrap(),
        &newer
    ));
}

#[test]
fn stalled_delivery_expires_by_timestamp_after_nine_hundred_seconds() {
    let start = Instant::now();
    for (age, retained) in [
        (Duration::from_secs(900), true),
        (Duration::from_secs(900) + Duration::from_nanos(1), false),
    ] {
        let mailbox = Mailbox::default();
        let stamp = Stamp {
            at: start,
            epoch: 0,
        };
        mailbox.publish(stamp, sample(stamp));
        assert_eq!(take(&mailbox, start + age).sample().is_some(), retained);
    }
}

#[test]
fn wake_reset_purges_the_queue_and_rejects_late_pre_wake_results() {
    let mailbox = Mailbox::default();
    let before = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    mailbox.publish(before, sample(before));
    mailbox.reset(1);
    mailbox.publish(before, sample(before));
    let reset = take(&mailbox, before.at);
    assert_eq!(reset.epoch(), 1);
    assert!(reset.sample().is_none());
    let after = Stamp {
        at: before.at + Duration::from_secs(1),
        epoch: 1,
    };
    mailbox.publish(after, sample(after));
    assert_eq!(take(&mailbox, after.at).epoch(), 1);
}

#[test]
fn lifecycle_slow_consumer_keeps_only_the_latest_awake_sample_despite_a_late_result() {
    let mailbox = Arc::new(Mailbox::default());
    let publisher = Publisher(Arc::clone(&mailbox));
    let base = Instant::now();
    let stamp = |ms, epoch| Stamp {
        at: base + Duration::from_millis(ms),
        epoch,
    };
    mailbox.lock().sleeping = true;
    assert!(publisher.options(0).is_none());
    mailbox.reset(1);
    mailbox.lock().sleeping = false;
    assert!(publisher.options(0).is_none());
    assert!(publisher.options(1).is_some());
    for ms in [100, 200, 300] {
        let current = stamp(ms, 1);
        publisher.publish(current, sample(current));
    }
    let late = stamp(350, 0);
    publisher.publish(late, sample(late));
    let latest = take(&mailbox, late.at).into_sample().unwrap();
    assert_eq!(latest.as_ref().as_ref().unwrap().stamp(), stamp(300, 1));
    let waker = Waker::from(Arc::new(Signals::default()));
    assert!(
        mailbox
            .poll_next(late.at, &mut Context::from_waker(&waker))
            .is_pending()
    );
}

#[test]
fn closing_delivery_wakes_the_consumer_purges_samples_and_is_terminal() {
    let mailbox = Mailbox::default();
    let signals = Arc::new(Signals::default());
    let waker = Waker::from(Arc::clone(&signals));
    let mut cx = Context::from_waker(&waker);
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    assert!(mailbox.poll_next(stamp.at, &mut cx).is_pending());
    mailbox.publish(stamp, sample(stamp));
    mailbox.close();
    mailbox.reset(1);
    mailbox.publish(stamp, sample(stamp));
    assert!(signals.0.load(Ordering::SeqCst) > 0);
    assert!(matches!(
        mailbox.poll_next(stamp.at, &mut cx),
        Poll::Ready(None)
    ));
}
