//! Ends a computation that is too large or that nobody waits for any more.

/// Why something was not computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfinished {
    /// More edges cross than BigQuery has room for.
    Exhausted,
    /// The caller did not want to go on.
    Stopped,
}

/// Is told now and then how many steps, of a few nanoseconds each, were done since the last call,
/// and answers whether to go on.
pub type GoesOn<'a> = &'a dyn Fn(usize) -> bool;

/// The most crossings that edges which are snapped together may have. BigQuery limits the memory
/// instead: lines with 2,750,000 of them passed and some with 2,920,000 did not.
pub(super) const MOST_CROSSINGS: usize = 2_800_000;

/// Tells `goes_on` about steps.
pub(super) fn count(goes_on: GoesOn<'_>, steps: usize) -> Result<(), Unfinished> {
    if goes_on(steps) {
        Ok(())
    } else {
        Err(Unfinished::Stopped)
    }
}
