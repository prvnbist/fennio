//! One file per operation. Each phase owns its files here.

// Phase A: read and understand
pub mod find;
pub mod grep;
pub mod info;
pub mod outline;
pub mod tree;
pub mod view;

// Phase B: change
pub mod apply;
pub mod change;
pub mod edit;
pub mod files;
pub mod replace;
pub mod undo;
pub mod write;

// Phase C: recover and run
pub mod checkpoint;
pub mod jobs;
pub mod run;

use crate::Result;

/// Runs `work` on every item with a few threads, and keeps the order.
fn in_parallel<T: Send, R: Send>(
    items: &mut [T],
    threads: usize,
    work: impl Fn(&mut T) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    if items.len() < 64 {
        return items.iter_mut().map(work).collect();
    }
    let size = items.len().div_ceil(threads.max(1));
    let parts: Vec<Result<Vec<R>>> = std::thread::scope(|scope| {
        let threads: Vec<_> = items
            .chunks_mut(size)
            .map(|chunk| scope.spawn(|| chunk.iter_mut().map(&work).collect()))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    let mut all = Vec::with_capacity(items.len());
    for part in parts {
        all.extend(part?);
    }
    Ok(all)
}
