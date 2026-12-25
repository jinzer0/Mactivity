use std::{cell::RefCell, collections::BTreeMap, marker::PhantomData, rc::Rc};

use super::PlatformError;

type Listener = Rc<dyn Fn(i32, u64)>;
type Completion = Box<dyn FnOnce(i32)>;

enum Handler {
    Once(Completion),
    Listener(Listener),
}

struct Entry {
    owner: u64,
    handler: Handler,
}

struct Registry {
    next: u64,
    entries: BTreeMap<u64, Entry>,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = const {
        RefCell::new(Registry { next: 1, entries: BTreeMap::new() })
    };
}

impl Registry {
    fn next_id(&mut self) -> Result<u64, PlatformError> {
        let id = self.next;
        self.next = id.checked_add(1).ok_or(PlatformError::Unavailable)?;
        Ok(id)
    }
}

pub(super) struct Owner {
    id: u64,
    _main_thread: PhantomData<Rc<()>>,
}

impl Owner {
    pub(super) fn new() -> Result<Self, PlatformError> {
        let id = REGISTRY.with(|registry| registry.borrow_mut().next_id())?;
        Ok(Self {
            id,
            _main_thread: PhantomData,
        })
    }

    pub(super) fn once(
        &self,
        complete: impl FnOnce(i32) + 'static,
    ) -> Result<Ticket, PlatformError> {
        self.register(Handler::Once(Box::new(complete)))
    }

    pub(super) fn listen(
        &self,
        listener: impl Fn(i32, u64) + 'static,
    ) -> Result<Ticket, PlatformError> {
        self.register(Handler::Listener(Rc::new(listener)))
    }

    fn register(&self, handler: Handler) -> Result<Ticket, PlatformError> {
        REGISTRY.with(|registry| {
            let mut registry = registry.borrow_mut();
            let id = registry.next_id()?;
            registry.entries.insert(
                id,
                Entry {
                    owner: self.id,
                    handler,
                },
            );
            Ok(Ticket {
                id,
                _main_thread: PhantomData,
            })
        })
    }

    pub(super) fn release(&self) {
        let _ = REGISTRY.try_with(|registry| {
            // Drop captures outside the borrow: a capture may own another ticket.
            let removed: Vec<_> = registry
                .borrow_mut()
                .entries
                .extract_if(.., |_, entry| entry.owner == self.id)
                .collect();
            drop(removed);
        });
    }
}

pub(super) struct Ticket {
    id: u64,
    _main_thread: PhantomData<Rc<()>>,
}

impl Ticket {
    pub(super) const fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = REGISTRY.try_with(|registry| {
            let removed = registry.borrow_mut().entries.remove(&self.id);
            drop(removed);
        });
    }
}

// SAFETY: Unique symbol shared with bridge.h; only integer values cross this ABI.
#[unsafe(no_mangle)]
pub(super) extern "C" fn mactivity_status_event(id: u64, code: i32, value: u64) {
    // Native callers enqueue on the main queue. Resolve the token at delivery, not when
    // queued, and leave the registry borrow before invoking or dropping application code.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let handler = REGISTRY.try_with(|registry| {
            let mut registry = registry.borrow_mut();
            match &registry.entries.get(&id)?.handler {
                Handler::Once(_) => registry.entries.remove(&id).map(|entry| entry.handler),
                Handler::Listener(listener) => Some(Handler::Listener(Rc::clone(listener))),
            }
        });
        if let Ok(Some(handler)) = handler {
            match handler {
                Handler::Once(complete) => complete(code),
                Handler::Listener(listener) => listener(code, value),
            }
        }
    }));
    if let Err(payload) = result {
        // A user-supplied panic payload can itself panic on drop; don't unwind through C.
        std::mem::forget(payload);
    }
}
