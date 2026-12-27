use super::*;

const FRAME_BUDGET: usize = 128 * 1024 * 1024 / 9_001;

#[test]
fn unsupported_app_channels_leave_room_for_interface_history() {
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let input = frame(&FixtureStream::new(FixtureKind::Cpu40), 0, stamp);
    let sample = DashboardStream::default().present(input).unwrap();
    let bytes = sample.history.last().unwrap().apps.payload_bytes();
    let sent = sample.timeline(&TrendKey::AppSent(owner(OWNERS - 1)));
    assert_eq!(
        sent.points()[0].value(),
        Observation::Partial {
            subtotal: 11.,
            reason: Missing::PermissionDenied
        }
    );
    for id in 0..OWNERS - 1 {
        let tx = sample.timeline(&TrendKey::AppSent(owner(id)));
        assert_eq!(tx.points()[0].value(), Gap(Missing::Unsupported));
    }
    // Reserve the rest of the frame for transfer, power and ranking data.
    assert!(bytes <= 6 * 1024, "65-owner app payload: {bytes} B");
}

#[test]
fn many_interfaces_preserve_both_directions_within_history_budget() {
    let mut stream = DashboardStream::default();
    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    let base = Instant::now();
    for tick in [0, 1] {
        let stamp = Stamp {
            at: base + STEP * tick,
            epoch: 0,
        };
        let mut input = frame(&fixture, tick, stamp);
        let Measured(native) = &mut input.system else {
            panic!("expected a system sample");
        };
        let template = native.transfers[0].clone();
        native
            .transfers
            .retain(|t| matches!(t.incoming.scope, TransferScope::PhysicalDevice(_)));
        for id in 0..30 {
            let scope = TransferScope::Interface(format!("link{id}"));
            let mut transfer = template.clone();
            transfer.incoming.scope = scope.clone();
            transfer.outgoing.scope = scope;
            transfer.incoming.source = "rx".into();
            transfer.outgoing.source = "tx".into();
            transfer.incoming.value = Measured(f64::from(id + tick));
            transfer.outgoing.value = Measured(f64::from(100 + id + tick));
            if id == 10 {
                transfer.outgoing.scope = TransferScope::Interface("other-tx".into());
            }
            if id == 7 && tick == 1 {
                transfer.outgoing.source = "other".into();
                transfer.outgoing.value = Gap(Missing::PermissionDenied);
            }
            native.transfers.push(transfer);
        }
        let sample = stream.present(input).unwrap();
        if tick == 1 {
            let scope = TransferScope::Interface("link7".into());
            let rx = sample.timeline(&TrendKey::Incoming(scope.clone()));
            let tx = sample.timeline(&TrendKey::Outgoing(scope));
            assert_eq!(rx.points()[0].value(), Measured(7.));
            assert_eq!(rx.points()[1].value(), Measured(8.));
            assert_eq!(rx.points()[1].source(), "rx");
            assert_eq!(tx.points()[0].value(), Measured(107.));
            assert_eq!(tx.points()[1].value(), Gap(Missing::PermissionDenied));
            assert_eq!(tx.points()[1].source(), "other");
            assert!(!tx.points()[1].connects());
            let alternate = TransferScope::Interface("other-tx".into());
            let split = sample.timeline(&TrendKey::Outgoing(alternate));
            assert_eq!(split.points()[1].value(), Measured(111.));
            let later = TransferScope::Interface("link29".into());
            let normal = sample.timeline(&TrendKey::Outgoing(later));
            assert_eq!(normal.points()[1].value(), Measured(130.));
            let bytes = retained_bytes(&mut stream, stamp);
            assert!(bytes <= 2 * FRAME_BUDGET, "two transfer frames: {bytes} B");
        }
    }
}

#[test]
fn interleaved_app_clocks_do_not_multiply_retained_history() {
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let mut input = frame(&FixtureStream::new(FixtureKind::Cpu40), 0, stamp);
    for (id, group) in input.apps.as_mut().unwrap().groups.iter_mut().enumerate() {
        let offset = Duration::from_millis((id % 3) as u64);
        group.usage.received.window = Window::Point(Stamp {
            at: stamp.at - offset,
            ..stamp
        });
    }
    let mut stream = DashboardStream::default();
    let sample = stream.present(input).unwrap();
    for id in 0..OWNERS {
        let trace = sample.timeline(&TrendKey::AppReceived(owner(id)));
        let point = &trace.points()[0];
        assert_eq!(
            point.at().at,
            stamp.at - Duration::from_millis(u64::from(id % 3))
        );
        if id == OWNERS - 1 {
            assert_eq!(point.value(), Measured(0.));
            assert_eq!(point.source(), "fixture:rx");
        } else {
            assert_eq!(point.value(), Gap(Missing::Unsupported));
        }
    }
    let bytes = retained_bytes(&mut stream, stamp);
    assert!(bytes <= FRAME_BUDGET, "interleaved app frame: {bytes} B");
}
