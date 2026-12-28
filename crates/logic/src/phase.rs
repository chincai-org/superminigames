//! Engine phase machine (section 12.1, ARC-5).
//!
//! The table of section 12.1 lists a `Guard` column that this pure transition
//! cannot evaluate (it has no lobby state), so a guard is the caller's job: the
//! trigger is only produced once the guard holds. The `(none) -> Lobby` row is
//! the actor's initial value, not a transition, so it has no trigger here.

#[allow(unused_imports)]
use vstd::prelude::*;

verus! {

/// Engine phase (section 12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Phase {
    /// The actor exists and the match has not started.
    Lobby,
    /// A round slot is starting: presence check, participants, pool, attempts.
    Starting,
    /// A game is running.
    InRound,
    /// A slot has been processed; totals are updated.
    RoundFinished,
    /// Terminal: the match is over.
    MatchFinished,
    /// Terminal: the match was abandoned.
    Cancelled,
}

/// One variant per trigger row of the table in section 12.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PhaseTrigger {
    /// `StartMatch` from the host; the caller has checked every guard.
    StartMatch,
    /// `Cancel` from the host.
    Cancel,
    /// The host left or disconnected.
    HostLeft,
    /// The round-start presence check found `InMatch <= 1` (RND-2).
    PresenceCheckFailed,
    /// The slot was skipped or forfeited: NotEnoughPlayers, EmptyPool or
    /// StartFailed (RND-3), or a forfeit of the single present player (RND-14).
    SlotSkipped,
    /// A game instance initialized successfully (RND-4).
    AttemptSucceeded,
    /// The game finished, the deadline was reached, or every participant left.
    RoundEnded,
    /// A fatal error, a panic, or an invalid result: the slot is skipped (RND-9).
    RoundAborted,
    /// `RoundFinished` with slots left (MTH-1).
    MoreSlotsRemain,
    /// `RoundFinished` after the last slot (MTH-1).
    LastSlotProcessed,
    /// `Starting` or `RoundFinished` after a `Leave` left one InMatch player
    /// (LOB-17, PRS-10): the match ends at once instead of running another slot.
    MatchForfeited,
    /// The LOB-16 idle timeout expired in `Lobby` (LOB-16, DEC-71).
    IdleTimeout,
    /// The event channel was full (ARC-10, DEC-71): any non-terminal phase ends.
    Overload,
}

/// The engine phase transition table of section 12.1 (VER-14).
///
/// Every allowed `(from, trigger, to)` row appears here, including the terminal
/// row `MatchFinished, Cancelled | any | terminal` (which yields `None`).
pub open spec fn is_table_transition(
    from: Phase,
    trigger: PhaseTrigger,
    to: Option<Phase>,
) -> bool {
    // 12.1: Lobby | StartMatch -> Starting (slot 0).
    (from == Phase::Lobby && trigger == PhaseTrigger::StartMatch && to == Some(Phase::Starting))
    // 12.1: Lobby | Cancel -> Cancelled.
        || (from == Phase::Lobby && trigger == PhaseTrigger::Cancel && to == Some(Phase::Cancelled))
        // 12.1: Lobby | host leaves or disconnects -> Cancelled.
        || (from == Phase::Lobby && trigger == PhaseTrigger::HostLeft && to == Some(Phase::Cancelled))
        // 12.1: Lobby | idle timeout -> Cancelled.
        || (from == Phase::Lobby && trigger == PhaseTrigger::IdleTimeout && to == Some(
            Phase::Cancelled,
        ))
        // 12.1, ARC-10: any non-terminal phase | overload -> Cancelled.
        || (trigger == PhaseTrigger::Overload && from != Phase::MatchFinished && from
            != Phase::Cancelled && to == Some(Phase::Cancelled))
        // 12.1: Starting | presence check (InMatch <= 1) -> MatchFinished.
        || (from == Phase::Starting && trigger == PhaseTrigger::PresenceCheckFailed && to == Some(
            Phase::MatchFinished,
        ))
        // 12.1: Starting | slot skipped -> RoundFinished.
        || (from == Phase::Starting && trigger == PhaseTrigger::SlotSkipped && to == Some(
            Phase::RoundFinished,
        ))
        // 12.1: Starting | slot skipped or forfeited (aborted before the game
        // starts) -> RoundFinished.
        || (from == Phase::Starting && trigger == PhaseTrigger::RoundAborted && to == Some(
            Phase::RoundFinished,
        ))
        // 12.1, LOB-17: Starting, RoundFinished | Leave leaves 1 InMatch player -> MatchFinished.
        || (from == Phase::Starting && trigger == PhaseTrigger::MatchForfeited && to == Some(
            Phase::MatchFinished,
        ))
        || (from == Phase::RoundFinished && trigger == PhaseTrigger::MatchForfeited && to == Some(
            Phase::MatchFinished,
        ))
        // 12.1: Starting | attempt succeeded -> InRound.
        || (from == Phase::Starting && trigger == PhaseTrigger::AttemptSucceeded && to == Some(
            Phase::InRound,
        ))
        // 12.1: InRound | game finished, deadline reached or all participants left.
        || (from == Phase::InRound && trigger == PhaseTrigger::RoundEnded && to == Some(
            Phase::RoundFinished,
        ))
        // 12.1: InRound | Fatal error or panic, or invalid result -> RoundFinished (Skipped).
        || (from == Phase::InRound && trigger == PhaseTrigger::RoundAborted && to == Some(
            Phase::RoundFinished,
        ))
        // 12.1: RoundFinished | more slots remain -> Starting (next slot).
        || (from == Phase::RoundFinished && trigger == PhaseTrigger::MoreSlotsRemain && to == Some(
            Phase::Starting,
        ))
        // 12.1: RoundFinished | last slot processed -> MatchFinished.
        || (from == Phase::RoundFinished && trigger == PhaseTrigger::LastSlotProcessed && to == Some(
            Phase::MatchFinished,
        ))
}

