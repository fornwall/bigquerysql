use std::marker::PhantomData;

use crate::error::Error;

const RECURSION_BUDGET: usize = 7 * 256 * 1024;

const RESERVE_PAST_THE_LAST_CHARGE: usize = 256 * 1024;

/// The stack, in bytes, that each thread parsing or analyzing SQL must have left when it
/// calls this crate: 2 MiB.
///
/// SQL nested too deeply is rejected with an error before it exhausts this much stack, but
/// that check cannot enlarge the stack or see how much of it is left, so start parsing and
/// analysis on a thread with at least this much room, for example one created with
/// [`std::thread::Builder::stack_size`]. Tests check that it covers the deepest nesting
/// the parser and analyzer accept, in unoptimized builds too, on Linux x86-64. Add room for
/// your own code, including a [`Catalog`](crate::Catalog) that analyzes SQL itself.
pub const REQUIRED_STACK_SIZE: usize = RECURSION_BUDGET + RESERVE_PAST_THE_LAST_CHARGE;

fn stack_address() -> usize {
    let anchor = 0u8;
    std::ptr::from_ref(&anchor) as usize
}

#[derive(Clone)]
pub(crate) struct StackRoom {
    base: usize,
    budget: usize,
    // The base address is meaningless on any other thread.
    not_send: PhantomData<*const ()>,
}

impl StackRoom {
    pub(crate) fn of_this_thread() -> Self {
        Self::of_this_thread_within(RECURSION_BUDGET)
    }

    fn of_this_thread_within(budget: usize) -> Self {
        StackRoom {
            base: stack_address(),
            budget,
            not_send: PhantomData,
        }
    }

    pub(crate) fn has_room(&self) -> bool {
        self.base.abs_diff(stack_address()) < self.budget
    }
}

#[cold]
pub(crate) fn out_of_stack_space_parsing() -> Error {
    Error::resource_exhausted(
        None,
        "Out of stack space due to deeply nested query expression during query parsing",
    )
}

#[cold]
pub(crate) fn out_of_stack_space_resolving() -> Error {
    Error::resource_exhausted(
        None,
        "Out of stack space due to deeply nested query expression during query resolution",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spend(room: &StackRoom, level: usize) -> usize {
        let padding = std::hint::black_box([0u64; 64]);
        if !room.has_room() {
            return level;
        }
        let rejected_at = spend(room, level + 1);
        std::hint::black_box(padding);
        rejected_at
    }

    fn depth_rejected_at(budget: usize, thread_stack: usize) -> usize {
        std::thread::Builder::new()
            .stack_size(thread_stack)
            .spawn(move || spend(&StackRoom::of_this_thread_within(budget), 0))
            .expect("a probe thread spawns")
            .join()
            .expect("the probe overran its thread stack instead of rejecting")
    }

    #[test]
    fn a_deeper_budget_admits_a_deeper_recursion() {
        let shallow = depth_rejected_at(64 * 1024, 8 * 1024 * 1024);
        let deep = depth_rejected_at(1024 * 1024, 8 * 1024 * 1024);
        assert!(
            deep > shallow && shallow > 0,
            "a sixteen-fold budget admitted {deep} levels against {shallow}, so \
             `stack_address` is not observing the stack pointer",
        );
    }

    #[test]
    fn the_budget_and_not_the_threads_size_decides_the_depth() {
        const BUDGET: usize = 256 * 1024;
        assert_eq!(
            depth_rejected_at(BUDGET, 4 * 1024 * 1024),
            depth_rejected_at(BUDGET, 64 * 1024 * 1024),
            "the same budget rejected at different depths on a 4 MiB and a 64 MiB thread; a \
             query the emulator accepts must not become one it rejects because a caller sized \
             its thread differently",
        );
    }

    #[test]
    fn a_recursion_past_the_budget_rejects_instead_of_overrunning_the_thread() {
        assert!(
            depth_rejected_at(128 * 1024, 512 * 1024) > 0,
            "the guard rejected at the very first charge, so the run below the budget it was \
             given proves nothing about a recursion reaching it",
        );
    }
}
