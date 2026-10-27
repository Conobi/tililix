//! Main-thread callback lists: a [`Subscription`] keeps its callback registered while it
//! lives, and [`notify`] runs the registered callbacks in subscription order. The
//! Fontconfig reload hook and the font catalogue each keep one list in a `thread_local!`.

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;
use std::thread::LocalKey;

/// Callbacks with their ids, in subscription order.
type Callbacks = Vec<(u64, Rc<dyn Fn()>)>;

/// One list of callbacks. Declare it in a `thread_local!` with
/// `const { Subscribers::new() }`.
pub(crate) struct Subscribers {
    list: RefCell<Callbacks>,
    next_id: Cell<u64>,
}

impl Subscribers {
    pub(crate) const fn new() -> Self {
        Self {
            list: RefCell::new(Vec::new()),
            next_id: Cell::new(0),
        }
    }
}

/// Keeps a [`subscribe`] callback registered while it lives.
#[must_use = "dropping the subscription unsubscribes"]
pub(crate) struct Subscription {
    list: &'static LocalKey<Subscribers>,
    id: u64,
    /// The list is the subscribing thread's: a subscription never changes threads.
    _main_thread: PhantomData<Rc<()>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // The removed callback is dropped once the list is released (it may own another
        // subscription); `try_with` skips a list already gone at thread exit.
        let _ = self.list.try_with(|subscribers| {
            let removed = {
                let mut list = subscribers.list.borrow_mut();
                let at = list.iter().position(|(id, _)| *id == self.id);
                at.map(|at| list.remove(at))
            };
            drop(removed);
        });
    }
}

/// Registers `f` on this thread's `list` until the returned subscription is dropped.
pub(crate) fn subscribe(
    list: &'static LocalKey<Subscribers>,
    f: impl Fn() + 'static,
) -> Subscription {
    let id = list.with(|subscribers| {
        let id = subscribers.next_id.get();
        subscribers.next_id.set(id + 1);
        subscribers.list.borrow_mut().push((id, Rc::new(f)));
        id
    });
    Subscription {
        list,
        id,
        _main_thread: PhantomData,
    }
}

/// Runs `list`'s callbacks in order on a copy of it: one an earlier callback dropped is
/// skipped, one added during the round waits for the next.
pub(crate) fn notify(list: &'static LocalKey<Subscribers>) {
    let round = list.with(|subscribers| subscribers.list.borrow().clone());
    for (id, callback) in round {
        let live = list.with(|subscribers| {
            subscribers
                .list
                .borrow()
                .iter()
                .any(|(live, _)| *live == id)
        });
        if live {
            callback();
        }
    }
}

/// Callbacks registered on `list` and not dropped yet.
#[cfg(test)]
pub(crate) fn count(list: &'static LocalKey<Subscribers>) -> usize {
    list.with(|subscribers| subscribers.list.borrow().len())
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static LIST: Subscribers = const { Subscribers::new() };
    }

    #[test]
    fn subscriptions_run_in_order_until_dropped() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let first = {
            let calls = calls.clone();
            subscribe(&LIST, move || calls.borrow_mut().push(1))
        };
        let second = {
            let calls = calls.clone();
            subscribe(&LIST, move || calls.borrow_mut().push(2))
        };
        notify(&LIST);
        drop(first);
        notify(&LIST);
        drop(second);
        notify(&LIST);
        assert_eq!(*calls.borrow(), [1, 2, 2]);
        assert_eq!(count(&LIST), 0);
    }

    #[test]
    fn subscriptions_dropped_during_a_round_are_skipped_and_added_ones_wait() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let later: Rc<RefCell<Option<Subscription>>> = Rc::default();
        let added: Rc<RefCell<Option<Subscription>>> = Rc::default();
        let _first = {
            let (calls, later, added) = (calls.clone(), later.clone(), added.clone());
            subscribe(&LIST, move || {
                calls.borrow_mut().push("first");
                later.borrow_mut().take();
                if added.borrow().is_none() {
                    let calls = calls.clone();
                    let subscription = subscribe(&LIST, move || calls.borrow_mut().push("added"));
                    *added.borrow_mut() = Some(subscription);
                }
            })
        };
        *later.borrow_mut() = Some({
            let calls = calls.clone();
            subscribe(&LIST, move || calls.borrow_mut().push("later"))
        });
        notify(&LIST);
        notify(&LIST);
        assert_eq!(*calls.borrow(), ["first", "first", "added"]);
    }
}