/// The next phase, or `None` when the trigger does not apply to `phase`
/// (section 12.1). `Cancelled` and `MatchFinished` are terminal, so every
/// trigger returns `None` from them (VER-14).
pub fn next_phase(phase: Phase, trigger: PhaseTrigger) -> (r: Option<Phase>)
    // VER-14 (12.1, ARC-5): the four clauses below are the phase-machine properties.
    ensures
        // 12.1: `Cancelled` and `MatchFinished` are absorbing.
        (phase == Phase::MatchFinished || phase == Phase::Cancelled) ==> r.is_none(),
        // 12.1, ARC-5: `Cancelled` is reachable only from `Lobby` (cancel, host
        // leaves, idle timeout) or from a non-terminal phase by overload.
        (r == Some(Phase::Cancelled)) ==> (
            (phase == Phase::Lobby && (trigger == PhaseTrigger::Cancel || trigger
                == PhaseTrigger::HostLeft || trigger == PhaseTrigger::IdleTimeout))
                || (trigger == PhaseTrigger::Overload && phase != Phase::MatchFinished && phase
                != Phase::Cancelled)
        ),
        // 12.1: `InRound` is reachable only from `Starting` by a successful attempt.
        (r == Some(Phase::InRound)) ==> (phase == Phase::Starting
            && trigger == PhaseTrigger::AttemptSucceeded),
        // 12.1: every returned transition appears in the table.
        r.is_some() ==> is_table_transition(phase, trigger, r),
{
    match (phase, trigger) {
        (Phase::MatchFinished | Phase::Cancelled, _) => None,
        (Phase::Lobby, PhaseTrigger::StartMatch) => Some(Phase::Starting),
        // 12.1: cancel, host leaving and the LOB-16 idle timeout all cancel a lobby.
        (
            Phase::Lobby,
            PhaseTrigger::Cancel | PhaseTrigger::HostLeft | PhaseTrigger::IdleTimeout,
        ) => Some(Phase::Cancelled),
        // ARC-10, DEC-71: overload cancels from any non-terminal phase. It is
        // listed before the per-phase rows because the table gives it no phase.
        (_, PhaseTrigger::Overload) => Some(Phase::Cancelled),
        (Phase::Starting, PhaseTrigger::PresenceCheckFailed) => Some(Phase::MatchFinished),
        // LOB-17: a `Leave` that leaves one InMatch player ends the match at once,
        // whether the slot was starting or had just been recorded.
        (Phase::Starting | Phase::RoundFinished, PhaseTrigger::MatchForfeited) => {
            Some(Phase::MatchFinished)
        },
        (Phase::Starting, PhaseTrigger::SlotSkipped | PhaseTrigger::RoundAborted) => {
            Some(Phase::RoundFinished)
        },
        (Phase::Starting, PhaseTrigger::AttemptSucceeded) => Some(Phase::InRound),
        (Phase::InRound, PhaseTrigger::RoundEnded | PhaseTrigger::RoundAborted) => {
            Some(Phase::RoundFinished)
        },
        (Phase::RoundFinished, PhaseTrigger::MoreSlotsRemain) => Some(Phase::Starting),
        (Phase::RoundFinished, PhaseTrigger::LastSlotProcessed) => Some(Phase::MatchFinished),
        _ => None,
    }
}

} // verus!
