use mactivity::mac_status::{MenuAction, MenuPresentation, PlatformError};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Default)]
pub(in crate::runtime) struct FakeMenu(Rc<RefCell<NativeMenu>>);

#[derive(Default)]
struct NativeMenu {
    create_fails: bool,
    update_fails: bool,
    action: Option<Rc<dyn Fn(MenuAction)>>,
    rendered: Option<(String, Option<String>, bool)>,
    creates: usize,
    removals: usize,
}

impl FakeMenu {
    pub(in crate::runtime) fn show(
        &self,
        presentation: MenuPresentation<'_>,
        callback: impl Fn(MenuAction) + 'static,
    ) -> Result<(), PlatformError> {
        let mut native = self.0.borrow_mut();
        if native.create_fails || native.update_fails || native.action.is_some() {
            return Err(PlatformError::Unavailable);
        }
        native.action = Some(Rc::new(callback));
        native.creates += 1;
        drop(native);
        self.update(presentation)
    }

    pub(in crate::runtime) fn update(
        &self,
        presentation: MenuPresentation<'_>,
    ) -> Result<(), PlatformError> {
        let mut native = self.0.borrow_mut();
        if native.update_fails || native.action.is_none() {
            return Err(PlatformError::Unavailable);
        }
        native.rendered = Some((
            presentation.title.into(),
            presentation.detail.map(str::to_owned),
            presentation.mini_open,
        ));
        Ok(())
    }

    pub(in crate::runtime) fn remove(&self) {
        let mut native = self.0.borrow_mut();
        assert!(native.action.take().is_some());
        native.rendered = None;
        native.removals += 1;
    }

    pub(super) fn fail_create(&self) {
        self.0.borrow_mut().create_fails = true;
    }

    pub(super) fn lose_item(&self) {
        self.0.borrow_mut().update_fails = true;
    }

    pub(super) fn callback(&self) -> Rc<dyn Fn(MenuAction)> {
        self.0
            .borrow()
            .action
            .clone()
            .expect("a reachable status menu")
    }

    pub(super) fn sends(&self, action: MenuAction) {
        self.callback()(action);
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        let native = self.0.borrow();
        (native.creates, native.removals)
    }

    pub(super) fn unavailable(&self) -> String {
        let native = self.0.borrow();
        let (title, reason, _) = native.rendered.as_ref().unwrap();
        assert_eq!(title, "CPU —");
        reason.clone().filter(|s| !s.is_empty()).unwrap()
    }

    pub(super) fn shows(&self, title: &str, detail: Option<&str>, mini_open: bool) {
        let native = self.0.borrow();
        let (actual, explanation, open) =
            native.rendered.as_ref().expect("status item not visible");
        assert_eq!(
            (actual.as_str(), explanation.as_deref(), *open),
            (title, detail, mini_open)
        );
    }
}
