/// Controls how periodic timers recover when deadlines were missed.
///
/// The policy only affects `every` timers; one-shot `after` timers always fire
/// once when due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TimerPolicy {
    /// Re-arms the next period relative to the current time, skipping missed
    /// ticks. This is the default.
    #[default]
    SkipMissed,
    /// Re-arms the next period relative to the previous deadline. Missed ticks
    /// become due immediately and fire on subsequent `poll_timers` calls.
    CatchUp,
}
