//! Running the same fallible work over many files at once.
//!
//! Hashing a mod library is limited by one CPU core when files are read one after another, so the
//! publisher spreads the files over a few threads.

use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
};

use anyhow::Result;

/// Most threads used at once. More gained almost nothing on an NVMe drive, and would make a hard
/// disk seek between files.
const MAX_WORKERS: usize = 4;

/// Applies `work` to every item on a few threads and returns the results in the items' order.
///
/// Blocks until every thread has finished. No new item is started after a failure.
///
/// # Errors
///
/// Returns the error of the earliest failed item.
///
/// # Panics
///
/// Panics when `work` panics.
///
/// # Examples
///
/// ```
/// let doubled = brahmin_core::parallel::try_map(&[1, 2, 3], |number| Ok(number * 2))?;
/// assert_eq!(doubled, [2, 4, 6]);
/// # Ok::<(), anyhow::Error>(())
/// ```
pub fn try_map<T: Sync, R: Send>(
    items: &[T],
    work: impl Fn(&T) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKERS)
        .min(items.len());
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let run = || {
        let mut results = Vec::new();
        while !failed.load(Ordering::Relaxed) {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(index) else {
                break;
            };
            let result = work(item);
            if result.is_err() {
                failed.store(true, Ordering::Relaxed);
            }
            results.push((index, result));
        }
        results
    };
    let mut results: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = (0..workers).map(|_| scope.spawn(run)).collect();
        threads
            .into_iter()
            .flat_map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    results.sort_unstable_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results keep the items' order, however the threads are scheduled.
    #[test]
    fn returns_results_in_item_order() -> Result<()> {
        let items: Vec<usize> = (0..1000).collect();
        assert_eq!(try_map(&items, |item| Ok(*item))?, items);
        assert!(try_map(&[] as &[usize], |item| Ok(*item))?.is_empty());
        Ok(())
    }

    /// A failure is returned and is never mistaken for a shorter list of results.
    #[test]
    fn reports_a_failed_item() {
        let items: Vec<usize> = (0..100).collect();
        let error = try_map(&items, |item| {
            anyhow::ensure!(*item != 7, "item {item}");
            Ok(*item)
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "item 7");
    }
}
