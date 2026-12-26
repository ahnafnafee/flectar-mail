use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

// Android's limited pthread key pool is shared with the renderer and WebView.
std::thread_local! {
    static VALUES: RefCell<HashMap<TypeId, Box<dyn Any>>> = RefCell::default();
}

pub(crate) struct Key<T>(pub fn() -> TypeId, pub fn() -> T);

impl<T: 'static> Key<T> {
    pub fn with<R>(&self, use_value: impl FnOnce(&T) -> R) -> R {
        VALUES.with(|values| {
            let id = (self.0)();
            let existing = values
                .borrow()
                .get(&id)
                .map(|v| v.downcast_ref::<Rc<T>>().unwrap().clone());
            let value = existing.unwrap_or_else(|| {
                let value = Rc::new((self.1)());
                values.borrow_mut().insert(id, Box::new(value.clone()));
                value
            });
            use_value(&value)
        })
    }
}

impl<T: 'static> Key<RefCell<T>> {
    pub fn with_borrow<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.with(|v| f(&v.borrow()))
    }
    pub fn with_borrow_mut<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        self.with(|v| f(&mut v.borrow_mut()))
    }
    pub fn set(&self, value: T) {
        self.with(|v| {
            v.replace(value);
        });
    }
    pub fn replace(&self, value: T) -> T {
        self.with(|v| v.replace(value))
    }
    pub fn take(&self) -> T
    where
        T: Default,
    {
        self.with(RefCell::take)
    }
}

impl<T: 'static> Key<Cell<T>> {
    pub fn get(&self) -> T
    where
        T: Copy,
    {
        self.with(Cell::get)
    }
    pub fn set(&self, value: T) {
        self.with(|v| v.set(value));
    }
    pub fn replace(&self, value: T) -> T {
        self.with(|v| v.replace(value))
    }
    pub fn take(&self) -> T
    where
        T: Default,
    {
        self.with(Cell::take)
    }
}

macro_rules! thread_local {
    ($($(#[$attr:meta])* $vis:vis static $name:ident: $ty:ty = $init:expr;)+) => {
        $(
            $(#[$attr])*
            $vis static $name: $crate::android_locals::Key<$ty> = $crate::android_locals::Key(
                || { struct Slot; std::any::TypeId::of::<Slot>() }, || $init
            );
        )+
    };
}
