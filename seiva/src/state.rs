//! State that survives recomposition.
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, vec::Vec};
use crate::{menu::Popup, Edit};
use core::any::Any;
use core::cell::{Cell, RefCell};
use core::marker::PhantomData;

/// All state lives here, so that `State` can be a small copyable handle.
#[derive(Default)]
pub(crate) struct Store {
    values: RefCell<BTreeMap<u64, Rc<dyn Any>>>,
    next: Cell<u64>,
    /// Some state has changed since the last composition.
    pub changed: Cell<bool>,
    /// The application's id, for `storage`
    pub app: Cell<&'static str>,
    #[cfg(target_os = "none")]
    pub argument: RefCell<alloc::string::String>,
    /// The application wants to end.
    pub quit: Cell<bool>,
    /// What `edit` has asked for
    pub edits: RefCell<Vec<Edit>>,
    /// The context menu that is open
    pub popup: RefCell<Option<Popup>>,
}

#[cfg(not(target_os = "none"))]
pub(crate) fn store<R>(f: impl FnOnce(&Store) -> R) -> R {
    std::thread_local!(static STORE: Store = Store::default());
    STORE.with(f)
}
#[cfg(target_os = "none")]
pub(crate) fn store<R>(f: impl FnOnce(&Store) -> R) -> R {
    struct Single(Store);
    // Programs on Cerne have one thread.
    unsafe impl Sync for Single {}
    static STORE: Single = Single(Store {
        values: RefCell::new(BTreeMap::new()),
        next: Cell::new(0),
        changed: Cell::new(false),
        app: Cell::new(""),
        argument: RefCell::new(alloc::string::String::new()),
        quit: Cell::new(false),
        edits: RefCell::new(Vec::new()),
        popup: RefCell::new(None),
    });
    f(&STORE.0)
}

/// A value that the interface depends on. Changing it updates the window.
///
/// A `State` is a handle that can be copied freely into event handlers. The
/// value goes away when the part of the interface that remembers it does; using
/// a leftover handle after that is an error and panics.
pub struct State<T> {
    id: u64,
    _type: PhantomData<*const T>, // also keeps it on this thread
}
impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for State<T> {}

impl<T: 'static> State<T> {
    pub(crate) fn new(value: T) -> Self {
        store(|s| {
            let id = s.next.get();
            s.next.set(id + 1);
            s.values.borrow_mut().insert(id, Rc::new(RefCell::new(value)));
            Self { id, _type: PhantomData }
        })
    }
    pub(crate) fn from_id(id: u64) -> Self {
        Self { id, _type: PhantomData }
    }
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
    fn cell<R>(&self, f: impl FnOnce(&RefCell<T>) -> R) -> R {
        // Hold a reference of our own, not the store: `f` may use other state.
        let value = store(|s| s.values.borrow().get(&self.id).cloned());
        let value = value.expect("state used after the part of the interface that remembers it was removed");
        f(value.downcast_ref().expect("two kinds of state in one place"))
    }

    /// Look at the value without copying it.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.cell(|c| f(&c.borrow()))
    }
    /// Change the value in place.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let r = self.update_silently(f);
        store(|s| s.changed.set(true));
        r
    }
    pub(crate) fn update_silently<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        self.cell(|c| f(&mut c.borrow_mut()))
    }
    pub fn set(&self, value: T) {
        self.update(|v| *v = value);
    }
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }
}

pub(crate) fn forget(id: u64) {
    // Dropped after the store is free again: the value may hold other things.
    let value: Option<Rc<dyn Any>> = store(|s| s.values.borrow_mut().remove(&id));
    drop(value);
}

pub(crate) type Handler = Rc<dyn Fn()>;
pub(crate) type Effect = Box<dyn FnOnce()>;
