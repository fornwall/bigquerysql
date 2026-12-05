use std::marker::PhantomData;

use crate::error::Error;

pub(crate) const RECURSION_BUDGET: usize = 7 * 256 * 1024;

pub(crate) const RESERVE_PAST_THE_LAST_CHARGE: usize = 256 * 1024;

/// Required stack size in bytes for each thread that parses or analyzes SQL.
///
/// Configure the calling thread's stack before invoking the frontend; recursion guards
/// limit nesting but do not enlarge the stack or discover the thread's remaining space.
/// The 2 MiB provision includes a 256 KiB reserve beyond the byte guard for entry frames,
/// work between guard checks, and cleanup. Stack tests cover parser-produced trees at the
/// accepted nesting boundaries, including unoptimized builds on Linux x86-64.
/// Callers must account separately for their own stack use and recursive catalog callbacks.
pub const REQUIRED_STACK_SIZE: usize = RECURSION_BUDGET + RESERVE_PAST_THE_LAST_CHARGE;

fn address_of_a_local_in_this_frame() -> usize {
    let anchor = 0u8;
    std::ptr::from_ref(&anchor) as usize
}

#[derive(Clone)]
pub(crate) struct StackRoom {
    base: usize,
    budget: usize,
    a_base_is_only_meaningful_on_the_thread_that_captured_it: PhantomData<*const ()>,
}

impl StackRoom {
    pub(crate) fn of_this_thread() -> Self {
        Self::of_this_thread_within(RECURSION_BUDGET)
    }

    fn of_this_thread_within(budget: usize) -> Self {
        StackRoom {
            base: address_of_a_local_in_this_frame(),
            budget,
            a_base_is_only_meaningful_on_the_thread_that_captured_it: PhantomData,
        }
    }

    pub(crate) fn has_room(&self) -> bool {
        self.base.abs_diff(address_of_a_local_in_this_frame()) < self.budget
    }
}

pub(crate) fn out_of_stack_space_parsing() -> Error {
    Error::resource_exhausted(
        None,
        "Out of stack space due to deeply nested query expression during query parsing",
    )
}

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
        let refused_at = spend(room, level + 1);
        std::hint::black_box(padding);
        refused_at
    }

    fn depth_refused_at(budget: usize, thread_stack: usize) -> usize {
        std::thread::Builder::new()
            .stack_size(thread_stack)
            .spawn(move || spend(&StackRoom::of_this_thread_within(budget), 0))
            .expect("a probe thread spawns")
            .join()
            .expect("the probe overran its thread stack instead of refusing")
    }

    #[test]
    fn a_deeper_budget_admits_a_deeper_recursion() {
        let shallow = depth_refused_at(64 * 1024, 8 * 1024 * 1024);
        let deep = depth_refused_at(1024 * 1024, 8 * 1024 * 1024);
        assert!(
            deep > shallow && shallow > 0,
            "a sixteen-fold budget admitted {deep} levels against {shallow}, so \
             `address_of_a_local_in_this_frame` is not observing the stack pointer",
        );
    }

    #[test]
    fn the_budget_and_not_the_threads_size_decides_the_depth() {
        const BUDGET: usize = 256 * 1024;
        assert_eq!(
            depth_refused_at(BUDGET, 4 * 1024 * 1024),
            depth_refused_at(BUDGET, 64 * 1024 * 1024),
            "the same budget refused at different depths on a 4 MiB and a 64 MiB thread; a \
             query the emulator accepts must not become one it refuses because a caller sized \
             its thread differently",
        );
    }

    #[test]
    fn a_recursion_past_the_budget_refuses_instead_of_overrunning_the_thread() {
        assert!(
            depth_refused_at(128 * 1024, 512 * 1024) > 0,
            "the guard refused at the very first charge, so the run below the budget it was \
             given proves nothing about a recursion reaching it",
        );
    }
}
