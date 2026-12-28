use std::cell::RefCell;
use std::io;
use std::path::Path;

pub(super) enum Event<'a> {
    StoreStartup,
    DirectoryOpen(&'a Path),
    InventoryDirectory(&'a Path),
    InventoryEntry(&'a Path),
    StageWrite,
    StageFlush(&'a Path),
    StageVerify(&'a Path),
    MetadataFlush(&'a Path),
    MetadataPersist(&'a Path),
    LockValidation,
    Publish(&'a Path),
    Published(&'a Path),
}

type Hook = Box<dyn FnMut(Event<'_>) -> io::Result<()>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

pub(super) fn check(event: Event<'_>) -> io::Result<()> {
    HOOK.with(|hook| match hook.borrow_mut().as_mut() {
        Some(hook) => hook(event),
        None => Ok(()),
    })
}

pub(super) fn with_hook<R>(
    hook: impl FnMut(Event<'_>) -> io::Result<()> + 'static,
    run: impl FnOnce() -> R,
) -> R {
    struct ResetHook;
    impl Drop for ResetHook {
        fn drop(&mut self) {
            HOOK.with(|slot| *slot.borrow_mut() = None);
        }
    }
    HOOK.with(|slot| {
        assert!(slot.borrow().is_none());
        *slot.borrow_mut() = Some(Box::new(hook));
    });
    let _reset = ResetHook;
    run()
}
