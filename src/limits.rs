//! Caps on one call, the cancel check and the allocation budget.

use crate::error::{Error, Res};
use std::sync::atomic::{AtomicBool, Ordering};

/// Caps on one call. Every entry point takes `&Limits` and a cancel flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Peak working memory of one call, in bytes (default 1 MiB). Every `Vec` of a parse is
    /// charged before it is allocated. More is [`Error::LimitExceeded`].
    pub max_alloc: usize,
    /// Most OS threads of one call (default `std::thread::available_parallelism`). This crate
    /// never spawns a thread; the field exists for the shared convention.
    pub max_threads: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_alloc: 1 << 20,
            max_threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
        }
    }
}

/// `Err(Cancelled)` once the flag is set.
pub(crate) fn check_cancel(cancel: &AtomicBool) -> Res<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

/// The bytes a call may still allocate.
pub(crate) struct Budget {
    left: usize,
}

impl Budget {
    pub(crate) fn new(limits: &Limits) -> Budget {
        Budget {
            left: limits.max_alloc,
        }
    }

    /// Charges `bytes`; `LimitExceeded` if fewer are left.
    pub(crate) fn take(&mut self, bytes: usize) -> Res<()> {
        self.left = self.left.checked_sub(bytes).ok_or(Error::LimitExceeded)?;
        Ok(())
    }

    /// An empty `Vec` with room for `n` items, charged before the allocation.
    pub(crate) fn vec<T>(&mut self, n: usize) -> Res<Vec<T>> {
        let size = size_of::<T>();
        let bytes = n.checked_mul(size).ok_or(Error::LimitExceeded)?;
        self.take(bytes)?;
        let mut v = Vec::new();
        v.try_reserve_exact(n).map_err(|_| Error::LimitExceeded)?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let l = Limits::default();
        assert_eq!(l.max_alloc, 1 << 20);
        assert!(l.max_threads >= 1);
    }

    #[test]
    fn cancel_flag() {
        let flag = AtomicBool::new(false);
        assert_eq!(check_cancel(&flag), Ok(()));
        flag.store(true, Ordering::Relaxed);
        assert_eq!(check_cancel(&flag), Err(Error::Cancelled));
    }

    #[test]
    fn budget_charges_and_refuses() {
        let limits = Limits {
            max_alloc: 16,
            max_threads: 1,
        };
        let mut b = Budget::new(&limits);
        let v = b.vec::<u32>(4).unwrap();
        assert!(v.capacity() >= 4);
        assert_eq!(b.take(1), Err(Error::LimitExceeded));
        assert_eq!(b.vec::<u8>(usize::MAX).err(), Some(Error::LimitExceeded));
    }
}
