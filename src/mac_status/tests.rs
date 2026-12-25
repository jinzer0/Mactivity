use super::*;
use std::{cell::RefCell, rc::Rc};

mod fixture;
use callbacks::mactivity_status_event as emit;
use fixture::Fixture;

fn menu(title: &str, mini_open: bool) -> MenuPresentation<'_> {
    MenuPresentation {
        title,
        detail: Some("CPU sample"),
        mini_open,
    }
}

#[test]
fn diagnosis_platform_contract() {
    assert_eq!(
        std::thread::spawn(AppKit::check_thread).join().unwrap(),
        Err(PlatformError::MainThreadRequired)
    );
    let fixture = Fixture::new();
    let mut platform = MacStatus::with_native(fixture.clone()).unwrap();
    let actions = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&actions);
    assert_eq!(
        platform.show_menu(menu("CPU 40%", false), move |action| output
            .borrow_mut()
            .push(action)),
        Ok(()),
        "an available boundary creates a menu item"
    );
    let before = fixture.0.borrow().item.as_ref().unwrap().0;
    platform.update_menu(menu("RAM 30%", true)).unwrap();
    let after = fixture.0.borrow().item.clone().unwrap();
    assert_eq!(
        (after.0, after.1.as_str(), after.2),
        (before, "RAM 30%", true)
    );
    let output = Rc::clone(&actions);
    platform
        .show_menu(menu("CPU 50%", true), move |action| {
            output.borrow_mut().push(action)
        })
        .unwrap();
    assert_eq!(fixture.0.borrow().item.as_ref().unwrap().0, before);
    emit(before, 2, 0);
    platform.remove_menu();
    platform.remove_menu();
    assert!(fixture.0.borrow().item.is_none());
    let output = Rc::clone(&actions);
    platform
        .show_menu(menu("New", false), move |action| {
            output.borrow_mut().push(action)
        })
        .unwrap();
    emit(before, 1, 0);
    assert_eq!(*actions.borrow(), [MenuAction::ToggleMini]);
    platform.remove_menu();

    assert_eq!(platform.login_status(), Ok(LoginStatus::Disabled));
    let authorization = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&authorization);
    let query = platform
        .notification_authorization(move |value| output.borrow_mut().push(value))
        .unwrap();
    fixture.reply();
    assert_eq!(
        *authorization.borrow(),
        [Ok(NotificationAuthorization::NotDetermined)]
    );
    drop(query);
    assert_eq!(fixture.writes(), (vec![], 0, vec![]));

    assert_eq!(
        platform.set_login_enabled(true),
        Ok(LoginStatus::RequiresApproval)
    );
    assert_eq!(
        platform.set_login_enabled(true),
        Ok(LoginStatus::RequiresApproval)
    );
    fixture.0.borrow_mut().login = 1; // System Settings approved the registration.
    assert_eq!(platform.login_status(), Ok(LoginStatus::Enabled));
    assert_eq!(platform.set_login_enabled(false), Ok(LoginStatus::Disabled));
    assert_eq!(platform.set_login_enabled(false), Ok(LoginStatus::Disabled));
    fixture.0.borrow_mut().reject_login = true;
    assert_eq!(platform.set_login_enabled(true), Err(PlatformError::Denied));
    assert_eq!(platform.login_status(), Ok(LoginStatus::Disabled));

    let output = Rc::clone(&authorization);
    let pending = platform
        .request_notification_authorization(move |value| output.borrow_mut().push(value))
        .unwrap();
    drop(pending);
    fixture.reply(); // Approval arrives after cancellation, as the app turns off alerts.
    assert_eq!(
        *authorization.borrow(),
        [Ok(NotificationAuthorization::NotDetermined)]
    );

    let output = Rc::clone(&authorization);
    let allowed = platform
        .notification_authorization(move |value| output.borrow_mut().push(value))
        .unwrap();
    let id = fixture.reply();
    emit(id, 1, 0); // A duplicate/late result must not replace the delivered response.
    drop(allowed);
    assert_eq!(
        authorization.borrow().last(),
        Some(&Ok(NotificationAuthorization::Authorized))
    );

    fixture.0.borrow_mut().deny_authorization = true;
    let output = Rc::clone(&authorization);
    let denied = platform
        .request_notification_authorization(move |value| output.borrow_mut().push(value))
        .unwrap();
    fixture.reply();
    assert_eq!(
        authorization.borrow().last(),
        Some(&Ok(NotificationAuthorization::Denied))
    );
    drop(denied);

    let alert = LocalNotification {
        id: NotificationId(42),
        title: "High CPU",
        body: "30 seconds",
    };
    let deliveries = Rc::new(RefCell::new(Vec::new()));
    for (authorization, expected) in [(2, Ok(())), (1, Err(PlatformError::Denied))] {
        fixture.0.borrow_mut().authorization = authorization;
        let output = Rc::clone(&deliveries);
        let send = platform
            .send_notification(alert, move |value| output.borrow_mut().push(value))
            .unwrap();
        fixture.reply();
        assert_eq!(deliveries.borrow().last(), Some(&expected));
        drop(send);
    }

    let clicks = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&clicks);
    platform
        .listen_for_notification_clicks(move |id| output.borrow_mut().push(id))
        .unwrap();
    let id = fixture.0.borrow().delegate.unwrap();
    emit(id, 0, 42);
    platform.stop_listening_for_notification_clicks();
    assert!(fixture.0.borrow().delegate.is_none());
    emit(id, 0, 43);
    assert_eq!(*clicks.borrow(), [NotificationId(42)]);

    for (code, unavailable) in [
        (-2, PlatformError::NotAppBundle),
        (-3, PlatformError::UnsupportedOs),
        (-4, PlatformError::FrameworkUnavailable),
    ] {
        fixture.0.borrow_mut().unavailable = Some(code);
        assert_eq!(platform.login_status(), Err(unavailable));
        assert_eq!(platform.set_login_enabled(true), Err(unavailable));
        assert_eq!(
            platform
                .request_notification_authorization(|_| unreachable!())
                .err(),
            Some(unavailable)
        );
        assert_eq!(
            platform.send_notification(alert, |_| unreachable!()).err(),
            Some(unavailable)
        );
    }
    assert_eq!(fixture.writes(), (vec![true, false], 2, vec![alert.id]));

    // Dropping one owner cancels its request even if a ticket outlives it.
    // A different owner's request remains deliverable.
    fixture.0.borrow_mut().unavailable = None;
    let other = MacStatus::with_native(fixture.clone()).unwrap();
    let output = Rc::clone(&authorization);
    let old = platform
        .notification_authorization(move |value| output.borrow_mut().push(value))
        .unwrap();
    let output = Rc::clone(&authorization);
    let current = other
        .notification_authorization(move |value| output.borrow_mut().push(value))
        .unwrap();
    drop(platform);
    fixture.reply();
    fixture.reply();
    drop((old, current));
    assert_eq!(
        *authorization.borrow(),
        [
            Ok(NotificationAuthorization::NotDetermined),
            Ok(NotificationAuthorization::Authorized),
            Ok(NotificationAuthorization::Denied),
            Ok(NotificationAuthorization::Denied),
        ]
    );
}
